// unafk-host shares this computer's displays with the unafk apps. It runs on
// macOS and on Linux with Hyprland; the *_darwin.go and *_linux.go files hold
// the parts that differ.
//
// It listens only on this machine's Tailscale address (and loopback, for local
// testing) and accepts a connection only from a device owned by the same
// Tailscale user, so "signed in to my tailnet" is the whole access model.
//
// Wire format, one TCP connection per session:
//
//	client -> host   one JSON line: {"h":1080,"fps":60,"kbps":15000}
//	host -> client   one JSON line: {"w":1920,"h":1080,...}, then raw H.264 (Annex B)
//	client -> host   JSON lines with pointer and key events, for the whole session
package main

import (
	"bufio"
	"context"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"net"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"time"
)

const port = 47800

func firstExisting(paths []string) (string, error) {
	for _, p := range paths {
		if _, err := os.Stat(p); err == nil {
			return p, nil
		}
	}
	return "", fmt.Errorf("none of %v exist", paths)
}

func tailscale(args ...string) ([]byte, error) {
	// Ask the Tailscale app directly where that is possible; the command
	// line tool is the fallback.
	var path string
	switch {
	case len(args) == 2 && args[0] == "status":
		path = "status"
	case len(args) == 3 && args[0] == "whois":
		path = "whois?addr=" + url.QueryEscape(args[2])
	}
	if path != "" {
		if out, err := localAPI(path); err == nil {
			return out, nil
		}
	}
	cli, err := firstExisting(tailscaleCLIs)
	if err != nil {
		return nil, err
	}
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, cli, args...)
	// Tailscale's Mac binary is the app and the command line tool in one. It
	// guesses which from the environment, and guesses "app" when the host was
	// opened from Finder, so say it outright.
	cmd.Env = append(os.Environ(), "TAILSCALE_BE_CLI=1")
	return cmd.Output()
}

// self returns this machine's tailnet address and the id of the user it
// belongs to.
func self() (ip string, userID int64, err error) {
	out, err := tailscale("status", "--json")
	if err != nil {
		return "", 0, err
	}
	var st struct {
		Self struct {
			UserID       int64
			TailscaleIPs []string
		}
	}
	if err := json.Unmarshal(out, &st); err != nil {
		line, _, _ := strings.Cut(strings.TrimSpace(string(out)), "\n")
		return "", 0, fmt.Errorf("tailscale status: %q", line)
	}
	if len(st.Self.TailscaleIPs) == 0 {
		return "", 0, errors.New("tailscale has no address yet")
	}
	return st.Self.TailscaleIPs[0], st.Self.UserID, nil
}

// allowed reports whether the peer may control this machine: loopback, or a
// tailnet device owned by the same user as this one.
func allowed(remote net.Addr, ownerID int64) (who string, ok bool) {
	tcp, isTCP := remote.(*net.TCPAddr)
	if !isTCP {
		return "", false
	}
	if tcp.IP.IsLoopback() {
		return "loopback", true
	}
	out, err := tailscale("whois", "--json", tcp.String())
	if err != nil {
		return "", false
	}
	var w struct {
		Node        struct{ ComputedName string }
		UserProfile struct {
			ID        int64
			LoginName string
		}
	}
	if err := json.Unmarshal(out, &w); err != nil {
		return "", false
	}
	return w.Node.ComputedName, w.UserProfile.ID != 0 && w.UserProfile.ID == ownerID
}

type hello struct {
	// Audio marks a second connection that carries sound instead of video.
	Audio bool `json:"audio"`
	// Cmd marks a short request. "displays", "add", "remove" and "main" are
	// about displays and are answered with one JSON line listing them; "app"
	// and "apk" are for the headset app updating itself (see serveApp).
	Cmd string `json:"cmd"`
	// App says which app an "app"/"apk" request is about: "" is the headset
	// app, "android" the phone app.
	App string `json:"app"`
	// Cursor false leaves the pointer out of the picture, for a viewer that
	// draws its own.
	Cursor *bool `json:"cursor"`
	ID  uint32 `json:"id"`
	W   int    `json:"w"`
	// Take, with "add", moves the Mac's desktop and windows onto the new screen.
	Take bool `json:"take"`
	// Display is the screen to stream; 0 means the main one.
	Display uint32 `json:"display"`
	H       int    `json:"h"`
	FPS     int    `json:"fps"`
	Kbps    int    `json:"kbps"`
}

type header struct {
	W       int    `json:"w"`
	H       int    `json:"h"`
	FPS     int    `json:"fps"`
	Display uint32 `json:"display"`
	// Screen is false when the picture is a test pattern because the screen
	// could not be captured; Why then says why, in words a viewer can show.
	Screen  bool   `json:"screen"`
	Why     string `json:"why,omitempty"`
	Control bool   `json:"control"` // false: macOS Accessibility permission missing
	// NoPointer is true when the pointer was left out of the picture as the
	// viewer asked. A host too old to do that never says so.
	NoPointer bool `json:"nopointer"`
}

type event struct {
	T  string  `json:"t"` // m move, b button, s scroll, k key, u text
	S  string  `json:"s"`
	X  float64 `json:"x"`
	Y  float64 `json:"y"`
	B  int     `json:"b"`
	D  bool    `json:"d"`
	DX float64 `json:"dx"`
	DY float64 `json:"dy"`
	C  int     `json:"c"`
	M  int     `json:"m"`
}

// captureError is a reason screen capture cannot start, worded for the
// viewer, who shows it over the test pattern.
type captureError string

func (e captureError) Error() string { return string(e) }

// whyNoCapture turns videoCommand's error into words a viewer can show.
func whyNoCapture(err error) string {
	var ce captureError
	if errors.As(err, &ce) {
		return string(ce)
	}
	var ee *exec.Error
	if errors.As(err, &ee) && errors.Is(ee.Err, exec.ErrNotFound) {
		return filepath.Base(ee.Name) + " is not installed on this computer, so its screen cannot be captured."
	}
	return "Screen capture could not start: " + err.Error()
}

// One viewer per display: a new session for a display ends its previous one.
var (
	sessMu     sync.Mutex
	sessCancel = map[uint32]context.CancelFunc{}
)

// Extra screens made for viewers only make sense while someone is looking at
// the Mac through them. Left behind, they keep windows, and possibly the menu
// bar and Dock, on a screen nobody at the Mac can see. So they go away a
// little after the last viewer has left; a viewer that wants one asks again.
var (
	viewersMu  sync.Mutex
	viewers    int
	viewersGen int
)

const virtualScreenGrace = 45 * time.Second

func viewerArrived() {
	viewersMu.Lock()
	viewers++
	viewersGen++
	viewersMu.Unlock()
}

func viewerLeft() {
	viewersMu.Lock()
	viewers--
	viewersGen++
	gen, none := viewersGen, viewers == 0
	viewersMu.Unlock()
	if !none {
		return
	}
	time.AfterFunc(virtualScreenGrace, func() {
		viewersMu.Lock()
		still := viewers == 0 && viewersGen == gen
		viewersMu.Unlock()
		if !still {
			return
		}
		for _, d := range displays() {
			if d.Virtual {
				log.Printf("no viewer left: removed virtual display %d: %v", d.ID, removeVirtualDisplay(d.ID))
			}
		}
	})
}

func serve(conn net.Conn, who string) {
	defer conn.Close()
	if tc, ok := conn.(*net.TCPConn); ok {
		tc.SetNoDelay(true)
	}
	rd := bufio.NewReader(conn)
	conn.SetReadDeadline(time.Now().Add(10 * time.Second))
	line, err := rd.ReadBytes('\n')
	if err != nil {
		return
	}
	conn.SetReadDeadline(time.Time{})
	h := hello{H: 1080, FPS: 60, Kbps: 15000}
	json.Unmarshal(line, &h)
	// A paused host, or one where this device's session was just ended, says so
	// in one line. Older apps do not know the words and simply try again.
	if why := refusal(who); why != "" && h.Cmd != "app" && h.Cmd != "apk" {
		if why == "ended" && h.Cmd == "" && !h.Audio {
			conn.Write([]byte(`{"ended":true,"error":"ended"}` + "\n"))
		} else if why == "paused" {
			conn.Write([]byte(`{"error":"paused"}` + "\n"))
		}
		return
	}
	if h.Audio {
		serveAudio(conn, who)
		return
	}
	if h.Cmd == "app" || h.Cmd == "apk" {
		serveApp(conn, who, h.Cmd == "apk", h.App)
		return
	}
	if h.Cmd != "" {
		serveCommand(conn, who, h)
		return
	}
	h.H = min(max(h.H, 480), 2160)
	h.FPS = min(max(h.FPS, 15), 60)
	h.Kbps = min(max(h.Kbps, 1000), 80000)

	disp, ok := findDisplay(h.Display)
	if !ok {
		log.Printf("%s asked for display %d, which does not exist", who, h.Display)
		conn.Write([]byte(`{"error":"This screen no longer exists on the computer."}` + "\n"))
		return
	}
	viewerArrived()
	defer viewerLeft()
	outH := min(h.H, disp.H) &^ 1
	outW := (disp.W * outH / disp.H) &^ 1

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	p, connID := join(who, false, cancel)
	defer p.part(connID)
	sessMu.Lock()
	if old := sessCancel[disp.ID]; old != nil {
		old()
	}
	sessCancel[disp.ID] = cancel
	sessMu.Unlock()

	// The display is kept awake (see keepAwake); this wakes it if the user put
	// it to sleep by hand.
	wakeDisplay()
	defer holdAwake()()

	// The real screen comes from a capture helper (see videoCommand) that uses
	// the hardware encoder. Without screen access, or if the helper fails,
	// send a test pattern instead: the viewer then shows that the link works
	// and only the screen capture is missing.
	// commands is the standard input of the program run started last, where
	// it takes commands (see captureCommands).
	var commands io.WriteCloser
	run := func(bin string, args ...string) (*exec.Cmd, io.ReadCloser, error) {
		cmd := exec.CommandContext(ctx, bin, args...)
		cmd.Stderr = log.Writer()
		if commands = nil; captureCommands {
			in, err := cmd.StdinPipe()
			if err != nil {
				return nil, nil, err
			}
			commands = in
		}
		out, err := cmd.StdoutPipe()
		if err != nil {
			return nil, nil, err
		}
		// Room for a whole frame, from the first one on (see sender.pump).
		if f, ok := out.(*os.File); ok {
			growPipe(f)
		}
		return cmd, out, cmd.Start()
	}
	var (
		cmd    *exec.Cmd
		video  io.ReadCloser
		screen bool
		why    string
		n0     int
	)
	first := make([]byte, 64<<10)
	withCursor := h.Cursor == nil || *h.Cursor
	bin, args, err := videoCommand(outW, outH, h.FPS, h.Kbps, disp, withCursor)
	switch {
	case err != nil:
		why = whyNoCapture(err)
		log.Printf("display %d: %v; sending the test pattern", disp.ID, err)
	case !canSeeScreen():
		why = noScreenAccess
		log.Printf("display %d: no screen access; sending the test pattern", disp.ID)
	default:
		cmd, video, err = run(bin, args...)
		if err != nil {
			why = fmt.Sprintf("The screen capture program (%s) could not start.", filepath.Base(bin))
			log.Printf("%s: %v; sending the test pattern", bin, err)
		} else {
			got := make(chan int, 1)
			go func(r io.Reader) {
				n, _ := r.Read(first)
				got <- n
			}(video)
			select {
			case n0 = <-got:
			case <-time.After(4 * time.Second):
			}
			if screen = n0 > 0; !screen {
				why = fmt.Sprintf("The screen capture program (%s) sent no picture. The host's log says more.", filepath.Base(bin))
				log.Printf("%s produced no video; sending the test pattern", filepath.Base(bin))
				cmd.Process.Kill()
				cmd.Wait()
			}
		}
	}
	if !screen {
		ffmpeg, err := firstExisting(ffmpegPaths)
		if err != nil {
			log.Printf("ffmpeg: %v", err)
			return
		}
		args := append([]string{"-hide_banner", "-loglevel", "error", "-nostdin",
			"-re", "-f", "lavfi", "-i", fmt.Sprintf("testsrc2=size=%dx%d:rate=%d", outW, outH, h.FPS)},
			testPatternEncoder(h.Kbps)...)
		args = append(args, "-bf", "0", "-g", fmt.Sprint(h.FPS*10), "-flush_packets", "1", "-f", "h264", "pipe:1")
		cmd, video, err = run(ffmpeg, args...)
		if err != nil {
			log.Printf("ffmpeg start: %v", err)
			return
		}
	}
	defer cmd.Wait()

	hdr, _ := json.Marshal(header{Display: disp.ID, W: outW, H: outH, FPS: h.FPS, Screen: screen, Why: why, Control: canControl(), NoPointer: screen && !withCursor})
	if _, err := conn.Write(append(hdr, '\n')); err != nil {
		return
	}
	log.Printf("session start: %s, display %d, %dx%d@%d %dkbps (screen=%v control=%v)",
		who, disp.ID, outW, outH, h.FPS, h.Kbps, screen, canControl())

	inj := &injector{display: disp.ID}
	defer inj.releaseAll()
	var events atomic.Int64
	go func() {
		defer cancel()
		for {
			line, err := rd.ReadBytes('\n')
			if err != nil {
				return
			}
			var e event
			if json.Unmarshal(line, &e) != nil {
				continue
			}
			events.Add(1)
			p.lastInput.Store(time.Now().UnixNano())
			switch e.T {
			case "m":
				inj.move(e.X, e.Y)
			case "b":
				inj.button(e.B, e.D, e.X, e.Y)
			case "s":
				inj.scroll(e.DX, e.DY)
			case "k":
				inj.key(e.C, e.D, e.M)
			case "u":
				inj.text(e.S)
			}
		}
	}()
	go func() {
		<-ctx.Done()
		conn.Close()
	}()
	// A capture program that can be started again is, when frames are late:
	// that is how it is asked for a keyframe and another bitrate. The test
	// pattern is sent as it comes: it only has to show that the link works.
	var again spawnFunc
	if captureRestarts {
		again = func(kbps int) (*exec.Cmd, io.ReadCloser, error) {
			bin, args, err := videoCommand(outW, outH, h.FPS, kbps, disp, withCursor)
			if err != nil {
				return nil, nil, err
			}
			return run(bin, args...)
		}
	}
	// One that takes commands is asked instead.
	var tune tuneFunc
	if in := commands; in != nil && screen {
		tune = func(kbps int, key bool) error {
			_, err := io.WriteString(in, captureCommand(kbps, key))
			return err
		}
	}
	n := sendVideo(conn, fmt.Sprintf("display %d", disp.ID), cmd, video, first[:n0], h.Kbps, h.FPS, screen, again, tune)
	log.Printf("session end: %s, %.1f MB sent, %d input events received", who, float64(n)/1e6, events.Load())
}

// serveCommand answers a display request and closes. Every answer is the
// current display list, so the viewer always redraws from the real state.
func serveCommand(conn net.Conn, who string, h hello) {
	switch h.Cmd {
	case "add":
		w, ht := min(max(h.W, 640), 3840), min(max(h.H, 480), 2160)
		id := addVirtualDisplay(w, ht)
		log.Printf("%s added a %dx%d virtual screen: display %d", who, w, ht, id)
		time.Sleep(time.Second) // the system takes a moment to bring a new display up
		if h.Take && id != 0 {
			log.Printf("moved the desktop onto display %d: %v", id, gatherOn(id))
			time.Sleep(time.Second)
		}
	case "remove":
		log.Printf("%s removed virtual display %d: %v", who, h.ID, removeVirtualDisplay(h.ID))
		time.Sleep(time.Second)
	case "main":
		log.Printf("%s made display %d the main one: %v", who, h.ID, setMainDisplay(h.ID))
		time.Sleep(time.Second)
	}
	out, _ := json.Marshal(struct {
		Displays []display `json:"displays"`
	}{displays()})
	conn.Write(append(out, '\n'))
}

// serveApp answers {"cmd":"app"} with the published app's size and SHA-256
// (zero size if none is published), and {"cmd":"apk"} with the same line
// followed by the file itself. Android only installs it over the running app
// if it is signed with the same key, so this cannot be used to swap in
// something else.
func serveApp(conn net.Conn, who string, withFile bool, app string) {
	var info struct {
		Size   int64  `json:"size"`
		SHA256 string `json:"sha256"`
		// App repeats which app this is, so a viewer can tell a host that
		// knows about several apps from an older one that only has the
		// headset app and would hand that out whatever was asked for.
		App string `json:"app"`
	}
	info.App = app
	path := appPath()
	if app == "android" {
		path = filepath.Join(filepath.Dir(path), "unafk-android.apk")
	}
	data, err := os.ReadFile(path)
	if err == nil {
		info.Size = int64(len(data))
		info.SHA256 = fmt.Sprintf("%x", sha256.Sum256(data))
	}
	line, _ := json.Marshal(info)
	if _, err := conn.Write(append(line, '\n')); err != nil || !withFile || info.Size == 0 {
		return
	}
	n, _ := conn.Write(data)
	log.Printf("%s downloaded the app update: %d of %d bytes", who, n, info.Size)
}

// serveAudio streams what this computer is playing: 48 kHz stereo 16-bit PCM, no
// framing. It runs beside the video session and ends when the viewer closes
// the connection.
func serveAudio(conn net.Conn, who string) {
	bin, args, err := audioCommand()
	if err != nil || !canSeeScreen() || !soundOn() {
		return
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	p, connID := join(who, true, cancel)
	defer p.part(connID)
	cmd := exec.CommandContext(ctx, bin, args...)
	cmd.Stderr = log.Writer()
	out, err := cmd.StdoutPipe()
	if err != nil || cmd.Start() != nil {
		return
	}
	defer cmd.Wait()
	go func() { // the viewer sends nothing; a read error means it left
		io.Copy(io.Discard, conn)
		cancel()
	}()
	n, _ := io.Copy(conn, out)
	log.Printf("audio end: %s, %.1f MB sent", who, float64(n)/1e6)
}

func listen(addr string, ownerID int64) {
	for {
		ln, err := net.Listen("tcp", addr)
		if err != nil {
			log.Printf("listen %s: %v (retrying)", addr, err)
			time.Sleep(10 * time.Second)
			continue
		}
		log.Printf("listening on %s", addr)
		for {
			conn, err := ln.Accept()
			if err != nil {
				log.Printf("accept %s: %v", addr, err)
				ln.Close()
				break
			}
			go func() {
				who, ok := allowed(conn.RemoteAddr(), ownerID)
				if !ok {
					log.Printf("refused %s (%s): not one of this user's tailnet devices", conn.RemoteAddr(), who)
					conn.Close()
					return
				}
				serve(conn, who)
			}()
		}
	}
}

func main() {
	if len(os.Args) > 1 && os.Args[1] == "--version" {
		fmt.Println(version)
		return
	}
	if p := logPath(); p != "" {
		os.MkdirAll(filepath.Dir(p), 0o700)
		if f, err := os.OpenFile(p, os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o600); err == nil {
			log.SetOutput(io.MultiWriter(os.Stderr, f))
		}
	}
	setup()
	loadSettings()
	log.Printf("unafk-host %s starting (screen=%v control=%v)", version, canSeeScreen(), canControl())
	stMu.Lock()
	on := cfg.Awake
	stMu.Unlock()
	keepAwake(on)

	go watchTailscale()
	go watchUpdates()
	go func() {
		var (
			ip      string
			ownerID int64
			err     error
		)
		for {
			if ip, ownerID, err = self(); err == nil {
				break
			}
			log.Printf("waiting for tailscale: %v", err)
			time.Sleep(10 * time.Second)
		}
		go listen(fmt.Sprintf("127.0.0.1:%d", port), ownerID)
		listen(net.JoinHostPort(ip, fmt.Sprint(port)), ownerID)
	}()

	// On macOS: the menu bar icon, its menu, setup and the session sign.
	// AppKit wants the main thread, so this is where main stays until the user
	// quits. On Linux it waits to be stopped.
	runUI()
}
