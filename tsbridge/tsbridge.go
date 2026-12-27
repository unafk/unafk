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
	"net"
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
	mu       sync.Mutex
	srv      *tsnet.Server
	nodeName string // the hostname Start was given
)

// For tests: another control server than Tailscale's, and where the
// backend's own log goes.
var (
	controlURL  string
	backendLogf = func(string, ...any) {} // backend chatter; flip to log.Printf to debug
)

// Asking for a login.
//
// A login is asked for once. Asking again is not harmless: it cancels the
// request in flight, makes a new node key and gets a new sign-in link, and
// the link the user is looking at, or has just approved, no longer signs
// this device in. And "NeedsLogin with no link" does not mean that nobody
// asked: Tailscale reports exactly that before the first link has arrived,
// and between an approved sign-in and the first network map. Nothing else in
// the status tells those apart (the node key is only saved, and HaveNodeKey
// only set, with the first network map), so the bridge keeps track itself.
const (
	loginIdle     = iota // nobody has asked: ask at the next poll
	loginAsked           // asked, no link yet
	loginLinked          // the link is there, waiting for the user
	loginFinished        // the link went away again: approved, the network map is on its way
)

// What a poll does about the login.
const (
	loginNothing = iota
	loginAsk     // ask for a login
	loginRecheck // have the control server asked again whether the link has been approved
)

const (
	// A request that brought no link in this long is taken for lost.
	askAgainAfter = time.Minute
	// The last way out, should an approved sign-in never bring a network map.
	finishAgainAfter = 5 * time.Minute
	// Time between two polls counts for this much at most, so the time the
	// app spent in the background (in the browser, signing in) is left out.
	// A longer gap means the app was away or the device slept.
	pollGap = 5 * time.Second
)

var (
	// loginMu makes one thing at a time of reading the state and acting on
	// it, so two polls cannot both ask, and of signing out.
	loginMu     sync.Mutex
	loginPhase  int
	loginWaited time.Duration // time seen pass in this phase
	loginPolled time.Time     // the last poll
	loginAsks   int           // logins asked for since Start, for tests
)

func setLoginPhase(phase int) {
	loginPhase = phase
	loginWaited = 0
}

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
		Dir:        dataDir,
		Hostname:   hostname,
		UserLogf:   log.Printf,
		Logf:       backendLogf,
		ControlURL: controlURL,
		SystemDial: controlDial,
	}
	if err := s.Start(); err != nil {
		return err
	}
	loginMu.Lock()
	setLoginPhase(loginIdle)
	loginAsks, loginPolled = 0, time.Time{}
	// tsnet asks for a login itself when it starts without one.
	if lc, err := s.LocalClient(); err == nil {
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		if st, err := lc.StatusWithoutPeers(ctx); err == nil && st.BackendState == ipn.NeedsLogin.String() {
			setLoginPhase(loginAsked)
		}
		cancel()
	}
	loginMu.Unlock()
	srv = s
	nodeName = hostname
	dataDirPath = dataDir
	return nil
}

// StatusJSON returns the current Status as JSON. It never fails: problems are
// reported in the Error field so the UI has one thing to render.
func StatusJSON() string {
	out, _ := json.Marshal(status())
	return string(out)
}

// loginStep follows one poll's answer and says what to do about the login.
// needsLogin and linked are Tailscale's state and whether it has a sign-in
// link. loginMu must be held.
func loginStep(needsLogin, linked bool, now time.Time) int {
	gap := now.Sub(loginPolled)
	if loginPolled.IsZero() || gap < 0 {
		gap = 0
	}
	loginPolled = now
	away := gap > pollGap
	gap = min(gap, pollGap)
	switch {
	case !needsLogin:
		// Signed in, or not known yet. The next NeedsLogin is a new one (the
		// key expired, the device was removed): ask then.
		setLoginPhase(loginIdle)
		return loginNothing
	case linked:
		if loginPhase != loginLinked {
			setLoginPhase(loginLinked)
			return loginNothing
		}
		if away {
			return loginRecheck
		}
		return loginNothing
	}
	switch loginPhase {
	case loginIdle:
		setLoginPhase(loginAsked)
		return loginAsk
	case loginLinked:
		setLoginPhase(loginFinished)
		return loginNothing
	}
	limit := askAgainAfter
	if loginPhase == loginFinished {
		limit = finishAgainAfter
	}
	loginWaited += gap
	if loginWaited < limit {
		return loginNothing
	}
	setLoginPhase(loginAsked)
	return loginAsk
}

// The connections to the control server.
//
// While the sign-in link is on show, Tailscale waits on one request for the
// approval, with no time limit. On Android it also turns TCP keep-alive off,
// so when that connection dies without a word, as it does when the device
// sleeps or the app is in the background for a while, nothing ever notices:
// the link has been approved and the app stays on it until it is restarted.
//
// So the bridge makes these connections itself, with keep-alive on, and
// closes them when the app comes back to a link that is still on show.
// Tailscale then makes the request again on a new connection; the link and
// the node key behind it stay as they are.
var (
	connMu       sync.Mutex
	controlConns = map[*controlConn]struct{}{}
)

type controlConn struct{ net.Conn }

func (c *controlConn) Close() error {
	connMu.Lock()
	delete(controlConns, c)
	connMu.Unlock()
	return c.Conn.Close()
}

// controlDial is tsnet's SystemDial: every connection that goes over the
// device's own network to the control server. Not DERP, not WireGuard.
func controlDial(ctx context.Context, network, addr string) (net.Conn, error) {
	d := net.Dialer{KeepAliveConfig: net.KeepAliveConfig{
		Enable:   true,
		Idle:     15 * time.Second,
		Interval: 5 * time.Second,
		Count:    3,
	}}
	conn, err := d.DialContext(ctx, network, addr)
	if err != nil {
		return nil, err
	}
	c := &controlConn{conn}
	connMu.Lock()
	controlConns[c] = struct{}{}
	connMu.Unlock()
	return c, nil
}

// dropControlConns closes the connections to the control server. Whatever
// waited on one fails and is tried again by Tailscale on a new one.
func dropControlConns() {
	connMu.Lock()
	conns := make([]*controlConn, 0, len(controlConns))
	for c := range controlConns {
		conns = append(conns, c)
	}
	connMu.Unlock()
	for _, c := range conns {
		c.Close()
	}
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
	loginMu.Lock()
	st, err := lc.Status(ctx)
	if err != nil {
		loginMu.Unlock()
		return Status{State: "NoState", Error: err.Error()}
	}
	res := Status{State: st.BackendState, AuthURL: st.AuthURL, Devices: []Device{}}
	// Round(0) takes the wall clock: the other one stands still while the
	// device sleeps, and a sleep is exactly the gap loginStep looks for.
	switch loginStep(st.BackendState == ipn.NeedsLogin.String(), st.AuthURL != "", time.Now().Round(0)) {
	case loginAsk:
		// Ask the control server for a login link; it shows up in a later poll.
		loginAsks++
		if err := lc.StartLoginInteractive(ctx); err != nil {
			res.Error = err.Error()
			setLoginPhase(loginIdle)
		}
	case loginRecheck:
		dropControlConns()
	}
	loginMu.Unlock()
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
	s, name := srv, nodeName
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
	// No poll asks for a login while this is under way; the first one after does.
	loginMu.Lock()
	defer loginMu.Unlock()
	err = lc.Logout(ctx)
	setLoginPhase(loginIdle)
	if err != nil {
		return err
	}
	// Signing out leaves Tailscale with new, empty settings. Give it the
	// ones tsnet set when it started, or the next sign-in would register
	// this device under the system's hostname.
	prefs, err := lc.GetPrefs(ctx)
	if err != nil {
		return err
	}
	prefs.Hostname = name
	prefs.ControlURL = controlURL
	prefs.WantRunning = true
	return lc.Start(ctx, ipn.Options{UpdatePrefs: prefs})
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
