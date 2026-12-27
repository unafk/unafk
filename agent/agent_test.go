package main

import (
	"bufio"
	"bytes"
	"encoding/json"
	"image/jpeg"
	"io"
	"net"
	"os"
	"os/exec"
	"strings"
	"sync"
	"testing"
	"time"
)

// fakeHost speaks the host's side of the protocol on a free loopback port: a test pattern as video, and it keeps the
// input lines it is sent.
type fakeHost struct {
	addr  string
	mu    sync.Mutex
	lines []string
	hello []string
}

func (h *fakeHost) got() []string {
	h.mu.Lock()
	defer h.mu.Unlock()
	return append([]string(nil), h.lines...)
}

func startFakeHost(t *testing.T) *fakeHost {
	ffmpeg, err := firstExisting("ffmpeg", ffmpegPaths)
	if err != nil {
		t.Skip("ffmpeg is not installed")
	}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	h := &fakeHost{addr: ln.Addr().String()}
	go func() {
		for {
			conn, err := ln.Accept()
			if err != nil {
				return
			}
			go func() {
				defer conn.Close()
				rd := bufio.NewReader(conn)
				line, err := rd.ReadString('\n')
				if err != nil {
					return
				}
				h.mu.Lock()
				h.hello = append(h.hello, strings.TrimSpace(line))
				h.mu.Unlock()
				if strings.Contains(line, `"cmd":"displays"`) {
					conn.Write([]byte(`{"displays":[{"id":1,"name":"Test","w":1280,"h":720,"main":true}]}` + "\n"))
					return
				}
				conn.Write([]byte(`{"w":1280,"h":720,"fps":15,"display":1,"screen":true,"control":true}` + "\n"))
				cmd := exec.Command(ffmpeg, "-hide_banner", "-loglevel", "error", "-nostdin", "-re",
					"-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=15",
					"-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency", "-pix_fmt", "yuv420p",
					"-bf", "0", "-g", "150", "-flush_packets", "1", "-f", "h264", "pipe:1")
				out, _ := cmd.StdoutPipe()
				if cmd.Start() != nil {
					return
				}
				defer cmd.Wait()
				defer cmd.Process.Kill()
				go io.Copy(conn, out)
				for {
					line, err := rd.ReadString('\n')
					if err != nil {
						return
					}
					h.mu.Lock()
					h.lines = append(h.lines, strings.TrimSpace(line))
					h.mu.Unlock()
				}
			}()
		}
	}()
	return h
}

// setup gives the test its own permission file and no Tailscale.
func setup(t *testing.T, computers map[string]entry) *server {
	t.Setenv("UNAFK_AGENT_DIR", t.TempDir())
	old := tailnetPeers
	tailnetPeers = func() ([]computer, error) { return nil, nil }
	t.Cleanup(func() { tailnetPeers = old })
	if err := (config{Computers: computers}).save(); err != nil {
		t.Fatal(err)
	}
	s := newServer()
	s.pause = func(int) {}
	t.Cleanup(s.closeAll)
	return s
}

func must(t *testing.T, r result) result {
	t.Helper()
	if !r.ok {
		t.Fatalf("refused: %s", r.text)
	}
	return r
}

func refused(t *testing.T, r result, about string) {
	t.Helper()
	if r.ok || !strings.Contains(r.text, about) {
		t.Fatalf("want a refusal about %q, got ok=%v %q", about, r.ok, r.text)
	}
}

func waitLines(h *fakeHost, n int) []string {
	for i := 0; i < 100 && len(h.got()) < n; i++ {
		time.Sleep(20 * time.Millisecond)
	}
	return h.got()
}

func TestSeesAndControlsTwoComputers(t *testing.T) {
	a, b := startFakeHost(t), startFakeHost(t)
	s := setup(t, map[string]entry{
		"alpha": {Access: accessControl, Address: a.addr},
		"beta":  {Access: accessControl, Address: b.addr},
	})

	list := must(t, s.call("computers", nil)).text
	if !strings.Contains(list, "alpha: see and control, ready") || !strings.Contains(list, "beta: see and control, ready") {
		t.Fatalf("computers said:\n%s", list)
	}
	must(t, s.call("connect", map[string]any{"computer": "alpha"}))
	shot := must(t, s.call("screenshot", nil)) // one open: no name needed
	img, err := jpeg.Decode(bytes.NewReader(shot.image))
	if err != nil {
		t.Fatalf("screenshot is not a picture: %v", err)
	}
	if img.Bounds().Dx() != 1280 || img.Bounds().Dy() != 720 {
		t.Fatalf("picture is %v", img.Bounds())
	}
	must(t, s.call("connect", map[string]any{"computer": "beta"}))
	refused(t, s.call("click", map[string]any{"x": 10.0, "y": 10.0}), "Say which one")
	// A position is only good inside that computer's own picture.
	refused(t, s.call("click", map[string]any{"computer": "beta", "x": 5000.0, "y": 10.0}), "inside the last screenshot")

	must(t, s.call("click", map[string]any{"computer": "alpha", "x": 640.0, "y": 360.0, "button": "right"}))
	must(t, s.call("type", map[string]any{"computer": "alpha", "text": "hej \"du\""}))
	must(t, s.call("key", map[string]any{"computer": "alpha", "keys": "cmd+c"}))
	must(t, s.call("scroll", map[string]any{"computer": "alpha", "dy": -100.0}))
	want := []string{
		`{"t":"m","x":0.50000,"y":0.50000}`,
		`{"t":"b","b":1,"d":true,"x":0.50000,"y":0.50000}`,
		`{"t":"b","b":1,"d":false,"x":0.50000,"y":0.50000}`,
		`{"t":"u","s":"hej \"du\""}`,
		`{"t":"k","c":117,"d":true,"m":65536}`,
		`{"t":"k","c":31,"d":true,"m":65536}`,
		`{"t":"k","c":31,"d":false,"m":65536}`,
		`{"t":"k","c":117,"d":false,"m":0}`,
		`{"t":"s","dx":0.00000,"dy":-100.00000}`,
	}
	got := waitLines(a, len(want))
	if strings.Join(got, "\n") != strings.Join(want, "\n") {
		t.Fatalf("alpha was sent:\n%s\nwant:\n%s", strings.Join(got, "\n"), strings.Join(want, "\n"))
	}
	if sent := b.got(); len(sent) != 0 {
		t.Fatalf("beta was sent input meant for alpha: %v", sent)
	}
	must(t, s.call("disconnect", map[string]any{"computer": "alpha"}))
	must(t, s.call("screenshot", nil)) // beta is the only one left

	data, _ := os.ReadFile(configDir() + "/agent-log.jsonl")
	if strings.Contains(string(data), "hej") {
		t.Fatal("the record holds typed text")
	}
	if !strings.Contains(string(data), `"characters":8`) || !strings.Contains(string(data), `"computer":"alpha"`) {
		t.Fatalf("the record is missing calls:\n%s", data)
	}
}

func TestPermissions(t *testing.T) {
	a := startFakeHost(t)
	s := setup(t, map[string]entry{"alpha": {Access: accessSee, Address: a.addr}})

	refused(t, s.call("connect", map[string]any{"computer": "gamma"}), "off for agents")
	must(t, s.call("connect", map[string]any{"computer": "alpha"}))
	must(t, s.call("screenshot", nil))
	for _, call := range []struct {
		tool string
		args map[string]any
	}{
		{"click", map[string]any{"x": 5.0, "y": 5.0}}, {"move", map[string]any{"x": 5.0, "y": 5.0}},
		{"drag", map[string]any{"x1": 1.0, "y1": 1.0, "x2": 9.0, "y2": 9.0}}, {"scroll", map[string]any{"dy": 100.0}},
		{"type", map[string]any{"text": "x"}}, {"key", map[string]any{"keys": "enter"}},
	} {
		refused(t, s.call(call.tool, call.args), "not control it")
	}
	if sent := a.got(); len(sent) != 0 {
		t.Fatalf("a see-only computer was sent input: %v", sent)
	}

	// Taking the computer away closes it, without a restart.
	cfg, _ := loadConfig()
	delete(cfg.Computers, "alpha")
	cfg.save()
	refused(t, s.call("screenshot", nil), "No computer is open")

	// So does the stop switch, for everything.
	(config{Computers: map[string]entry{"alpha": {Access: accessControl, Address: a.addr}}}).save()
	must(t, s.call("connect", map[string]any{"computer": "alpha"}))
	os.WriteFile(stopPath(), nil, 0o600)
	refused(t, s.call("screenshot", nil), "stopped")
	refused(t, s.call("connect", map[string]any{"computer": "alpha"}), "stopped")
	if len(s.sessions) != 0 {
		t.Fatal("a session is still open after stop")
	}
	os.Remove(stopPath())
	must(t, s.call("connect", map[string]any{"computer": "alpha"}))
}

// A computer that is off for agents is never contacted, not even to ask
// whether the host runs.
func TestOffComputerIsNotContacted(t *testing.T) {
	a := startFakeHost(t)
	s := setup(t, nil)
	tailnetPeers = func() ([]computer, error) {
		return []computer{{Name: "alpha", Address: a.addr, OS: "linux", Online: true}}, nil
	}
	list := must(t, s.call("computers", nil)).text
	if !strings.Contains(list, "alpha (linux): off for agents") {
		t.Fatalf("computers said:\n%s", list)
	}
	refused(t, s.call("connect", map[string]any{"computer": "alpha"}), "off for agents")
	time.Sleep(100 * time.Millisecond)
	a.mu.Lock()
	defer a.mu.Unlock()
	if len(a.hello) != 0 {
		t.Fatalf("the host was contacted: %v", a.hello)
	}
}

func TestCombo(t *testing.T) {
	for _, bad := range []string{"", "+", "cmd+nosuch", "a+b"} {
		if _, ok := combo(bad); ok {
			t.Errorf("%q should not be a shortcut", bad)
		}
	}
	p, ok := combo("ctrl+alt+t")
	if !ok || len(p) != 6 || p[2] != (press{48, true, metaCtrl | metaAlt}) {
		t.Errorf("ctrl+alt+t gave %v", p)
	}
}

func TestMCPSpeaks(t *testing.T) {
	setup(t, nil)
	inR, inW, _ := os.Pipe()
	outR, outW, _ := os.Pipe()
	go func() { newServer().run(inR, outW); outW.Close() }()
	inW.WriteString(`{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}` + "\n" +
		`{"jsonrpc":"2.0","method":"notifications/initialized"}` + "\n" +
		`{"jsonrpc":"2.0","id":2,"method":"tools/list"}` + "\n" +
		`{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"screenshot","arguments":{}}}` + "\n")
	inW.Close()
	rd := bufio.NewReader(outR)
	var answers []map[string]any
	for {
		line, err := rd.ReadBytes('\n')
		if err != nil {
			break
		}
		var m map[string]any
		if json.Unmarshal(line, &m) != nil {
			t.Fatalf("not JSON: %s", line)
		}
		answers = append(answers, m)
	}
	if len(answers) != 3 {
		t.Fatalf("want 3 answers, got %d", len(answers))
	}
	if n := len(answers[1]["result"].(map[string]any)["tools"].([]any)); n != 10 {
		t.Fatalf("want 10 tools, got %d", n)
	}
	if answers[2]["result"].(map[string]any)["isError"] != true {
		t.Fatal("a screenshot with nothing open should be an error")
	}
}

func TestReadJPEG(t *testing.T) {
	// Two small pictures back to back, with bytes that look like an end
	// marker inside a table of the first.
	pic := func(table []byte) []byte {
		b := []byte{0xFF, 0xD8, 0xFF, 0xDB, 0, byte(2 + len(table))}
		b = append(b, table...)
		b = append(b, 0xFF, 0xDA, 0, 2, 1, 2, 0xFF, 0x00, 3, 0xFF, 0xD0, 4, 0xFF, 0xD9)
		return b
	}
	one, two := pic([]byte{9, 0xFF, 0xD9, 9}), pic([]byte{7})
	r := bufio.NewReader(bytes.NewReader(append(append([]byte{0, 1}, one...), two...)))
	for i, want := range [][]byte{one, two} {
		got, err := readJPEG(r)
		if err != nil || !bytes.Equal(got, want) {
			t.Fatalf("picture %d: %v % x", i, err, got)
		}
	}
	if _, err := readJPEG(r); err == nil {
		t.Fatal("want an error at the end of the stream")
	}
}
