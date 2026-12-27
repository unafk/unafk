//! Still pictures of a decoded frame, for assistants and for `shot`.

use crate::decode::Frame;

/// The size a `w`×`h` picture has when it is made to fit `max_width`.
pub fn fitted(w: u32, h: u32, max_width: u32) -> (u32, u32) {
    if w <= max_width || w == 0 {
        return (w, h);
    }
    (max_width, ((h as f64 * max_width as f64 / w as f64).round() as u32).max(1))
}

/// The frame as RGBA at `w`×`h`, each pixel the average of the ones it covers.
pub fn scaled_rgba(frame: &Frame, w: u32, h: u32) -> Vec<u8> {
    let src = frame.rgba();
    if (w, h) == (frame.w, frame.h) {
        return src;
    }
    let (sw, sh, w, h) = (frame.w as usize, frame.h as usize, w as usize, h as usize);
    let mut out = vec![255u8; w * h * 4];
    for y in 0..h {
        let (y0, y1) = (y * sh / h, ((y + 1) * sh / h).max(y * sh / h + 1).min(sh));
        for x in 0..w {
            let (x0, x1) = (x * sw / w, ((x + 1) * sw / w).max(x * sw / w + 1).min(sw));
            let mut sum = [0u32; 3];
            for yy in y0..y1 {
                for xx in x0..x1 {
                    let p = (yy * sw + xx) * 4;
                    sum[0] += src[p] as u32;
                    sum[1] += src[p + 1] as u32;
                    sum[2] += src[p + 2] as u32;
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            let o = (y * w + x) * 4;
            out[o] = (sum[0] / n) as u8;
            out[o + 1] = (sum[1] / n) as u8;
            out[o + 2] = (sum[2] / n) as u8;
        }
    }
    out
}

pub struct Jpeg {
    pub data: Vec<u8>,
    pub w: u32,
    pub h: u32,
}

/// The frame as a JPEG at most `max_width` wide.
pub fn jpeg(frame: &Frame, max_width: u32) -> Result<Jpeg, String> {
    let (w, h) = fitted(frame.w, frame.h, max_width);
    let rgba = scaled_rgba(frame, w, h);
    let mut data = Vec::new();
    jpeg_encoder::Encoder::new(&mut data, 80)
        .encode(&rgba, w as u16, h as u16, jpeg_encoder::ColorType::Rgba)
        .map_err(|e| e.to_string())?;
    Ok(Jpeg { data, w, h })
}

/// The frame as a PNG at its own size, for `shot`.
pub fn png(frame: &Frame) -> Result<Vec<u8>, String> {
    // Without the alpha byte: the picture has nothing see-through in it.
    let rgb: Vec<u8> = frame.rgba().as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
    let mut data = Vec::new();
    let mut enc = png::Encoder::new(&mut data, frame.w, frame.h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    // A script waits for every shot, so quick matters more than small.
    enc.set_compression(png::Compression::Fast);
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&rgb).map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits() {
        assert_eq!(fitted(1920, 1080, 1280), (1280, 720));
        assert_eq!(fitted(800, 600, 1280), (800, 600));
    }

    #[test]
    fn grey_stays_grey() {
        let (w, h) = (64u32, 36u32);
        let mut nv12 = vec![126u8; (w * h) as usize];
        nv12.extend(vec![128u8; (w * h / 2) as usize]);
        let f = Frame { w, h, nv12 };
        let small = scaled_rgba(&f, 32, 18);
        assert_eq!(small.len(), 32 * 18 * 4);
        assert!(small.chunks(4).all(|p| p[0] == p[1] && p[1] == p[2] && p[3] == 255));
        let j = jpeg(&f, 32).unwrap();
        assert_eq!((j.w, j.h), (32, 18));
        assert_eq!(&j.data[..2], &[0xFF, 0xD8]);
    }

    #[test]
    fn png_has_the_size() {
        let (w, h) = (64u32, 36u32);
        let mut nv12 = vec![126u8; (w * h) as usize];
        nv12.extend(vec![128u8; (w * h / 2) as usize]);
        let p = png(&Frame { w, h, nv12 }).unwrap();
        assert_eq!(&p[..8], b"\x89PNG\r\n\x1a\n");
        // The first chunk is the header: width and height, 8 bits, RGB.
        assert_eq!(&p[12..16], b"IHDR");
        assert_eq!(&p[16..26], &[0, 0, 0, 64, 0, 0, 0, 36, 8, 2]);
    }
}
