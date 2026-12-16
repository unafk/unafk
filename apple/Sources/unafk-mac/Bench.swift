import Foundation
import UnafkKit

/// The command line side: the same session and measurements as the app, with
/// no window. Every line it prints is one JSON object, so a script or a
/// coding agent can read the result.
enum Bench {
    static let usage = """
    unafk-mac                          open the app
    unafk-mac hosts                    list this user's computers and which run the host
    unafk-mac displays <host>          list a host's screens
    unafk-mac bench <host> [options]   stream without a window and print measurements

    bench options:
      --seconds N     how long to stream (default 10)
      --height N      picture height to ask for (default 1440)
      --fps N         frames per second (default 60)
      --kbps N        bitrate (default 20000)
      --display N     screen id, 0 for the main one (default 0)
      --no-cursor     ask the host to leave the pointer out
      --probe N       measure input to picture N times; this moves the host's pointer
      --log PATH      write the log here instead of ~/Library/Logs/unafk-client/
      --quiet         print only the summary lines

    unafk-mac do <host> STEP...        control a computer: screenshot, mouse, keyboard
    unafk-mac drive <host>             the same, with steps read from standard input
    unafk-mac selftest                 check this build's own parsing

    <host> is a Tailscale address or name; 127.0.0.1 is the host on this Mac.
    """

    static func fail(_ s: String) -> Never {
        FileHandle.standardError.write((s + "\n").data(using: .utf8)!)
        exit(2)
    }

    static func run(_ args: [String]) -> Never {
        switch args.first {
        case "hosts": hosts()
        case "displays":
            guard args.count > 1 else { fail(usage) }
            displays(args[1])
        case "bench":
            guard args.count > 1 else { fail(usage) }
            bench(args[1], Array(args.dropFirst(2)))
        case "do", "drive":
            guard args.count > 1 else { fail(Drive.usage) }
            Drive.run(args[1], Array(args.dropFirst(2)), stdin: args[0] == "drive")
        case "selftest": SelfTest.run()
        case "mcp": MCP.run()
        default: fail(usage + "\n\n" + Drive.usage)
        }
    }

    private static func hosts() -> Never {
        let (list, problem) = Tailnet.devices()
        if let problem { FileHandle.standardError.write((problem + "\n").data(using: .utf8)!) }
        func line(_ c: Computer) {
            var d: [String: Any] = ["name": c.name, "address": c.address, "os": c.os, "online": c.online, "host": c.answers ?? false, "ssh": c.ssh ?? false]
            if let direct = c.direct { d["direct"] = direct }
            if let ms = c.ms { d["connect_ms"] = ms }
            print(jsonLine(d))
        }
        let pending = list.filter { $0.answers == nil }
        list.filter { $0.answers != nil }.forEach(line)
        var left = pending.count
        if left == 0 { exit(0) }
        let lock = NSLock()
        Tailnet.check(pending) { c in
            lock.lock()
            line(c)
            left -= 1
            if left == 0 { exit(0) }
            lock.unlock()
        }
        dispatchMain()
    }

    private static func displays(_ host: String) -> Never {
        HostCommand.displays(host: host) { r in
            switch r {
            case .failure(let e): fail(e.localizedDescription)
            case .success(let (list, reply)):
                for d in list {
                    print(jsonLine(["id": d.id, "name": d.name ?? "", "w": d.w, "h": d.h, "main": d.main ?? false,
                                    "virtual": d.virtual ?? false] as [String: Any]))
                }
                print(jsonLine(["connect_ms": reply.connectMs, "answer_ms": reply.totalMs] as [String: Any]))
                exit(0)
            }
        }
        dispatchMain()
    }

    private static func bench(_ host: String, _ opts: [String]) -> Never {
        var req = StreamRequest()
        var seconds = 10.0, probes = 0, quiet = false
        var path: String?
        var i = 0
        func value() -> String {
            i += 1
            guard i < opts.count else { fail("\(opts[i - 1]) needs a value") }
            return opts[i]
        }
        while i < opts.count {
            switch opts[i] {
            case "--seconds": seconds = Double(value()) ?? 10
            case "--height": req.height = Int(value()) ?? 1440
            case "--fps": req.fps = Int(value()) ?? 60
            case "--kbps": req.kbps = Int(value()) ?? 20000
            case "--display": req.display = UInt32(value()) ?? 0
            case "--no-cursor": req.cursor = false
            case "--probe": probes = Int(value()) ?? 0
            case "--log": path = value()
            case "--quiet": quiet = true
            default: fail("unknown option \(opts[i])\n\n" + usage)
            }
            i += 1
        }
        let log = SessionLog(host: host, path: path, echo: !quiet)
        let s = StreamSession(host: host, request: req, log: log)
        var probeDone = probes == 0
        var timeUp = false
        let q = DispatchQueue(label: "unafk.bench")
        func maybeStop() { if probeDone && timeUp { s.stop() } }
        s.onHeader = { h in
            guard h.w != nil else { return }
            q.asyncAfter(deadline: .now() + seconds) { timeUp = true; maybeStop() }
            if probes > 0 {
                // Let the stream settle before timing anything.
                q.asyncAfter(deadline: .now() + 2) {
                    LatencyProbe(session: s).run(count: probes) { _, _ in q.async { probeDone = true; maybeStop() } }
                }
            }
        }
        s.onEnd = { why in
            log.close()
            if quiet, let u = log.url, let text = try? String(contentsOf: u) {
                for l in text.split(separator: "\n") where l.contains("\"ev\":\"summary\"") || l.contains("\"ev\":\"probe_summary\"") || l.contains("\"ev\":\"error\"") {
                    print(l)
                }
            }
            if let u = log.url { FileHandle.standardError.write("log: \(u.path)\n".data(using: .utf8)!) }
            exit(why == "stopped" ? 0 : 1)
        }
        s.start(info: ["client": "unafk-mac \(appVersion) bench"])
        dispatchMain()
    }
}
