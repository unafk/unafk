package main

import (
	"bytes"
	"time"
)

// A frame is one H.264 access unit: everything a decoder needs for one
// picture, as Annex B bytes that end with an access unit delimiter.
type frame struct {
	data []byte
	key  bool      // holds an IDR picture (with the SPS and PPS before it)
	at   time.Time // when its first byte came from the encoder
}

// delimiter ends every frame that is sent. An Annex B stream only shows that
// a frame is complete when the next start code arrives, so without it a
// viewer shows each frame one frame late.
var delimiter = []byte{0, 0, 0, 1, 0x09, 0xF0}

var startCode = []byte{0, 0, 1}

// auSplitter cuts an encoder's Annex B stream into frames as the bytes
// arrive. It leaves out what a viewer has no use for: filler (NAL type 12,
// which a constant bitrate encoder pads a quiet picture with) and the
// encoder's own delimiters (type 9), and ends each frame with one delimiter.
//
// A new frame starts at a delimiter, SEI, SPS or PPS that follows a slice,
// and at a slice that starts a picture (first_mb_in_slice is 0) after
// another slice. A delimiter after a slice ends the frame at once; so does
// flush, for a caller that knows the encoder has written the whole frame.
type auSplitter struct {
	hold  []byte // a tail that may be the start of a start code
	au    []byte // the frame being collected
	began time.Time
	vcl   bool // it has a slice
	key   bool
	skip  bool // inside a NAL that is left out
	size  int  // of the last frame, to size the next
	torn  int  // times bytes arrived that belong to a frame already ended
	out   []frame
}

// feed takes the next bytes of the stream and returns the frames they
// completed. The result is only valid until the next call.
func (s *auSplitter) feed(p []byte, now time.Time) []frame {
	s.out = s.out[:0]
	in := p
	if len(s.hold) > 0 {
		in = append(append(make([]byte, 0, len(s.hold)+len(p)), s.hold...), p...)
		s.hold = s.hold[:0]
	}
	for {
		j := bytes.Index(in, startCode)
		if j < 0 || j+4 >= len(in) {
			// No start code, or one whose NAL header and first byte are still
			// to come. Keep what may belong to it for the next call.
			keep := j
			if j < 0 {
				keep = len(in)
				for keep > 0 && len(in)-keep < 3 && in[keep-1] == 0 {
					keep--
				}
			} else if j > 0 && in[j-1] == 0 {
				keep--
			}
			s.body(in[:keep], now)
			s.hold = append(s.hold, in[keep:]...)
			return s.out
		}
		cut := j // the start code may have four bytes
		if j > 0 && in[j-1] == 0 {
			cut--
		}
		s.body(in[:cut], now)
		t := in[j+3] & 0x1f
		slice := t == 1 || t == 5
		if s.vcl {
			switch {
			case t >= 6 && t <= 9, t >= 14 && t <= 18:
				s.end()
			case slice && in[j+4]&0x80 != 0:
				s.end()
			}
		}
		s.skip = t == 9 || t == 12
		if !s.skip {
			s.body(in[cut:j+4], now)
		}
		if slice {
			s.vcl = true
			s.key = s.key || t == 5
		}
		in = in[j+4:]
	}
}

func (s *auSplitter) body(p []byte, now time.Time) {
	if s.skip || len(p) == 0 {
		return
	}
	if s.au == nil {
		if !bytes.HasPrefix(p, startCode) && !bytes.HasPrefix(p, delimiter[:4]) {
			// Zeros between NALs, or the rest of a NAL whose frame flush
			// already ended: flush was called too early, and there is no
			// frame to put it in.
			if len(bytes.TrimLeft(p, "\x00")) > 0 {
				s.torn++
			}
			return
		}
		s.au = make([]byte, 0, max(s.size+s.size/4, 4096)+len(p))
		s.began = now
	}
	s.au = append(s.au, p...)
}

func (s *auSplitter) end() {
	s.au = append(s.au, delimiter...)
	s.out = append(s.out, frame{data: s.au, key: s.key, at: s.began})
	s.size = len(s.au)
	s.au, s.vcl, s.key = nil, false, false
}

// flush ends the frame being collected, if it has a picture, and adds it to
// what feed returned. Call it after feed when the encoder is known to have
// written a whole frame.
func (s *auSplitter) flush() []frame {
	if s.vcl {
		s.end()
	}
	return s.out
}
