package main

import (
	"errors"
	"fmt"
	"log"
	"os"
	"os/exec"
	"os/signal"
	"path/filepath"
	"sort"
	"sync"
	"syscall"
)

var tailscaleCLIs = []string{"/usr/bin/tailscale", "/usr/local/bin/tailscale", "/usr/sbin/tailscale"}

var ffmpegPaths = []string{"/usr/bin/ffmpeg", "/usr/local/bin/ffmpeg"}

// setup finds the Hyprland session when the host runs outside it (from a
// systemd user service, say), creates the virtual input devices, and removes
// the virtual screens it made when it is stopped.
func setup() {
	if os.Getenv("XDG_RUNTIME_DIR") == "" {
		os.Setenv("XDG_RUNTIME_DIR", fmt.Sprintf("/run/user/%d", os.Getuid()))
	}
	run := os.Getenv("XDG_RUNTIME_DIR")
	if sig := os.Getenv("HYPRLAND_INSTANCE_SIGNATURE"); sig == "" || !exists(filepath.Join(run, "hypr", sig, ".socket.sock")) {
		if sig = newestHyprland(run); sig != "" {
			os.Setenv("HYPRLAND_INSTANCE_SIGNATURE", sig)
		}
	}
	if w := os.Getenv("WAYLAND_DISPLAY"); w == "" || !exists(filepath.Join(run, w)) {
		if m, _ := filepath.Glob(filepath.Join(run, "wayland-[0-9]*")); len(m) > 0 {
			for _, p := range m {
				if filepath.Ext(p) != ".lock" {
					os.Setenv("WAYLAND_DISPLAY", filepath.Base(p))
					break
				}
			}
		}
	}
	if err := openInput(); err != nil {
		log.Printf("input: %v", err)
	}
	sigs := make(chan os.Signal, 1)
	signal.Notify(sigs, syscall.SIGINT, syscall.SIGTERM)
	go func() {
		<-sigs
		removeAllVirtual()
		closeInput()
		os.Exit(0)
	}()
}

func exists(p string) bool { _, err := os.Stat(p); return err == nil }

// newestHyprland returns the signature of the most recently started Hyprland
// instance, which is the one on screen.
func newestHyprland(run string) string {
	m, _ := filepath.Glob(filepath.Join(run, "hypr", "*", ".socket.sock"))
	sort.Slice(m, func(i, j int) bool {
		a, _ := os.Stat(m[i])
		b, _ := os.Stat(m[j])
		return a != nil && b != nil && a.ModTime().After(b.ModTime())
	})
	if len(m) == 0 {
		return ""
	}
	return filepath.Base(filepath.Dir(m[0]))
}

func xdg(env, fallback string) string {
	if d := os.Getenv(env); d != "" {
		return d
	}
	home, _ := os.UserHomeDir()
	return filepath.Join(home, fallback)
}

func logPath() string {
	return filepath.Join(xdg("XDG_STATE_HOME", ".local/state"), "unafk", "host.log")
}

func settingsPath() string {
	return filepath.Join(xdg("XDG_CONFIG_HOME", ".config"), "unafk", "host.json")
}

// appPath is where scripts/publish-app.sh puts the headset app so that
// headsets can update themselves from this host instead of over a USB cable.
func appPath() string {
	return filepath.Join(xdg("XDG_DATA_HOME", ".local/share"), "unafk", "unafk-quest.apk")
}

// runUI waits: the Linux host has no interface of its own. setup handles
// being stopped.
func runUI() { select {} }

// notify shows a desktop notification, if a notification daemon is running.
func notify(title, body string) {
	exec.Command("notify-send", "-a", "unafk", title, body).Start()
}

// noScreenAccess is what a viewer is told when canSeeScreen is false.
const noScreenAccess = "gpu-screen-recorder is not installed on this computer, so its screen cannot be captured."

func canSeeScreen() bool { _, err := exec.LookPath("gpu-screen-recorder"); return err == nil }

func canControl() bool { return inputReady() }

func askForPermissions() {
	if !canSeeScreen() {
		log.Printf("screen capture needs gpu-screen-recorder (pacman -S gpu-screen-recorder)")
	}
	if _, err := exec.LookPath("wf-recorder"); err != nil {
		log.Printf("added (virtual) screens need wf-recorder (pacman -S wf-recorder); without it they show a test pattern")
	}
	if !canControl() {
		log.Printf("input needs write access to /dev/uinput (add yourself to the input group, or a udev uaccess rule)")
	}
}

const (
	// keyframeSeconds is how often the recorders send a keyframe by
	// themselves. The stream is TCP, so nothing is lost on the way and a
	// viewer only needs the first one; each later one is a burst of 100 KB or
	// more on a still screen.
	keyframeSeconds = 10
	// stillQP is the lowest quantiser (best quality) the encoder may use.
	stillQP = "20"
)

// videoCommand captures one Hyprland output with gpu-screen-recorder, which
// encodes on the GPU (VA-API or NVENC) and writes raw H.264 to stdout.
// gpu-screen-recorder captures through KMS, which has only the outputs with a
// connector: it cannot see virtual (headless) outputs, and it has no
// Wayland screencopy capture (only the portal, which asks the person at the
// computer to pick a screen). Virtual outputs therefore go through
// wf-recorder, if installed.
//
// kbps is a ceiling, not a rate to fill. "-bm cbr" is how gpu-screen-recorder
// takes a bitrate at all (its vbr and qp modes take a quality name and have
// no ceiling), and on VA-API it then pads every frame with filler up to that
// rate: a still desktop cost the whole 20 Mbit/s. rc_mode=VBR keeps the
// ceiling and drops the padding, and qmin stops the encoder from spending the
// spare bits on polishing a picture that is already sharp. Both are options of
// ffmpeg's VA-API encoders; the same two go to wf-recorder.
func videoCommand(w, h, fps, kbps int, d display, cursor bool) (string, []string, error) {
	if d.Virtual {
		bin, err := exec.LookPath("wf-recorder")
		if err != nil {
			return "", nil, captureError("Added screens need wf-recorder, which is not installed on this computer.")
		}
		return bin, []string{
			// -D: a frame at every refresh, not only when the picture changes. A
			// virtual screen that nobody has drawn on yet is still, and without
			// this the viewer would get no video at all until something moved.
			"-o", d.name, "-y", "-D", "-r", fmt.Sprint(fps),
			"-c", "h264_vaapi", "-d", "/dev/dri/renderD128",
			"-F", fmt.Sprintf("scale_vaapi=w=%d:h=%d:format=nv12", w, h),
			// kbps is the ceiling, as for gpu-screen-recorder below.
			"-p", fmt.Sprintf("b=%dk", kbps), "-p", fmt.Sprintf("maxrate=%dk", kbps),
			"-p", "rc_mode=VBR", "-p", "qmin=" + stillQP, "-p", "bf=0",
			"-p", fmt.Sprintf("g=%d", fps*keyframeSeconds), "-m", "h264", "-f", "pipe:1",
		}, nil // wf-recorder always leaves the pointer out
	}
	bin, err := exec.LookPath("gpu-screen-recorder")
	if err != nil {
		return "", nil, err
	}
	if d.name == "" {
		return "", nil, errors.New("display has no output name")
	}
	return bin, []string{
		"-w", d.name, "-s", fmt.Sprintf("%dx%d", w, h), "-f", fmt.Sprint(fps),
		"-c", "h264", "-k", "h264", "-bm", "cbr", "-q", fmt.Sprint(kbps),
		"-keyint", fmt.Sprint(keyframeSeconds),
		"-cursor", map[bool]string{true: "yes", false: "no"}[cursor], "-v", "no",
		"-ffmpeg-video-opts", "rc_mode=VBR;qmin=" + stillQP,
		"-ffmpeg-opts", "flush_packets=1", "-o", "/dev/stdout",
	}, nil
}

// audioCommand records what the default output is playing, through
// PipeWire's PulseAudio server.
func audioCommand() (string, []string, error) {
	bin, err := exec.LookPath("parec")
	return bin, []string{"-d", "@DEFAULT_MONITOR@", "--raw", "--format=s16le", "--rate=48000",
		"--channels=2", "--latency-msec=20"}, err
}

func testPatternEncoder(kbps int) []string {
	return []string{"-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency",
		"-pix_fmt", "yuv420p", "-b:v", fmt.Sprintf("%dk", kbps)}
}

func wakeDisplay() { dispatch(`hl.dsp.dpms({ action = "on" })`, "dpms on") }

var (
	awakeMu    sync.Mutex
	awakeOn    = true
	awakeCount int
	awakeCmd   *exec.Cmd
)

// keepAwake turns the "keep the display on" setting on or off. On Linux it
// applies only while someone is connected (see holdAwake), so an unattended
// desktop still blanks and locks itself.
func keepAwake(on bool) {
	awakeMu.Lock()
	awakeOn = on
	awakeMu.Unlock()
}

// holdAwake stops the screen from blanking and locking until the returned
// function is called, by holding a systemd idle inhibitor (hypridle honours
// these).
func holdAwake() func() {
	awakeMu.Lock()
	defer awakeMu.Unlock()
	awakeCount++
	if awakeCmd == nil && awakeOn {
		cmd := exec.Command("systemd-inhibit", "--what=idle", "--who=unafk host",
			"--why=Someone is viewing this screen remotely", "--mode=block", "sleep", "infinity")
		cmd.SysProcAttr = &syscall.SysProcAttr{Pdeathsig: syscall.SIGTERM}
		if cmd.Start() == nil {
			awakeCmd = cmd
		}
	}
	var once sync.Once
	return func() {
		once.Do(func() {
			awakeMu.Lock()
			defer awakeMu.Unlock()
			if awakeCount--; awakeCount == 0 && awakeCmd != nil {
				awakeCmd.Process.Kill()
				awakeCmd.Wait()
				awakeCmd = nil
			}
		})
	}
}

// localAPI is only used on macOS, where the command line tool is part of the
// app and can hang; here the tool is asked.
func localAPI(string) ([]byte, error) { return nil, errors.New("not used on Linux") }
