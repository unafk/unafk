package main

import (
	"bufio"
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"image/jpeg"
	"io"
	"net"
	"os/exec"
	"strconv"
	"sync"
	"time"
)

// Pictures handed to an agent are no wider than this. Positions the agent
// gives are pixels in that picture.
const maxWidth = 1568

var ffmpegPaths = []string{"/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg", "/usr/bin/ffmpeg"}

type streamHeader struct {
	W       int    `json:"w"`
	H       int    `json:"h"`
	Display uint32 `json:"display"`
	Screen  bool   `json:"screen"`
	Why     string `json:"why"`
	Control bool   `json:"control"`
	Error   string `json:"error"`
	Ended   bool   `json:"ended"`
}

// session is one open computer: a video connection to its host, the newest
// picture from it, and input the other way. The host sends H.264; ffmpeg
// turns that into JPEG pictures, since there is no decoder in Go itself.
type session struct {
	name   string
	header streamHeader
	conn   net.Conn
	ffmpeg *exec.Cmd

	wmu sync.Mutex // one writer on conn at a time

	mu      sync.Mutex
	frame   []byte
	frameAt time.Time
	arrived chan struct{} // closed and replaced when a picture arrives
	closed  string        // why the session ended; "" while it is open
	acted   time.Time     // when input was last sent
	w, h    int           // size of the last picture handed to the agent
}

func openSession(name, addr string, display uint32) (*session, error) {
	ffmpeg, err := firstExisting("ffmpeg", ffmpegPaths)
	if err != nil {
		return nil, errors.New("ffmpeg is needed to read the picture and is not installed on this computer.")
	}
	conn, err := net.DialTimeout("tcp", hostAddr(addr), 5*time.Second)
	if err != nil {
		return nil, fmt.Errorf("%s does not answer. Is the unafk host running there?", name)
	}
	if tc, ok := conn.(*net.TCPConn); ok {
		tc.SetNoDelay(true)
	}
	// A modest picture: an agent reads stills, it does not need 60 a second.
	hello := fmt.Sprintf(`{"h":1080,"fps":15,"kbps":8000,"display":%d,"cursor":true}`+"\n", display)
	conn.SetDeadline(time.Now().Add(15 * time.Second))
	if _, err := conn.Write([]byte(hello)); err != nil {
		conn.Close()
		return nil, fmt.Errorf("%s closed the connection.", name)
	}
	rd := bufio.NewReaderSize(conn, 1<<18)
	line, err := rd.ReadBytes('\n')
	if err != nil {
		conn.Close()
		return nil, fmt.Errorf("%s did not answer. The host there may not let this computer in.", name)
	}
	conn.SetDeadline(time.Time{})
	var h streamHeader
	if json.Unmarshal(line, &h) != nil {
		conn.Close()
		return nil, fmt.Errorf("%s sent something that is not an unafk answer.", name)
	}
	if h.Error != "" || h.Ended || h.W == 0 {
		conn.Close()
		switch h.Error {
		case "paused":
			return nil, fmt.Errorf("The host is paused on %s.", name)
		case "ended":
			return nil, fmt.Errorf("The session was ended at %s. Its owner does not want it used right now.", name)
		case "":
			return nil, fmt.Errorf("%s refused the connection.", name)
		}
		return nil, errors.New(h.Error)
	}

	cmd := exec.Command(ffmpeg, "-hide_banner", "-loglevel", "error", "-nostdin",
		// No "-fflags nobuffer": with it ffmpeg 9 gives no pictures at all.
		"-probesize", "32768", "-analyzeduration", "0", "-flags", "low_delay",
		"-f", "h264", "-i", "pipe:0",
		"-vf", "scale='min("+strconv.Itoa(maxWidth)+",iw)':-2:out_range=full,format=yuvj420p",
		"-fps_mode", "passthrough", "-q:v", "4", "-f", "image2pipe", "-c:v", "mjpeg", "pipe:1")
	in, err := cmd.StdinPipe()
	if err != nil {
		conn.Close()
		return nil, err
	}
	out, err := cmd.StdoutPipe()
	if err != nil {
		conn.Close()
		return nil, err
	}
	if err := cmd.Start(); err != nil {
		conn.Close()
		return nil, errors.New("ffmpeg could not start.")
	}
	s := &session{name: name, header: h, conn: conn, ffmpeg: cmd, arrived: make(chan struct{})}
	go func() {
		_, err := io.Copy(in, rd)
		in.Close()
		if err == nil {
			s.end("The computer closed the connection.")
		} else {
			s.end("The connection to the computer was lost.")
		}
	}()
	go func() {
		r := bufio.NewReaderSize(out, 1<<20)
		for {
			pic, err := readJPEG(r)
			if err != nil {
				break
			}
			s.mu.Lock()
			s.frame, s.frameAt = pic, time.Now()
			close(s.arrived)
			s.arrived = make(chan struct{})
			s.mu.Unlock()
		}
		s.end("The picture from the computer could not be read.")
		cmd.Wait()
	}()
	return s, nil
}

func (s *session) end(why string) {
	s.mu.Lock()
	first := s.closed == ""
	if first {
		s.closed = why
		close(s.arrived)
		s.arrived = make(chan struct{})
	}
	s.mu.Unlock()
	if first {
		s.conn.Close()
		if s.ffmpeg.Process != nil {
			s.ffmpeg.Process.Kill()
		}
	}
}

func (s *session) why() string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.closed
}

// picture returns the newest picture. After input it waits for one that is
// newer than the input, so that the agent sees what its action did; a host
// that sends nothing new gets a deadline, and then the newest is the answer.
func (s *session) picture() ([]byte, int, int, error) {
	s.mu.Lock()
	notBefore := s.acted.Add(350 * time.Millisecond)
	s.mu.Unlock()
	deadline := time.Now().Add(2500 * time.Millisecond)
	if wait := time.Until(notBefore); wait > 0 {
		time.Sleep(wait)
	}
	for {
		s.mu.Lock()
		frame, at, closed, arrived := s.frame, s.frameAt, s.closed, s.arrived
		s.mu.Unlock()
		if closed != "" {
			return nil, 0, 0, errors.New(closed + " Connect again.")
		}
		late := time.Now().After(deadline)
		if frame != nil && (!at.Before(notBefore) || late) {
			c, err := jpeg.DecodeConfig(bytes.NewReader(frame))
			if err != nil {
				return nil, 0, 0, errors.New("The picture from the computer could not be read.")
			}
			s.mu.Lock()
			s.w, s.h = c.Width, c.Height
			s.mu.Unlock()
			return frame, c.Width, c.Height, nil
		}
		if frame == nil && time.Now().After(deadline.Add(8*time.Second)) {
			return nil, 0, 0, errors.New("No picture from the computer yet.")
		}
		select {
		case <-arrived:
		case <-time.After(100 * time.Millisecond):
		}
	}
}

func (s *session) send(line string) error {
	if why := s.why(); why != "" {
		return errors.New(why + " Connect again.")
	}
	s.wmu.Lock()
	s.conn.SetWriteDeadline(time.Now().Add(5 * time.Second))
	_, err := s.conn.Write([]byte(line + "\n"))
	s.wmu.Unlock()
	if err != nil {
		s.end("The connection to the computer was lost.")
		return errors.New("The connection to the computer was lost. Connect again.")
	}
	s.mu.Lock()
	s.acted = time.Now()
	s.mu.Unlock()
	return nil
}

func num(v float64) string { return strconv.FormatFloat(v, 'f', 5, 64) }

func (s *session) move(x, y float64) error {
	return s.send(`{"t":"m","x":` + num(x) + `,"y":` + num(y) + `}`)
}

func (s *session) button(b int, down bool, x, y float64) error {
	return s.send(fmt.Sprintf(`{"t":"b","b":%d,"d":%t,"x":%s,"y":%s}`, b, down, num(x), num(y)))
}

func (s *session) scroll(dx, dy float64) error {
	return s.send(`{"t":"s","dx":` + num(dx) + `,"dy":` + num(dy) + `}`)
}

func (s *session) key(p press) error {
	return s.send(fmt.Sprintf(`{"t":"k","c":%d,"d":%t,"m":%d}`, p.code, p.down, p.meta))
}

func (s *session) text(t string) error {
	q, _ := json.Marshal(t)
	return s.send(`{"t":"u","s":` + string(q) + `}`)
}

// readJPEG reads one JPEG picture from a stream of them, following the
// file's own structure: a marker's bytes can also turn up inside a table.
func readJPEG(r *bufio.Reader) ([]byte, error) {
	// Find the start of a picture.
	prev := byte(0)
	for {
		b, err := r.ReadByte()
		if err != nil {
			return nil, err
		}
		if prev == 0xFF && b == 0xD8 {
			break
		}
		prev = b
	}
	out := []byte{0xFF, 0xD8}
	marker := byte(0) // a marker already read while scanning picture data
	for {
		m := marker
		marker = 0
		if m == 0 {
			b, err := r.ReadByte()
			if err != nil {
				return nil, err
			}
			if b != 0xFF {
				return nil, errors.New("not a JPEG")
			}
			for m, err = r.ReadByte(); m == 0xFF && err == nil; m, err = r.ReadByte() {
				// padding before a marker
			}
			if err != nil {
				return nil, err
			}
		}
		out = append(out, 0xFF, m)
		if m == 0xD9 {
			return out, nil
		}
		if m == 0x01 || (m >= 0xD0 && m <= 0xD7) {
			continue
		}
		var l [2]byte
		if _, err := io.ReadFull(r, l[:]); err != nil {
			return nil, err
		}
		n := int(l[0])<<8 | int(l[1])
		if n < 2 {
			return nil, errors.New("not a JPEG")
		}
		seg := make([]byte, n-2)
		if _, err := io.ReadFull(r, seg); err != nil {
			return nil, err
		}
		out = append(append(out, l[:]...), seg...)
		if m != 0xDA {
			continue
		}
		// The picture data runs to the next real marker.
		for marker == 0 {
			b, err := r.ReadByte()
			if err != nil {
				return nil, err
			}
			if b != 0xFF {
				out = append(out, b)
				continue
			}
			n, err := r.ReadByte()
			if err != nil {
				return nil, err
			}
			switch {
			case n == 0x00 || (n >= 0xD0 && n <= 0xD7):
				out = append(out, 0xFF, n)
			case n == 0xFF:
				r.UnreadByte() // padding: look at it again as a marker's start
			default:
				marker = n
			}
			if len(out) > 64<<20 {
				return nil, errors.New("picture too large")
			}
		}
	}
}
