//! H.264 decoding through ffmpeg's libraries: on the GPU where it can
//! (VAAPI on Linux, D3D11VA on Windows), in software where it cannot.
//!
//! A decoded picture is copied to memory as NV12. The window uploads that as
//! a texture; screenshots and the latency probe read it.

use std::ptr;

use ffmpeg_sys_next as ff;

/// One decoded picture: `w`×`h` luma bytes, then the interleaved chroma rows
/// (`w` bytes wide, `(h + 1) / 2` rows). `w` is even.
pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub nv12: Vec<u8>,
}

impl Frame {
    pub fn y(&self) -> &[u8] {
        &self.nv12[..(self.w * self.h) as usize]
    }

    pub fn uv(&self) -> &[u8] {
        &self.nv12[(self.w * self.h) as usize..]
    }

    /// The picture as RGBA, for screenshots. Limited-range BT.709, which is
    /// what the hosts send.
    pub fn rgba(&self) -> Vec<u8> {
        let (w, h) = (self.w as usize, self.h as usize);
        let (y, uv) = (self.y(), self.uv());
        let mut out = vec![255u8; w * h * 4];
        for row in 0..h {
            let crow = &uv[(row / 2) * w..];
            for col in 0..w {
                let l = 1.164 * (y[row * w + col] as f32 - 16.0);
                let u = crow[col & !1] as f32 - 128.0;
                let v = crow[(col & !1) + 1] as f32 - 128.0;
                let o = (row * w + col) * 4;
                out[o] = (l + 1.793 * v).clamp(0.0, 255.0) as u8;
                out[o + 1] = (l - 0.213 * u - 0.533 * v).clamp(0.0, 255.0) as u8;
                out[o + 2] = (l + 2.112 * u).clamp(0.0, 255.0) as u8;
            }
        }
        out
    }
}

pub trait Decoder: Send {
    /// Takes one whole picture in Annex B form, parameter sets included when
    /// it is a key frame. Returns the decoded picture, or none when the
    /// decoder has nothing to show for it.
    fn decode(&mut self, access_unit: &[u8]) -> Result<Option<Frame>, String>;

    /// How pictures are decoded, for logs: "vaapi", "d3d11va" or "software".
    fn name(&self) -> &'static str;
}

/// The best decoder this computer has. `UNAFK_DECODER=software` skips the GPU.
pub fn new_decoder() -> Result<Box<dyn Decoder>, String> {
    Ok(Box::new(Ffmpeg::new(std::env::var("UNAFK_DECODER").as_deref() != Ok("software"))?))
}

#[cfg(windows)]
const HW: (ff::AVHWDeviceType, ff::AVPixelFormat, &str) =
    (ff::AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA, ff::AVPixelFormat::AV_PIX_FMT_D3D11, "d3d11va");
#[cfg(not(windows))]
const HW: (ff::AVHWDeviceType, ff::AVPixelFormat, &str) =
    (ff::AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI, ff::AVPixelFormat::AV_PIX_FMT_VAAPI, "vaapi");

const EAGAIN: i32 = -11;

struct Ffmpeg {
    ctx: *mut ff::AVCodecContext,
    packet: *mut ff::AVPacket,
    frame: *mut ff::AVFrame,
    copy: *mut ff::AVFrame,
    device: *mut ff::AVBufferRef,
    /// The packet's bytes, with the zero padding ffmpeg reads past the end.
    data: Vec<u8>,
    hardware: bool,
}

// The pointers are only used from the thread that owns the decoder.
unsafe impl Send for Ffmpeg {}

/// ffmpeg asks which picture format to decode to. Taking the GPU's format is
/// what turns hardware decoding on; if the GPU then refuses the stream,
/// ffmpeg asks again without it.
unsafe extern "C" fn pick_format(ctx: *mut ff::AVCodecContext, list: *const ff::AVPixelFormat) -> ff::AVPixelFormat {
    unsafe {
        let mut p = list;
        while *p != ff::AVPixelFormat::AV_PIX_FMT_NONE {
            if *p == HW.1 {
                return *p;
            }
            p = p.add(1);
        }
        ff::avcodec_default_get_format(ctx, list)
    }
}

impl Ffmpeg {
    fn new(try_gpu: bool) -> Result<Self, String> {
        unsafe {
            ff::av_log_set_level(ff::AV_LOG_FATAL);
            let codec = ff::avcodec_find_decoder(ff::AVCodecID::AV_CODEC_ID_H264);
            if codec.is_null() {
                return Err("ffmpeg has no H.264 decoder.".into());
            }
            let ctx = ff::avcodec_alloc_context3(codec);
            if ctx.is_null() {
                return Err("Could not start the decoder.".into());
            }
            // Show each picture as soon as it is decoded: hosts send no
            // pictures that must wait for a later one.
            (*ctx).flags |= ff::AV_CODEC_FLAG_LOW_DELAY as i32;
            // Threads that split one picture add no delay; threads that take
            // a picture each would add one picture per thread.
            (*ctx).thread_type = ff::FF_THREAD_SLICE;
            (*ctx).thread_count = 4;
            let mut device: *mut ff::AVBufferRef = ptr::null_mut();
            if try_gpu && ff::av_hwdevice_ctx_create(&mut device, HW.0, ptr::null(), ptr::null_mut(), 0) == 0 {
                (*ctx).hw_device_ctx = ff::av_buffer_ref(device);
                (*ctx).get_format = Some(pick_format);
            }
            let mut me = Ffmpeg {
                ctx,
                packet: ff::av_packet_alloc(),
                frame: ff::av_frame_alloc(),
                copy: ff::av_frame_alloc(),
                device,
                data: Vec::new(),
                hardware: false,
            };
            if ff::avcodec_open2(ctx, codec, ptr::null_mut()) < 0 {
                me.ctx = ctx;
                return Err("Could not start the decoder.".into());
            }
            Ok(me)
        }
    }
}

impl Drop for Ffmpeg {
    fn drop(&mut self) {
        unsafe {
            ff::avcodec_free_context(&mut self.ctx);
            ff::av_packet_free(&mut self.packet);
            ff::av_frame_free(&mut self.frame);
            ff::av_frame_free(&mut self.copy);
            ff::av_buffer_unref(&mut self.device);
        }
    }
}

impl Decoder for Ffmpeg {
    fn decode(&mut self, access_unit: &[u8]) -> Result<Option<Frame>, String> {
        unsafe {
            self.data.clear();
            self.data.extend_from_slice(access_unit);
            self.data.resize(access_unit.len() + ff::AV_INPUT_BUFFER_PADDING_SIZE as usize, 0);
            (*self.packet).data = self.data.as_mut_ptr();
            (*self.packet).size = access_unit.len() as i32;
            let sent = ff::avcodec_send_packet(self.ctx, self.packet);
            if sent < 0 && sent != EAGAIN {
                return Err(format!("decoder refused a picture ({sent})"));
            }
            let got = ff::avcodec_receive_frame(self.ctx, self.frame);
            if got == EAGAIN {
                return Ok(None);
            }
            if got < 0 {
                return Err(format!("decoder gave no picture ({got})"));
            }
            let mut f = self.frame;
            self.hardware = (*f).format == HW.1 as i32;
            if self.hardware {
                ff::av_frame_unref(self.copy);
                let r = ff::av_hwframe_transfer_data(self.copy, f, 0);
                if r < 0 {
                    return Err(format!("could not read the picture back from the GPU ({r})"));
                }
                f = self.copy;
            }
            let out = pack(f);
            ff::av_frame_unref(self.frame);
            ff::av_frame_unref(self.copy);
            out.map(Some)
        }
    }

    fn name(&self) -> &'static str {
        if self.hardware { HW.2 } else { "software" }
    }
}

/// Copies an ffmpeg picture in memory into a tight NV12 buffer.
unsafe fn pack(f: *const ff::AVFrame) -> Result<Frame, String> {
    unsafe {
        let (w, h) = ((*f).width as usize, (*f).height as usize);
        if w == 0 || h == 0 || w % 2 != 0 {
            return Err(format!("a picture of {w}×{h}"));
        }
        let ch = h.div_ceil(2);
        let mut nv12 = vec![0u8; w * h + w * ch];
        let (luma, chroma) = nv12.split_at_mut(w * h);
        let plane = |i: usize, row: usize, len: usize| -> &[u8] {
            std::slice::from_raw_parts((*f).data[i].add(row * (*f).linesize[i] as usize), len)
        };
        for row in 0..h {
            luma[row * w..(row + 1) * w].copy_from_slice(plane(0, row, w));
        }
        let fmt = (*f).format;
        if fmt == ff::AVPixelFormat::AV_PIX_FMT_NV12 as i32 {
            for row in 0..ch {
                chroma[row * w..(row + 1) * w].copy_from_slice(plane(1, row, w));
            }
        } else if fmt == ff::AVPixelFormat::AV_PIX_FMT_YUV420P as i32 || fmt == ff::AVPixelFormat::AV_PIX_FMT_YUVJ420P as i32 {
            for row in 0..ch {
                let (u, v) = (plane(1, row, w / 2), plane(2, row, w / 2));
                let out = &mut chroma[row * w..(row + 1) * w];
                for i in 0..w / 2 {
                    out[2 * i] = u[i];
                    out[2 * i + 1] = v[i];
                }
            }
        } else {
            return Err(format!("a picture format this app cannot show ({fmt})"));
        }
        Ok(Frame { w: w as u32, h: h as u32, nv12 })
    }
}
