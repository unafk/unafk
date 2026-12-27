package tsbridge

// Signing in, against a control server that runs inside the test. Nothing
// here talks to Tailscale's own servers.
//
// What these tests hold the bridge to:
//   - A login is asked for once. The bridge used to ask at every poll that
//     found "NeedsLogin, no link", which Tailscale also reports between an
//     approved sign-in and the first network map; asking then starts a
//     second login with a new node key and a new link
//     (TestOldPollingStartsSecondLogin).
//   - An approval is found even when the connection on which Tailscale
//     waits for it has died without a word, as it does when the device
//     sleeps (TestApprovalOverDeadConnection).
//
// BRIDGE_DEBUG=1 prints the backend's log.

import (
	"context"
	"crypto/tls"
	"encoding/json"
	"fmt"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"tailscale.com/derp/derpserver"
	"tailscale.com/ipn"
	"tailscale.com/net/netns"
	"tailscale.com/net/stun/stuntest"
	"tailscale.com/tailcfg"
	"tailscale.com/tstest/integration/testcontrol"
	"tailscale.com/types/key"
	"tailscale.com/types/logger"
	"tailscale.com/types/nettype"
)

// rig is a control server, the way to it, and what the node's backend logged.
type rig struct {
	t       *testing.T
	control *testcontrol.Server
	way     *way
	dir     string

	// While held is set, the control server answers no map request, which
	// keeps a node that has just signed in waiting for its first network map.
	held atomic.Bool

	mu       sync.Mutex
	asked    int       // "StartLoginInteractiveAs" lines: logins asked for, by tsnet or the bridge
	keys     int       // "Generating a new nodekey" lines
	approved time.Time // the node took the approval
	mapped   time.Time // and left NeedsLogin, with its first network map
}

func newRig(t *testing.T) *rig {
	t.Helper()
	r := &rig{t: t, dir: t.TempDir()}
	netns.SetEnabled(false)
	t.Cleanup(func() { netns.SetEnabled(true) })
	// Start sets these for Android; put them back afterwards.
	t.Setenv("HOME", r.dir)
	t.Setenv("TMPDIR", r.dir)
	// Should a node ever turn to another control server than the rig's, it
	// gets nowhere. poll and oldPoll also stop the test on a foreign link.
	t.Setenv("HTTPS_PROXY", "http://127.0.0.1:9")
	t.Setenv("HTTP_PROXY", "http://127.0.0.1:9")
	t.Setenv("NO_PROXY", "127.0.0.1,localhost")

	r.control = &testcontrol.Server{
		DERPMap:     runDERP(t),
		RequireAuth: true,
		Logf:        logger.Discard,
		HoldMapRequest: func(*tailcfg.MapRequest) func() {
			for r.held.Load() {
				time.Sleep(5 * time.Millisecond)
			}
			return nil
		},
	}
	r.control.HTTPTestServer = httptest.NewServer(r.control)
	t.Cleanup(r.control.HTTPTestServer.Close)
	r.way = newWay(t, r.control.HTTPTestServer.Listener.Addr().String())
	controlURL = "http://" + r.way.ln.Addr().String()

	backendLogf = func(format string, a ...any) {
		line := fmt.Sprintf(format, a...)
		if os.Getenv("BRIDGE_DEBUG") != "" {
			fmt.Fprintf(os.Stderr, "%s %s\n", time.Now().Format("05.000"), line)
		}
		r.mu.Lock()
		if strings.Contains(line, "StartLoginInteractiveAs") {
			r.asked++
		}
		if strings.Contains(line, "Generating a new nodekey") {
			r.keys++
		}
		if strings.Contains(line, "authRoutine-success") {
			r.approved = time.Now()
		}
		if strings.Contains(line, "Switching ipn state NeedsLogin -> ") {
			r.mapped = time.Now()
		}
		r.mu.Unlock()
	}
	t.Cleanup(func() {
		r.held.Store(false)
		r.way.cut()
		Stop()
		controlURL = ""
		backendLogf = func(string, ...any) {}
	})
	return r
}

// runDERP runs a relay and a STUN server on loopback and returns the map
// that names them. A node needs a relay to count as Running. (This is
// tstest/integration's RunDERPAndSTUN; importing that package would add
// some forty modules to go.mod.)
func runDERP(t *testing.T) *tailcfg.DERPMap {
	t.Helper()
	d := derpserver.New(key.NewNode(), logger.Discard)
	srv := httptest.NewUnstartedServer(derpserver.Handler(d))
	srv.Config.ErrorLog = logger.StdLogger(logger.Discard)
	srv.Config.TLSNextProto = make(map[string]func(*http.Server, *tls.Conn, http.Handler))
	srv.StartTLS()
	stunAddr, stunCleanup := stuntest.ServeWithPacketListener(t, nettype.Std{})
	t.Cleanup(func() {
		srv.CloseClientConnections()
		srv.Close()
		d.Close()
		stunCleanup()
	})
	return &tailcfg.DERPMap{Regions: map[tailcfg.DERPRegionID]*tailcfg.DERPRegion{
		1: {RegionID: 1, RegionCode: "test", Nodes: []*tailcfg.DERPNode{{
			Name:             "t1",
			RegionID:         1,
			HostName:         "127.0.0.1",
			IPv4:             "127.0.0.1",
			IPv6:             "none",
			STUNPort:         stunAddr.Port,
			DERPPort:         srv.Listener.Addr().(*net.TCPAddr).Port,
			InsecureForTests: true,
			STUNTestIP:       "127.0.0.1",
		}}},
	}}
}

func (r *rig) start() {
	r.t.Helper()
	if err := Start(r.dir, "bridge-test"); err != nil {
		r.t.Fatal(err)
	}
}

func (r *rig) counts() (asked, keys int) {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.asked, r.keys
}

func (r *rig) resetCounts() {
	r.mu.Lock()
	r.asked, r.keys = 0, 0
	r.mu.Unlock()
}

// way is the node's way to the control server: a relay on loopback that can
// be shut, cut, or made to go silent like a connection through a network
// that has gone away.
type way struct {
	ln   net.Listener
	to   string
	shut atomic.Bool // take no connections

	mu    sync.Mutex
	conns map[net.Conn]*atomic.Bool // each with whether it has gone silent
}

func newWay(t *testing.T, to string) *way {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	w := &way{ln: ln, to: to, conns: map[net.Conn]*atomic.Bool{}}
	t.Cleanup(func() { ln.Close(); w.cut() })
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			if w.shut.Load() {
				c.Close()
				continue
			}
			d, err := net.Dial("tcp", to)
			if err != nil {
				c.Close()
				continue
			}
			silent := new(atomic.Bool)
			w.mu.Lock()
			w.conns[c], w.conns[d] = silent, silent
			w.mu.Unlock()
			go w.carry(c, d, silent)
			go w.carry(d, c, silent)
		}
	}()
	return w
}

func (w *way) carry(from, to net.Conn, silent *atomic.Bool) {
	buf := make([]byte, 32<<10)
	for {
		n, err := from.Read(buf)
		if silent.Load() {
			// Swallow it, and keep both ends open: neither side hears anything again.
			if err != nil {
				return
			}
			continue
		}
		if n > 0 {
			to.Write(buf[:n])
		}
		if err != nil {
			to.Close()
			return
		}
	}
}

// silence makes every connection there is now go silent, without closing
// it. New connections work.
func (w *way) silence() {
	w.mu.Lock()
	defer w.mu.Unlock()
	for _, silent := range w.conns {
		silent.Store(true)
	}
}

// cut closes every connection.
func (w *way) cut() {
	w.mu.Lock()
	defer w.mu.Unlock()
	for c := range w.conns {
		c.Close()
	}
	w.conns = map[net.Conn]*atomic.Bool{}
}

// poll is what the app does: one StatusJSON.
func poll(t *testing.T) Status {
	t.Helper()
	var st Status
	if err := json.Unmarshal([]byte(StatusJSON()), &st); err != nil {
		t.Fatal(err)
	}
	ours(t, st.AuthURL)
	return st
}

// ours stops everything if a link is not the rig's control server's.
func ours(t *testing.T, link string) {
	t.Helper()
	if link != "" && !strings.HasPrefix(link, "http://127.0.0.1:") {
		Stop()
		t.Fatalf("a sign-in link from another control server than the test's")
	}
}

// oldPoll is the bridge's status() as it was: ask for a login whenever the
// node needs one and has no link.
func oldPoll(t *testing.T) Status {
	t.Helper()
	lc, err := srv.LocalClient()
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	st, err := lc.Status(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if st.BackendState == ipn.NeedsLogin.String() && st.AuthURL == "" {
		if err := lc.StartLoginInteractive(ctx); err != nil {
			t.Fatal(err)
		}
	}
	ours(t, st.AuthURL)
	return Status{State: st.BackendState, AuthURL: st.AuthURL}
}

// look reads the state without asking for anything.
func look(t *testing.T) (state, authURL string) {
	t.Helper()
	lc, err := srv.LocalClient()
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	st, err := lc.StatusWithoutPeers(ctx)
	if err != nil {
		t.Fatal(err)
	}
	return st.BackendState, st.AuthURL
}

// until polls every few milliseconds until ok says so.
func until(t *testing.T, what string, poll func(*testing.T) Status, ok func(Status) bool) Status {
	t.Helper()
	deadline := time.Now().Add(30 * time.Second)
	for {
		st := poll(t)
		if ok(st) {
			return st
		}
		if time.Now().After(deadline) {
			t.Fatalf("waiting for %s: still state=%s link=%q error=%q", what, st.State, st.AuthURL, st.Error)
		}
		time.Sleep(10 * time.Millisecond)
	}
}

func linked(st Status) bool  { return st.State == "NeedsLogin" && st.AuthURL != "" }
func running(st Status) bool { return st.State == "Running" }

// untilApproved waits, without asking for anything, until the node has
// taken the approval of the link it had: it still needs a login, and the
// link is gone. Call it with the network map held back.
func untilApproved(t *testing.T) {
	t.Helper()
	deadline := time.Now().Add(30 * time.Second)
	for {
		state, url := look(t)
		if state == "NeedsLogin" && url == "" {
			return
		}
		if time.Now().After(deadline) {
			t.Fatalf("the approval did not arrive: state=%s link=%q", state, url)
		}
		time.Sleep(2 * time.Millisecond)
	}
}

// away makes the next poll look like the first after time in the background.
func away() {
	loginMu.Lock()
	loginPolled = loginPolled.Add(-time.Minute)
	loginMu.Unlock()
}

// The old polling, in the time between an approval and the first network
// map: a second login, with a new node key and a new link.
func TestOldPollingStartsSecondLogin(t *testing.T) {
	r := newRig(t)
	r.start()
	first := until(t, "the first link", oldPoll, linked).AuthURL
	// Keep the node waiting for its first network map, as a slow network would.
	r.held.Store(true)
	if !r.control.CompleteAuth(first) {
		t.Fatal("the control server does not know the link")
	}
	untilApproved(t)
	second := until(t, "the second link", oldPoll, linked).AuthURL
	if second == first {
		t.Fatalf("the first link again")
	}
	asked, keys := r.counts()
	t.Logf("old polling: %d logins asked for, %d node keys made, a second link after the approval", asked, keys)
	if keys < 2 {
		t.Errorf("%d node keys made, want at least 2", keys)
	}
	// With this control server the node gets out of it: the first key still
	// works for the map request, so it is Running once the map comes, with
	// the second login left hanging. Whether Tailscale's own server keeps
	// the first key alive too is not known here.
	r.held.Store(false)
	st := until(t, "Running or the link staying", oldPoll, func(st Status) bool { return running(st) })
	t.Logf("old polling, once the network map came: %s", st.State)
}

// How long the node says "NeedsLogin, no link" after an approval when
// nothing is slow. Any poll in that time used to start a second login.
func TestWindowAfterApproval(t *testing.T) {
	r := newRig(t)
	r.start()
	st := until(t, "the link", poll, linked)
	r.control.CompleteAuth(st.AuthURL)
	until(t, "Running", poll, running)
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.approved.IsZero() || r.mapped.IsZero() {
		t.Fatalf("the backend's log has changed: approval at %v, first network map at %v", r.approved, r.mapped)
	}
	t.Logf("on loopback the node said NeedsLogin without a link for %v after the approval", r.mapped.Sub(r.approved).Round(100*time.Microsecond))
}

func TestSignIn(t *testing.T) {
	r := newRig(t)
	r.start()
	first := until(t, "the link", poll, linked).AuthURL

	r.held.Store(true)
	r.control.CompleteAuth(first)
	untilApproved(t)
	// Polls between the approval and the network map, some of them at once.
	var wg sync.WaitGroup
	for i := 0; i < 4; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for j := 0; j < 50; j++ {
				StatusJSON()
				time.Sleep(2 * time.Millisecond)
			}
		}()
	}
	wg.Wait()
	if st := poll(t); st.State != "NeedsLogin" || st.AuthURL != "" {
		t.Fatalf("state=%s link=%q while the network map is held back, want NeedsLogin and no link", st.State, st.AuthURL)
	}
	r.held.Store(false)
	until(t, "Running", poll, running)

	if asked, keys := r.counts(); asked != 1 || keys != 1 {
		t.Errorf("%d logins asked for and %d node keys made, want 1 and 1", asked, keys)
	}
	if loginAsks != 0 {
		t.Errorf("the bridge asked for %d logins, want 0: tsnet asks when it starts", loginAsks)
	}

	t.Run("restart", func(t *testing.T) {
		Stop()
		r.resetCounts()
		r.start()
		st := until(t, "Running", poll, func(st Status) bool {
			if st.State == "NeedsLogin" {
				t.Fatalf("a signed-in node came up as NeedsLogin (link=%q)", st.AuthURL)
			}
			return running(st)
		})
		if st.Self == nil || st.Self.IP == "" {
			t.Errorf("no address after the restart")
		}
		if asked, _ := r.counts(); asked != 0 {
			t.Errorf("%d logins asked for after a restart, want 0", asked)
		}
	})

	t.Run("logout", func(t *testing.T) {
		r.resetCounts()
		if err := Logout(); err != nil {
			t.Fatal(err)
		}
		st := until(t, "a new link", poll, linked)
		if st.AuthURL == first {
			t.Fatalf("the old link again")
		}
		// It is asked for once, however long the link is on show.
		for i := 0; i < 20; i++ {
			poll(t)
		}
		r.control.CompleteAuth(st.AuthURL)
		st = until(t, "Running", poll, running)
		if asked, _ := r.counts(); asked != 1 {
			t.Errorf("%d logins asked for after signing out, want 1", asked)
		}
		if st.Self == nil || st.Self.Name != "bridge-test" {
			t.Errorf("signed in again as %+v, want the name given to Start", st.Self)
		}
	})

	t.Run("expired key", func(t *testing.T) {
		r.resetCounts()
		expire := func(at time.Time) {
			for _, n := range r.control.AllNodes() {
				n = n.Clone()
				n.KeyExpiry = at
				r.control.UpdateNode(n)
			}
		}
		expire(time.Now().Add(-time.Hour))
		// Nothing sends a link by itself here: the bridge has to ask, once.
		st := until(t, "a link after the key expired", poll, linked)
		for i := 0; i < 20; i++ {
			poll(t)
		}
		expire(time.Time{}) // this control server gives the new key the old one's expiry
		r.control.CompleteAuth(st.AuthURL)
		until(t, "Running", poll, running)
		if asked, _ := r.counts(); asked != 1 {
			t.Errorf("%d logins asked for after the key expired, want 1", asked)
		}
	})
}

// A new install with no network, which then comes.
func TestControlUnreachableAtStart(t *testing.T) {
	r := newRig(t)
	r.way.shut.Store(true)
	r.start()

	end := time.Now().Add(2 * time.Second)
	for time.Now().Before(end) {
		if st := poll(t); st.State == "Running" || st.AuthURL != "" {
			t.Fatalf("state=%s link=%q with no control server", st.State, st.AuthURL)
		}
		time.Sleep(20 * time.Millisecond)
	}
	if asked, _ := r.counts(); asked != 1 {
		t.Errorf("%d logins asked for while unreachable, want 1", asked)
	}

	r.way.shut.Store(false)
	st := until(t, "the link once the control server is there", poll, linked)
	r.control.CompleteAuth(st.AuthURL)
	until(t, "Running", poll, running)
	if asked, _ := r.counts(); asked != 1 {
		t.Errorf("%d logins asked for, want 1", asked)
	}
}

// The connection to the control server is closed while the link is on show.
// Tailscale notices that by itself and the same link still works.
func TestLinkSurvivesClosedConnection(t *testing.T) {
	r := newRig(t)
	r.start()
	first := until(t, "the link", poll, linked).AuthURL
	for i := 0; i < 3; i++ {
		r.way.cut()
		time.Sleep(300 * time.Millisecond)
		if st := poll(t); !linked(st) || st.AuthURL != first {
			t.Fatalf("state=%s link=%q after the connection broke, want the first link", st.State, st.AuthURL)
		}
	}
	r.control.CompleteAuth(first)
	until(t, "Running", poll, running)
	if asked, keys := r.counts(); asked != 1 || keys != 1 {
		t.Errorf("%d logins asked for and %d node keys made, want 1 and 1", asked, keys)
	}
}

// deadAndApproved brings a new install to where a device is that slept
// while its link was on show: the connection on which Tailscale waits for
// the approval has gone silent, and the link has been approved meanwhile.
func (r *rig) deadAndApproved() (link string) {
	t := r.t
	t.Helper()
	r.start()
	link = until(t, "the link", poll, linked).AuthURL
	time.Sleep(200 * time.Millisecond) // let the request that waits for the approval go out
	r.way.silence()
	if !r.control.CompleteAuth(link) {
		t.Fatal("the control server does not know the link")
	}
	return link
}

// The approval is not seen over a connection that died without a word, and
// Tailscale does not try another by itself. (Here the connection stays
// silent for good, as it does on Android, where Tailscale has TCP keep-alive
// off; the bridge turns it on, which this test cannot show.) When the app
// comes back the bridge closes the connection, and that finds the approval.
func TestApprovalOverDeadConnection(t *testing.T) {
	r := newRig(t)
	link := r.deadAndApproved()
	end := time.Now().Add(4 * time.Second)
	for time.Now().Before(end) {
		// Looking only: this is Tailscale by itself, as the app was.
		if state, url := look(t); state != "NeedsLogin" || url != link {
			t.Fatalf("state=%s link=%q: the approval got through a dead connection?", state, url)
		}
		time.Sleep(50 * time.Millisecond)
	}
	t.Logf("approved, and still on the link 4 s later")

	away()
	until(t, "Running after asking again", poll, running)
	if asked, keys := r.counts(); asked != 1 || keys != 1 {
		t.Errorf("%d logins asked for and %d node keys made, want 1 and 1", asked, keys)
	}
}

// The same, and the app is restarted instead. The approved key was only in
// memory (Tailscale saves it with the first network map), so this control
// server wants a new sign-in; one approval of the new link does it.
func TestRestartAfterDeadConnection(t *testing.T) {
	r := newRig(t)
	link := r.deadAndApproved()
	Stop()
	r.resetCounts()
	r.start()
	st := until(t, "Running or a link", poll, func(st Status) bool { return running(st) || linked(st) })
	t.Logf("after the restart: %s", st.State)
	if linked(st) {
		if st.AuthURL == link {
			t.Errorf("the old link after the restart")
		}
		r.control.CompleteAuth(st.AuthURL)
		until(t, "Running", poll, running)
	}
	if asked, _ := r.counts(); asked > 1 {
		t.Errorf("%d logins asked for, want at most 1", asked)
	}
}

// Asking again about a link that has not been approved changes nothing.
func TestRecheckKeepsLink(t *testing.T) {
	r := newRig(t)
	r.start()
	link := until(t, "the link", poll, linked).AuthURL
	for i := 0; i < 5; i++ {
		away()
		if st := poll(t); !linked(st) || st.AuthURL != link {
			t.Fatalf("state=%s link=%q after asking again, want the same link", st.State, st.AuthURL)
		}
		time.Sleep(100 * time.Millisecond)
	}
	r.control.CompleteAuth(link)
	until(t, "Running", poll, running)
	if asked, keys := r.counts(); asked != 1 || keys != 1 {
		t.Errorf("%d logins asked for and %d node keys made, want 1 and 1", asked, keys)
	}
}

// The rules, with a clock of their own.
func TestLoginStep(t *testing.T) {
	now := time.Unix(1000, 0)
	reset := func(phase int) {
		setLoginPhase(phase)
		loginPolled = time.Time{}
	}
	// step polls after d and returns what would be done.
	step := func(d time.Duration, needsLogin, linked bool) int {
		now = now.Add(d)
		return loginStep(needsLogin, linked, now)
	}
	// steps polls n times and returns how many of each were done.
	steps := func(n int, d time.Duration, needsLogin, linked bool) (asks, rechecks int) {
		for i := 0; i < n; i++ {
			switch step(d, needsLogin, linked) {
			case loginAsk:
				asks++
			case loginRecheck:
				rechecks++
			}
		}
		return
	}
	const poll = 1500 * time.Millisecond
	loginMu.Lock()
	defer loginMu.Unlock()
	defer reset(loginIdle)

	// Nobody asked (signed out, key expired): ask at once, and once.
	reset(loginIdle)
	if step(poll, true, false) != loginAsk {
		t.Fatal("did not ask when nobody had")
	}
	if asks, _ := steps(30, poll, true, false); asks != 0 {
		t.Fatalf("asked again within 45 s")
	}
	// A request that brings no link is asked again after a minute.
	if asks, _ := steps(20, poll, true, false); asks != 1 {
		t.Fatalf("asked %d times for a link that did not come, want once more after a minute", asks)
	}

	// The link is on show: never ask.
	reset(loginAsked)
	if asks, rechecks := steps(400, poll, true, true); asks != 0 || rechecks != 0 {
		t.Fatalf("with the link on show for ten minutes: asked %d times and looked again %d times, want 0 and 0", asks, rechecks)
	}
	// Look again when the app comes back, once.
	if step(10*time.Minute, true, true) != loginRecheck {
		t.Fatal("did not look again on coming back")
	}
	if _, rechecks := steps(10, poll, true, true); rechecks != 0 {
		t.Fatal("kept looking again after coming back")
	}

	// The link came and went: approved. No asking for five minutes of polls.
	if asks, rechecks := steps(190, poll, true, false); asks != 0 || rechecks != 0 {
		t.Fatalf("asked %d times, looked again %d times within 285 s of an approval", asks, rechecks)
	}
	if asks, _ := steps(20, poll, true, false); asks != 1 {
		t.Fatal("the last way out never came")
	}

	// Time in the background does not count: an hour in the browser, then back.
	reset(loginAsked)
	step(poll, true, true)
	if asks, _ := steps(3, time.Hour, true, false); asks != 0 {
		t.Fatal("asked on coming back from the background after an approval")
	}

	// Leaving NeedsLogin arms it again.
	step(poll, false, false)
	if step(poll, true, false) != loginAsk {
		t.Fatal("did not ask on a new NeedsLogin")
	}
}
