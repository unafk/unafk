//! Sends a session's video so that what the viewer sees stays live. The
//! encoder is read all the time into a short queue of frames; this sends them
//! in small pieces and watches how long the oldest one has waited. When the
//! connection cannot keep up, waiting frames are dropped up to the next key
//! frame and ffmpeg is restarted at a lower bitrate (a new ffmpeg starts with
//! a key frame). After a quiet spell the bitrate goes back up. The same design
//! as the Go host's sender.

use std::collections::VecDeque;
use std::io::Write;
use std::net::TcpStream;
use std::process::ChildStdout;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::display::Display;
use crate::flv::{FlvReader, Frame};
use crate::logf;
use crate::platform::{self, Video};

/// How long a frame may wait for the connection before the queue is dropped.
const LIMIT: Duration = Duration::from_millis(100);
/// Frames behind a key frame also get the time it took to send, up to this,
/// fading out over KEY_FADE.
const KEY_ALLOW_MAX: Duration = Duration::from_millis(500);
const KEY_FADE: Duration = Duration::from_secs(1);
const CHUNK: usize = 16 << 10;
const LOWER_GAP: Duration = Duration::from_secs(1);
const RESTART_GAP: Duration = Duration::from_secs(3);
/// A restart that has not produced a frame by then is given up.
const GIVE_UP: Duration = Duration::from_secs(5);
const QUIET_START: Duration = Duration::from_secs(10);
const QUIET_MAX: Duration = Duration::from_secs(120);
const FLOOR_KBPS: i32 = 2000;

struct Queued {
    frame: Frame,
    at: Instant,
}

struct Shared {
    q: VecDeque<Queued>,
    /// The encoder whose frames are sent; older ones are being stopped.
    live: u64,
    /// Running encoders. Dropping one stops its ffmpeg.
    videos: Vec<(u64, Video)>,
    /// The live encoder stopped.
    ended: bool,
    /// A restart that has not produced its first frame yet.
    pending: Option<u64>,
    next_gen: u64,
}

type Sh = Arc<(Mutex<Shared>, Condvar)>;

/// What a restart needs to start the same capture again.
#[derive(Clone)]
struct Capture {
    disp: Display,
    w: i32,
    h: i32,
    fps: i32,
    cursor: bool,
    screen: bool,
}

fn pump(sh: Sh, enc: u64, mut frames: FlvReader<ChildStdout>) {
    loop {
        let r = frames.next();
        let (m, cv) = &*sh;
        let mut s = m.lock().unwrap();
        if enc != s.live {
            return; // replaced; its ffmpeg is being stopped
        }
        match r {
            Ok(frame) => s.q.push_back(Queued { frame, at: Instant::now() }),
            Err(_) => s.ended = true,
        }
        cv.notify_all();
        if s.ended {
            return;
        }
    }
}

/// Makes `v` the live encoder: its frames replace whatever is queued.
fn go_live(sh: &Sh, s: &mut Shared, enc: u64, mut v: Video) -> Vec<(u64, Video)> {
    let first = v.first.take();
    let frames = v.frames.take();
    s.live = enc;
    s.ended = false;
    s.q.clear();
    if let Some(frame) = first {
        s.q.push_back(Queued { frame, at: Instant::now() });
    }
    let old = std::mem::take(&mut s.videos);
    s.videos.push((enc, v));
    if let Some(frames) = frames {
        let sh = sh.clone();
        std::thread::spawn(move || pump(sh, enc, frames));
    }
    sh.1.notify_all();
    old
}

fn restart(sh: Sh, enc: u64, cap: Capture, kbps: i32, who: String) {
    let started = Instant::now();
    let res = platform::start_video(&cap.disp, cap.w, cap.h, cap.fps, kbps, cap.cursor);
    let mut s = sh.0.lock().unwrap();
    let wanted = s.pending == Some(enc);
    if wanted {
        s.pending = None;
    }
    match res {
        Ok(v) if wanted && v.screen == cap.screen && started.elapsed() < GIVE_UP => {
            let old = go_live(&sh, &mut s, enc, v);
            drop(s);
            drop(old); // stops the old ffmpeg
            logf!("video {who}: encoder restarted at {kbps} kbps in {} ms", started.elapsed().as_millis());
        }
        Ok(_) => logf!("video {who}: restart at {kbps} kbps given up"),
        Err(e) => logf!("video {who}: restart at {kbps} kbps failed: {e}"),
    }
}

/// Streams until the viewer leaves or the encoder stops. Returns bytes sent.
#[allow(clippy::too_many_arguments)]
pub fn run(conn: &mut TcpStream, video: Video, disp: Display, w: i32, h: i32, fps: i32, kbps: i32, cursor: bool, who: &str) -> u64 {
    // The test pattern is never dropped, as in the Go host.
    let droppable = video.screen;
    let cap = Capture { disp, w, h, fps, cursor, screen: video.screen };
    let sh: Sh = Arc::new((
        Mutex::new(Shared { q: VecDeque::new(), live: 0, videos: Vec::new(), ended: false, pending: None, next_gen: 2 }),
        Condvar::new(),
    ));
    {
        let mut s = sh.0.lock().unwrap();
        let _ = go_live(&sh, &mut s, 1, video);
    }

    let asked = kbps;
    let floor = FLOOR_KBPS.min(asked);
    let mut cur = asked;
    let start = Instant::now();
    let mut last_restart: Option<Instant> = None;
    let mut last_drop: Option<Instant> = None;
    let mut last_raise: Option<Instant> = None;
    let mut before_raise = asked;
    let mut quiet = QUIET_START;
    let mut dropping = false;
    // Frames were dropped: lower the bitrate (to `back_to` if a raise caused
    // it), judged by what the connection carried then.
    let (mut need_lower, mut drop_carried, mut back_to) = (false, 0.0f64, 0);
    let mut want_key = false;
    let mut pending_since: Option<Instant> = None;
    let (mut key_allow, mut key_done) = (Duration::ZERO, start);
    // What the connection carried lately, for choosing a lower bitrate.
    let mut window: VecDeque<(Instant, usize)> = VecDeque::new();
    let mut last_tune = start - Duration::from_secs(10);
    let mut total = 0u64;
    let (mut st_at, mut st_bytes, mut st_sent, mut st_dropped, mut st_late) = (start, 0usize, 0u32, 0u32, Duration::ZERO);

    let begin_restart = |sh: &Sh, kbps: i32| {
        let enc = {
            let mut s = sh.0.lock().unwrap();
            let g = s.next_gen;
            s.next_gen += 1;
            s.pending = Some(g);
            g
        };
        let (sh, cap, who) = (sh.clone(), cap.clone(), who.to_string());
        std::thread::spawn(move || restart(sh, enc, cap, kbps, who));
    };

    'outer: loop {
        let now = Instant::now();
        if now - last_tune >= Duration::from_secs(1) {
            platform::tune_send(conn);
            last_tune = now;
        }
        while window.front().is_some_and(|(t, _)| now - *t > Duration::from_secs(2)) {
            window.pop_front();
        }

        // Restarts, as in the Go host: a lower bitrate after drops (at most
        // once a second), otherwise at most every 3 s: the same bitrate for a
        // key frame while dropping, a higher one after a quiet spell.
        let pending = sh.0.lock().unwrap().pending.is_some();
        let since = |t: Option<Instant>| t.map_or(Duration::MAX, |t| now - t);
        if pending && pending_since.is_some_and(|t| now - t > GIVE_UP) {
            sh.0.lock().unwrap().pending = None;
            pending_since = None;
        } else if !pending && since(last_restart) >= LOWER_GAP {
            pending_since = None;
            let mut next = None;
            if need_lower {
                need_lower = false;
                let c = cur as f64;
                let mut k = (((drop_carried * 0.85).max(c * 0.35).min(c * 0.7)) as i32 / 100 * 100).max(floor);
                if back_to > 0 && back_to < cur {
                    k = back_to;
                }
                if k < cur {
                    next = Some((k, "frames were late"));
                }
            }
            if next.is_none() && since(last_restart) >= RESTART_GAP {
                if want_key {
                    next = Some((cur, "for a key frame"));
                } else if cur < asked && since(last_drop) >= quiet && since(last_restart) >= quiet {
                    next = Some((((cur as f64 * 1.2) as i32 / 100 * 100).min(asked), "no late frames for a while"));
                    (last_raise, before_raise) = (Some(now), cur);
                }
            }
            if let Some((k, why)) = next {
                cur = k;
                begin_restart(&sh, cur);
                (last_restart, pending_since) = (Some(now), Some(now));
                logf!("video {who}: restarting the encoder at {cur} kbps ({why})");
            }
        }

        // The next frame to send, dropping what is too late.
        let frame = {
            let (m, cv) = &*sh;
            let mut s = m.lock().unwrap();
            if !dropping && droppable && let Some(front) = s.q.front() {
                let fade = 1.0 - ((now - key_done).as_secs_f64() / KEY_FADE.as_secs_f64()).min(1.0);
                let late = now - front.at;
                st_late = st_late.max(late);
                if late > LIMIT + key_allow.mul_f64(fade) {
                    let span = window.front().map_or(Duration::ZERO, |(t, _)| now - *t).max(Duration::from_millis(250));
                    drop_carried = window.iter().map(|(_, n)| *n).sum::<usize>() as f64 * 8.0 / span.as_secs_f64() / 1000.0;
                    (dropping, want_key, need_lower, back_to) = (true, true, true, 0);
                    // Late soon after a raise: it was too much. Go back, and
                    // wait longer before trying again.
                    if last_raise.is_some_and(|t| now - t < quiet) {
                        quiet = (quiet * 2).min(QUIET_MAX);
                        back_to = before_raise;
                    }
                    last_raise = None;
                    last_drop = Some(now);
                    logf!(
                        "video {who}: {} frames waited, the oldest for {} ms, while the connection took {drop_carried:.0} kbit/s; dropping until a key frame",
                        s.q.len(),
                        late.as_millis()
                    );
                }
            }
            if dropping {
                while s.q.front().is_some_and(|f| !f.frame.key) {
                    s.q.pop_front();
                    st_dropped += 1;
                }
                if !s.q.is_empty() {
                    dropping = false;
                }
            }
            match s.q.pop_front() {
                Some(f) => f.frame,
                None => {
                    if s.ended {
                        break 'outer;
                    }
                    let _ = cv.wait_timeout(s, Duration::from_millis(50));
                    continue;
                }
            }
        };
        if frame.key {
            want_key = false;
        }

        let t0 = Instant::now();
        for piece in frame.data.chunks(CHUNK) {
            if conn.write_all(piece).is_err() {
                break 'outer;
            }
        }
        let done = Instant::now();
        if frame.key {
            (key_allow, key_done) = ((done - t0).min(KEY_ALLOW_MAX), done);
        }
        let n = frame.data.len();
        window.push_back((done, n));
        total += n as u64;
        st_bytes += n;
        st_sent += 1;

        if done - st_at >= Duration::from_secs(5) {
            let secs = (done - st_at).as_secs_f64();
            logf!(
                "video {who}: {:.2} Mbit/s, {st_sent} frames sent, {st_dropped} dropped, at most {} ms late, {cur} kbps",
                st_bytes as f64 * 8.0 / secs / 1e6,
                st_late.as_millis()
            );
            (st_at, st_bytes, st_sent, st_dropped, st_late) = (done, 0, 0, 0, Duration::ZERO);
        }
    }

    // Stop every encoder, outside the lock.
    let videos = {
        let mut s = sh.0.lock().unwrap();
        s.pending = None;
        s.live = u64::MAX;
        std::mem::take(&mut s.videos)
    };
    drop(videos);
    total
}
