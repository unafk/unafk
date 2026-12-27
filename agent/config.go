package main

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strings"
)

// What an agent may do with one computer. A computer that is not in the
// file is off: the agent can see that it exists and nothing more.
const (
	accessOff     = "off"
	accessSee     = "see"
	accessControl = "control"
)

type entry struct {
	Access string `json:"access"`
	// Address is only for a computer Tailscale does not list, such as a test
	// host; it may end in a port. Leave it out otherwise: the address then comes from Tailscale.
	Address string `json:"address,omitempty"`
}

type config struct {
	Computers map[string]entry `json:"computers"`
}

func configDir() string {
	if p := os.Getenv("UNAFK_AGENT_DIR"); p != "" {
		return p
	}
	dir, err := os.UserConfigDir()
	if err != nil {
		home, _ := os.UserHomeDir()
		dir = filepath.Join(home, ".config")
	}
	return filepath.Join(dir, "unafk")
}

func configPath() string { return filepath.Join(configDir(), "agent.json") }

// loadConfig reads the permissions. It is read again on every tool call, so
// taking a computer away works at once, also for a session that is open.
func loadConfig() (config, error) {
	c := config{Computers: map[string]entry{}}
	data, err := os.ReadFile(configPath())
	if errors.Is(err, os.ErrNotExist) {
		return c, nil
	}
	if err != nil {
		return c, err
	}
	if err := json.Unmarshal(data, &c); err != nil {
		return config{Computers: map[string]entry{}}, fmt.Errorf("%s: %v", configPath(), err)
	}
	if c.Computers == nil {
		c.Computers = map[string]entry{}
	}
	return c, nil
}

func (c config) save() error {
	if err := os.MkdirAll(configDir(), 0o700); err != nil {
		return err
	}
	data, _ := json.MarshalIndent(c, "", "  ")
	tmp := configPath() + ".tmp"
	if err := os.WriteFile(tmp, append(data, '\n'), 0o600); err != nil {
		return err
	}
	return os.Rename(tmp, configPath())
}

func (c config) access(name string) string {
	switch a := c.Computers[strings.ToLower(name)].Access; a {
	case accessSee, accessControl:
		return a
	}
	return accessOff
}

func (c config) names() []string {
	var out []string
	for n := range c.Computers {
		out = append(out, n)
	}
	sort.Strings(out)
	return out
}
