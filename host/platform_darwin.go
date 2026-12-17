package main

import (
	"fmt"
	"log"
	"os"
	"os/exec"
	"path/filepath"
	"sync"
)

var tailscaleCLIs = []string{
	"/Applications/Tailscale.app/Contents/MacOS/Tailscale",
	"/opt/homebrew/bin/tailscale",
	"/usr/local/bin/tailscale",
}

var ffmpegPaths = []string{"/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg"}

func setup() {}

func supportDir() string {
	home, _ := os.UserHomeDir()
	return filepath.Join(home, "Library", "Application Support", "unafk")
}

func logPath() string {
	home, err := os.UserHomeDir()
	if err != nil {
		return ""
	}
	return filepath.Join(home, "Library", "Logs", "unafk-host.log")
}

func settingsPath() string { return filepath.Join(supportDir(), "host.json") }

// appPath is where scripts/publish-app.sh puts the headset app so that
// headsets can update themselves from this host instead of over a USB cable.
func appPath() string { return filepath.Join(supportDir(), "unafk-quest.apk") }

func helper() (string, error) {
	exe, err := os.Executable()
	if err != nil {
		return "", err
	}
	return filepath.Join(filepath.Dir(exe), "unafk-capture"), nil
}

// noScreenAccess is what a viewer is told when canSeeScreen is false.
const noScreenAccess = "Screen Recording is off for unafk-host. Allow it on the Mac in System Settings → Privacy & Security → Screen Recording."

// videoCommand runs the unafk-capture helper next to this binary
// (ScreenCaptureKit + VideoToolbox).
func videoCommand(w, h, fps, kbps int, d display, cursor bool) (string, []string, error) {
	bin, err := helper()
	c := "cursor"
	if !cursor {
		c = "nocursor"
	}
	return bin, []string{fmt.Sprint(w), fmt.Sprint(h), fmt.Sprint(fps), fmt.Sprint(kbps), fmt.Sprint(d.ID), c}, err
}

func audioCommand() (string, []string, error) {
	bin, err := helper()
	return bin, []string{"audio"}, err
}

func testPatternEncoder(kbps int) []string {
	return []string{"-c:v", "h264_videotoolbox", "-realtime", "1", "-b:v", fmt.Sprintf("%dk", kbps)}
}

func wakeDisplay() { exec.Command("/usr/bin/caffeinate", "-u", "-t", "2").Start() }

// holdAwake does nothing on macOS: keepAwake covers the whole time the host
// runs.
func holdAwake() func() { return func() {} }

var (
	awakeMu sync.Mutex
	awake   *exec.Cmd
)

// keepAwake holds the display awake for as long as the host runs, or lets it
// sleep again. A sleeping display captures as black, and once it sleeps macOS
// locks the screen, which would leave a remote viewer at the login window.
func keepAwake(on bool) {
	awakeMu.Lock()
	defer awakeMu.Unlock()
	if awake != nil {
		awake.Process.Kill()
		go awake.Wait()
		awake = nil
	}
	if on {
		awake = exec.Command("/usr/bin/caffeinate", "-d", "-i", "-w", fmt.Sprint(os.Getpid()))
		if err := awake.Start(); err != nil {
			log.Printf("caffeinate: %v", err)
			awake = nil
		}
	}
}
