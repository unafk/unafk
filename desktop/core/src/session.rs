//! One video connection to a host: connects, decodes, and carries input the
//! other way.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::annexb::Splitter;
use crate::decode::{self, Decoder, Frame};
use crate::wire::{self, StreamHeader, StreamRequest};

/// When one picture arrived and was decoded.
#[derive(Clone, Debug)]
pub struct Timing {
    pub index: u64,
    pub bytes: usize,
    pub key: bool,
    /// When the picture's last byte arrived.
    pub arrived: Instant,
    /// When it was known to be complete and went to the decoder.
    pub submitted: Instant,
    pub decoded: Instant,
    /// Time since the picture before it arrived; zero for the first.
    pub gap_ms: f64,
    /// "vaapi", "d3d11va" or "software".
    pub decoder: &'static str,
}

pub enum Event {
    Frame(Arc<Frame>, Timing),
    /// A picture the decoder could not read.
    DecodeError(String),
    /// The session is over, with why in words for the user. Sent once.
    End(String),
}

struct Inner {
    host: String,
    header: StreamHeader,
    writer: Mutex<TcpStream>,
    latest: Mutex<Option<Arc<Frame>>>,
    ended: AtomicBool,
    connect_ms: f64,
    header_ms: f64,
    started: Instant,
}

/// Cheap to clone; every clone is the same session.
#[derive(Clone)]
pub struct Session {
    inner: Arc<Inner>,
}

pub fn ms(from: Instant, to: Instant) -> f64 {
    to.saturating_duration_since(from).as_secs_f64() * 1000.0
}

impl Session {
    /// Connects and waits for the host's answer, which includes starting its
    /// capture: a second or two. `on_event` is then called on the session's
    /// own thread for every picture, and once at the end.
    pub fn connect(host: &str, request: &StreamRequest, on_event: impl FnMut(Event) + Send + 'static) -> Result<Session, String> {
        let started = Instant::now();
        let mut stream = wire::dial(host, Duration::from_secs(8))?;
        let connect_ms = ms(started, Instant::now());
        stream.write_all(format!("{}\n", request.line()).as_bytes()).map_err(|e| format!("Could not reach {host}: {e}"))?;

        // The header line, read by hand so that no video byte is lost in a
        // buffered reader.
        let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
        let mut head = Vec::new();
        let mut buf = vec![0u8; 1 << 18];
        let rest = loop {
            let n = stream.read(&mut buf).map_err(|_| "The computer did not answer.".to_string())?;
            if n == 0 {
                return Err("The computer did not answer.".into());
            }
            head.extend_from_slice(&buf[..n]);
            if let Some(nl) = head.iter().position(|&b| b == b'\n') {
                let rest = head.split_off(nl + 1);
                head.truncate(nl);
                break rest;
            }
            if head.len() > 1 << 16 {
                return Err("The computer sent something that is not an unafk answer.".into());
            }
        };
        let header_at = Instant::now();
        let header: StreamHeader =
            serde_json::from_slice(&head).map_err(|_| "The computer sent something that is not an unafk answer.".to_string())?;
        if header.error.is_some() || header.ended == Some(true) || header.w.is_none() {
            return Err(match header.error.as_deref() {
                Some("paused") => "The host is paused on that computer.".into(),
                Some("ended") => "The session was ended at the computer.".into(),
                Some(e) => e.to_string(),
                None => "The computer refused the connection.".into(),
            });
        }
        let decoder = decode::new_decoder()?;
        let _ = stream.set_read_timeout(None);
        let writer = stream.try_clone().map_err(|e| e.to_string())?;
        let inner = Arc::new(Inner {
            host: host.to_string(),
            header,
            writer: Mutex::new(writer),
            latest: Mutex::new(None),
            ended: AtomicBool::new(false),
            connect_ms,
            header_ms: ms(started, header_at),
            started,
        });
        let theirs = inner.clone();
        std::thread::Builder::new()
            .name("unafk-session".into())
            .spawn(move || receive(theirs, stream, rest, header_at, decoder, on_event))
            .map_err(|e| e.to_string())?;
        Ok(Session { inner })
    }

    pub fn host(&self) -> &str {
        &self.inner.host
    }

    pub fn header(&self) -> &StreamHeader {
        &self.inner.header
    }

    /// Time to open the connection: about one network round trip.
    pub fn connect_ms(&self) -> f64 {
        self.inner.connect_ms
    }

    /// Time until the host answered, which includes starting its capture.
    pub fn header_ms(&self) -> f64 {
        self.inner.header_ms
    }

    pub fn started(&self) -> Instant {
        self.inner.started
    }

    /// The newest decoded picture.
    pub fn latest(&self) -> Option<Arc<Frame>> {
        self.inner.latest.lock().unwrap().clone()
    }

    pub fn ended(&self) -> bool {
        self.inner.ended.load(Ordering::Relaxed)
    }

    /// Ends the session. The end event says "stopped".
    pub fn stop(&self) {
        self.inner.ended.store(true, Ordering::Relaxed);
        let _ = self.inner.writer.lock().unwrap().shutdown(Shutdown::Both);
    }

    fn send(&self, line: String) {
        if self.ended() {
            return;
        }
        let mut w = self.inner.writer.lock().unwrap();
        let _ = w.write_all(line.as_bytes());
    }

    /// Positions are 0–1 across the streamed display.
    pub fn move_to(&self, x: f64, y: f64) {
        self.send(format!("{{\"t\":\"m\",\"x\":{x:.5},\"y\":{y:.5}}}\n"));
    }

    /// Button 0 is left, 1 right, 2 middle.
    pub fn button(&self, b: u8, down: bool, x: f64, y: f64) {
        self.send(format!("{{\"t\":\"b\",\"b\":{b},\"d\":{down},\"x\":{x:.5},\"y\":{y:.5}}}\n"));
    }

    pub fn scroll(&self, dx: f64, dy: f64) {
        self.send(format!("{{\"t\":\"s\",\"dx\":{dx:.5},\"dy\":{dy:.5}}}\n"));
    }

    /// `code` is an Android key code and `meta` an Android meta state, which
    /// is what every host expects.
    pub fn key(&self, code: u32, down: bool, meta: u32) {
        self.send(format!("{{\"t\":\"k\",\"c\":{code},\"d\":{down},\"m\":{meta}}}\n"));
    }

    pub fn text(&self, s: &str) {
        self.send(format!("{{\"t\":\"u\",\"s\":{}}}\n", serde_json::Value::from(s)));
    }
}

/// Collects the NAL units of one picture, as Annex B.
#[derive(Default)]
struct Picture {
    bytes: Vec<u8>,
    key: bool,
    has_slice: bool,
    arrived: Option<Instant>,
}

fn receive(
    inner: Arc<Inner>,
    mut stream: TcpStream,
    rest: Vec<u8>,
    rest_at: Instant,
    mut decoder: Box<dyn Decoder>,
    mut on_event: impl FnMut(Event),
) {
    let mut splitter = Splitter::new();
    let mut pic = Picture::default();
    let mut started = false; // a decoder has to start at a key frame
    let mut index = 0u64;
    let mut last_arrived: Option<Instant> = None;
    let mut buf = vec![0u8; 1 << 18];
    let mut chunk = rest;
    let mut at = rest_at;
    let why = loop {
        let mut done: Vec<Picture> = Vec::new();
        splitter.feed(&chunk, at, |nal, when, next_type, next_starts| {
            let Some(&first) = nal.first() else { return };
            let kind = first & 0x1F;
            if matches!(kind, 1 | 5 | 7 | 8) {
                pic.bytes.extend_from_slice(&[0, 0, 0, 1]);
                pic.bytes.extend_from_slice(nal);
            }
            if matches!(kind, 1 | 5) {
                pic.key |= kind == 5;
                pic.has_slice = true;
                pic.arrived = Some(when);
            }
            // A picture may come as several slices. It is complete when what
            // follows is not another slice of the same picture.
            let more = matches!(next_type, 1 | 5) && !next_starts;
            if pic.has_slice && !more {
                done.push(std::mem::take(&mut pic));
            }
        });
        for p in done {
            started |= p.key;
            if !started {
                continue;
            }
            let submitted = Instant::now();
            let arrived = p.arrived.unwrap_or(submitted);
            match decoder.decode(&p.bytes) {
                Ok(Some(frame)) => {
                    let frame = Arc::new(frame);
                    *inner.latest.lock().unwrap() = Some(frame.clone());
                    let t = Timing {
                        index,
                        bytes: p.bytes.len(),
                        key: p.key,
                        arrived,
                        submitted,
                        decoded: Instant::now(),
                        gap_ms: last_arrived.map(|l| ms(l, arrived)).unwrap_or(0.0),
                        decoder: decoder.name(),
                    };
                    index += 1;
                    last_arrived = Some(arrived);
                    on_event(Event::Frame(frame, t));
                }
                Ok(None) => {}
                Err(e) => on_event(Event::DecodeError(e)),
            }
        }
        if splitter.pending() > 32 << 20 {
            break "The computer sent a picture this app cannot read.";
        }
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break "The computer closed the connection.",
            Ok(n) => {
                at = Instant::now();
                chunk.clear();
                chunk.extend_from_slice(&buf[..n]);
            }
        }
    };
    let why = if inner.ended.swap(true, Ordering::Relaxed) { "stopped" } else { why };
    let _ = stream.shutdown(Shutdown::Both);
    on_event(Event::End(why.to_string()));
}

/// Where pointer and keyboard input goes. A session is one; tests use a
/// stand-in that only writes down what it was given.
pub trait Input {
    fn move_to(&self, x: f64, y: f64);
    fn button(&self, b: u8, down: bool, x: f64, y: f64);
    fn scroll(&self, dx: f64, dy: f64);
    fn key(&self, code: u32, down: bool, meta: u32);
    fn text(&self, s: &str);
}

impl Input for Session {
    fn move_to(&self, x: f64, y: f64) {
        Session::move_to(self, x, y)
    }

    fn button(&self, b: u8, down: bool, x: f64, y: f64) {
        Session::button(self, b, down, x, y)
    }

    fn scroll(&self, dx: f64, dy: f64) {
        Session::scroll(self, dx, dy)
    }

    fn key(&self, code: u32, down: bool, meta: u32) {
        Session::key(self, code, down, meta)
    }

    fn text(&self, s: &str) {
        Session::text(self, s)
    }
}
