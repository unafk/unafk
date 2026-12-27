package main

import (
	"fmt"
	"io"
	"log"
	"net"
	"os"
	"os/exec"
	"sync"
	"sync/atomic"
	"time"
)

// Sending video. The encoder is read all the time, frame by frame, so the
// network never holds it up. Frames wait in a short queue for the
// connection. When the connection is slower than the video, frames are
// dropped instead of being shown late: everything up to the next keyframe
// goes. A capture program that takes commands (see captureCommands) is asked
// for a keyframe and a lower bitrate; one that can only be started again (see
// captureRestarts) is, at a lower bitrate, because a new one starts with a
// keyframe. The bitrate goes up again, slowly, while nothing is dropped.

const (
	// lateLimit is how long a frame may wait for the connection before
	// frames are dropped. It is not two frame times, as one would like: a
	// keyframe is about a tenth of a second of video data, and the frames
	// behind it wait while it is sent.
	lateLimit = 100 * time.Millisecond
	// lateLimitNoKey is the same where the capture program can neither be
	// asked for a keyframe nor started again: there, dropping means a still
	// picture until its next keyframe, which can be seconds away, so it takes
	// more to be worth it.
	lateLimitNoKey = 500 * time.Millisecond
	// The frames behind a keyframe may also wait for as long as the keyframe
	// took to get sent (at most keyAllowMax), an allowance that runs out over
	// keyGrace. Without it a link only just fast enough would drop frames
	// after every keyframe, and need another keyframe, without end.
	keyAllowMax = 500 * time.Millisecond
	keyGrace    = time.Second

	// unsentLowat is how much unsent data the kernel takes before a write
	// waits. What sits there is late and cannot be dropped any more.
	unsentLowat = 16 << 10
	writeChunk  = 16 << 10

	keyAgain      = time.Second      // before a capture program is asked for a keyframe a second time
	minRestartGap = 3 * time.Second  // between two starts of the capture program
	minLowerGap   = time.Second      // the same, when the bitrate has to come down
	lowerBy       = 0.7              // bitrate after frames were dropped: at most this much of the old
	lowerByMost   = 0.35             // and at least this much
	lowerHeadroom = 0.85             // of what the connection carried
	raiseBy       = 1.2              // bitrate after a quiet period
	raiseAfterMin = 10 * time.Second // the quiet period; doubles when a raise is followed by drops
	raiseAfterMax = 2 * time.Minute
	floorKbps     = 2000
	startTimeout  = 5 * time.Second // a restarted capture program that sends nothing is given up
	// pipeSettle is how long the pipe from the encoder has to stay empty
	// before the frame read from it is taken for complete.
	pipeSettle = 300 * time.Microsecond
	statsEvery = 5 * time.Second
)

// frameQueue holds the frames between the encoder and the connection, and
// decides which are dropped. Frames come from one capture program at a time
// (active); a restarted one (next) takes over with its first frame.
type frameQueue struct {
	mu   sync.Mutex
	cond *sync.Cond
	late time.Duration

	frames   []frame
	dropping bool // waiting for a keyframe
	ended    bool // the capture program stopped; send what is left
	closed   bool
	waiting  bool // the writer has nothing to send

	active, next int
	activeEnded  bool
	switchedAt   time.Time

	keyStart time.Time // when the keyframe now being written came from the encoder
	allow    time.Duration
	allowAt  time.Time

	events int // times dropping began
	// At the last of them: how many frames waited, and the oldest for how long.
	lateFrames int
	lateBy     time.Duration
	dropped    int // frames
	notify     chan struct{}
}

func newFrameQueue(late time.Duration, active int) *frameQueue {
	q := &frameQueue{late: late, active: active, notify: make(chan struct{}, 1)}
	q.cond = sync.NewCond(&q.mu)
	return q
}

func (q *frameQueue) poke() {
	select {
	case q.notify <- struct{}{}:
	default:
	}
}

// limit is how long the frame at the head may have waited.
func (q *frameQueue) limit(now time.Time) time.Duration {
	switch {
	case !q.keyStart.IsZero():
		return q.late + min(now.Sub(q.keyStart), keyAllowMax)
	case q.allow > 0:
		if left := keyGrace - now.Sub(q.allowAt); left > 0 {
			return q.late + time.Duration(float64(q.allow)*float64(left)/float64(keyGrace))
		}
	}
	return q.late
}

// trim applies the drop policy. After it, while dropping, the queue is empty
// or starts with a keyframe that is not late.
func (q *frameQueue) trim(now time.Time) {
	if !q.dropping && len(q.frames) > 0 && now.Sub(q.frames[0].at) > q.limit(now) {
		q.dropping = true
		q.events++
		q.lateFrames, q.lateBy = len(q.frames), now.Sub(q.frames[0].at)
		q.poke()
	}
	if !q.dropping {
		return
	}
	keep := len(q.frames)
	for i := len(q.frames) - 1; i >= 0; i-- {
		if q.frames[i].key {
			if now.Sub(q.frames[i].at) <= q.late {
				keep = i
			}
			break
		}
	}
	q.dropped += keep
	n := copy(q.frames, q.frames[keep:])
	clear(q.frames[n:])
	q.frames = q.frames[:n]
}

// push adds frames from capture program src. False means src is no longer
// wanted and should stop.
func (q *frameQueue) push(src int, frames []frame, now time.Time) bool {
	q.mu.Lock()
	defer q.mu.Unlock()
	if q.closed {
		return false
	}
	if len(frames) == 0 {
		return src == q.active || src == q.next
	}
	if src != q.active {
		if src != q.next {
			return false
		}
		q.active, q.next, q.activeEnded, q.switchedAt = src, 0, false, now
		q.poke()
	}
	q.frames = append(q.frames, frames...)
	q.trim(now)
	if len(q.frames) > 0 {
		q.cond.Signal()
	}
	return true
}

// take returns the next frame to send, if there is one.
func (q *frameQueue) take(now time.Time) (frame, bool) {
	q.trim(now)
	if len(q.frames) == 0 {
		return frame{}, false
	}
	f := q.frames[0]
	n := copy(q.frames, q.frames[1:])
	q.frames[n] = frame{}
	q.frames = q.frames[:n]
	q.dropping = false
	if f.key {
		q.keyStart = f.at
	}
	return f, true
}

// pop waits for the next frame to send. False means there will be none.
func (q *frameQueue) pop() (frame, bool) {
	q.mu.Lock()
	defer q.mu.Unlock()
	for !q.closed {
		if f, ok := q.take(time.Now()); ok {
			q.waiting = false
			return f, true
		}
		if q.ended {
			break
		}
		if !q.waiting {
			q.waiting = true
			if q.dropping {
				q.poke()
			}
		}
		q.cond.Wait()
	}
	return frame{}, false
}

// wrote says that f, from take, has gone to the connection.
func (q *frameQueue) wrote(f frame, now time.Time) {
	if !f.key {
		return
	}
	q.mu.Lock()
	q.allow, q.allowAt = min(now.Sub(q.keyStart), keyAllowMax), now
	q.keyStart = time.Time{}
	q.mu.Unlock()
}

// damaged says that a frame went out incomplete: what follows it cannot be
// shown until the next keyframe.
func (q *frameQueue) damaged() {
	q.mu.Lock()
	q.dropping = true
	q.mu.Unlock()
	q.poke()
}

func (q *frameQueue) expect(src int) {
	q.mu.Lock()
	q.next = src
	q.mu.Unlock()
}

// cancel gives up on src taking over. False means it was not about to.
func (q *frameQueue) cancel(src int) bool {
	q.mu.Lock()
	defer q.mu.Unlock()
	if q.next != src {
		return false
	}
	q.next = 0
	return true
}

// sourceEnded says that capture program src stopped by itself.
func (q *frameQueue) sourceEnded(src int) {
	q.mu.Lock()
	defer q.mu.Unlock()
	switch {
	case src == q.active && q.next == 0, src == q.next && q.activeEnded:
		q.next, q.ended = 0, true
		q.cond.Broadcast()
	case src == q.active:
		q.activeEnded = true
	case src == q.next:
		q.next = 0
	}
	q.poke()
}

func (q *frameQueue) close() {
	q.mu.Lock()
	q.closed = true
	q.cond.Broadcast()
	q.mu.Unlock()
}

type queueState struct {
	dropping, waiting bool
	active, next      int
	events, dropped   int
	switchedAt        time.Time
	lateFrames        int
	lateBy            time.Duration
}

func (q *frameQueue) state() queueState {
	q.mu.Lock()
	defer q.mu.Unlock()
	return queueState{q.dropping, q.waiting, q.active, q.next, q.events, q.dropped, q.switchedAt, q.lateFrames, q.lateBy}
}

// nextBitrate is the bitrate to go to after frames were dropped at cur,
// when the connection carried carried kbit/s in the last second.
func nextBitrate(cur, carried, floor int) int {
	k := min(max(int(float64(carried)*lowerHeadroom), int(float64(cur)*lowerByMost)), int(float64(cur)*lowerBy))
	return max(k/100*100, floor)
}

// spawnFunc starts the capture program again at another bitrate.
type spawnFunc func(kbps int) (*exec.Cmd, io.ReadCloser, error)

// tuneFunc asks the running capture program for another bitrate (kbps, 0
// for none) and, with key, for a keyframe.
type tuneFunc func(kbps int, key bool) error

// captureCommand is what tuneFunc writes to unafk-capture.
func captureCommand(kbps int, key bool) string {
	s := ""
	if kbps > 0 {
		s = fmt.Sprintf("bitrate %d\n", kbps)
	}
	if key {
		s += "keyframe\n"
	}
	return s
}

type sender struct {
	conn  net.Conn
	label string
	q     *frameQueue
	spawn spawnFunc
	tune  tuneFunc
	asked int
	floor int

	sent   atomic.Int64 // bytes
	frames atomic.Int64
	torn   atomic.Int64
	// Since the last stats line.
	maxBacklog atomic.Int64 // bytes the kernel had not sent yet
	maxLate    atomic.Int64 // ns from the encoder to the connection

	mu      sync.Mutex
	procs   map[int]*exec.Cmd
	stopped bool
	wg      sync.WaitGroup

	// The rest belongs to control.
	running     int // kbps
	needLower   bool
	dropCarried int // kbit/s the connection carried when frames were dropped
	lastID      int
	pending     int // id of a capture program that has not sent a frame yet
	pendingKbps int
	pendingWhy  string
	pendingAt   time.Time
	lastSpawn   time.Time // the last start, or with tune the last change of bitrate
	lastKey     time.Time // when tune was last asked for a keyframe
	lastDrop    time.Time
	lastRaise   time.Time
	raiseAfter  time.Duration
	beforeRaise int // kbps before the last raise
	backTo      int // kbps to return to after a raise that was too much
	seenEvents  int
	samples     []rateSample
}

type rateSample struct {
	at   time.Time
	sent int64
}

// sendVideo sends the capture program's video until it or the connection
// ends, and returns the bytes sent. first is what was already read from
// video. With drop, late frames are dropped; tune or else spawn, if not nil,
// is then used to get a keyframe and another bitrate. It ends cmd, and every
// program spawn started, before it returns.
func sendVideo(conn net.Conn, label string, cmd *exec.Cmd, video io.ReadCloser, first []byte, kbps, fps int, drop bool, spawn spawnFunc, tune tuneFunc) int64 {
	if err := setUnsentLowat(conn, unsentLowat); err != nil {
		log.Printf("%s: TCP_NOTSENT_LOWAT: %v", label, err)
	}
	late := max(lateLimit, 2*time.Second/time.Duration(fps))
	if spawn == nil && tune == nil {
		late = lateLimitNoKey
	}
	if !drop {
		late, spawn, tune = 1<<62, nil, nil
	}
	s := &sender{
		conn: conn, label: label, spawn: spawn, tune: tune,
		q:     newFrameQueue(late, 1),
		asked: kbps, floor: min(floorKbps, kbps), running: kbps,
		lastID: 1, raiseAfter: raiseAfterMin, procs: map[int]*exec.Cmd{1: cmd},
		samples: []rateSample{{at: time.Now()}},
	}
	s.wg.Add(1)
	go s.pump(1, cmd, video, first)
	done, controlDone := make(chan struct{}), make(chan struct{})
	go func() {
		defer close(controlDone)
		s.control(done)
	}()

	// UNAFK_FRAMELOG names a file that gets a line per frame sent: where the
	// frame ends in the stream, and when it came from the encoder (ns). A
	// measuring viewer on the same computer reads how late frames arrive from it.
	var framelog *os.File
	if p := os.Getenv("UNAFK_FRAMELOG"); p != "" {
		framelog, _ = os.Create(p)
		defer framelog.Close()
	}
write:
	for {
		f, ok := s.q.pop()
		if !ok {
			break
		}
		for b := f.data; len(b) > 0; {
			n, err := conn.Write(b[:min(len(b), writeChunk)])
			s.sent.Add(int64(n))
			if err != nil {
				break write
			}
			b = b[n:]
			storeMax(&s.maxBacklog, int64(unsentBytes(conn)))
		}
		now := time.Now()
		s.q.wrote(f, now)
		s.frames.Add(1)
		storeMax(&s.maxLate, int64(now.Sub(f.at)))
		if framelog != nil {
			fmt.Fprintf(framelog, "%d %d %v\n", s.sent.Load(), f.at.UnixNano(), f.key)
		}
	}
	s.q.close()
	close(done)
	<-controlDone
	s.mu.Lock()
	s.stopped = true
	for _, c := range s.procs {
		c.Process.Kill()
	}
	s.mu.Unlock()
	s.wg.Wait()
	return s.sent.Load()
}

func storeMax(a *atomic.Int64, v int64) {
	for {
		old := a.Load()
		if v <= old || a.CompareAndSwap(old, v) {
			return
		}
	}
}

// pump reads one capture program until it ends or is no longer wanted.
func (s *sender) pump(id int, cmd *exec.Cmd, out io.ReadCloser, first []byte) {
	defer s.wg.Done()
	defer func() {
		cmd.Process.Kill()
		cmd.Wait()
		s.mu.Lock()
		delete(s.procs, id)
		s.mu.Unlock()
	}()
	// The encoder writes a frame at once, in one piece or in a few right
	// after each other. With a pipe that has room for it, a pipe that is and
	// stays empty after a read means the frame is complete, and it can go out
	// without waiting for the next one to start.
	pipe, _ := out.(*os.File)
	if !growPipe(pipe) {
		pipe = nil
	}
	var sp auSplitter
	feed := func(p []byte) bool {
		now := time.Now()
		frames := sp.feed(p, now)
		if pipeEmpty(pipe) {
			if time.Sleep(pipeSettle); pipeEmpty(pipe) {
				frames = sp.flush()
			}
		}
		ok := s.q.push(id, frames, now)
		if sp.torn > 0 {
			// A frame bigger than the pipe was taken for complete too early.
			s.torn.Add(int64(sp.torn))
			sp.torn = 0
			s.q.damaged()
		}
		return ok
	}
	if len(first) > 0 && !feed(first) {
		return
	}
	buf := make([]byte, 1<<20)
	for {
		n, err := out.Read(buf)
		if n > 0 && !feed(buf[:n]) {
			return
		}
		if err != nil {
			s.q.push(id, sp.flush(), time.Now())
			s.q.sourceEnded(id)
			return
		}
	}
}

// control restarts the capture program for a keyframe or another bitrate,
// and writes the stats line.
func (s *sender) control(done chan struct{}) {
	tick := time.NewTicker(250 * time.Millisecond)
	defer tick.Stop()
	var (
		statsAt             = time.Now()
		statsSent, statsFrm int64
		statsDropped        int
	)
	for {
		select {
		case <-done:
			return
		case <-s.q.notify:
		case <-tick.C:
		}
		now := time.Now()
		st := s.q.state()
		s.step(now, st)
		if d := now.Sub(statsAt); d >= statsEvery {
			sent, frm := s.sent.Load(), s.frames.Load()
			torn := ""
			if t := s.torn.Swap(0); t > 0 {
				torn = fmt.Sprintf(", %d torn", t)
			}
			log.Printf("%s: sent %.1f Mbit/s, %d frames, dropped %d%s, most unsent %d KB, latest %d ms, bitrate %d kbps",
				s.label, float64(sent-statsSent)*8/1e6/d.Seconds(), frm-statsFrm, st.dropped-statsDropped, torn,
				s.maxBacklog.Swap(0)>>10, time.Duration(s.maxLate.Swap(0)).Milliseconds(), s.running)
			statsAt, statsSent, statsFrm, statsDropped = now, sent, frm, st.dropped
		}
	}
}

// carried is what the connection took in about the last second, in kbit/s.
func (s *sender) carried(now time.Time) int {
	sent := s.sent.Load()
	if n := len(s.samples); n == 0 || now.Sub(s.samples[n-1].at) >= 200*time.Millisecond {
		s.samples = append(s.samples, rateSample{now, sent})
		if len(s.samples) > 6 {
			s.samples = s.samples[1:]
		}
	}
	old := s.samples[0]
	if d := now.Sub(old.at).Seconds(); d > 0.2 {
		return int(float64(sent-old.sent) * 8 / 1000 / d)
	}
	return s.running
}

func (s *sender) step(now time.Time, st queueState) {
	carried := s.carried(now)
	if s.pending != 0 {
		switch {
		case st.active == s.pending:
			log.Printf("%s: capture restarted at %d kbps (%s); its first frame came after %d ms",
				s.label, s.pendingKbps, s.pendingWhy, st.switchedAt.Sub(s.pendingAt).Milliseconds())
			s.running, s.pending = s.pendingKbps, 0
			if s.running >= s.asked {
				s.raiseAfter = raiseAfterMin
			}
		case st.next != s.pending, now.Sub(s.pendingAt) > startTimeout && s.q.cancel(s.pending):
			log.Printf("%s: the capture program did not start again at %d kbps", s.label, s.pendingKbps)
			s.mu.Lock()
			if c := s.procs[s.pending]; c != nil {
				c.Process.Kill()
			}
			s.mu.Unlock()
			s.pending = 0
		}
	}
	if st.events != s.seenEvents {
		s.seenEvents = st.events
		s.lastDrop = now
		s.needLower, s.dropCarried = true, carried
		// Late frames soon after the bitrate went up: it was too much. Go
		// back to what worked, and wait longer before trying again.
		s.backTo = 0
		if !s.lastRaise.IsZero() && now.Sub(s.lastRaise) < s.raiseAfter {
			s.raiseAfter = min(2*s.raiseAfter, raiseAfterMax)
			s.backTo = s.beforeRaise
		}
		s.lastRaise = time.Time{}
		log.Printf("%s: %d frames waited, the oldest for %d ms, while the connection took %d kbit/s; dropping until a keyframe",
			s.label, st.lateFrames, st.lateBy.Milliseconds(), carried)
	}
	if s.tune != nil {
		s.stepTune(now, st)
		return
	}
	if s.spawn == nil || s.pending != 0 || now.Sub(s.lastSpawn) < minLowerGap {
		return
	}
	if s.needLower {
		s.needLower = false
		k := nextBitrate(s.running, s.dropCarried, s.floor)
		if s.backTo > 0 && s.backTo < s.running {
			k = s.backTo
		}
		if k < s.running {
			s.start(now, k, "frames were late")
			return
		}
	}
	if now.Sub(s.lastSpawn) < minRestartGap {
		return
	}
	switch {
	case st.dropping && st.waiting:
		s.start(now, s.running, "for a keyframe")
	case !st.dropping && s.running < s.asked && now.Sub(s.lastDrop) >= s.raiseAfter && now.Sub(s.lastSpawn) >= s.raiseAfter:
		s.start(now, min(s.asked, int(float64(s.running)*raiseBy)/100*100), "no late frames for a while")
		s.lastRaise, s.beforeRaise = now, s.running
	}
}

// stepTune is step for a capture program that takes commands: nothing is
// started, the bitrate changes at once and a keyframe comes with the next
// frame.
func (s *sender) stepTune(now time.Time, st queueState) {
	kbps, key, why := 0, false, ""
	switch {
	case s.needLower:
		s.needLower = false
		key, why = true, "frames were late"
		if now.Sub(s.lastSpawn) >= minLowerGap {
			k := nextBitrate(s.running, s.dropCarried, s.floor)
			if s.backTo > 0 && s.backTo < s.running {
				k = s.backTo
			}
			if k < s.running {
				kbps = k
			}
		}
	case st.dropping && st.waiting && now.Sub(s.lastKey) >= keyAgain:
		key, why = true, "still no keyframe"
	case !st.dropping && s.running < s.asked && now.Sub(s.lastDrop) >= s.raiseAfter && now.Sub(s.lastSpawn) >= s.raiseAfter:
		kbps, why = min(s.asked, int(float64(s.running)*raiseBy)/100*100), "no late frames for a while"
		s.lastRaise, s.beforeRaise = now, s.running
	default:
		return
	}
	if err := s.tune(kbps, key); err != nil {
		// The capture program is ending, and the session with it.
		log.Printf("%s: asking the capture program: %v", s.label, err)
		s.tune = nil
		return
	}
	if key {
		s.lastKey = now
	}
	if kbps > 0 {
		log.Printf("%s: capture asked for %d kbps, was %d (%s)", s.label, kbps, s.running, why)
		s.running, s.lastSpawn = kbps, now
		if s.running >= s.asked {
			s.raiseAfter = raiseAfterMin
		}
	} else {
		log.Printf("%s: capture asked for a keyframe (%s)", s.label, why)
	}
}

func (s *sender) start(now time.Time, kbps int, why string) {
	s.lastSpawn = now
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.stopped {
		return
	}
	cmd, out, err := s.spawn(kbps)
	if err != nil {
		log.Printf("%s: starting the capture program again: %v", s.label, err)
		return
	}
	s.lastID++
	s.pending, s.pendingKbps, s.pendingWhy, s.pendingAt = s.lastID, kbps, why, now
	s.procs[s.lastID] = cmd
	s.q.expect(s.lastID)
	s.wg.Add(1)
	go s.pump(s.lastID, cmd, out, nil)
}
