package main

import (
	"bytes"
	"testing"
	"time"
)

func nal(four bool, header byte, payload ...byte) []byte {
	b := []byte{0, 0, 1}
	if four {
		b = []byte{0, 0, 0, 1}
	}
	return append(append(b, header), payload...)
}

func cat(parts ...[]byte) []byte { return bytes.Join(parts, nil) }

// The stream gpu-screen-recorder writes: no delimiters, an SEI before every
// frame, filler after the slices of a quiet picture.
func TestSplitterGSR(t *testing.T) {
	var (
		sps    = nal(true, 0x67, 1, 2, 3)
		pps    = nal(true, 0x68, 4)
		sei    = nal(true, 0x06, 5, 6)
		idr    = nal(false, 0x65, 0x88, 9, 9, 0, 0, 3, 9)
		p1     = nal(false, 0x41, 0x9a, 7, 7)
		p2     = nal(false, 0x41, 0x9b, 8)
		filler = nal(false, 0x0c, 0xff, 0xff, 0xff, 0x80)
	)
	stream := cat(sps, pps, sei, idr, filler, sei, p1, filler, sei, p2)
	want := []frame{
		{data: cat(sps, pps, sei, idr, delimiter), key: true},
		{data: cat(sei, p1, delimiter)},
		{data: cat(sei, p2, delimiter)},
	}
	for _, chunk := range []int{1, 2, 3, 5, 7, len(stream)} {
		var s auSplitter
		var got []frame
		for i := 0; i < len(stream); i += chunk {
			got = append(got, s.feed(stream[i:min(i+chunk, len(stream))], time.Time{})...)
		}
		if len(got) != 2 {
			t.Fatalf("chunk %d: %d frames before the end of the stream, want 2", chunk, len(got))
		}
		s.feed(nil, time.Time{})
		got = append(got, s.flush()...)
		checkFrames(t, chunk, got, want)
		if s.torn != 0 {
			t.Errorf("chunk %d: torn = %d", chunk, s.torn)
		}
	}
}

func checkFrames(t *testing.T, chunk int, got, want []frame) {
	t.Helper()
	if len(got) != len(want) {
		t.Fatalf("chunk %d: %d frames, want %d", chunk, len(got), len(want))
	}
	for i := range want {
		if !bytes.Equal(got[i].data, want[i].data) || got[i].key != want[i].key {
			t.Errorf("chunk %d, frame %d: key=%v % x\nwant key=%v % x", chunk, i, got[i].key, got[i].data, want[i].key, want[i].data)
		}
	}
}

// The stream unafk-capture writes: a delimiter after every frame, which
// ends the frame without waiting for the next one. The delimiter is not
// doubled.
func TestSplitterDelimited(t *testing.T) {
	var (
		aud = delimiter
		sps = nal(true, 0x27, 1)
		pps = nal(true, 0x28, 2)
		idr = nal(true, 0x25, 0xb8, 1)
		p   = nal(true, 0x21, 0xe0, 2)
	)
	var s auSplitter
	got := append([]frame(nil), s.feed(cat(sps, pps, idr, aud), time.Time{})...)
	if len(got) != 1 {
		t.Fatalf("a delimiter after the keyframe gave %d frames, want 1 at once", len(got))
	}
	got = append(got, s.feed(cat(p, aud, p, aud), time.Time{})...)
	want := []frame{{data: cat(sps, pps, idr, aud), key: true}, {data: cat(p, aud)}, {data: cat(p, aud)}}
	checkFrames(t, 0, got, want)
}

// Slices of one picture stay in one frame; a slice with first_mb_in_slice 0
// starts the next. flush ends a frame early, and only a whole one.
func TestSplitterSlicesAndFlush(t *testing.T) {
	a1, a2 := nal(false, 0x41, 0x9a, 1), nal(false, 0x41, 0x1a, 2)
	b1, b2 := nal(false, 0x41, 0x9b, 3), nal(false, 0x41, 0x1b, 4)
	var s auSplitter
	got := append([]frame(nil), s.feed(cat(a1, a2, b1), time.Time{})...)
	checkFrames(t, 0, got, []frame{{data: cat(a1, a2, delimiter)}})
	s.feed(b2, time.Time{})
	got = append([]frame(nil), s.flush()...)
	checkFrames(t, 0, got, []frame{{data: cat(b1, b2, delimiter)}})
	s.feed(nal(true, 0x67, 1), time.Time{})
	if got := s.flush(); len(got) != 0 {
		t.Errorf("flush ended a frame without a picture: % x", got[0].data)
	}
	// Bytes that continue a frame flush already ended are counted, not sent.
	var u auSplitter
	u.feed(a1, time.Time{})
	u.flush()
	if got := u.feed([]byte{7, 7, 7}, time.Time{}); len(got) != 0 || u.torn != 1 {
		t.Errorf("after an early flush: %d frames, torn = %d", len(got), u.torn)
	}
}

func testFrames(t0 time.Time, kinds string, every time.Duration) []frame {
	var fs []frame
	for i, k := range kinds {
		fs = append(fs, frame{data: []byte{byte(i)}, key: k == 'K', at: t0.Add(time.Duration(i) * every)})
	}
	return fs
}

func TestQueueSendsInOrder(t *testing.T) {
	t0 := time.Unix(1000, 0)
	q := newFrameQueue(100*time.Millisecond, 1)
	q.push(1, testFrames(t0, "KPP", 16*time.Millisecond), t0.Add(40*time.Millisecond))
	for i := 0; i < 3; i++ {
		now := t0.Add(50 * time.Millisecond)
		f, ok := q.take(now)
		if !ok || f.data[0] != byte(i) {
			t.Fatalf("frame %d: got %v %v", i, f.data, ok)
		}
		q.wrote(f, now)
	}
	if _, ok := q.take(t0.Add(time.Second)); ok {
		t.Fatal("a frame from an empty queue")
	}
	if st := q.state(); st.events != 0 || st.dropped != 0 || st.dropping {
		t.Fatalf("dropped without reason: %+v", st)
	}
}

func TestQueueDropsLateFramesUntilKeyframe(t *testing.T) {
	t0 := time.Unix(1000, 0)
	ms := time.Millisecond
	q := newFrameQueue(100*ms, 1)
	// The writer is stuck; frames pile up. Nothing is dropped inside the limit.
	q.push(1, testFrames(t0, "PPPPPP", 16*ms), t0.Add(96*ms))
	if st := q.state(); st.dropping || st.dropped != 0 {
		t.Fatalf("dropped early: %+v", st)
	}
	// Past it, everything waiting goes.
	q.push(1, testFrames(t0.Add(96*ms), "P", 0), t0.Add(101*ms))
	if st := q.state(); !st.dropping || st.dropped != 7 || st.events != 1 {
		t.Fatalf("after the limit: %+v", st)
	}
	select {
	case <-q.notify:
	default:
		t.Fatal("dropping did not wake the controller")
	}
	// So does every frame that is not a keyframe, however fresh.
	q.push(1, testFrames(t0.Add(112*ms), "PP", 16*ms), t0.Add(130*ms))
	if _, ok := q.take(t0.Add(130 * ms)); ok {
		t.Fatal("sent a frame that needs the dropped ones")
	}
	if st := q.state(); st.dropped != 9 || st.events != 1 {
		t.Fatalf("while dropping: %+v", st)
	}
	// A keyframe and what follows it are sent again.
	q.push(1, testFrames(t0.Add(200*ms), "KP", 16*ms), t0.Add(220*ms))
	f, ok := q.take(t0.Add(220 * ms))
	if !ok || !f.key {
		t.Fatalf("no keyframe after dropping: %v %v", f, ok)
	}
	q.wrote(f, t0.Add(221*ms))
	if f, ok := q.take(t0.Add(221 * ms)); !ok || f.key {
		t.Fatalf("the frame after the keyframe: %v %v", f, ok)
	}
	if st := q.state(); st.dropping || st.dropped != 9 {
		t.Fatalf("after the keyframe: %+v", st)
	}
}

// A keyframe that became late while the writer was stuck is no use either:
// what follows it would be late too.
func TestQueueDropsLateKeyframe(t *testing.T) {
	t0 := time.Unix(1000, 0)
	ms := time.Millisecond
	q := newFrameQueue(100*ms, 1)
	q.push(1, testFrames(t0, "P", 0), t0.Add(150*ms))
	q.push(1, testFrames(t0.Add(160*ms), "KPP", 16*ms), t0.Add(200*ms))
	if st := q.state(); !st.dropping || st.dropped != 1 {
		t.Fatalf("a fresh keyframe was dropped: %+v", st)
	}
	q.push(1, testFrames(t0.Add(250*ms), "P", 0), t0.Add(270*ms))
	if st := q.state(); !st.dropping || st.dropped != 5 {
		t.Fatalf("a late keyframe was kept: %+v", st)
	}
	// Of two keyframes the newer one is where sending starts again.
	q.push(1, testFrames(t0.Add(300*ms), "KPKP", 16*ms), t0.Add(350*ms))
	f, ok := q.take(t0.Add(350 * ms))
	if !ok || !f.key || f.data[0] != 2 {
		t.Fatalf("did not start at the newest keyframe: %v %v", f, ok)
	}
}

// The frames behind a keyframe wait while it is sent. That is not a reason
// to drop them, but waiting on after it is.
func TestQueueAllowsForKeyframe(t *testing.T) {
	t0 := time.Unix(1000, 0)
	ms := time.Millisecond
	q := newFrameQueue(100*ms, 1)
	q.push(1, testFrames(t0, "K", 0), t0)
	k, _ := q.take(t0)
	q.push(1, testFrames(t0.Add(16*ms), "PPPPPPPPPPPP", 16*ms), t0.Add(200*ms))
	if st := q.state(); st.dropping {
		t.Fatal("dropped frames that waited behind a keyframe")
	}
	q.wrote(k, t0.Add(200*ms))
	if _, ok := q.take(t0.Add(201 * ms)); !ok {
		t.Fatal("no frame after the keyframe")
	}
	// A second later the allowance is gone.
	q.push(1, testFrames(t0.Add(1100*ms), "P", 0), t0.Add(1250*ms))
	if st := q.state(); !st.dropping {
		t.Fatal("kept frames that stayed late after the keyframe")
	}
}

// A restarted capture program takes over with its first frame; the old one
// is told to stop.
func TestQueueSwitchesSource(t *testing.T) {
	t0 := time.Now() // pop reads the clock
	q := newFrameQueue(100*time.Millisecond, 1)
	if q.push(2, testFrames(t0, "K", 0), t0) {
		t.Fatal("took frames from a program nobody started")
	}
	q.expect(2)
	if !q.push(1, testFrames(t0, "P", 0), t0) || !q.push(2, nil, t0) {
		t.Fatal("refused the running program, or the new one before its first frame")
	}
	if !q.push(2, testFrames(t0, "K", 0), t0) {
		t.Fatal("refused the new program's first frame")
	}
	if q.push(1, testFrames(t0, "P", 0), t0) {
		t.Fatal("still took frames from the old program")
	}
	if st := q.state(); st.active != 2 || st.next != 0 {
		t.Fatalf("after the switch: %+v", st)
	}
	q.sourceEnded(2)
	for i := 0; i < 2; i++ {
		if _, ok := q.pop(); !ok {
			t.Fatal("what was queued was not sent after the program ended")
		}
	}
	if _, ok := q.pop(); ok {
		t.Fatal("pop did not end with the program")
	}
}

func TestNextBitrate(t *testing.T) {
	for _, c := range []struct{ cur, carried, want int }{
		{20000, 15000, 12700}, // what the link carried, with headroom
		{20000, 19000, 14000}, // at least a real step down
		{20000, 3000, 7000},   // but not more than about two thirds at once
		{2500, 1000, 2000},    // and never under the floor
	} {
		if got := nextBitrate(c.cur, c.carried, 2000); got != c.want {
			t.Errorf("nextBitrate(%d, %d) = %d, want %d", c.cur, c.carried, got, c.want)
		}
	}
}

func TestCaptureCommand(t *testing.T) {
	for _, c := range []struct {
		kbps int
		key  bool
		want string
	}{
		{0, true, "keyframe\n"},
		{6000, false, "bitrate 6000\n"},
		{6000, true, "bitrate 6000\nkeyframe\n"}, // the keyframe is made at the new bitrate
	} {
		if got := captureCommand(c.kbps, c.key); got != c.want {
			t.Errorf("captureCommand(%d, %v) = %q, want %q", c.kbps, c.key, got, c.want)
		}
	}
}

// A capture program that takes commands: late frames get a keyframe and a
// lower bitrate at once, a keyframe that does not come is asked for again,
// and the bitrate goes back up after a quiet while.
func TestSenderTunes(t *testing.T) {
	type ask struct {
		kbps int
		key  bool
	}
	var asks []ask
	t0 := time.Unix(1000, 0)
	s := &sender{
		label: "test", q: newFrameQueue(lateLimit, 1),
		asked: 20000, floor: 2000, running: 20000, raiseAfter: raiseAfterMin,
		samples: []rateSample{{at: t0}},
		tune:    func(kbps int, key bool) error { asks = append(asks, ask{kbps, key}); return nil },
	}
	next := func(d time.Duration, st queueState, want ...ask) {
		t.Helper()
		asks = nil
		s.step(t0.Add(d), st)
		if len(asks) != len(want) || (len(want) == 1 && asks[0] != want[0]) {
			t.Fatalf("at %v: asked %+v, want %+v", d, asks, want)
		}
	}
	next(time.Second, queueState{})
	// Frames were dropped while the connection carried next to nothing.
	next(2*time.Second, queueState{events: 1, dropping: true}, ask{7000, true})
	if s.running != 7000 {
		t.Fatalf("running %d", s.running)
	}
	// Again soon after: a keyframe, but the bitrate has only just come down.
	next(2600*time.Millisecond, queueState{events: 2, dropping: true}, ask{0, true})
	next(3*time.Second, queueState{events: 2, dropping: true, waiting: true})
	next(3700*time.Millisecond, queueState{events: 2, dropping: true, waiting: true}, ask{0, true})
	next(5*time.Second, queueState{events: 2})
	next(2600*time.Millisecond+raiseAfterMin, queueState{events: 2}, ask{8400, false})
	if s.running != 8400 {
		t.Fatalf("running %d", s.running)
	}
}
