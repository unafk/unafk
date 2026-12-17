// Package tsbridge embeds a Tailscale node inside the Android app, so the
// headset joins the user's tailnet without a system VPN. It is built into an
// .aar with gomobile; only simple types cross the Kotlin boundary, so status
// travels as JSON.
package tsbridge

import (
	"context"
	"encoding/json"
	"errors"
	"log"
	"os"
	"sort"
	"strings"
	"sync"
	"time"

	// Android denies apps the netlink socket Go uses to list interfaces and
	// has no /etc/resolv.conf; this feature supplies working fallbacks.
	_ "tailscale.com/feature/androidbin"
	"tailscale.com/ipn"
	"tailscale.com/tsnet"
)

var (
	mu  sync.Mutex
	srv *tsnet.Server
)

// Device is one machine on the tailnet, as shown in the device list.
type Device struct {
	Name   string `json:"name"`
	DNS    string `json:"dns"`
	IP     string `json:"ip"`
	OS     string `json:"os"`
	Online bool   `json:"online"`
	// Path is "direct", "relay" or "" (no traffic yet, so not known).
	Path  string `json:"path"`
	Relay string `json:"relay"`
	// SSH is true when Tailscale SSH is on there (the peer publishes SSH
	// host keys).
	SSH bool `json:"ssh"`
}

// Status is the snapshot the UI polls.
type Status struct {
	// State is Tailscale's backend state: NoState, NeedsLogin,
	// NeedsMachineAuth, Starting, Running, Stopped.
	State   string   `json:"state"`
	AuthURL string   `json:"authUrl"`
	Self    *Device  `json:"self,omitempty"`
	Tailnet string   `json:"tailnet"`
	Devices []Device `json:"devices"`
	Error   string   `json:"error,omitempty"`
}

// Start brings the embedded node up. dataDir must be app-private storage; it
// holds the node key, so the login survives restarts. Safe to call twice.
func Start(dataDir, hostname string) error {
	mu.Lock()
	defer mu.Unlock()
	if srv != nil {
		return nil
	}
	// Android gives apps no HOME; Tailscale's path helpers expect one.
	os.Setenv("HOME", dataDir)
	os.Setenv("TMPDIR", dataDir)
	if err := os.MkdirAll(dataDir, 0o700); err != nil {
		return err
	}
	s := &tsnet.Server{
		Dir:      dataDir,
		Hostname: hostname,
		UserLogf: log.Printf,
		Logf:     func(string, ...any) {}, // backend chatter; flip to log.Printf to debug
	}
	if err := s.Start(); err != nil {
		return err
	}
	srv = s
	dataDirPath = dataDir
	return nil
}

// StatusJSON returns the current Status as JSON. It never fails: problems are
// reported in the Error field so the UI has one thing to render.
func StatusJSON() string {
	out, _ := json.Marshal(status())
	return string(out)
}

func status() Status {
	mu.Lock()
	s := srv
	mu.Unlock()
	if s == nil {
		return Status{State: "NoState", Error: "not started"}
	}
	lc, err := s.LocalClient()
	if err != nil {
		return Status{State: "NoState", Error: err.Error()}
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	st, err := lc.Status(ctx)
	if err != nil {
		return Status{State: "NoState", Error: err.Error()}
	}
	res := Status{State: st.BackendState, AuthURL: st.AuthURL, Devices: []Device{}}
	if st.BackendState == ipn.NeedsLogin.String() && st.AuthURL == "" {
		// Ask the control server for a login link; it shows up in a later poll.
		if err := lc.StartLoginInteractive(ctx); err != nil {
			res.Error = err.Error()
		}
	}
	if st.CurrentTailnet != nil {
		res.Tailnet = st.CurrentTailnet.Name
	}
	if st.Self != nil {
		d := Device{Name: st.Self.HostName, DNS: trimDot(st.Self.DNSName), OS: st.Self.OS, Online: st.Self.Online}
		if len(st.Self.TailscaleIPs) > 0 {
			d.IP = st.Self.TailscaleIPs[0].String()
		}
		res.Self = &d
	}
	for _, p := range st.Peer {
		d := Device{Name: p.HostName, DNS: trimDot(p.DNSName), OS: p.OS, Online: p.Online, Relay: p.Relay, SSH: len(p.SSH_HostKeys) > 0}
		if len(p.TailscaleIPs) > 0 {
			d.IP = p.TailscaleIPs[0].String()
		}
		switch {
		case p.CurAddr != "":
			d.Path = "direct"
		case p.Active:
			d.Path = "relay"
		}
		res.Devices = append(res.Devices, d)
	}
	sort.Slice(res.Devices, func(i, j int) bool {
		a, b := res.Devices[i], res.Devices[j]
		if a.Online != b.Online {
			return a.Online
		}
		return strings.ToLower(a.Name) < strings.ToLower(b.Name)
	})
	return res
}

// Logout signs this device out of the tailnet; the next status poll will ask
// for a fresh login.
func Logout() error {
	mu.Lock()
	s := srv
	mu.Unlock()
	if s == nil {
		return errors.New("not started")
	}
	lc, err := s.LocalClient()
	if err != nil {
		return err
	}
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	return lc.Logout(ctx)
}

// Stop shuts the node down. The login is kept on disk.
func Stop() {
	mu.Lock()
	defer mu.Unlock()
	if srv != nil {
		closeAllTunnels()
		closeAllSSH()
		srv.Close()
		srv = nil
	}
}

func trimDot(s string) string { return strings.TrimSuffix(s, ".") }
