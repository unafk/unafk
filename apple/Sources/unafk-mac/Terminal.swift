import AppKit
import SwiftTerm

/// Terminals on other computers. Each is the Mac's own `ssh` in a window, so
/// the user's keys, agent, `~/.ssh/config` and Tailscale SSH work as they do
/// in any terminal.
enum SSH {
    private static var open = [TerminalWindow]()

    /// A name `ssh` can be given as the user: nothing that could be read as
    /// an option or as part of the address.
    static func valid(_ user: String) -> Bool {
        guard let first = user.unicodeScalars.first, user.count <= 64 else { return false }
        let rest = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "._-"))
        return first != "-" && first != "." && user.unicodeScalars.allSatisfy { rest.contains($0) && $0.isASCII }
    }

    /// The user name used on that computer last time.
    static func user(for c: Computer) -> String? {
        UserDefaults.standard.string(forKey: "ssh.user." + c.address)
    }

    /// Asks for the user name on that computer and remembers it. Nil when
    /// the user gave none.
    static func askUser(for c: Computer) -> String? {
        let alert = NSAlert()
        alert.messageText = "User name on \(c.name)"
        alert.informativeText = "The name you sign in with on that computer."
        let field = NSTextField(frame: NSRect(x: 0, y: 0, width: 240, height: 24))
        field.stringValue = user(for: c) ?? UserDefaults.standard.string(forKey: "ssh.user.last") ?? NSUserName()
        alert.accessoryView = field
        alert.addButton(withTitle: "Open terminal")
        alert.addButton(withTitle: "Cancel")
        alert.window.initialFirstResponder = field
        while alert.runModal() == .alertFirstButtonReturn {
            let name = field.stringValue.trimmingCharacters(in: .whitespaces)
            if valid(name) {
                UserDefaults.standard.set(name, forKey: "ssh.user." + c.address)
                UserDefaults.standard.set(name, forKey: "ssh.user.last")
                return name
            }
            alert.informativeText = "Use letters, digits, dot, dash and underscore only."
        }
        return nil
    }

    /// Opens a terminal on that computer, asking for the user name the first
    /// time.
    static func open(_ c: Computer) {
        guard let user = user(for: c).flatMap({ valid($0) ? $0 : nil }) ?? askUser(for: c) else { return }
        let w = TerminalWindow(c, user: user)
        open.append(w)
        w.onClose = { [weak w] in open.removeAll { $0 === w } }
    }
}

/// The terminal view, telling its window when `ssh` first says something
/// (which may be a question, not yet a session) and when it has ended.
final class SSHView: LocalProcessTerminalView {
    var onOutput: (() -> Void)?
    var onEnd: ((Int32?) -> Void)?

    override func dataReceived(slice: ArraySlice<UInt8>) {
        super.dataReceived(slice: slice)
        if let onOutput {
            self.onOutput = nil
            onOutput()
        }
    }

    override func processTerminated(_ source: LocalProcess, exitCode: Int32?) {
        super.processTerminated(source, exitCode: exitCode)
        onEnd?(exitCode)
    }
}

final class TerminalWindow: NSObject, NSWindowDelegate {
    private let computer: Computer
    private var user: String
    private let window: NSWindow
    private let term = SSHView(frame: NSRect(x: 0, y: 0, width: 860, height: 520))
    private let status = NSTextField(labelWithString: "")
    private let who = NSButton(title: "", target: nil, action: nil)
    private let again = NSButton(title: "Reconnect", target: nil, action: nil)
    private var running = false
    var onClose: (() -> Void)?

    init(_ c: Computer, user: String) {
        computer = c
        self.user = user
        window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 860, height: 548),
                          styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: false)
        super.init()
        let bg = NSColor(red: 0x0E / 255, green: 0x0F / 255, blue: 0x11 / 255, alpha: 1)
        window.title = c.name
        window.appearance = NSAppearance(named: .darkAqua)
        window.backgroundColor = bg
        window.isReleasedWhenClosed = false
        window.minSize = NSSize(width: 420, height: 260)
        window.delegate = self

        term.nativeBackgroundColor = bg
        term.nativeForegroundColor = NSColor(red: 0xF3 / 255, green: 0xF4 / 255, blue: 0xF6 / 255, alpha: 1)
        term.font = NSFont.monospacedSystemFont(ofSize: 13, weight: .regular)
        term.onEnd = { [weak self] code in DispatchQueue.main.async { self?.ended(code) } }

        status.font = NSFont.monospacedSystemFont(ofSize: 11, weight: .medium)
        status.textColor = NSColor(red: 0x9A / 255, green: 0xA1 / 255, blue: 0xAB / 255, alpha: 1)
        status.lineBreakMode = .byTruncatingTail
        for b in [who, again] {
            b.bezelStyle = .inline
            b.controlSize = .small
            b.target = self
        }
        who.action = #selector(changeUser)
        who.toolTip = "Sign in as someone else"
        again.action = #selector(reconnect)
        again.isHidden = true

        let bar = NSStackView(views: [status, NSView(), again, who])
        bar.orientation = .horizontal
        bar.spacing = 8
        bar.edgeInsets = NSEdgeInsets(top: 0, left: 12, bottom: 0, right: 10)
        let content = NSView(frame: NSRect(x: 0, y: 0, width: 860, height: 548))
        for v in [term, bar] as [NSView] {
            v.translatesAutoresizingMaskIntoConstraints = false
            content.addSubview(v)
        }
        NSLayoutConstraint.activate([
            term.topAnchor.constraint(equalTo: content.topAnchor, constant: 6),
            term.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 8),
            term.trailingAnchor.constraint(equalTo: content.trailingAnchor),
            term.bottomAnchor.constraint(equalTo: bar.topAnchor),
            bar.leadingAnchor.constraint(equalTo: content.leadingAnchor),
            bar.trailingAnchor.constraint(equalTo: content.trailingAnchor),
            bar.bottomAnchor.constraint(equalTo: content.bottomAnchor),
            bar.heightAnchor.constraint(equalToConstant: 28),
        ])
        window.contentView = content
        window.center()
        window.makeKeyAndOrderFront(nil)
        window.makeFirstResponder(term)
        start()
    }

    private func start() {
        running = true
        again.isHidden = true
        who.title = "\(user)@\(computer.name)"
        status.stringValue = "Connecting…"
        term.onOutput = { [weak self] in DispatchQueue.main.async { if self?.running == true { self?.status.stringValue = "" } } }
        var env = ProcessInfo.processInfo.environment
        env["TERM"] = "xterm-256color"
        term.startProcess(executable: "/usr/bin/ssh", args: ["-t", "\(user)@\(computer.sshTarget)"],
                          environment: env.map { "\($0.key)=\($0.value)" })
    }

    private func ended(_ code: Int32?) {
        running = false
        term.onOutput = nil
        status.stringValue = "Connection closed"
        again.isHidden = false
    }

    @objc private func reconnect() {
        guard !running else { return }
        term.feed(text: "\r\n")
        start()
        window.makeFirstResponder(term)
    }

    @objc private func changeUser() {
        guard let name = SSH.askUser(for: computer), name != user || !running else { return }
        user = name
        if running {
            // The old session's end must not be taken for the new one's.
            term.onEnd = nil
            term.terminate()
            term.onEnd = { [weak self] code in DispatchQueue.main.async { self?.ended(code) } }
        }
        term.feed(text: "\r\n")
        start()
        window.makeFirstResponder(term)
    }

    func windowWillClose(_ n: Notification) {
        term.onEnd = nil
        if running { term.terminate() }
        onClose?()
    }
}
