import Foundation
import Network
import UnafkKit

/// A computer on the tailnet that may run the host.
struct Computer: Identifiable, Equatable {
    var id: String { address }
    var name: String
    var address: String
    var os: String
    var online = true
    var direct: Bool?
    /// Time to open a connection to the host, about one round trip. Nil until
    /// the host has answered.
    var ms: Double?
    /// Whether the host answers there; nil while that is being checked.
    var answers: Bool?
    /// Its Tailscale name, which SSH is given when there is one.
    var dns = ""
    /// Whether SSH answers there; nil while that is being checked.
    var ssh: Bool?

    var isComputer: Bool { ["macos", "linux", "windows"].contains(os.lowercased()) }
    /// Worth offering to open: an online computer that runs the host or
    /// answers SSH, or may.
    var openable: Bool { online && isComputer && !(answers == false && ssh == false) }
    /// No host there, but a terminal can be opened.
    var terminalOnly: Bool { answers == false && ssh == true }
    var sshTarget: String { dns.isEmpty ? address : dns }

    var detail: String { facts(time: true) }
    /// The same without the connection time, for a row that also has a button.
    var brief: String { facts(time: false) }

    private func facts(time: Bool) -> String {
        var parts = [os.isEmpty ? "DEVICE" : os.uppercased()]
        if !online { parts.append("OFFLINE"); return parts.joined(separator: " · ") }
        if direct == false { parts.append("RELAY") }
        if !isComputer { return parts.joined(separator: " · ") }
        switch (answers, ssh) {
        case (true?, _):
            parts.append("HOST INSTALLED")
            if time, let ms { parts.append(String(format: "%.0f MS", ms)) }
        case (false?, true?): parts.append("TERMINAL ONLY")
        case (false?, false?): parts.append("NO HOST")
        default: parts.append("CHECKING…")
        }
        return parts.joined(separator: " · ")
    }
}

enum Tailnet {
    private static let clis = [
        "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
        "/opt/homebrew/bin/tailscale",
        "/usr/local/bin/tailscale",
    ]

    /// Every device on the tailnet, this Mac first, and what went wrong if
    /// Tailscale could not be asked. Says nothing yet about which run the host.
    static func devices() -> ([Computer], String?) {
        let me = Computer(name: "This Mac", address: "127.0.0.1", os: "macos", ssh: false)
        var st = localStatus()
        var problem: String?
        if st == nil { (st, problem) = cliStatus() }
        note("devices: \(st == nil ? "no answer" : "\((st?["Peer"] as? [String: Any])?.count ?? 0) peers, \(st?["BackendState"] as? String ?? "?")")\(problem.map { ", " + $0 } ?? "")")
        guard let st else { return ([me], problem) }
        if let state = st["BackendState"] as? String, state != "Running" {
            return ([me], "Tailscale is not connected (\(state)). Open Tailscale and sign in.")
        }
        var list = [Computer]()
        for (_, v) in (st["Peer"] as? [String: Any] ?? [:]) {
            guard let n = v as? [String: Any], let ip = (n["TailscaleIPs"] as? [String])?.first else { continue }
            let online = n["Online"] as? Bool ?? false
            var c = Computer(name: n["HostName"] as? String ?? ip, address: ip, os: n["OS"] as? String ?? "", online: online)
            if online { c.direct = !((n["CurAddr"] as? String) ?? "").isEmpty }
            if let dns = n["DNSName"] as? String { c.dns = dns.hasSuffix(".") ? String(dns.dropLast()) : dns }
            if !online || !c.isComputer {
                c.answers = false
                c.ssh = false
            } else if !((n["sshHostKeys"] as? [String]) ?? []).isEmpty {
                c.ssh = true // Tailscale SSH is on there
            }
            list.append(c)
        }
        list.sort { ($0.online ? 0 : 1, $0.name.lowercased()) < ($1.online ? 0 : 1, $1.name.lowercased()) }
        return ([me] + list, nil)
    }

    /// Tailscale's own local API, which the app and its command line tool
    /// use. Asked first because the tool can hang when the app is busy.
    /// One line in `~/Library/Logs/unafk-client/app.log`, for finding out why
    /// a list is empty on a Mac nobody can look at.
    static func note(_ text: String) {
        let dir = NSHomeDirectory() + "/Library/Logs/unafk-client"
        try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        let line = "\(ISO8601DateFormatter().string(from: Date())) \(appVersion) \(text)\n"
        if let h = FileHandle(forWritingAtPath: dir + "/app.log") {
            h.seekToEndOfFile(); h.write(Data(line.utf8)); try? h.close()
        } else {
            try? line.write(toFile: dir + "/app.log", atomically: true, encoding: .utf8)
        }
    }

    private static func localStatus() -> [String: Any]? {
        let fm = FileManager.default
        var dirs = ["/Library/Tailscale"]
        let groups = NSHomeDirectory() + "/Library/Group Containers"
        for g in (try? fm.contentsOfDirectory(atPath: groups)) ?? [] where g.hasSuffix("io.tailscale.ipn.macos") {
            dirs.append(groups + "/" + g)
        }
        for dir in dirs {
            do { _ = try fm.contentsOfDirectory(atPath: dir) } catch {
                if fm.fileExists(atPath: dir) { note("local api: cannot read Tailscale's folder: \(error.localizedDescription)") }
            }
            for f in (try? fm.contentsOfDirectory(atPath: dir)) ?? [] where f.hasPrefix("sameuserproof-") {
                let parts = f.split(separator: "-", maxSplits: 2).map(String.init)
                guard parts.count == 3, let port = Int(parts[1]),
                      let url = URL(string: "http://127.0.0.1:\(port)/localapi/v0/status") else { continue }
                var req = URLRequest(url: url, timeoutInterval: 4)
                let auth = Data((":" + parts[2]).utf8).base64EncodedString()
                req.setValue("Basic " + auth, forHTTPHeaderField: "Authorization")
                let done = DispatchSemaphore(value: 0)
                var found: [String: Any]?
                URLSession.shared.dataTask(with: req) { data, resp, error in
                    note("local api: port \(port), status \((resp as? HTTPURLResponse)?.statusCode ?? 0)\(error.map { ", " + $0.localizedDescription } ?? "")")
                    if let data { found = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] }
                    done.signal()
                }.resume()
                _ = done.wait(timeout: .now() + 5)
                if let found, found["BackendState"] != nil { return found }
            }
        }
        return nil
    }

    private static func cliStatus() -> ([String: Any]?, String?) {
        guard let cli = clis.first(where: { FileManager.default.isExecutableFile(atPath: $0) }) else {
            return (nil, "Tailscale is not installed on this Mac. Install it and sign in to see your devices.")
        }
        let p = Process()
        p.executableURL = URL(fileURLWithPath: cli)
        p.arguments = ["status", "--json"]
        let out = Pipe(), err = Pipe()
        p.standardOutput = out
        p.standardError = err
        p.standardInput = FileHandle.nullDevice
        // Without this the app's binary may start as a second copy of the app.
        p.environment = ProcessInfo.processInfo.environment.merging(["TAILSCALE_BE_CLI": "1"]) { _, new in new }
        guard (try? p.run()) != nil else { return (nil, "Could not run Tailscale's command line tool.") }
        var timedOut = false
        let killer = DispatchWorkItem { timedOut = true; p.terminate() }
        DispatchQueue.global().asyncAfter(deadline: .now() + 6, execute: killer)
        let data = out.fileHandleForReading.readDataToEndOfFile()
        let complaint = String(data: err.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8) ?? ""
        p.waitUntilExit()
        killer.cancel()
        note("tool: \(cli), exit \(p.terminationStatus), \(data.count) bytes\(timedOut ? ", timed out" : "") \(complaint.prefix(200))")
        if timedOut { return (nil, "Tailscale did not answer. Quit Tailscale, open it again, then press refresh.") }
        guard let st = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else {
            let why = complaint.split(separator: "\n").first.map(String.init) ?? "it gave no answer"
            return (nil, "Tailscale did not list your devices: \(why)")
        }
        return (st, nil)
    }

    /// Asks each computer for its displays, and whether SSH answers there.
    /// The ones that answer the first run the host. `each` is called once
    /// per computer, when both are known.
    static func check(_ list: [Computer], each: @escaping (Computer) -> Void) {
        for c in list where c.answers == nil {
            let lock = NSLock()
            var c = c
            var left = c.ssh == nil ? 2 : 1
            func done(_ change: (inout Computer) -> Void) {
                lock.lock()
                change(&c)
                left -= 1
                let result = left == 0 ? c : nil
                lock.unlock()
                if let result { each(result) }
            }
            HostCommand.displays(host: c.address, timeout: 3) { r in
                done { c in
                    c.answers = false
                    if case .success(let (_, reply)) = r {
                        c.answers = true
                        c.ms = reply.connectMs
                    }
                }
            }
            if c.ssh == nil { answers(c.address, port: 22, timeout: 3) { ok in done { $0.ssh = ok } } }
        }
    }

    /// Whether something accepts a connection there in time.
    static func answers(_ host: String, port: UInt16, timeout: Double, _ result: @escaping (Bool) -> Void) {
        let conn = NWConnection(host: NWEndpoint.Host(host), port: NWEndpoint.Port(rawValue: port)!, using: .tcp)
        let queue = DispatchQueue(label: "unafk.answers")
        var told = false
        func tell(_ ok: Bool) {
            guard !told else { return }
            told = true
            conn.cancel()
            result(ok)
        }
        conn.stateUpdateHandler = { state in
            switch state {
            case .ready: tell(true)
            case .failed, .cancelled: tell(false)
            default: break
            }
        }
        conn.start(queue: queue)
        queue.asyncAfter(deadline: .now() + timeout) { tell(false) }
    }
}
