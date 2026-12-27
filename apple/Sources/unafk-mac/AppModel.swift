import AppKit
import SwiftUI
import UnafkKit

/// A picture quality the user can pick by name.
struct Preset: Identifiable, Equatable {
    let name: String
    let height: Int
    let fps: Int
    let kbps: Int
    var id: String { name }

    static let all = [
        Preset(name: "Full · 2160p 60", height: 2160, fps: 60, kbps: 40000),
        Preset(name: "Sharp · 1440p 60", height: 1440, fps: 60, kbps: 20000),
        Preset(name: "Balanced · 1080p 60", height: 1080, fps: 60, kbps: 12000),
        Preset(name: "Light · 720p 30", height: 720, fps: 30, kbps: 4000),
    ]
}

final class AppModel: ObservableObject {
    @Published var computers = [Computer]()
    @Published var tailscaleProblem: String?
    @Published var address = ""
    @Published var connected: String?
    @Published var status = "Pick a computer."
    @Published var hud = ""
    @Published var showStats = true
    @Published var sound = false { didSet { applySound() } }
    @Published var displays = [HostDisplay]()
    @Published var display: UInt32 = 0
    @Published var preset = Preset.all.first { $0.name == UserDefaults.standard.string(forKey: "preset") } ?? Preset.all[1] {
        didSet { UserDefaults.standard.set(preset.name, forKey: "preset") }
    }
    /// The computer chosen in the list, and the screens it offers.
    @Published var selected: String?
    @Published var optionDisplays = [HostDisplay]()
    @Published var optionDisplay: UInt32 = 0
    /// True from Connect until the user is back at the list.
    @Published var inSession = false
    @Published var live = false
    @Published var attempt = 0
    @Published var listed = false
    @Published var fullScreen = false
    @Published var liveFacts = ""
    @Published var pictureFacts = ""
    @Published var rows = [(String, String, Bool)]()
    @Published var gaps = [Double](repeating: 0, count: 24)
    private var sessionHost = ""

    /// What assistants on this Mac may do through the app; off at every start.
    @Published var assistantAccess = AssistantAccess.off { didSet { assistant.apply(assistantAccess) } }
    /// The last thing an assistant did, or what setting one up said.
    @Published var assistantNote = ""
    private lazy var assistant = AssistantServer(model: self)
    private let frameLock = NSLock()
    private var frame: CVPixelBuffer?

    /// The newest decoded picture, for an assistant's screenshot.
    func latestFrame() -> CVPixelBuffer? {
        frameLock.lock()
        defer { frameLock.unlock() }
        return frame
    }

    func stopAssistant() { assistant.stop() }
    private var probeRow: (String, String, Bool)?

    var sessionName: String { computers.first { $0.address == sessionHost }?.name ?? sessionHost }
    var displayName: String { displays.first { $0.id == display }?.name ?? "" }
    var optionDisplayName: String { optionDisplays.first { $0.id == optionDisplay }?.name ?? "Main screen" }

    func select(_ address: String) {
        guard selected != address else { return }
        selected = address
        optionDisplays = []
        optionDisplay = 0
        HostCommand.displays(host: address, timeout: 3) { r in
            DispatchQueue.main.async {
                if case .success(let (list, _)) = r, self.selected == address { self.optionDisplays = list }
            }
        }
    }
    @Published var probe = ""
    @Published var probing = false
    @Published var logURL: URL?

    let video = VideoView(frame: .zero)
    private(set) var session: StreamSession?
    private var audio: HostAudio?
    private var header = ""
    private var retries = 0
    private var began = Date()
    private var retry: DispatchWorkItem?

    func refresh() {
        DispatchQueue.global().async {
            let (list, problem) = Tailnet.devices()
            DispatchQueue.main.async {
                self.tailscaleProblem = problem
                self.listed = true
                // Keep what earlier checks found until the new answers come in.
                self.computers = list.map { c in
                    guard c.answers == nil, let old = self.computers.first(where: { $0.address == c.address }) else { return c }
                    var c = c
                    c.answers = old.answers
                    c.ms = old.ms
                    if c.ssh == nil { c.ssh = old.ssh }
                    return c
                }
            }
            Tailnet.check(list) { c in
                DispatchQueue.main.async {
                    if let i = self.computers.firstIndex(where: { $0.address == c.address }) { self.computers[i] = c }
                    // Start on the first computer that answers, so Connect is one key away.
                    if self.selected == nil, c.answers == true, c.address != "127.0.0.1" { self.select(c.address) }
                }
            }
        }
    }

    func connect(_ host: String, display: UInt32 = 0, again: Bool = false) {
        let host = host.trimmingCharacters(in: .whitespaces)
        guard !host.isEmpty else { return }
        disconnect()
        if !again { retries = 0 }
        sessionHost = host
        inSession = true
        attempt = again ? retries : 0
        status = again ? "Connection lost. Trying again…" : "Connecting to \(computers.first { $0.address == host }?.name ?? host)…"
        self.display = display
        var req = StreamRequest()
        req.height = preset.height
        req.fps = preset.fps
        req.kbps = preset.kbps
        req.display = display
        let log = SessionLog(host: host)
        logURL = log.url
        let s = StreamSession(host: host, request: req, log: log)
        session = s
        video.session = s
        connected = host
        s.onHeader = { [weak self] h in
            DispatchQueue.main.async {
                guard let self, self.session === s, let w = h.w, let ht = h.h else { return }
                self.display = h.display ?? display
                self.header = "\(w)×\(ht) @ \(h.fps ?? 0)" + (h.screen == false ? " · " + (h.why.flatMap { $0.isEmpty ? nil : $0 } ?? "no screen access on the computer") : "")
                    + (h.control == false ? " · no control" : "")
                self.pictureFacts = "\(w)×\(ht) · \(h.fps ?? 0)"
                self.status = ""
                self.live = true
                self.attempt = 0
                self.began = Date()
                self.video.window?.makeFirstResponder(self.video)
            }
        }
        s.onFrame = { [weak self] pb, t in
            guard let self else { return }
            self.frameLock.lock()
            self.frame = pb
            self.frameLock.unlock()
            self.video.show(pb, t)
        }
        s.metrics.onStats = { [weak self] d in
            let text = AppModel.hudText(d)
            DispatchQueue.main.async {
                guard let self, self.session === s else { return }
                self.hud = self.header + "\n" + text
                self.take(d)
            }
        }
        s.onEnd = { [weak self] why in
            DispatchQueue.main.async {
                guard let self, self.session === s else { return }
                // Only a session that got as far as a picture is worth trying
                // again: a refusal or a wrong address will not get better.
                let refused = s.header?.w == nil
                // Another viewer opening the same screen ends this session.
                // If both kept coming back they would take it from each other
                // for ever, so only a session that lasted counts as a fresh start.
                if !refused, Date().timeIntervalSince(self.began) > 15 { self.retries = 0 }
                self.teardown()
                self.status = why == "stopped" ? "Disconnected." : why
                if why != "stopped", !refused, self.retries < 5 {
                    self.retries += 1
                    let again = DispatchWorkItem { [weak self] in self?.connect(host, display: display, again: true) }
                    self.retry = again
                    self.status = why + "\nTrying again…"
                    self.attempt = self.retries
                    DispatchQueue.main.asyncAfter(deadline: .now() + Double(self.retries), execute: again)
                }
            }
        }
        let c = computers.first { $0.address == host }
        var info: [String: Any] = ["client": "unafk-mac \(appVersion)", "os": c?.os ?? ""]
        if let direct = c?.direct { info["direct"] = direct }
        s.start(info: info)
        loadDisplays()
        applySound()
    }

    func disconnect() {
        retry?.cancel()
        retry = nil
        inSession = false
        attempt = 0
        guard let s = session else { status = ""; return }
        teardown()
        s.stop()
        status = ""
        refresh()
    }

    private func teardown() {
        session = nil
        video.session = nil
        video.clear()
        audio?.stop()
        audio = nil
        connected = nil
        live = false
        frameLock.lock()
        frame = nil
        frameLock.unlock()
        probeRow = nil
        rows = []
        gaps = [Double](repeating: 0, count: 24)
        hud = ""
        probing = false
    }

    private func applySound() {
        audio?.stop()
        audio = nil
        if sound, let host = connected {
            audio = HostAudio()
            audio?.start(host: host)
        }
    }

    func loadDisplays() {
        guard let host = connected else { return }
        HostCommand.displays(host: host) { r in
            DispatchQueue.main.async {
                if case .success(let (list, _)) = r, self.connected == host { self.displays = list }
            }
        }
    }

    func measure() {
        guard let s = session, !probing else { return }
        probing = true
        probe = "Measuring… the pointer on the computer will jump."
        LatencyProbe(session: s).run(count: 20) { samples, misses in
            let a = samples.map(\.arrivedMs).sorted(), d = samples.map(\.decodedMs).sorted()
            DispatchQueue.main.async {
                self.probing = false
                if !a.isEmpty { self.probeRow = ("Input to picture", String(format: "%.0f ms", d[d.count / 2]), false) }
                if a.isEmpty {
                    self.probe = "No change seen. Is the pointer in the picture?"
                } else {
                    self.probe = String(format: "Input to picture, %d samples%@\narrived: median %.0f ms, worst %.0f ms\ndecoded: median %.0f ms, worst %.0f ms",
                                        a.count, misses > 0 ? ", \(misses) missed" : "", a[a.count / 2], a.last!, d[d.count / 2], d.last!)
                }
            }
        }
    }

    /// Turns one second of measurements into what the bar and the panel show.
    private func take(_ d: [String: Any]) {
        func v(_ k: String, _ f: String) -> Double { ((d[k] as? [String: Any])?[f] as? Double) ?? 0 }
        let ms = computers.first { $0.address == sessionHost }?.ms
        var facts = [String]()
        if let ms { facts.append(String(format: "%.0f ms", ms)) }
        facts.append(String(format: "%.0f fps", d["fps"] as? Double ?? 0))
        facts.append(String(format: "%.0f Mbit", (d["kbps"] as? Double ?? 0) / 1000))
        liveFacts = facts.joined(separator: " · ")
        var r = [(String, String, Bool)]()
        if let probeRow { r.append(probeRow) }
        r.append(("Frame gap, worst", String(format: "%.0f ms", v("gap_ms", "max")), v("gap_ms", "max") > 40))
        r.append(("Frame wait", String(format: "%.1f ms", v("wait_ms", "avg")), v("wait_ms", "avg") > 8))
        r.append(("Decode", String(format: "%.1f ms", v("decode_ms", "avg")), false))
        r.append(("To screen", String(format: "%.1f ms", v("show_ms", "avg")), false))
        let skipped = d["skipped"] as? Int ?? 0
        r.append(("Skipped", "\(skipped)", skipped > 0))
        rows = r
        gaps = Array((gaps + [v("gap_ms", "max")]).suffix(24))
    }

    static func hudText(_ d: [String: Any]) -> String {
        func v(_ k: String, _ f: String) -> Double { ((d[k] as? [String: Any])?[f] as? Double) ?? 0 }
        var s = String(format: "%.0f fps · %.1f Mbit/s\n", d["fps"] as? Double ?? 0, (d["kbps"] as? Double ?? 0) / 1000)
        s += String(format: "gap    %5.1f avg %5.1f max\n", v("gap_ms", "avg"), v("gap_ms", "max"))
        s += String(format: "wait   %5.1f avg %5.1f max\n", v("wait_ms", "avg"), v("wait_ms", "max"))
        s += String(format: "decode %5.1f avg %5.1f max\n", v("decode_ms", "avg"), v("decode_ms", "max"))
        s += String(format: "show   %5.1f avg %5.1f max", v("show_ms", "avg"), v("show_ms", "max"))
        if let e = d["errors"] as? Int, e > 0 { s += "\n\(e) decode errors" }
        if let k = d["skipped"] as? Int, k > 0 { s += "\n\(k) frames skipped" }
        return s
    }
}
