//! Sound comes from WASAPI loopback capture of the default playback device: a
//! copy of what is being played, which keeps playing on the computer's own
//! speakers too. Viewers want 48 kHz stereo signed 16-bit PCM; Windows
//! converts to that itself where it can, and otherwise the mix format is
//! converted here.

use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::Duration;

use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient,
    IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize};

use crate::logf;

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const BUFFER_DURATION: i64 = 200 * 10_000; // 200 ms in 100 ns units

/// The sound of this computer as a byte stream. Capture stops when it is
/// dropped.
pub struct Audio {
    rx: Receiver<Vec<u8>>,
    pending: Vec<u8>,
    at: usize,
    stop: Arc<AtomicBool>,
}

impl Read for Audio {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.at >= self.pending.len() {
            match self.rx.recv() {
                Ok(chunk) => {
                    self.pending = chunk;
                    self.at = 0;
                }
                Err(_) => return Ok(0), // capture ended
            }
        }
        let n = buf.len().min(self.pending.len() - self.at);
        buf[..n].copy_from_slice(&self.pending[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub fn start_audio() -> Result<Audio, String> {
    let (tx, rx) = mpsc::sync_channel(64);
    let (ready_tx, ready_rx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    std::thread::spawn(move || {
        // COM objects belong to the thread that made them.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        if let Err(e) = loopback(&tx, &ready_tx, &stop2) {
            let _ = ready_tx.send(Err(e.clone()));
            logf!("audio: {e}");
        }
        unsafe { CoUninitialize() };
    });
    ready_rx.recv().map_err(|_| "audio capture ended".to_string())??;
    Ok(Audio { rx, pending: Vec::new(), at: 0, stop })
}

fn e(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |err| format!("{what}: {err}")
}

fn loopback(tx: &SyncSender<Vec<u8>>, ready: &mpsc::Sender<Result<(), String>>, stop: &AtomicBool) -> Result<(), String> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(e("MMDeviceEnumerator"))?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).map_err(e("no playback device"))?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(e("IAudioClient"))?;

        // Ask Windows for the viewer's format first.
        let want = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM,
            nChannels: 2,
            nSamplesPerSec: 48000,
            nAvgBytesPerSec: 48000 * 4,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        let mut conv = None;
        if client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER_DURATION, 0, &want, None).is_err() {
            let mix = client.GetMixFormat().map_err(e("GetMixFormat"))?;
            let c = Converter::new(mix);
            let init = client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, BUFFER_DURATION, 0, mix, None);
            let fmt = std::ptr::read_unaligned(mix);
            let (rate, channels, bits) = (fmt.nSamplesPerSec, fmt.nChannels, fmt.wBitsPerSample);
            logf!("audio: converting from {rate} Hz, {channels} channels, {bits}-bit");
            CoTaskMemFree(Some(mix as *const _));
            init.map_err(e("IAudioClient.Initialize"))?;
            conv = Some(c?);
        }
        let capture: IAudioCaptureClient = client.GetService().map_err(e("IAudioCaptureClient"))?;
        client.Start().map_err(e("IAudioClient.Start"))?;
        let _ = ready.send(Ok(()));

        let block_align = conv.as_ref().map_or(4, |c| c.block_align);
        let mut result = Ok(());
        while !stop.load(Ordering::Relaxed) {
            let packet = match capture.GetNextPacketSize() {
                Ok(n) => n,
                Err(err) => {
                    // The device went away or changed format.
                    result = Err(format!("capture: {err}"));
                    break;
                }
            };
            if packet == 0 {
                // Nothing is delivered while nothing plays.
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            let (mut data, mut frames, mut bflags) = (std::ptr::null_mut(), 0u32, 0u32);
            if let Err(err) = capture.GetBuffer(&mut data, &mut frames, &mut bflags, None, None) {
                result = Err(format!("capture: {err}"));
                break;
            }
            let n = frames as usize * block_align;
            let mut raw = vec![0u8; n];
            if bflags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) == 0 && n > 0 {
                raw.copy_from_slice(std::slice::from_raw_parts(data, n));
            }
            let _ = capture.ReleaseBuffer(frames);
            let pcm = match conv.as_mut() {
                Some(c) => c.convert(&raw),
                None => raw,
            };
            if tx.send(pcm).is_err() {
                break;
            }
        }
        let _ = client.Stop();
        result
    }
}

/// Turns the device's mix format (usually 32-bit float, possibly more than
/// two channels or another rate) into 48 kHz stereo 16-bit.
struct Converter {
    channels: usize,
    block_align: usize,
    bits: usize,
    float: bool,
    step: f64, // input frames per output frame
    pos: f64,  // position of the next output frame, relative to prev
    prev: [f64; 2],
}

impl Converter {
    unsafe fn new(f: *const WAVEFORMATEX) -> Result<Converter, String> {
        let fmt = unsafe { std::ptr::read_unaligned(f) };
        let mut tag = fmt.wFormatTag;
        if tag == WAVE_FORMAT_EXTENSIBLE {
            // WAVEFORMATEXTENSIBLE: the sub-format GUID follows at byte 24,
            // and its first field is the plain format tag.
            tag = unsafe { std::ptr::read_unaligned((f as *const u8).add(24) as *const u32) } as u16;
        }
        let c = Converter {
            channels: fmt.nChannels as usize,
            block_align: fmt.nBlockAlign as usize,
            bits: fmt.wBitsPerSample as usize,
            float: tag == WAVE_FORMAT_IEEE_FLOAT,
            step: fmt.nSamplesPerSec as f64 / 48000.0,
            pos: 0.0,
            prev: [0.0; 2],
        };
        let ok = c.channels >= 1
            && if c.float { c.bits == 32 } else { tag == WAVE_FORMAT_PCM && matches!(c.bits, 16 | 24 | 32) };
        if !ok {
            return Err("unsupported audio mix format".into());
        }
        Ok(c)
    }

    fn sample(&self, frame: &[u8], ch: usize) -> f64 {
        let ch = ch.min(self.channels - 1); // mono: the same on both sides
        let b = &frame[ch * self.bits / 8..];
        if self.float {
            f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64
        } else {
            match self.bits {
                16 => i16::from_le_bytes([b[0], b[1]]) as f64 / 32768.0,
                24 => i32::from_le_bytes([0, b[0], b[1], b[2]]) as f64 / 2147483648.0,
                _ => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64 / 2147483648.0,
            }
        }
    }

    /// Resamples linearly between consecutive input frames.
    fn convert(&mut self, input: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(input.len() / self.block_align.max(1) * 4 + 8);
        for fr in input.chunks_exact(self.block_align) {
            let cur = [self.sample(fr, 0), self.sample(fr, 1)];
            while self.pos <= 1.0 {
                for ch in 0..2 {
                    let v = self.prev[ch] + (cur[ch] - self.prev[ch]) * self.pos;
                    let s = (v * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
                    out.extend_from_slice(&s.to_le_bytes());
                }
                self.pos += self.step;
            }
            self.pos -= 1.0;
            self.prev = cur;
        }
        out
    }
}
