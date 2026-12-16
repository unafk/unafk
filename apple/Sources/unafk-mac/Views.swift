import SwiftUI
import UnafkKit

/// The colours of the unafk apps and website.
enum Ink {
    static func hex(_ v: UInt32) -> Color {
        Color(red: Double((v >> 16) & 0xFF) / 255, green: Double((v >> 8) & 0xFF) / 255, blue: Double(v & 0xFF) / 255)
    }
    static let bg = hex(0x0E0F11), surface = hex(0x17191C), surface2 = hex(0x212429), line = hex(0x2C3036)
    static let text = hex(0xF3F4F6), muted = hex(0x9AA1AB), faint = hex(0x5E5E5B)
    static let accent = hex(0xFF5A36), accentSoft = hex(0x3A1E17)
    static let ok = hex(0x4ADE80), warn = hex(0xFFC81F), err = hex(0xFF4B3E), ink = hex(0x161616)
}

/// Small capital letters in the fixed-width face, for facts about a thing.
struct Fact: View {
    let text: String
    var color = Ink.muted
    var size: CGFloat = 10
    init(_ text: String, color: Color = Ink.muted, size: CGFloat = 10) {
        self.text = text
        self.color = color
        self.size = size
    }
    var body: some View {
        Text(text.uppercased()).font(.system(size: size, weight: .medium, design: .monospaced)).tracking(1.1).foregroundColor(color)
    }
}

struct VideoHolder: NSViewRepresentable {
    let view: VideoView
    func makeNSView(context: Context) -> VideoView { view }
    func updateNSView(_ nsView: VideoView, context: Context) {}
}

struct ContentView: View {
    @ObservedObject var m: AppModel

    var body: some View {
        Group {
            if m.inSession { SessionView(m: m) } else { ComputersView(m: m) }
        }
        .frame(minWidth: 940, minHeight: 600)
        .background(Ink.bg)
        .ignoresSafeArea()
        .preferredColorScheme(.dark)
        .onAppear { m.refresh() }
    }
}

// MARK: Computers

struct ComputersView: View {
    @ObservedObject var m: AppModel

    var body: some View {
        VStack(spacing: 0) {
            ZStack { Fact("unafk", size: 11) }
                .frame(maxWidth: .infinity).frame(height: 44)
                .overlay(Rectangle().fill(Ink.line).frame(height: 1), alignment: .bottom)
            HStack(spacing: 0) {
                ComputerList(m: m).frame(width: 400)
                Rectangle().fill(Ink.line).frame(width: 1)
                ComputerDetail(m: m)
            }
        }
    }
}

struct ComputerList: View {
    @ObservedObject var m: AppModel
    @State private var showOthers = false
    @State private var showAddress = false

    private var main: [Computer] { m.computers.filter(\.openable) }
    private var others: [Computer] { m.computers.filter { !$0.openable } }

    private var summary: String {
        let ready = m.computers.filter { $0.answers == true }.count
        let off = m.computers.filter { $0.isComputer && !$0.online }.count
        var s = "Tailnet · \(ready) ready"
        if off > 0 { s += " · \(off) offline" }
        return s
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            HStack(alignment: .top) {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Your computers").font(.system(size: 26, weight: .semibold)).foregroundColor(Ink.text)
                    Fact(summary)
                }
                Spacer()
                Button { m.refresh() } label: {
                    Image(systemName: "arrow.clockwise").font(.system(size: 12, weight: .semibold))
                        .foregroundColor(Ink.muted).frame(width: 28, height: 28)
                        .background(Ink.surface).cornerRadius(6)
                }
                .buttonStyle(.plain).help("Look again")
            }
            ScrollView {
                VStack(spacing: 8) {
                    if let problem = m.tailscaleProblem {
                        Notice(tag: "Tailscale", color: Ink.warn, symbol: "wifi.slash", title: "Tailscale is not answering",
                               text: problem, button: "Open Tailscale") {
                            NSWorkspace.shared.open(URL(fileURLWithPath: "/Applications/Tailscale.app"))
                        }
                    } else if m.listed && !m.computers.contains(where: { $0.answers != false && $0.address != "127.0.0.1" }) {
                        Notice(tag: "List", color: Ink.muted, symbol: "display.trianglebadge.exclamationmark",
                               title: "No computer runs the host yet",
                               text: "Install unafk host on the computer you want to reach. It takes a minute.",
                               button: "How to install the host") {
                            if let u = URL(string: "https://unafk.app") { NSWorkspace.shared.open(u) }
                        }
                    }
                    ForEach(main) { c in
                        ComputerRow(c: c, selected: m.selected == c.address,
                                    terminal: c.answers == true && c.ssh == true ? { SSH.open(c) } : nil)
                            .onTapGesture { m.select(c.address) }
                    }
                    if !others.isEmpty {
                        Button { showOthers.toggle() } label: { OthersRow(count: others.count, open: showOthers) }
                            .buttonStyle(.plain)
                        if showOthers {
                            ForEach(others) { c in ComputerRow(c: c, selected: false).opacity(0.45) }
                        }
                    }
                }
            }
            if showAddress {
                HStack(spacing: 8) {
                    TextField("Address or name", text: $m.address)
                        .textFieldStyle(.plain).foregroundColor(Ink.text)
                        .padding(.horizontal, 10).padding(.vertical, 8)
                        .background(Ink.surface).cornerRadius(6)
                        .overlay(RoundedRectangle(cornerRadius: 6).stroke(Ink.line))
                        .onSubmit { m.connect(m.address) }
                    Button("Open") { m.connect(m.address) }.buttonStyle(Outline())
                }
            }
            if !m.assistantNote.isEmpty { Fact(m.assistantNote, color: Ink.warn) }
            VStack(spacing: 10) {
                HStack(spacing: 8) {
                    AssistantButton(m: m)
                    Spacer()
                    Button { showAddress.toggle() } label: { Fact("Other address", color: Ink.faint) }.buttonStyle(.plain)
                }
                HStack(spacing: 8) {
                    Circle().fill(m.tailscaleProblem == nil ? Ink.ok : Ink.warn).frame(width: 7, height: 7)
                    Fact(m.tailscaleProblem == nil ? "Tailscale connected" : "Tailscale not connected")
                    Spacer()
                    Fact("v\(appVersion)", color: Ink.faint)
                }
            }
        }
        .padding(EdgeInsets(top: 26, leading: 24, bottom: 18, trailing: 24))
    }
}

func symbol(for os: String) -> String {
    switch os.lowercased() {
    case "macos": return "desktopcomputer"
    case "linux": return "server.rack"
    case "windows": return "pc"
    case "ios", "android": return "iphone"
    default: return "shippingbox"
    }
}

struct ComputerRow: View {
    let c: Computer
    let selected: Bool
    /// Opens a terminal there, on rows that offer one beside the screen.
    var terminal: (() -> Void)?

    var body: some View {
        HStack(spacing: 14) {
            Image(systemName: symbol(for: c.os)).font(.system(size: 17))
                .foregroundColor(selected ? Ink.accent : Ink.text).frame(width: 24)
            VStack(alignment: .leading, spacing: 4) {
                Text(c.name).font(.system(size: 15, weight: .medium)).foregroundColor(Ink.text)
                Fact(terminal == nil ? c.detail : c.brief, color: c.direct == false && c.online ? Ink.warn : Ink.muted)
                    .lineLimit(1).minimumScaleFactor(0.8)
            }
            Spacer()
            if let terminal {
                Button(action: terminal) {
                    Image(systemName: "terminal").font(.system(size: 12, weight: .semibold)).foregroundColor(Ink.text)
                        .padding(.horizontal, 9).padding(.vertical, 7)
                    .overlay(RoundedRectangle(cornerRadius: 6).stroke(Ink.line))
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain).help("Open a terminal on \(c.name)")
            }
            if c.openable { Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold)).foregroundColor(Ink.faint) }
        }
        .padding(.horizontal, 14).padding(.vertical, 12)
        .background(selected ? Ink.surface2 : Ink.surface)
        .cornerRadius(8)
        .overlay(RoundedRectangle(cornerRadius: 8).stroke(selected ? Ink.accent : Ink.line))
        .contentShape(Rectangle())
    }
}

struct OthersRow: View {
    let count: Int
    let open: Bool

    var body: some View {
        HStack(spacing: 14) {
            Image(systemName: "iphone").font(.system(size: 16)).foregroundColor(Ink.muted).frame(width: 24)
            VStack(alignment: .leading, spacing: 4) {
                Text(count == 1 ? "1 other device" : "\(count) other devices").font(.system(size: 14)).foregroundColor(Ink.muted)
                Fact("Offline, or no host and no terminal", color: Ink.faint)
            }
            Spacer()
            Image(systemName: open ? "chevron.up" : "chevron.down").font(.system(size: 11, weight: .semibold)).foregroundColor(Ink.faint)
        }
        .padding(.horizontal, 14).padding(.vertical, 12)
        .overlay(RoundedRectangle(cornerRadius: 8).stroke(Ink.line, style: StrokeStyle(lineWidth: 1, dash: [4, 4])))
        .contentShape(Rectangle())
    }
}

struct Notice: View {
    let tag: String
    let color: Color
    let symbol: String
    let title: String
    let text: String
    let button: String
    let action: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Fact(tag, color: color)
            Image(systemName: symbol).font(.system(size: 22)).foregroundColor(color)
            Text(title).font(.system(size: 17, weight: .semibold)).foregroundColor(Ink.text)
            Text(text).font(.system(size: 13)).foregroundColor(Ink.muted).fixedSize(horizontal: false, vertical: true)
            Button(button, action: action).buttonStyle(Outline())
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(18)
        .background(Ink.surface).cornerRadius(10)
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(Ink.line))
    }
}

struct Outline: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.font(.system(size: 14, weight: .medium)).foregroundColor(Ink.text)
            .padding(.horizontal, 16).padding(.vertical, 9)
            .background(configuration.isPressed ? Ink.surface2 : Color.clear).cornerRadius(8)
            .overlay(RoundedRectangle(cornerRadius: 8).stroke(Ink.line))
            .contentShape(Rectangle())
    }
}

struct Primary: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.font(.system(size: 16, weight: .semibold)).foregroundColor(Ink.ink)
            .padding(.horizontal, 28).padding(.vertical, 13)
            .background(Ink.accent.opacity(configuration.isPressed ? 0.8 : 1)).cornerRadius(8)
            .contentShape(Rectangle())
    }
}

struct ComputerDetail: View {
    @ObservedObject var m: AppModel

    var body: some View {
        if let c = m.computers.first(where: { $0.address == m.selected }) {
            VStack(alignment: .leading, spacing: 22) {
                ZStack {
                    LinearGradient(colors: [Ink.hex(0x1B1F26), Ink.hex(0x101215)], startPoint: .topLeading, endPoint: .bottomTrailing)
                    Image(systemName: symbol(for: c.os)).font(.system(size: 84, weight: .ultraLight)).foregroundColor(Ink.line)
                }
                .frame(maxWidth: .infinity).frame(minHeight: 160, maxHeight: 300)
                .cornerRadius(10)
                .overlay(RoundedRectangle(cornerRadius: 10).stroke(Ink.line))
                VStack(alignment: .leading, spacing: 6) {
                    Text(c.name).font(.system(size: 30, weight: .semibold)).foregroundColor(Ink.text)
                    Fact(c.detail)
                }
                if c.terminalOnly {
                    Text("unafk host is not installed on this computer, so its screen cannot be shown. It answers SSH, so you can open a terminal.")
                        .font(.system(size: 13)).foregroundColor(Ink.muted).fixedSize(horizontal: false, vertical: true)
                } else {
                HStack(spacing: 12) {
                    Choice(label: "Screen", value: m.optionDisplayName) {
                        [("Main screen", m.optionDisplay == 0, { m.optionDisplay = 0 })]
                            + m.optionDisplays.map { d in (d.label, m.optionDisplay == d.id, { m.optionDisplay = d.id }) }
                    }
                    Choice(label: "Picture", value: m.preset.name) {
                        Preset.all.map { p in (p.name, m.preset == p, { m.preset = p }) }
                    }
                    Choice(label: "Sound", value: m.sound ? "On" : "Off") {
                        [("On", m.sound, { m.sound = true }), ("Off", !m.sound, { m.sound = false })]
                    }
                }
                }
                Spacer(minLength: 0)
                HStack(spacing: 12) {
                    if c.terminalOnly {
                        Button { SSH.open(c) } label: {
                            HStack(spacing: 10) { Text("Open terminal"); Text("↵").font(.system(size: 12, design: .monospaced)) }
                        }
                        .buttonStyle(Primary()).keyboardShortcut(.defaultAction)
                    } else {
                        Button { m.connect(c.address, display: m.optionDisplay) } label: {
                            HStack(spacing: 10) { Text("Connect"); Text("↵").font(.system(size: 12, design: .monospaced)) }
                        }
                        .buttonStyle(Primary()).keyboardShortcut(.defaultAction)
                        if c.ssh == true { Button("Terminal") { SSH.open(c) }.buttonStyle(Outline()) }
                    }
                    Spacer()
                    if c.answers == nil { Fact("Checking for the host…") }
                }
            }
            .padding(EdgeInsets(top: 26, leading: 32, bottom: 26, trailing: 32))
        } else {
            VStack(spacing: 10) {
                Image(systemName: "desktopcomputer").font(.system(size: 44, weight: .ultraLight)).foregroundColor(Ink.line)
                Text("Pick a computer.").font(.system(size: 15)).foregroundColor(Ink.muted)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }
}

/// SwiftUI's Menu draws its own label on the Mac, so a choice is a button
/// that opens a plain AppKit menu where the pointer is.
final class MenuAction: NSObject {
    let run: () -> Void
    init(_ run: @escaping () -> Void) { self.run = run }
    @objc func fire() { run() }
}

func popMenu(_ items: [(String, Bool, () -> Void)]) {
    let menu = NSMenu()
    for (title, on, run) in items {
        let a = MenuAction(run)
        let item = NSMenuItem(title: title, action: #selector(MenuAction.fire), keyEquivalent: "")
        item.target = a
        item.representedObject = a // the item holds its target weakly; this keeps it alive
        item.state = on ? .on : .off
        menu.addItem(item)
    }
    guard let event = NSApp.currentEvent, let view = NSApp.keyWindow?.contentView else { return }
    NSMenu.popUpContextMenu(menu, with: event, for: view)
}

struct Choice: View {
    let label: String
    let value: String
    let items: () -> [(String, Bool, () -> Void)]

    var body: some View {
        Button { popMenu(items()) } label: {
            VStack(alignment: .leading, spacing: 8) {
                Fact(label)
                HStack {
                    Text(value).font(.system(size: 15, weight: .medium)).foregroundColor(Ink.text).lineLimit(1)
                    Spacer()
                    Image(systemName: "chevron.up.chevron.down").font(.system(size: 10, weight: .semibold)).foregroundColor(Ink.muted)
                }
            }
            .padding(14)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Ink.surface).cornerRadius(8)
            .overlay(RoundedRectangle(cornerRadius: 8).stroke(Ink.line))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

// MARK: Assistants

/// The menu for what coding assistants on this Mac may do, and for setting
/// one up.
func popAssistantMenu(_ m: AppModel) {
    var items: [(String, Bool, () -> Void)] = AssistantAccess.allCases.map { a in
        ("Assistants: " + a.label, m.assistantAccess == a, { m.assistantAccess = a; m.assistantNote = "" })
    }
    items.append(("Add unafk to Claude Code", false, { m.addAssistant("claude") }))
    items.append(("Add unafk to Codex", false, { m.addAssistant("codex") }))
    items.append(("Copy the setup for another assistant", false, {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(AppModel.assistantConfig, forType: .string)
        m.assistantNote = "Setup copied."
    }))
    popMenu(items)
}

struct AssistantButton: View {
    @ObservedObject var m: AppModel

    var body: some View {
        Button { popAssistantMenu(m) } label: {
            Fact("Assistants · " + m.assistantAccess.label, color: m.assistantAccess == .off ? Ink.faint : Ink.warn)
        }
        .buttonStyle(.plain)
    }
}

// MARK: Session

struct SessionView: View {
    @ObservedObject var m: AppModel

    var body: some View {
        VStack(spacing: 0) {
            SessionBar(m: m)
            ZStack {
                VideoHolder(view: m.video)
                if !m.status.isEmpty { SessionMessage(m: m) }
                if m.showStats && m.connected != nil && m.status.isEmpty {
                    MeasurePanel(m: m)
                        .padding(16)
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomTrailing)
                }
            }
        }
    }
}

struct BarButton: View {
    let symbol: String
    var on = false
    let help: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol).font(.system(size: 12, weight: .medium))
                .foregroundColor(on ? Ink.accent : Ink.text).frame(width: 30, height: 28)
                .background(Ink.surface2).cornerRadius(6)
        }
        .buttonStyle(.plain).help(help)
    }
}

struct SessionBar: View {
    @ObservedObject var m: AppModel

    var body: some View {
        HStack(spacing: 12) {
            Circle().fill(m.live ? Ink.accent : Ink.faint).frame(width: 7, height: 7)
            Text(m.sessionName).font(.system(size: 14, weight: .semibold)).foregroundColor(Ink.text)
            if !m.displayName.isEmpty { Fact(m.displayName) }
            Spacer()
            if m.assistantAccess != .off {
                Fact(m.assistantNote.isEmpty ? (m.assistantAccess == .control ? "Assistants can control" : "Assistants can see") : m.assistantNote, color: Ink.warn)
            }
            if m.live { Fact(m.liveFacts, color: Ink.ok) }
            BarButton(symbol: "sparkles", on: m.assistantAccess != .off, help: "Assistants") { popAssistantMenu(m) }
            if m.displays.count > 1, let host = m.connected {
                BarButton(symbol: "display.2", help: "Screen") {
                    popMenu(m.displays.map { d in (d.label, m.display == d.id, { m.connect(host, display: d.id) }) })
                }
            }
            BarButton(symbol: m.sound ? "speaker.wave.2.fill" : "speaker.slash", on: m.sound, help: "Sound") { m.sound.toggle() }
            BarButton(symbol: "gauge.medium", on: m.showStats, help: "Measurements") { m.showStats.toggle() }
            BarButton(symbol: "arrow.up.left.and.arrow.down.right", help: "Full screen") { NSApp.keyWindow?.toggleFullScreen(nil) }
            Button { m.disconnect() } label: {
                Text("Disconnect").font(.system(size: 13, weight: .medium)).foregroundColor(Ink.accent)
                    .padding(.horizontal, 12).frame(height: 28).background(Ink.accentSoft).cornerRadius(6)
            }
            .buttonStyle(.plain)
        }
        .padding(.leading, m.fullScreen ? 14 : 84).padding(.trailing, 10)
        .frame(height: 44)
        .background(Ink.surface)
        .overlay(Rectangle().fill(Ink.line).frame(height: 1), alignment: .bottom)
    }
}

struct SessionMessage: View {
    @ObservedObject var m: AppModel

    var body: some View {
        VStack(spacing: 14) {
            if m.attempt > 0 {
                Fact("Session", color: Ink.warn)
                Text("Connection lost. Trying again…").font(.system(size: 20, weight: .semibold)).foregroundColor(Ink.text)
                Text("Attempt \(m.attempt) of 5.").font(.system(size: 14)).foregroundColor(Ink.muted)
                Button("Stop trying") { m.disconnect() }.buttonStyle(Outline())
            } else if m.connected != nil {
                ProgressView().controlSize(.small)
                Text(m.status).font(.system(size: 15)).foregroundColor(Ink.muted)
                Button("Cancel") { m.disconnect() }.buttonStyle(Outline())
            } else {
                Fact("Session", color: Ink.err)
                Text(m.status).font(.system(size: 20, weight: .semibold)).foregroundColor(Ink.text)
                    .multilineTextAlignment(.center).fixedSize(horizontal: false, vertical: true)
                Button("Back to computers") { m.disconnect() }.buttonStyle(Outline())
            }
        }
        .padding(40)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.black.opacity(0.72))
    }
}

struct MeasurePanel: View {
    @ObservedObject var m: AppModel

    var body: some View {
        VStack(alignment: .leading, spacing: 9) {
            HStack {
                Fact("Measure", color: Ink.text)
                Spacer()
                Fact(m.pictureFacts, color: Ink.faint)
            }
            ForEach(m.rows, id: \.0) { row in
                HStack {
                    Fact(row.0)
                    Spacer()
                    Fact(row.1, color: row.2 ? Ink.warn : Ink.text, size: 11)
                }
            }
            HStack(alignment: .bottom, spacing: 3) {
                ForEach(Array(m.gaps.enumerated()), id: \.offset) { _, g in
                    Rectangle().fill(g > 40 ? Ink.warn : Ink.faint)
                        .frame(maxWidth: .infinity).frame(height: max(2, min(36, g * 0.6)))
                }
            }
            .frame(height: 36, alignment: .bottom)
            Button { m.measure() } label: {
                Fact(m.probing ? "Measuring…" : "Measure input to picture", color: m.probing ? Ink.muted : Ink.accent)
            }
            .buttonStyle(.plain).disabled(m.probing)
            if let url = m.logURL {
                Button { NSWorkspace.shared.activateFileViewerSelecting([url]) } label: { Fact("Show this session's log", color: Ink.muted) }
                    .buttonStyle(.plain)
            }
        }
        .padding(14)
        .frame(width: 270)
        .background(Ink.bg.opacity(0.92)).cornerRadius(10)
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(Ink.line))
    }
}
