// unafk-agent lets an AI agent see and use the user's computers through
// their unafk hosts. It is an MCP server on standard input and output, with
// no window: it holds its own connections, to several computers at once, and
// runs wherever Go and ffmpeg do.
//
// The user decides which computers an agent may use, and how, with
// "unafk-agent allow"; everything else is off. See docs/agent.md.
package main

import (
	"bufio"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"time"
)

var version = "0.1.0"

const usage = `unafk-agent: lets an AI agent see and use your computers through unafk.

  unafk-agent                        run as an MCP server (what an agent starts)
  unafk-agent computers              your computers and what an agent may do
  unafk-agent allow <name> see       let agents see a computer's screen
  unafk-agent allow <name> control   let agents see it and use mouse and keyboard
  unafk-agent deny <name>            take a computer away again
  unafk-agent stop                   stop every agent now, until "resume"
  unafk-agent resume
  unafk-agent shot <name> <file>     save one picture of a computer's screen
`

func main() {
	args := os.Args[1:]
	if len(args) == 0 || args[0] == "mcp" {
		newServer().run(os.Stdin, os.Stdout)
		return
	}
	fail := func(err error) {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	switch {
	case args[0] == "-version" || args[0] == "--version" || args[0] == "version":
		fmt.Println(version)
	case args[0] == "computers":
		cfg, err := loadConfig()
		if err != nil {
			fail(err)
		}
		fmt.Print(newServer().status(cfg), "\n")
	case args[0] == "allow" && len(args) == 3 && (args[2] == accessSee || args[2] == accessControl):
		cfg, err := loadConfig()
		if err != nil {
			fail(err)
		}
		name := strings.ToLower(args[1])
		e := cfg.Computers[name]
		e.Access = args[2]
		cfg.Computers[name] = e
		if err := cfg.save(); err != nil {
			fail(err)
		}
		fmt.Printf("Agents may now %s %s.\n", map[string]string{accessSee: "see", accessControl: "see and control"}[args[2]], name)
	case args[0] == "deny" && len(args) == 2:
		cfg, err := loadConfig()
		if err != nil {
			fail(err)
		}
		delete(cfg.Computers, strings.ToLower(args[1]))
		if err := cfg.save(); err != nil {
			fail(err)
		}
		fmt.Printf("Agents may no longer use %s.\n", strings.ToLower(args[1]))
	case args[0] == "stop":
		os.MkdirAll(configDir(), 0o700)
		if err := os.WriteFile(stopPath(), []byte(time.Now().Format(time.RFC3339)+"\n"), 0o600); err != nil {
			fail(err)
		}
		fmt.Println("Stopped. Agents can do nothing until you run: unafk-agent resume")
	case args[0] == "resume":
		os.Remove(stopPath())
		fmt.Println("Agents may work again.")
	case args[0] == "shot" && len(args) == 3:
		s := newServer()
		r := s.call("connect", map[string]any{"computer": args[1]})
		if !r.ok {
			fail(fmt.Errorf("%s", r.text))
		}
		r = s.call("screenshot", map[string]any{"computer": args[1]})
		s.closeAll()
		if !r.ok {
			fail(fmt.Errorf("%s", r.text))
		}
		if err := os.WriteFile(args[2], r.image, 0o600); err != nil {
			fail(err)
		}
		fmt.Println(r.text)
	default:
		fmt.Fprint(os.Stderr, usage)
		os.Exit(2)
	}
}

func stopPath() string { return filepath.Join(configDir(), "agent.stop") }

func stopped() bool {
	_, err := os.Stat(stopPath())
	return err == nil
}

const instructions = `unafk lets you see and use computers the user owns, over their private network. Start with computers: it lists them and says what you may do with each. The user decides that, per computer, with the unafk-agent command; you cannot change it, and a computer that is off is not yours to use, so do not look for another way in. connect opens a computer, and several can be open at once: say which one with "computer" in every call (it can be left out while only one is open). Take a screenshot before you click, and again after, since windows move. Positions are pixels in the last screenshot of that computer. Use type for text and key for shortcuts; on a Mac the main modifier is cmd, on Linux and Windows it is ctrl or super. Someone may be using the computer: your pointer and keys are theirs too. Stop and ask the user before anything that deletes, sends, buys or changes settings, unless they asked for exactly that. A screenshot can show private things: do not copy passwords or keys out of it. disconnect when you are done.`

type result struct {
	ok    bool
	text  string
	image []byte
}

func bad(format string, a ...any) result { return result{text: fmt.Sprintf(format, a...)} }
func good(format string, a ...any) result {
	return result{ok: true, text: fmt.Sprintf(format, a...)}
}

type server struct {
	sessions map[string]*session
	pause    func(ms int)
}

func newServer() *server {
	return &server{sessions: map[string]*session{}, pause: func(ms int) { time.Sleep(time.Duration(ms) * time.Millisecond) }}
}

func (s *server) closeAll() {
	for n, se := range s.sessions {
		se.end("Disconnected.")
		delete(s.sessions, n)
	}
}

var controlTools = map[string]bool{"click": true, "move": true, "drag": true, "scroll": true, "type": true, "key": true}

func tool(name, about string, props map[string]any, required []string, reads bool) map[string]any {
	if props == nil {
		props = map[string]any{}
	}
	if required == nil {
		required = []string{}
	}
	return map[string]any{"name": name, "description": about,
		"inputSchema": map[string]any{"type": "object", "properties": props, "required": required},
		"annotations": map[string]any{"readOnlyHint": reads, "destructiveHint": !reads, "openWorldHint": true}}
}

func toolList() []map[string]any {
	which := map[string]any{"type": "string", "description": "The computer's name. Can be left out while only one is open."}
	x := map[string]any{"type": "number", "description": "Pixels from the left of the last screenshot."}
	y := map[string]any{"type": "number", "description": "Pixels from the top of the last screenshot."}
	return []map[string]any{
		tool("computers", "The user's computers, what you may do with each, and which are open.", nil, nil, true),
		tool("connect", "Open one of the user's computers. Several can be open at once.",
			map[string]any{"computer": map[string]any{"type": "string", "description": "The computer's name, as computers lists it."},
				"screen": map[string]any{"type": "number", "description": "Screen id; leave out for the main screen."}}, []string{"computer"}, false),
		tool("disconnect", "Close a computer.", map[string]any{"computer": which}, nil, false),
		tool("screenshot", "A computer's screen as a picture.", map[string]any{"computer": which}, nil, true),
		tool("click", "Click at a position.",
			map[string]any{"computer": which, "x": x, "y": y,
				"button": map[string]any{"type": "string", "enum": []string{"left", "right", "middle"}},
				"double": map[string]any{"type": "boolean", "description": "Double-click."}}, []string{"x", "y"}, false),
		tool("move", "Move the pointer without clicking, for hover menus and tooltips.",
			map[string]any{"computer": which, "x": x, "y": y}, []string{"x", "y"}, false),
		tool("drag", "Press at one position, move to another and release.",
			map[string]any{"computer": which, "x1": x, "y1": y, "x2": x, "y2": y}, []string{"x1", "y1", "x2", "y2"}, false),
		tool("scroll", "Scroll at a position, or where the pointer is.",
			map[string]any{"computer": which, "x": x, "y": y, "dx": map[string]any{"type": "number", "description": "Sideways."},
				"dy": map[string]any{"type": "number", "description": "Positive scrolls up, negative down. About 100 is a few lines."}}, nil, false),
		tool("type", "Type text as it is, where the keyboard focus is.",
			map[string]any{"computer": which, "text": map[string]any{"type": "string"}}, []string{"text"}, false),
		tool("key", "Press a key or a shortcut: enter, esc, tab, backspace, up, f5, cmd+space, ctrl+c, ctrl+alt+t.",
			map[string]any{"computer": which, "keys": map[string]any{"type": "string"}}, []string{"keys"}, false),
	}
}

// run is the MCP loop: one JSON-RPC message per line, answered in order.
func (s *server) run(in *os.File, out *os.File) {
	defer s.closeAll()
	rd := bufio.NewReaderSize(in, 1<<20)
	send := func(v map[string]any) {
		v["jsonrpc"] = "2.0"
		data, _ := json.Marshal(v)
		out.Write(append(data, '\n'))
	}
	for {
		line, err := rd.ReadBytes('\n')
		if len(line) > 1 {
			var m struct {
				ID     json.RawMessage `json:"id"`
				Method string          `json:"method"`
				Params struct {
					ProtocolVersion string         `json:"protocolVersion"`
					Name            string         `json:"name"`
					Arguments       map[string]any `json:"arguments"`
				} `json:"params"`
			}
			if json.Unmarshal(line, &m) == nil && m.Method != "" && len(m.ID) > 0 {
				switch m.Method {
				case "initialize":
					v := m.Params.ProtocolVersion
					if v == "" {
						v = "2025-06-18"
					}
					send(map[string]any{"id": m.ID, "result": map[string]any{"protocolVersion": v,
						"capabilities": map[string]any{"tools": map[string]any{}},
						"serverInfo":   map[string]any{"name": "unafk-agent", "version": version},
						"instructions": instructions}})
				case "ping":
					send(map[string]any{"id": m.ID, "result": map[string]any{}})
				case "tools/list":
					send(map[string]any{"id": m.ID, "result": map[string]any{"tools": toolList()}})
				case "tools/call":
					r := s.call(m.Params.Name, m.Params.Arguments)
					content := []map[string]any{}
					if r.image != nil {
						content = append(content, map[string]any{"type": "image", "mimeType": "image/jpeg", "data": base64.StdEncoding.EncodeToString(r.image)})
					}
					content = append(content, map[string]any{"type": "text", "text": r.text})
					send(map[string]any{"id": m.ID, "result": map[string]any{"content": content, "isError": !r.ok}})
				default:
					send(map[string]any{"id": m.ID, "error": map[string]any{"code": -32601, "message": "Method not found"}})
				}
			}
		}
		if err != nil {
			return
		}
	}
}

// call runs one tool and writes it to the record.
func (s *server) call(name string, a map[string]any) result {
	r, computer := s.do(name, a)
	record(name, computer, a, r)
	return r
}

// record keeps a line per tool call, so the user can read afterwards what an
// agent did. Typed text is not kept, only how long it was.
func record(tool, computer string, a map[string]any, r result) {
	e := map[string]any{"time": time.Now().Format(time.RFC3339), "tool": tool, "ok": r.ok}
	if computer != "" {
		e["computer"] = computer
	}
	for _, k := range []string{"x", "y", "x1", "y1", "x2", "y2", "dx", "dy", "button", "double", "keys", "screen"} {
		if v, ok := a[k]; ok {
			e[k] = v
		}
	}
	if t, ok := a["text"].(string); ok {
		e["characters"] = len([]rune(t))
	}
	if !r.ok {
		e["said"] = r.text
	}
	data, _ := json.Marshal(e)
	if os.MkdirAll(configDir(), 0o700) != nil {
		return
	}
	f, err := os.OpenFile(filepath.Join(configDir(), "agent-log.jsonl"), os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o600)
	if err != nil {
		return
	}
	f.Write(append(data, '\n'))
	f.Close()
}

func (s *server) do(name string, a map[string]any) (result, string) {
	if stopped() {
		s.closeAll()
		return bad("The user has stopped agents from using unafk. Do not try again until they say so."), ""
	}
	cfg, err := loadConfig()
	if err != nil {
		return bad("The permission file cannot be read, so nothing is allowed: %v", err), ""
	}
	// A computer taken away is closed at once.
	for n, se := range s.sessions {
		if cfg.access(n) == accessOff {
			se.end("Disconnected.")
			delete(s.sessions, n)
		}
	}
	f := func(k string) (float64, bool) { v, ok := a[k].(float64); return v, ok }
	want, _ := a["computer"].(string)
	want = strings.ToLower(strings.TrimSpace(want))

	switch name {
	case "computers":
		return good("%s", s.status(cfg)), ""

	case "connect":
		if want == "" {
			return bad("connect needs a computer name."), ""
		}
		if cfg.access(want) == accessOff {
			return bad("%s is off for agents. Only the user can change that, by running: unafk-agent allow %s see (or control)", want, want), want
		}
		list, err := findComputers(cfg)
		var c *computer
		for i := range list {
			if list[i].Name == want {
				c = &list[i]
			}
		}
		switch {
		case c == nil && err != nil:
			return bad("%v", err), want
		case c == nil:
			return bad("The user has no computer called %s. Use computers to see the names.", want), want
		case !c.Online:
			return bad("%s is not online.", want), want
		case !c.Answers:
			return bad("%s is online but the unafk host does not answer there.", want), want
		}
		if old := s.sessions[want]; old != nil {
			old.end("Disconnected.")
			delete(s.sessions, want)
		}
		id, _ := f("screen")
		se, err := openSession(want, c.Address, uint32(id))
		if err != nil {
			return bad("%v", err), want
		}
		if _, w, h, err := se.picture(); err != nil {
			se.end("Disconnected.")
			return bad("%v", err), want
		} else {
			s.sessions[want] = se
			text := fmt.Sprintf("Connected to %s. Screenshots are %d×%d.", want, w, h)
			if !se.header.Screen {
				text += " The host cannot capture that screen and sends a test pattern instead"
				if se.header.Why != "" {
					text += ": " + se.header.Why
				} else {
					text += "."
				}
			}
			if cfg.access(want) == accessSee {
				text += " You may see it, not control it."
			} else if !se.header.Control {
				text += " The host there has no permission to move the mouse or type, so input will do nothing."
			}
			return good("%s", text), want
		}
	}

	// Everything else is about one open computer.
	var se *session
	switch {
	case want != "":
		se = s.sessions[want]
		if se == nil {
			return bad("%s is not open. Use connect first.", want), want
		}
	case len(s.sessions) == 1:
		for n, only := range s.sessions {
			want, se = n, only
		}
	case len(s.sessions) == 0:
		return bad("No computer is open. Use computers to see them, then connect."), ""
	default:
		return bad("Several computers are open (%s). Say which one with \"computer\".", strings.Join(s.open(), ", ")), ""
	}
	if why := se.why(); why != "" && name != "disconnect" {
		delete(s.sessions, want)
		return bad("%s Connect to %s again.", why, want), want
	}
	if controlTools[name] && cfg.access(want) != accessControl {
		return bad("You may see %s, not control it. Only the user can change that, by running: unafk-agent allow %s control", want, want), want
	}
	// A position in the last screenshot, as a share of the screen.
	spot := func(kx, ky string) (float64, float64, bool) {
		x, okx := f(kx)
		y, oky := f(ky)
		se.mu.Lock()
		w, h := se.w, se.h
		se.mu.Unlock()
		if !okx || !oky || w == 0 || x < 0 || y < 0 || x > float64(w) || y > float64(h) {
			return 0, 0, false
		}
		return x / float64(w), y / float64(h), true
	}
	sent := func(errs ...error) (result, bool) {
		for _, err := range errs {
			if err != nil {
				delete(s.sessions, want)
				return bad("%v", err), false
			}
		}
		return result{}, true
	}

	switch name {
	case "disconnect":
		se.end("Disconnected.")
		delete(s.sessions, want)
		return good("Disconnected from %s.", want), want

	case "screenshot":
		pic, w, h, err := se.picture()
		if err != nil {
			delete(s.sessions, want)
			return bad("%v", err), want
		}
		return result{ok: true, image: pic, text: fmt.Sprintf("%s, %d×%d. Positions for click, move, drag and scroll are pixels in this picture.", want, w, h)}, want

	case "move", "click":
		x, y, ok := spot("x", "y")
		if !ok {
			return bad("%s needs x and y inside the last screenshot of %s.", name, want), want
		}
		if r, ok := sent(se.move(x, y)); !ok {
			return r, want
		}
		if name == "move" {
			return good("Moved."), want
		}
		button, _ := a["button"].(string)
		b, known := map[string]int{"": 0, "left": 0, "right": 1, "middle": 2}[strings.ToLower(button)]
		if !known {
			return bad("button is left, right or middle."), want
		}
		times := 1
		if d, _ := a["double"].(bool); d {
			times = 2
		}
		s.pause(40)
		for i := 0; i < times; i++ {
			e1 := se.button(b, true, x, y)
			s.pause(40)
			e2 := se.button(b, false, x, y)
			s.pause(60)
			if r, ok := sent(e1, e2); !ok {
				return r, want
			}
		}
		return good("Clicked. Take a screenshot to see the result."), want

	case "drag":
		x1, y1, ok1 := spot("x1", "y1")
		x2, y2, ok2 := spot("x2", "y2")
		if !ok1 || !ok2 {
			return bad("drag needs x1, y1, x2, y2 inside the last screenshot of %s.", want), want
		}
		errs := []error{se.move(x1, y1)}
		s.pause(40)
		errs = append(errs, se.button(0, true, x1, y1))
		for i := 1; i <= 12; i++ {
			s.pause(20)
			t := float64(i) / 12
			errs = append(errs, se.move(x1+(x2-x1)*t, y1+(y2-y1)*t))
		}
		s.pause(40)
		errs = append(errs, se.button(0, false, x2, y2))
		if r, ok := sent(errs...); !ok {
			return r, want
		}
		return good("Dragged."), want

	case "scroll":
		if x, y, ok := spot("x", "y"); ok {
			if r, ok := sent(se.move(x, y)); !ok {
				return r, want
			}
			s.pause(40)
		}
		dx, _ := f("dx")
		dy, _ := f("dy")
		if r, ok := sent(se.scroll(dx, dy)); !ok {
			return r, want
		}
		return good("Scrolled."), want

	case "type":
		text, _ := a["text"].(string)
		if text == "" {
			return bad("type needs text."), want
		}
		runes := []rune(text)
		for i := 0; i < len(runes); i += 20 {
			if r, ok := sent(se.text(string(runes[i:min(i+20, len(runes))]))); !ok {
				return r, want
			}
			s.pause(30)
		}
		return good("Typed %d characters.", len(runes)), want

	case "key":
		keys, _ := a["keys"].(string)
		presses, ok := combo(keys)
		if !ok {
			return bad("Unknown key or shortcut. Examples: enter, esc, tab, cmd+space, ctrl+alt+t, f5."), want
		}
		for _, p := range presses {
			if r, ok := sent(se.key(p)); !ok {
				return r, want
			}
			s.pause(25)
		}
		return good("Pressed %s.", keys), want
	}
	return bad("Unknown tool."), ""
}

func (s *server) open() []string {
	var out []string
	for n := range s.sessions {
		out = append(out, n)
	}
	sort.Strings(out)
	return out
}

// status says, in words an agent and a person can both read, which computers
// there are and what may be done with each.
func (s *server) status(cfg config) string {
	list, err := findComputers(cfg)
	var lines []string
	if err != nil {
		lines = append(lines, fmt.Sprint(err))
	}
	for _, c := range list {
		line := c.Name
		if c.OS != "" {
			line += " (" + c.OS + ")"
		}
		switch cfg.access(c.Name) {
		case accessOff:
			line += ": off for agents"
		case accessSee:
			line += ": see only"
		case accessControl:
			line += ": see and control"
		}
		switch {
		case cfg.access(c.Name) == accessOff:
		case !c.Online:
			line += ", not online"
		case !c.Answers:
			line += ", the unafk host does not answer"
		default:
			if len(c.Screens) > 1 {
				var ids []string
				for _, d := range c.Screens {
					ids = append(ids, fmt.Sprintf("%d %s %d×%d", d.ID, d.Name, d.W, d.H))
				}
				line += ", screens: " + strings.Join(ids, "; ")
			} else {
				line += ", ready"
			}
		}
		if s.sessions[c.Name] != nil && s.sessions[c.Name].why() == "" {
			line += ", open"
		}
		lines = append(lines, line)
	}
	if len(list) == 0 && err == nil {
		lines = append(lines, "No computers found.")
	}
	if stopped() {
		lines = append(lines, "The user has stopped agents: nothing can be done until they run unafk-agent resume.")
	}
	return strings.Join(lines, "\n")
}
