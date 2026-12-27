//! Windows: displays from the desktop's monitor list, video through ffmpeg
//! (Desktop Duplication and the graphics card's encoder), sound from WASAPI
//! loopback, input through SendInput.

mod audio;
mod displays;
mod input;
mod keymap;
mod video;

pub use audio::start_audio;
pub use displays::{add_virtual_display, displays, gather_on, remove_virtual_display, set_main_display};
pub use input::Injector;
pub use video::{Video, start_video};

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use windows::Win32::System::Power::{ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};

use crate::logf;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A command for a helper program that opens no console window: the host is
/// a GUI program, so each console child would otherwise flash one.
pub fn command(bin: &Path) -> Command {
    let mut c = Command::new(bin);
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("unafk")
}

pub fn log_path() -> PathBuf {
    data_dir().join("host.log")
}

pub fn settings_path() -> PathBuf {
    data_dir().join("host.json")
}

/// Where a published headset app goes, so that headsets can update
/// themselves from this host instead of over a USB cable. The phone app sits
/// beside it as unafk-android.apk.
pub fn app_path() -> PathBuf {
    data_dir().join("unafk-quest.apk")
}

pub fn tailscale_cli() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        candidates.push(PathBuf::from(pf).join("Tailscale").join("tailscale.exe"));
    }
    candidates.push(PathBuf::from(r"C:\Program Files\Tailscale\tailscale.exe"));
    candidates.into_iter().find(|p| p.exists())
}

pub fn init() {
    // Physical pixels everywhere: monitor rectangles, the cursor position and
    // what Desktop Duplication captures then all agree, whatever the scaling.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let mut session = 0u32;
    if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) }.is_ok() && session == 0 {
        NO_DESKTOP.store(true, Ordering::Relaxed);
        logf!(
            "running in session 0, which has no desktop: the screen cannot be captured or controlled. \
             Start the host from the signed-in user's desktop instead."
        );
    }
    std::thread::spawn(awake_loop);
    // Find the working hardware encoders before the first viewer arrives.
    std::thread::spawn(video::encoders);
}

/// The host has no window of its own yet: it waits until it is stopped.
pub fn run_ui() {
    loop {
        std::thread::park();
    }
}

/// No notifications yet: they go to the log.
pub fn notify(title: &str, body: &str) {
    logf!("{title}: {body}");
}

/// Set when the host runs in session 0 (as a service, say), which has no
/// desktop to capture or control.
static NO_DESKTOP: AtomicBool = AtomicBool::new(false);

/// Windows asks for no permission to capture the screen; capture needs ffmpeg
/// and a desktop.
pub fn can_see_screen() -> bool {
    !NO_DESKTOP.load(Ordering::Relaxed) && video::ffmpeg_path().is_ok()
}

/// Windows asks for no permission to send input. Input does not reach
/// programs running as administrator unless the host does too.
pub fn can_control() -> bool {
    !NO_DESKTOP.load(Ordering::Relaxed)
}

static AWAKE_ON: AtomicBool = AtomicBool::new(true);
static AWAKE_HOLDS: AtomicUsize = AtomicUsize::new(0);

/// Turns the "keep the display on" setting on or off. It applies only while
/// someone is connected (see hold_awake), so an unattended computer still
/// turns its screen off and locks.
pub fn keep_awake(on: bool) {
    AWAKE_ON.store(on, Ordering::Relaxed);
}

fn poke_awake() {
    if AWAKE_ON.load(Ordering::Relaxed) && AWAKE_HOLDS.load(Ordering::Relaxed) > 0 {
        // Without ES_CONTINUOUS this resets the idle timers once.
        unsafe { SetThreadExecutionState(ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED) };
    }
}

fn awake_loop() {
    loop {
        poke_awake();
        std::thread::sleep(Duration::from_secs(20));
    }
}

pub struct AwakeHold;

impl Drop for AwakeHold {
    fn drop(&mut self) {
        AWAKE_HOLDS.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Keeps the display on and the computer awake until the result is dropped:
/// a display that is off captures nothing, and Windows locks the session when
/// it times out.
pub fn hold_awake() -> AwakeHold {
    AWAKE_HOLDS.fetch_add(1, Ordering::Relaxed);
    poke_awake();
    AwakeHold
}

/// Turns the display back on if the user switched it off: any input does
/// that, so this sends a mouse move of zero.
pub fn wake_display() {
    unsafe { SetThreadExecutionState(ES_DISPLAY_REQUIRED) };
    input::nudge();
}

/// Keeps what waits unsent in the kernel close to what the connection can
/// carry right now (Windows' "ideal send backlog"), so a slow link makes video
/// queue in the host, where late frames can be dropped, rather than in the
/// socket. Called now and then: the ideal changes with the link.
pub fn tune_send(conn: &std::net::TcpStream) -> Option<u32> {
    use std::os::windows::io::AsRawSocket;
    use windows::Win32::Networking::WinSock::{SO_SNDBUF, SOCKET, SOL_SOCKET, WSAIoctl, setsockopt};
    const SIO_IDEAL_SEND_BACKLOG_QUERY: u32 = 0x4004_747B;
    let s = SOCKET(conn.as_raw_socket() as usize);
    let mut isb = 0u32;
    let mut got = 0u32;
    let r = unsafe {
        WSAIoctl(s, SIO_IDEAL_SEND_BACKLOG_QUERY, None, 0, Some(&mut isb as *mut u32 as *mut _), 4, &mut got, None, None)
    };
    if r != 0 {
        return None;
    }
    let size = isb.max(16 << 10) as i32;
    unsafe { setsockopt(s, SOL_SOCKET, SO_SNDBUF, Some(&size.to_ne_bytes())) };
    Some(size as u32)
}
