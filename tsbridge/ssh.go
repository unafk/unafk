package tsbridge

import (
	"bufio"
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"encoding/pem"
	"errors"
	"net"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"time"

	"golang.org/x/crypto/ssh"
	"golang.org/x/crypto/ssh/knownhosts"
)

// SSH terminals to tailnet machines, dialled through the embedded node.
// Kotlin starts a session with SSHConnect, polls SSHState, and pumps
// SSHRead/SSHWrite on its own threads. Private keys and passwords only live
// in memory for the length of a connection; nothing here logs them.

const (
	sshKeepalive   = 30 * time.Second
	sshDialTimeout = 20 * time.Second
	// Tailscale SSH in "check" mode holds the sign-in until the user has
	// approved it in a browser, so the handshake may take minutes.
	sshHandshakeTimeout = 10 * time.Minute
	// Output waiting for SSHRead beyond this makes the reader wait, so a
	// stalled app cannot make the buffer grow without end.
	sshMaxBuffered = 1 << 20
)

var (
	dataDirPath string // set by Start; holds known_hosts

	sshMu       sync.Mutex
	sshNextID   int64
	sshSessions = map[int64]*sshSession{}

	knownHostsMu sync.Mutex
)

var errNotStarted = errors.New("not started")

// sshDial opens the TCP connection for a session through the embedded node.
// A variable so a quick local check can dial without Tailscale.
var sshDial = func(ctx context.Context, addr string) (net.Conn, error) {
	mu.Lock()
	s := srv
	mu.Unlock()
	if s == nil {
		return nil, errNotStarted
	}
	return s.Dial(ctx, "tcp", addr)
}

type sshSession struct {
	mu     sync.Mutex
	cond   *sync.Cond
	state  string
	buf    []byte
	ended  bool // no more output will come
	cols   int
	rows   int
	conn   net.Conn
	client *ssh.Client
	sess   *ssh.Session
	stdin  interface{ Write([]byte) (int, error) }
	done   chan struct{}
}

func newSSHSession(cols, rows int) *sshSession {
	s := &sshSession{state: "connecting", cols: cols, rows: rows, done: make(chan struct{})}
	s.cond = sync.NewCond(&s.mu)
	return s
}

// Write adds output for SSHRead. It is the session's stdout and stderr.
func (s *sshSession) Write(p []byte) (int, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	for len(s.buf) > sshMaxBuffered && !s.ended {
		s.cond.Wait()
	}
	if s.ended {
		return 0, errors.New("session closed")
	}
	s.buf = append(s.buf, p...)
	s.cond.Broadcast()
	return len(p), nil
}

// setState records a state unless the session already reached a final one.
func (s *sshSession) setState(st string) {
	s.mu.Lock()
	if s.state == "connecting" || s.state == "open" {
		s.state = st
	}
	s.mu.Unlock()
}

// finish ends the session: final state, no more output, connection closed.
func (s *sshSession) finish(st string) {
	s.mu.Lock()
	if s.state == "connecting" || s.state == "open" {
		s.state = st
	}
	wasEnded := s.ended
	s.ended = true
	s.cond.Broadcast()
	client, conn := s.client, s.conn
	s.mu.Unlock()
	if !wasEnded {
		close(s.done)
	}
	if client != nil {
		client.Close()
	}
	if conn != nil {
		conn.Close()
	}
}

func getSSH(id int64) *sshSession {
	sshMu.Lock()
	defer sshMu.Unlock()
	return sshSessions[id]
}

// Probe reports whether a TCP port on a tailnet address accepts a connection
// within timeoutMs, dialled through the embedded node. Closes at once.
func Probe(ip string, port int, timeoutMs int) bool {
	mu.Lock()
	s := srv
	mu.Unlock()
	if s == nil {
		return false
	}
	ctx, cancel := context.WithTimeout(context.Background(), time.Duration(timeoutMs)*time.Millisecond)
	defer cancel()
	c, err := s.Dial(ctx, "tcp", net.JoinHostPort(ip, strconv.Itoa(port)))
	if err != nil {
		return false
	}
	c.Close()
	return true
}

// NewSSHKey makes an ed25519 key and returns the private key in OpenSSH PEM
// form. Nothing is written to disk.
func NewSSHKey() ([]byte, error) {
	_, priv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		return nil, err
	}
	block, err := ssh.MarshalPrivateKey(priv, "")
	if err != nil {
		return nil, err
	}
	return pem.EncodeToMemory(block), nil
}

// SSHPublicKey returns the authorized_keys line for a private key, with comment.
func SSHPublicKey(privateKey []byte, comment string) (string, error) {
	signer, err := ssh.ParsePrivateKey(privateKey)
	if err != nil {
		return "", errors.New("the key could not be read")
	}
	line := strings.TrimSpace(string(ssh.MarshalAuthorizedKey(signer.PublicKey())))
	if comment = strings.TrimSpace(comment); comment != "" {
		line += " " + comment
	}
	return line, nil
}

// SSHConnect starts connecting in the background and returns a session id at
// once. Auth is tried in order: "none" (Tailscale SSH), the key if not empty,
// the password if not empty. Host keys: for a peer with Tailscale SSH, checked
// against the keys Tailscale publishes; otherwise trust on first use, stored
// in <dataDir>/known_hosts; a changed key is refused.
func SSHConnect(ip string, port int, user string, privateKey []byte, password string, cols int, rows int) int64 {
	ss := newSSHSession(cols, rows)
	sshMu.Lock()
	sshNextID++
	id := sshNextID
	sshSessions[id] = ss
	sshMu.Unlock()
	// Copy the key: the caller may wipe its array once this returns.
	key := append([]byte(nil), privateKey...)
	go ss.run(ip, port, user, key, password)
	return id
}

func (ss *sshSession) run(ip string, port int, user string, key []byte, password string) {
	defer func() {
		for i := range key {
			key[i] = 0
		}
	}()
	addr := net.JoinHostPort(ip, strconv.Itoa(port))

	hostKeyCB, err := hostKeyCallback(ip, port)
	if err != nil {
		ss.finish("failed " + err.Error())
		return
	}
	var changedFP, hostKeyErr string
	checkHostKey := func(hostname string, remote net.Addr, k ssh.PublicKey) error {
		err := hostKeyCB(hostname, remote, k)
		if err == nil {
			return nil
		}
		var ch *hostKeyChangedError
		if errors.As(err, &ch) {
			changedFP = ch.fingerprint
		} else {
			hostKeyErr = err.Error()
		}
		return err
	}

	var methods []ssh.AuthMethod // "none" is always tried first by the library
	if len(key) > 0 {
		signer, err := ssh.ParsePrivateKey(key)
		if err != nil {
			ss.finish("failed the device key could not be read")
			return
		}
		methods = append(methods, ssh.PublicKeys(signer))
	}
	if password != "" {
		methods = append(methods, ssh.Password(password))
	}
	methods = append(methods, ssh.KeyboardInteractive(func(name, instruction string, questions []string, echos []bool) ([]string, error) {
		if text := strings.TrimSpace(strings.TrimSpace(name) + "\n" + strings.TrimSpace(instruction)); text != "" {
			ss.Write(crlf(text + "\n"))
		}
		if len(questions) == 0 {
			return nil, nil
		}
		if password == "" {
			return nil, errors.New("no password")
		}
		answers := make([]string, len(questions))
		for i := range questions {
			if !echos[i] {
				answers[i] = password
			}
		}
		return answers, nil
	}))

	cfg := &ssh.ClientConfig{
		User:            user,
		Auth:            methods,
		HostKeyCallback: checkHostKey,
		BannerCallback: func(msg string) error {
			ss.Write(crlf(msg))
			return nil
		},
	}

	ctx, cancel := context.WithTimeout(context.Background(), sshDialTimeout)
	conn, err := sshDial(ctx, addr)
	cancel()
	if errors.Is(err, errNotStarted) {
		ss.finish("failed Tailscale is not running")
		return
	}
	if err != nil {
		ss.finish("failed the computer did not answer on port " + strconv.Itoa(port))
		return
	}
	ss.mu.Lock()
	ss.conn = conn
	ended := ss.ended
	ss.mu.Unlock()
	if ended { // closed while dialling
		conn.Close()
		return
	}

	conn.SetDeadline(time.Now().Add(sshHandshakeTimeout))
	c, chans, reqs, err := ssh.NewClientConn(conn, addr, cfg)
	if err != nil {
		switch {
		case changedFP != "":
			ss.finish("host-key-changed " + changedFP)
		case hostKeyErr != "":
			ss.finish("failed " + hostKeyErr)
		case strings.Contains(err.Error(), "unable to authenticate"):
			if password == "" {
				ss.finish("needs-password")
			} else {
				ss.finish("failed the password was not accepted")
			}
		case isClosed(ss):
			ss.finish("closed")
		default:
			ss.finish("failed " + plainSSHError(err))
		}
		return
	}
	conn.SetDeadline(time.Time{})
	client := ssh.NewClient(c, chans, reqs)
	ss.mu.Lock()
	ss.client = client
	ended = ss.ended
	ss.mu.Unlock()
	if ended {
		client.Close()
		return
	}

	sess, err := client.NewSession()
	if err != nil {
		ss.finish("failed the computer refused a terminal session")
		return
	}
	modes := ssh.TerminalModes{ssh.ECHO: 1, ssh.TTY_OP_ISPEED: 38400, ssh.TTY_OP_OSPEED: 38400}
	ss.mu.Lock()
	cols, rows := ss.cols, ss.rows
	ss.mu.Unlock()
	if err := sess.RequestPty("xterm-256color", rows, cols, modes); err != nil {
		ss.finish("failed the computer refused a terminal")
		return
	}
	stdin, err := sess.StdinPipe()
	if err != nil {
		ss.finish("failed " + plainSSHError(err))
		return
	}
	sess.Stdout = ss
	sess.Stderr = ss
	if err := sess.Shell(); err != nil {
		ss.finish("failed the computer refused to start a shell")
		return
	}
	ss.mu.Lock()
	ss.sess = sess
	ss.stdin = stdin
	// A resize that came in while the terminal was being set up.
	if ss.cols != cols || ss.rows != rows {
		go sess.WindowChange(ss.rows, ss.cols)
	}
	ss.mu.Unlock()
	ss.setState("open")

	go ss.keepalive(client)
	sess.Wait()
	ss.finish("closed")
}

func (ss *sshSession) keepalive(c *ssh.Client) {
	t := time.NewTicker(sshKeepalive)
	defer t.Stop()
	for {
		select {
		case <-ss.done:
			return
		case <-t.C:
			if _, _, err := c.SendRequest("keepalive@openssh.com", true, nil); err != nil {
				ss.finish("closed")
				return
			}
		}
	}
}

func isClosed(ss *sshSession) bool {
	ss.mu.Lock()
	defer ss.mu.Unlock()
	return ss.ended
}

func plainSSHError(err error) string {
	msg := err.Error()
	msg = strings.TrimPrefix(msg, "ssh: handshake failed: ")
	msg = strings.TrimPrefix(msg, "ssh: ")
	if errors.Is(err, os.ErrDeadlineExceeded) || strings.Contains(msg, "i/o timeout") {
		return "the computer stopped answering"
	}
	if strings.Contains(msg, "EOF") || strings.Contains(msg, "connection reset") {
		return "the computer closed the connection"
	}
	return msg
}

// crlf turns lone \n into \r\n, for text written straight to the terminal.
func crlf(s string) []byte {
	s = strings.ReplaceAll(s, "\r\n", "\n")
	return []byte(strings.ReplaceAll(s, "\n", "\r\n"))
}

// SSHState: "connecting", "open", "needs-password" (every method failed and
// no password was given), "host-key-changed <SHA256 fingerprint>",
// "failed <plain reason>", "closed".
func SSHState(id int64) string {
	ss := getSSH(id)
	if ss == nil {
		return "closed"
	}
	ss.mu.Lock()
	defer ss.mu.Unlock()
	return ss.state
}

// SSHRead blocks until output is available and returns it. Banner text comes
// through here too, before the shell output, with \r\n line ends. Returns an
// error once the session is over (after the remaining output is drained).
func SSHRead(id int64) ([]byte, error) {
	ss := getSSH(id)
	if ss == nil {
		return nil, errors.New("closed")
	}
	ss.mu.Lock()
	defer ss.mu.Unlock()
	for len(ss.buf) == 0 && !ss.ended {
		ss.cond.Wait()
	}
	if len(ss.buf) == 0 {
		return nil, errors.New(ss.state)
	}
	out := ss.buf
	ss.buf = nil
	ss.cond.Broadcast() // a writer may be waiting for room
	return out, nil
}

// SSHWrite sends keystrokes (or pasted text) to the shell.
func SSHWrite(id int64, data []byte) error {
	ss := getSSH(id)
	if ss == nil {
		return errors.New("closed")
	}
	ss.mu.Lock()
	stdin := ss.stdin
	ss.mu.Unlock()
	if stdin == nil {
		return errors.New("not open")
	}
	_, err := stdin.Write(data)
	return err
}

// SSHResize tells the server the terminal's new size.
func SSHResize(id int64, cols int, rows int) error {
	ss := getSSH(id)
	if ss == nil {
		return errors.New("closed")
	}
	ss.mu.Lock()
	ss.cols, ss.rows = cols, rows
	sess := ss.sess
	ss.mu.Unlock()
	if sess == nil {
		return nil // used when the terminal is set up
	}
	return sess.WindowChange(rows, cols)
}

// SSHClose ends a session and forgets it. A blocked SSHRead returns an error.
func SSHClose(id int64) {
	sshMu.Lock()
	ss := sshSessions[id]
	delete(sshSessions, id)
	sshMu.Unlock()
	if ss != nil {
		ss.finish("closed")
	}
}

func closeAllSSH() {
	sshMu.Lock()
	all := sshSessions
	sshSessions = map[int64]*sshSession{}
	sshMu.Unlock()
	for _, ss := range all {
		ss.finish("closed")
	}
}

// Host keys.

type hostKeyChangedError struct{ fingerprint string }

func (e *hostKeyChangedError) Error() string {
	return "the computer's key has changed (" + e.fingerprint + ")"
}

// hostKeyCallback checks a Tailscale SSH peer against the host keys Tailscale
// publishes for it, and any other machine against known_hosts (trust on
// first use).
func hostKeyCallback(ip string, port int) (ssh.HostKeyCallback, error) {
	if keys := tailscaleHostKeys(ip); len(keys) > 0 && port == 22 {
		return func(_ string, _ net.Addr, k ssh.PublicKey) error {
			got := k.Marshal()
			for _, want := range keys {
				if bytes.Equal(want.Marshal(), got) {
					return nil
				}
			}
			return errors.New("the computer's key is not the one Tailscale knows for it")
		}, nil
	}
	if dataDirPath == "" {
		return nil, errors.New("Tailscale is not running")
	}
	file := filepath.Join(dataDirPath, "known_hosts")
	return func(hostname string, remote net.Addr, k ssh.PublicKey) error {
		knownHostsMu.Lock()
		defer knownHostsMu.Unlock()
		f, err := os.OpenFile(file, os.O_CREATE|os.O_RDONLY, 0o600)
		if err != nil {
			return err
		}
		f.Close()
		check, err := knownhosts.New(file)
		if err != nil {
			return errors.New("the list of known computers could not be read")
		}
		err = check(hostname, remote, k)
		var ke *knownhosts.KeyError
		switch {
		case err == nil:
			return nil
		case errors.As(err, &ke) && len(ke.Want) > 0:
			return &hostKeyChangedError{fingerprint: ssh.FingerprintSHA256(k)}
		case errors.As(err, &ke):
			// First visit: remember this key.
			line := knownhosts.Line([]string{knownhosts.Normalize(hostname)}, k)
			f, err := os.OpenFile(file, os.O_APPEND|os.O_WRONLY, 0o600)
			if err != nil {
				return err
			}
			defer f.Close()
			_, err = f.WriteString(line + "\n")
			return err
		default:
			return err
		}
	}, nil
}

// tailscaleHostKeys returns the SSH host keys Tailscale publishes for the
// peer with this address, or nil if it has none (Tailscale SSH is off).
func tailscaleHostKeys(ip string) []ssh.PublicKey {
	mu.Lock()
	s := srv
	mu.Unlock()
	if s == nil {
		return nil
	}
	lc, err := s.LocalClient()
	if err != nil {
		return nil
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	st, err := lc.Status(ctx)
	if err != nil {
		return nil
	}
	for _, p := range st.Peer {
		for _, a := range p.TailscaleIPs {
			if a.String() != ip {
				continue
			}
			var keys []ssh.PublicKey
			for _, line := range p.SSH_HostKeys {
				if k, _, _, _, err := ssh.ParseAuthorizedKey([]byte(line)); err == nil {
					keys = append(keys, k)
				}
			}
			return keys
		}
	}
	return nil
}

// SSHForgetHostKey removes the remembered host key for an address (any port),
// so the next connection trusts the key it is offered. The app calls it after
// the user has agreed to a changed key.
func SSHForgetHostKey(ip string) error {
	if dataDirPath == "" {
		return errors.New("not started")
	}
	knownHostsMu.Lock()
	defer knownHostsMu.Unlock()
	file := filepath.Join(dataDirPath, "known_hosts")
	data, err := os.ReadFile(file)
	if errors.Is(err, os.ErrNotExist) {
		return nil
	}
	if err != nil {
		return err
	}
	var out bytes.Buffer
	sc := bufio.NewScanner(bytes.NewReader(data))
	sc.Buffer(make([]byte, 64*1024), 1024*1024)
	for sc.Scan() {
		line := sc.Text()
		if !knownHostsLineFor(line, ip) {
			out.WriteString(line + "\n")
		}
	}
	if err := sc.Err(); err != nil {
		return err
	}
	tmp := file + ".tmp"
	if err := os.WriteFile(tmp, out.Bytes(), 0o600); err != nil {
		return err
	}
	return os.Rename(tmp, file)
}

func knownHostsLineFor(line, ip string) bool {
	fields := strings.Fields(line)
	if len(fields) == 0 || strings.HasPrefix(fields[0], "#") {
		return false
	}
	hosts := fields[0]
	if strings.HasPrefix(hosts, "@") && len(fields) > 1 { // @cert-authority, @revoked
		hosts = fields[1]
	}
	for _, h := range strings.Split(hosts, ",") {
		if h == ip || strings.HasPrefix(h, "["+ip+"]:") {
			return true
		}
	}
	return false
}
