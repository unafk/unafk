package main

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"os"
	"os/exec"
	"sort"
	"strings"
	"sync"
	"time"
)

const hostPort = "47800"

type screen struct {
	ID      uint32 `json:"id"`
	Name    string `json:"name"`
	W       int    `json:"w"`
	H       int    `json:"h"`
	Main    bool   `json:"main"`
	Virtual bool   `json:"virtual"`
}

type computer struct {
	Name    string
	Address string
	OS      string
	Online  bool
	// Answers is true when the unafk host replied on this computer.
	Answers bool
	Screens []screen
}

var tailscaleCLIs = []string{
	"/Applications/Tailscale.app/Contents/MacOS/Tailscale",
	"/opt/homebrew/bin/tailscale", "/usr/local/bin/tailscale", "/usr/bin/tailscale", "/usr/sbin/tailscale",
}

func firstExisting(name string, paths []string) (string, error) {
	for _, p := range paths {
		if st, err := os.Stat(p); err == nil && !st.IsDir() {
			return p, nil
		}
	}
	if p, err := exec.LookPath(name); err == nil {
		return p, nil
	}
	return "", fmt.Errorf("%s is not installed on this computer", name)
}

// tailnetPeers lists this user's own devices, this one included. Devices that
// belong to someone else are left out: their hosts would refuse anyway.
var tailnetPeers = func() ([]computer, error) {
	cli, err := firstExisting("tailscale", tailscaleCLIs)
	if err != nil {
		return nil, err
	}
	ctx, cancel := context.WithTimeout(context.Background(), 8*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, cli, "status", "--json")
	// Tailscale's Mac binary is the app and the command line tool in one.
	cmd.Env = append(os.Environ(), "TAILSCALE_BE_CLI=1")
	out, err := cmd.Output()
	if err != nil {
		return nil, errors.New("Tailscale did not answer. Is it running and signed in?")
	}
	type node struct {
		DNSName      string
		HostName     string
		OS           string
		UserID       int64
		Online       bool
		TailscaleIPs []string
	}
	var st struct {
		Self node
		Peer map[string]node
	}
	if err := json.Unmarshal(out, &st); err != nil {
		return nil, errors.New("Tailscale gave an answer this program cannot read.")
	}
	name := func(n node) string {
		if label, _, _ := strings.Cut(n.DNSName, "."); label != "" {
			return strings.ToLower(label)
		}
		return strings.ToLower(n.HostName)
	}
	var list []computer
	if n := name(st.Self); n != "" {
		list = append(list, computer{Name: n, Address: "127.0.0.1", OS: st.Self.OS, Online: true})
	}
	for _, p := range st.Peer {
		if p.UserID != st.Self.UserID || len(p.TailscaleIPs) == 0 || name(p) == "" {
			continue
		}
		// Phones, tablets and TV boxes cannot run the host.
		if os := strings.ToLower(p.OS); os == "android" || os == "ios" || os == "tvos" {
			continue
		}
		list = append(list, computer{Name: name(p), Address: p.TailscaleIPs[0], OS: p.OS, Online: p.Online})
	}
	return list, nil
}

// hostAddr is where a computer's host listens. An address from the permission
// file may name its own port; otherwise it is the usual one.
func hostAddr(addr string) string {
	if _, _, err := net.SplitHostPort(addr); err == nil {
		return addr
	}
	return net.JoinHostPort(addr, hostPort)
}

// askScreens asks a host for its screens. An error means no host answered.
func askScreens(addr string, wait time.Duration) ([]screen, error) {
	conn, err := net.DialTimeout("tcp", hostAddr(addr), wait)
	if err != nil {
		return nil, err
	}
	defer conn.Close()
	conn.SetDeadline(time.Now().Add(wait + 3*time.Second))
	if _, err := conn.Write([]byte(`{"cmd":"displays"}` + "\n")); err != nil {
		return nil, err
	}
	line, err := bufio.NewReaderSize(conn, 1<<16).ReadBytes('\n')
	if err != nil {
		return nil, err
	}
	var a struct {
		Displays []screen `json:"displays"`
		Error    string   `json:"error"`
	}
	if err := json.Unmarshal(line, &a); err != nil {
		return nil, err
	}
	if a.Error != "" {
		return nil, errors.New(a.Error)
	}
	return a.Displays, nil
}

// findComputers lists the computers an agent could be given: the user's own
// tailnet devices and the ones the permission file names with an address.
// Only computers the agent may use are asked whether the host runs, so that
// a computer that is off limits is never contacted.
func findComputers(cfg config) ([]computer, error) {
	list, err := tailnetPeers()
	seen := map[string]int{}
	for i, c := range list {
		seen[c.Name] = i
	}
	for _, n := range cfg.names() {
		e := cfg.Computers[n]
		if e.Address == "" {
			continue
		}
		if i, ok := seen[n]; ok {
			list[i].Address = e.Address
		} else {
			list = append(list, computer{Name: n, Address: e.Address, Online: true})
		}
	}
	var wg sync.WaitGroup
	for i := range list {
		if cfg.access(list[i].Name) == accessOff || !list[i].Online {
			continue
		}
		wg.Add(1)
		go func(c *computer) {
			defer wg.Done()
			if s, err := askScreens(c.Address, 2*time.Second); err == nil {
				c.Answers, c.Screens = true, s
			}
		}(&list[i])
	}
	wg.Wait()
	sort.Slice(list, func(i, j int) bool { return list[i].Name < list[j].Name })
	if len(list) > 0 {
		err = nil
	}
	return list, err
}
