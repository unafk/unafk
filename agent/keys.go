package main

import (
	"strconv"
	"strings"
)

// Key names as the Android key codes every host expects. The same table as
// the Mac app's (apple/Sources/UnafkKit/Keys.swift).
const (
	metaShift = 0x1
	metaAlt   = 0x2
	metaCtrl  = 0x1000
	metaMeta  = 0x10000
)

var modifiers = map[string][2]int{
	"shift": {59, metaShift}, "alt": {57, metaAlt}, "option": {57, metaAlt}, "opt": {57, metaAlt},
	"ctrl": {113, metaCtrl}, "control": {113, metaCtrl},
	"cmd": {117, metaMeta}, "command": {117, metaMeta}, "meta": {117, metaMeta}, "super": {117, metaMeta}, "win": {117, metaMeta},
}

var namedKeys = map[string]int{
	"enter": 66, "return": 66, "esc": 111, "escape": 111, "tab": 61, "space": 62,
	"backspace": 67, "delete": 112, "del": 112,
	"up": 19, "down": 20, "left": 21, "right": 22,
	"home": 122, "end": 123, "pageup": 92, "pagedown": 93,
	"minus": 69, "-": 69, "equals": 70, "=": 70, "comma": 55, ",": 55, "period": 56, ".": 56,
	"slash": 76, "/": 76, "backslash": 73, "\\": 73, "semicolon": 74, ";": 74,
	"quote": 75, "'": 75, "grave": 68, "`": 68, "[": 71, "]": 72,
}

func keyCode(name string) (int, bool) {
	if c, ok := namedKeys[name]; ok {
		return c, true
	}
	if len(name) == 1 {
		switch ch := name[0]; {
		case ch >= 'a' && ch <= 'z':
			return 29 + int(ch-'a'), true
		case ch >= '0' && ch <= '9':
			return 7 + int(ch-'0'), true
		}
	}
	if strings.HasPrefix(name, "f") {
		if k, err := strconv.Atoi(name[1:]); err == nil && k >= 1 && k <= 12 {
			return 130 + k, true
		}
	}
	return 0, false
}

type press struct {
	code int
	down bool
	meta int
}

// combo turns "cmd+shift+p" into the presses and releases that make it. A
// lone modifier is a tap of that key.
func combo(s string) ([]press, bool) {
	parts := strings.Split(strings.ToLower(s), "+")
	if s == "+" || s == "" {
		return nil, false
	}
	var mods [][2]int
	key := -1
	for i, p := range parts {
		if m, ok := modifiers[p]; ok {
			mods = append(mods, m)
		} else if c, ok := keyCode(p); ok && i == len(parts)-1 {
			key = c
		} else {
			return nil, false
		}
	}
	var out []press
	state := 0
	for _, m := range mods {
		state |= m[1]
		out = append(out, press{m[0], true, state})
	}
	if key >= 0 {
		out = append(out, press{key, true, state}, press{key, false, state})
	}
	for i := len(mods) - 1; i >= 0; i-- {
		state &^= mods[i][1]
		out = append(out, press{mods[i][0], false, state})
	}
	return out, true
}
