//! Video comes from ffmpeg: its ddagrab source captures a display with Desktop
//! Duplication on the graphics card the display is connected to, and a
//! hardware encoder turns it into H.264. Which combination works depends on
//! the machine (a laptop's displays may hang off the integrated GPU while the
//! encoder is on the discrete one), so `start_video` tries them from fastest
//! to most compatible and remembers the one that worked for each display.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Stdio};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::Duration;

use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};

use super::command;
use crate::display::Display;
use crate::logf;

/// A running capture.
pub struct Video {
    child: Child,
    pub out: ChildStdout,
    /// What it produced first, read to make sure it works.
    pub first: Vec<u8>,
    /// false: a test pattern instead of the screen.
    pub screen: bool,
}

impl Video {
    pub fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        self.stop();
    }
}

/// ffmpeg next to this program, on PATH, or where winget links it.
pub fn ffmpeg_path() -> Result<PathBuf, String> {
    if let Ok(exe) = std::env::current_exe() {
        let p = exe.with_file_name("ffmpeg.exe");
        if p.exists() {
            return Ok(p);
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let p = dir.join("ffmpeg.exe");
            if p.exists() {
                return Ok(p);
            }
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let p = PathBuf::from(local).join(r"Microsoft\WinGet\Links\ffmpeg.exe");
        if p.exists() {
            return Ok(p);
        }
    }
    Err("ffmpeg not found: install it with  winget install Gyan.FFmpeg".into())
}

/// Where Desktop Duplication finds a display: the index of the graphics
/// adapter it is connected to, its output index there, and the adapter's
/// vendor. ffmpeg's d3d11va device and ddagrab filter take these indices.
struct Output {
    adapter: u32,
    output: u32,
    vendor: u32,
}

fn dxgi_outputs() -> HashMap<String, Output> {
    let mut out = HashMap::new();
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return out };
    for a in 0.. {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(a) }) else { break };
        let vendor = unsafe { adapter.GetDesc1() }.map(|d| d.VendorId).unwrap_or(0);
        for o in 0.. {
            let Ok(output) = (unsafe { adapter.EnumOutputs(o) }) else { break };
            if let Ok(desc) = unsafe { output.GetDesc() } {
                let n = desc.DeviceName.iter().position(|&c| c == 0).unwrap_or(desc.DeviceName.len());
                out.insert(String::from_utf16_lossy(&desc.DeviceName[..n]), Output { adapter: a, output: o, vendor });
            }
        }
    }
    out
}

/// The H.264 encoders that work on this machine, hardware ones first. ffmpeg
/// lists an encoder whether or not the hardware for it exists, so each is
/// tried on a few blank frames.
pub fn encoders() -> &'static [&'static str] {
    static LIST: OnceLock<Vec<&'static str>> = OnceLock::new();
    LIST.get_or_init(|| {
        let mut list = Vec::new();
        match ffmpeg_path() {
            Err(e) => logf!("{e}"),
            Ok(ff) => {
                for enc in ["h264_nvenc", "h264_amf", "h264_qsv"] {
                    let ok = command(&ff)
                        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-f", "lavfi", "-i"])
                        .args(["color=black:size=640x360:rate=30", "-frames:v", "5", "-pix_fmt", "nv12", "-c:v", enc])
                        .args(["-f", "null", "-"])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status()
                        .is_ok_and(|s| s.success());
                    if ok {
                        list.push(enc);
                    }
                }
            }
        }
        list.push("libx264");
        logf!("H.264 encoders: {list:?}");
        list
    })
}

fn vendor_encoder(vendor: u32) -> Option<&'static str> {
    match vendor {
        0x10DE => Some("h264_nvenc"),
        0x1002 | 0x1022 => Some("h264_amf"),
        _ => None, // Intel's encoder takes D3D11 frames only through hwmap: use the copy path
    }
}

/// Low-latency H.264 like the other hosts': constant bitrate, no B-frames, a
/// key frame every ten seconds, BT.709 colour.
fn encoder_args(enc: &str, fps: i32, kbps: i32) -> Vec<String> {
    let rate = format!("{kbps}k");
    let buf = format!("{}k", (kbps / 4).max(500)); // a quarter second: small, for low latency
    let mut a: Vec<&str> = vec!["-c:v", enc];
    match enc {
        "h264_nvenc" => a.extend(["-preset", "p1", "-tune", "ull", "-zerolatency", "1", "-rc", "cbr", "-profile:v", "high"]),
        "h264_amf" => a.extend(["-usage", "ultralowlatency", "-rc", "cbr", "-profile:v", "high"]),
        "h264_qsv" => a.extend(["-preset", "veryfast", "-look_ahead", "0", "-low_delay_brc", "1", "-profile:v", "high"]),
        _ => a.extend(["-preset", "ultrafast", "-tune", "zerolatency"]),
    }
    let gop = (fps * 10).to_string();
    let mut out: Vec<String> = a.into_iter().map(String::from).collect();
    out.extend(
        [
            "-b:v", &rate, "-maxrate", &rate, "-bufsize", &buf, "-bf", "0", "-g", &gop,
            "-color_primaries", "bt709", "-color_trc", "bt709", "-colorspace", "bt709",
            "-flush_packets", "1", "-f", "h264", "pipe:1",
        ]
        .map(String::from),
    );
    out
}

fn sw_scale(w: i32, h: i32) -> String {
    format!("scale={w}:{h}:flags=bilinear:out_color_matrix=bt709:out_range=tv,format=nv12")
}

struct Plan {
    name: String,
    args: Vec<String>,
}

fn plans(disp: &Display, w: i32, h: i32, fps: i32, kbps: i32, cursor: bool) -> Vec<Plan> {
    let encs = encoders();
    let best = encs[0];
    let mouse = if cursor { "1" } else { "0" };
    let mut plans = Vec::new();
    let strs = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    if let Some(o) = dxgi_outputs().get(&disp.dev) {
        let device = strs(&["-init_hw_device", &format!("d3d11va=dda:{}", o.adapter), "-filter_hw_device", "dda"]);
        let grab = format!("ddagrab=output_idx={}:framerate={fps}:draw_mouse={mouse}", o.output);
        // Fastest: the frames never leave the graphics card the display is
        // on, when that card has an encoder of its own.
        if let Some(enc) = vendor_encoder(o.vendor).filter(|e| encs.contains(e)) {
            let mut args = device.clone();
            args.extend(strs(&["-filter_complex", &format!("{grab},scale_d3d11=width={w}:height={h}:format=nv12")]));
            args.extend(encoder_args(enc, fps, kbps));
            plans.push(Plan { name: format!("Desktop Duplication + {enc} on the GPU"), args });
        }
        // Otherwise each frame is copied to memory, scaled there and handed
        // to whichever encoder works.
        let mut args = device;
        args.extend(strs(&["-filter_complex", &format!("{grab},hwdownload,format=bgra,{}", sw_scale(w, h))]));
        args.extend(encoder_args(best, fps, kbps));
        plans.push(Plan { name: format!("Desktop Duplication + {best}"), args });
    } else {
        logf!("display {} ({}) has no Desktop Duplication output", disp.id, disp.dev);
    }
    // Last resort: GDI screen capture, slower but independent of the GPU.
    let mut args = strs(&[
        "-f", "gdigrab", "-framerate", &fps.to_string(),
        "-offset_x", &(disp.x as i32).to_string(), "-offset_y", &(disp.y as i32).to_string(),
        "-video_size", &format!("{}x{}", disp.w, disp.h), "-draw_mouse", mouse, "-i", "desktop",
        "-vf", &sw_scale(w, h),
    ]);
    args.extend(encoder_args(best, fps, kbps));
    plans.push(Plan { name: format!("GDI capture + {best}"), args });
    plans
}

/// Starts ffmpeg and waits for its first output, so that a pipeline that
/// cannot work on this machine is noticed before the viewer is told anything.
fn try_ffmpeg(ff: &Path, args: &[String], wait: Duration) -> Result<(Child, ChildStdout, Vec<u8>), String> {
    let mut child = command(ff)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    if let Some(err) = child.stderr.take() {
        std::thread::spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                logf!("ffmpeg: {line}");
            }
        });
    }
    let mut out = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 64 << 10];
        let n = out.read(&mut buf).unwrap_or(0);
        buf.truncate(n);
        let _ = tx.send((buf, out));
    });
    match rx.recv_timeout(wait) {
        Ok((first, out)) if !first.is_empty() => Ok((child, out, first)),
        _ => {
            let _ = child.kill();
            let _ = child.wait();
            Err("no video".into())
        }
    }
}

static LAST_GOOD: Mutex<Option<HashMap<u32, String>>> = Mutex::new(None);

pub fn start_video(disp: &Display, w: i32, h: i32, fps: i32, kbps: i32, cursor: bool) -> Result<Video, String> {
    let ff = ffmpeg_path()?;
    let mut plans = plans(disp, w, h, fps, kbps, cursor);
    let good = LAST_GOOD.lock().unwrap().get_or_insert_with(HashMap::new).get(&disp.id).cloned();
    if let Some(i) = plans.iter().position(|p| Some(&p.name) == good.as_ref()) {
        plans.swap(0, i);
    }
    for p in &plans {
        match try_ffmpeg(&ff, &p.args, Duration::from_secs(6)) {
            Ok((child, out, first)) => {
                if good.as_ref() != Some(&p.name) {
                    logf!("display {} captured with {}", disp.id, p.name);
                    LAST_GOOD.lock().unwrap().get_or_insert_with(HashMap::new).insert(disp.id, p.name.clone());
                }
                return Ok(Video { child, out, first, screen: true });
            }
            Err(e) => logf!("display {}: {} did not work: {e}", disp.id, p.name),
        }
    }
    // Nothing could capture the screen, which happens while Windows shows the
    // lock screen or a UAC prompt, or when the host runs without a desktop. A
    // test pattern at least shows the viewer that the connection works.
    logf!("display {}: sending the test pattern", disp.id);
    let mut args: Vec<String> = ["-re", "-f", "lavfi", "-i", &format!("testsrc2=size={w}x{h}:rate={fps}"), "-vf", "format=nv12"]
        .map(String::from)
        .to_vec();
    args.extend(encoder_args(encoders()[0], fps, kbps));
    let (child, out, first) = try_ffmpeg(&ff, &args, Duration::from_secs(6))?;
    Ok(Video { child, out, first, screen: false })
}
