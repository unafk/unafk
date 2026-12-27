//! Cuts an Annex B byte stream into NAL units.

use std::time::Instant;

/// A NAL unit ends where the next start code begins, so a unit is only handed
/// on once the next one's first bytes are here. The caller is told when the
/// unit's last byte arrived, to show how long that took.
pub struct Splitter {
    buf: Vec<u8>,
    scan: usize,
    /// Index of the current unit's first byte; none before the first start code.
    nal: Option<usize>,
    /// Bytes before this index came in earlier chunks.
    boundary: usize,
    prev_at: Instant,
}

impl Default for Splitter {
    fn default() -> Self {
        Self::new()
    }
}

impl Splitter {
    pub fn new() -> Self {
        Splitter { buf: Vec::new(), scan: 0, nal: None, boundary: 0, prev_at: Instant::now() }
    }

    /// `emit` gets the unit, when its last byte arrived, the type of the unit
    /// that follows, and whether that one starts a new picture.
    pub fn feed(&mut self, data: &[u8], at: Instant, mut emit: impl FnMut(&[u8], Instant, u8, bool)) {
        self.boundary = self.buf.len();
        self.buf.extend_from_slice(data);
        let n = self.buf.len();
        while self.scan + 3 <= n {
            let b = &self.buf;
            if b[self.scan] == 0 && b[self.scan + 1] == 0 && b[self.scan + 2] == 1 {
                // The next unit's header and first payload byte say whether
                // the picture before it is complete.
                if self.scan + 5 > n {
                    break;
                }
                if let Some(start) = self.nal {
                    let mut end = self.scan;
                    while end > start && b[end - 1] == 0 {
                        end -= 1;
                    }
                    let when = if end <= self.boundary { self.prev_at } else { at };
                    emit(&b[start..end], when, b[self.scan + 3] & 0x1F, b[self.scan + 4] & 0x80 != 0);
                }
                self.nal = Some(self.scan + 3);
                self.scan += 3;
            } else {
                self.scan += 1;
            }
        }
        let drop = match self.nal {
            Some(start) => start,
            None => self.scan.saturating_sub(2),
        };
        if drop > 0 {
            self.buf.drain(..drop);
            self.scan -= drop;
            if self.nal.is_some() {
                self.nal = Some(0);
            }
        }
        self.boundary = self.buf.len();
        self.prev_at = at;
    }

    /// Bytes held while waiting for a unit to end. A real unit is far smaller
    /// than a few megabytes, so much more than that means this is not H.264.
    pub fn pending(&self) -> usize {
        self.buf.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(chunks: &[&[u8]]) -> Vec<(Vec<u8>, u8, bool)> {
        let mut s = Splitter::new();
        let mut out = Vec::new();
        for c in chunks {
            s.feed(c, Instant::now(), |u, _, next, starts| out.push((u.to_vec(), next, starts)));
        }
        out
    }

    const STREAM: &[u8] = &[0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3, 0, 0, 1, 0x65, 0x88, 9, 9, 0, 0, 0, 1, 0x09, 0xF0];

    #[test]
    fn whole() {
        let u = units(&[STREAM]);
        assert_eq!(u.len(), 3);
        assert_eq!(u[0], (vec![0x67, 1, 2], 8, false));
        assert_eq!(u[1], (vec![0x68, 3], 5, true));
        assert_eq!(u[2], (vec![0x65, 0x88, 9, 9], 9, true));
    }

    #[test]
    fn byte_by_byte() {
        let chunks: Vec<&[u8]> = STREAM.chunks(1).collect();
        assert_eq!(units(&chunks), units(&[STREAM]));
    }
}
