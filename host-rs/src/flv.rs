//! Reads H.264 out of an FLV stream, one whole frame at a time. ffmpeg's raw
//! H.264 output gives no sign of where a frame ends; FLV wraps each frame in a
//! tag of known length, so the host learns a frame is complete the moment it
//! is, and can end it with an access unit delimiter for the viewer.

use std::io::{self, Read};

/// Marks the end of a frame, so a viewer decodes it now rather than when the
/// next one starts.
pub const AUD: [u8; 6] = [0, 0, 0, 1, 9, 0xF0];

/// One encoded frame, Annex B, ready to send.
pub struct Frame {
    pub data: Vec<u8>,
    pub key: bool,
}

pub struct FlvReader<R> {
    r: R,
    started: bool,
    /// SPS and PPS from the stream's header, Annex B, repeated before every
    /// key frame so a viewer can start at any of them.
    params: Vec<u8>,
    len_size: usize,
}

impl<R: Read> FlvReader<R> {
    pub fn new(r: R) -> Self {
        FlvReader { r, started: false, params: Vec::new(), len_size: 4 }
    }

    fn exact(&mut self, n: usize) -> io::Result<Vec<u8>> {
        let mut b = vec![0u8; n];
        self.r.read_exact(&mut b)?;
        Ok(b)
    }

    /// The next frame. An error ends the stream.
    pub fn next(&mut self) -> io::Result<Frame> {
        if !self.started {
            // "FLV", version, flags, header size; then the first tag's
            // "previous tag size", always 0.
            let h = self.exact(9)?;
            if &h[..3] != b"FLV" {
                return Err(bad("not FLV"));
            }
            let skip = u32::from_be_bytes([h[5], h[6], h[7], h[8]]) as usize;
            self.exact(skip.saturating_sub(9) + 4)?;
            self.started = true;
        }
        loop {
            let t = self.exact(11)?;
            let size = u32::from_be_bytes([0, t[1], t[2], t[3]]) as usize;
            let body = self.exact(size)?;
            self.exact(4)?; // previous tag size
            if t[0] & 0x1F != 9 || body.len() < 5 {
                continue; // not video (the metadata tag)
            }
            if body[0] & 0x80 != 0 || body[0] & 0x0F != 7 {
                return Err(bad("FLV video that is not plain H.264"));
            }
            let key = body[0] >> 4 == 1;
            match body[1] {
                0 => self.read_config(&body[5..])?,
                1 => {
                    if let Some(f) = self.frame(&body[5..], key) {
                        return Ok(f);
                    }
                }
                _ => {}
            }
        }
    }

    /// The AVCDecoderConfigurationRecord: NAL length size, SPS and PPS.
    fn read_config(&mut self, c: &[u8]) -> io::Result<()> {
        let short = || bad("short H.264 configuration");
        if c.len() < 7 {
            return Err(short());
        }
        self.len_size = (c[4] & 3) as usize + 1;
        self.params.clear();
        let mut p = 5;
        for _ in 0..2 {
            let n = (*c.get(p).ok_or_else(short)? & if p == 5 { 0x1F } else { 0xFF }) as usize;
            p += 1;
            for _ in 0..n {
                let l = u16::from_be_bytes([*c.get(p).ok_or_else(short)?, *c.get(p + 1).ok_or_else(short)?]) as usize;
                p += 2;
                let nal = c.get(p..p + l).ok_or_else(short)?;
                self.params.extend_from_slice(&[0, 0, 0, 1]);
                self.params.extend_from_slice(nal);
                p += l;
            }
        }
        Ok(())
    }

    /// Length-prefixed NAL units to Annex B: drops filler data and the
    /// encoder's own delimiters and parameter sets, puts SPS and PPS before
    /// a key frame and one delimiter after the frame.
    fn frame(&self, mut d: &[u8], key: bool) -> Option<Frame> {
        let mut out = Vec::with_capacity(d.len() + self.params.len() + 16);
        if key {
            out.extend_from_slice(&self.params);
        }
        let mut picture = false;
        while d.len() >= self.len_size {
            let mut l = 0usize;
            for &b in &d[..self.len_size] {
                l = l << 8 | b as usize;
            }
            d = &d[self.len_size..];
            let Some(nal) = d.get(..l) else { break };
            d = &d[l..];
            let Some(&h) = nal.first() else { continue };
            match h & 0x1F {
                9 | 12 => continue,                 // delimiter, filler
                7 | 8 if key => continue,           // already sent from the header
                1 | 5 => picture = true,
                _ => {}
            }
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(nal);
        }
        if !picture {
            return None;
        }
        out.extend_from_slice(&AUD);
        Some(Frame { data: out, key })
    }
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}
