import CoreVideo
import Foundation
import UnafkKit

/// Controls a computer from the command line: look at its screen, move and
/// click, type. Made for scripts and coding agents; each step prints one JSON
/// line saying what happened.
enum Drive {
    static let usage = """
    unafk-mac do <host> [options] STEP...    run the steps, then disconnect
    unafk-mac drive <host> [options]         read steps from standard input, one per line

    steps:
      shot PATH                  save the screen as a PNG
      move X Y                   move the pointer
      click X Y [right|middle] [double]
      drag X1 Y1 X2 Y2
      scroll DX DY               at the pointer; positive DY scrolls up
      type TEXT                  type text as it is
      key COMBO                  a key or shortcut: enter, esc, cmd+space, ctrl+alt+t
      wait MS

    X and Y are pixels in the picture (as in a shot), or 0–1 with a decimal
    point for a fraction of the screen. With `do`, quote each step:
      unafk-mac do <host> 'click 640 400' 'type hello' 'key enter' 'wait 500' 'shot /tmp/a.png'

    options:
      --height N    picture height (default 1080)
      --display N   screen id, 0 for the main one
      --log PATH    write the session log here
    """

    private static var session: StreamSession!
    private static let lock = NSLock()
    private static var latest: (CVPixelBuffer, FrameTiming)?
    private static var size = (w: 0, h: 0)
    private static var ended: String?
    private static var pointer = (x: 0.5, y: 0.5)

    static func run(_ host: String, _ args: [String], stdin: Bool) -> Never {
        var req = StreamRequest()
        req.height = 1080
        req.fps = 30
        req.kbps = 12000
        var steps = [String]()
        var path: String?
        var i = 0
        while i < args.count {
            let a = args[i]
            if ["--height", "--display", "--log"].contains(a) {
                guard i + 1 < args.count else { Bench.fail("\(a) needs a value") }
                i += 1
                switch a {
                case "--height": req.height = Int(args[i]) ?? 1080
                case "--display": req.display = UInt32(args[i]) ?? 0
                default: path = args[i]
                }
            } else if a.hasPrefix("--") {
                Bench.fail("unknown option \(a)\n\n" + usage)
            } else {
                steps.append(a)
            }
            i += 1
        }
        if !stdin && steps.isEmpty { Bench.fail(usage) }

        let log = SessionLog(host: host, path: path)
        let s = StreamSession(host: host, request: req, log: log)
        session = s
        let ready = DispatchSemaphore(value: 0)
        var announced = false
        s.onHeader = { h in
            lock.lock()
            size = (h.w ?? 0, h.h ?? 0)
            lock.unlock()
        }
        s.onFrame = { pb, t in
            lock.lock()
            latest = (pb, t)
            let first = !announced
            announced = true
            lock.unlock()
            if first { ready.signal() }
        }
        s.onEnd = { why in
            lock.lock()
            ended = why
            lock.unlock()
            ready.signal()
        }
        s.start(info: ["client": "unafk-mac \(appVersion) drive"])

        Thread.detachNewThread {
            if ready.wait(timeout: .now() + 20) == .timedOut { stop(1, "no picture from \(host) in 20 s") }
            if let why = current(\.0) { stop(1, why) }
            let h = s.header
            var hello: [String: Any] = ["ok": true, "step": "connect", "w": h?.w ?? 0, "h": h?.h ?? 0, "display": h?.display ?? 0,
                                        "control": h?.control ?? false, "screen": h?.screen ?? false]
            if let why = h?.why, !why.isEmpty { hello["why"] = why }
            say(hello)
            var failed = false
            func one(_ line: String) {
                let line = line.trimmingCharacters(in: .whitespaces)
                if line.isEmpty || line.hasPrefix("#") { return }
                if let why = current(\.0) { stop(1, why) }
                if !step(line) { failed = true }
            }
            if stdin {
                while let line = readLine() { one(line) }
            } else {
                for line in steps {
                    one(line)
                    if failed { break } // later steps assume the earlier ones worked
                }
            }
            Thread.sleep(forTimeInterval: 0.15) // let the last input leave before closing
            stop(failed ? 1 : 0, nil)
        }
        dispatchMain()
    }

    private static func current<T>(_ k: KeyPath<(String?, Int), T>) -> T {
        lock.lock()
        defer { lock.unlock() }
        return (ended, 0)[keyPath: k]
    }

    private static func say(_ d: [String: Any]) {
        print(jsonLine(d))
        fflush(stdout)
    }

    private static func stop(_ code: Int32, _ why: String?) -> Never {
        if let why { say(["ok": false, "error": why]) }
        session.stop()
        Thread.sleep(forTimeInterval: 0.1)
        session.log.close()
        exit(code)
    }

    /// A position as the host wants it. Whole numbers are pixels in the
    /// picture; numbers with a decimal point are fractions of it.
    private static func pos(_ xs: String, _ ys: String) -> (Double, Double)? {
        guard let x = Double(xs), let y = Double(ys) else { return nil }
        lock.lock()
        let (w, h) = size
        lock.unlock()
        let fx = xs.contains(".") && x <= 1 ? x : x / Double(max(1, w))
        let fy = ys.contains(".") && y <= 1 ? y : y / Double(max(1, h))
        guard fx >= 0, fx <= 1, fy >= 0, fy <= 1 else { return nil }
        return (fx, fy)
    }

    private static func pause(_ ms: Int) { Thread.sleep(forTimeInterval: Double(ms) / 1000) }

    private static func step(_ line: String) -> Bool {
        let parts = line.split(separator: " ", maxSplits: 1).map(String.init)
        let verb = parts[0].lowercased()
        let rest = parts.count > 1 ? parts[1] : ""
        let a = rest.split(separator: " ").map(String.init)
        func bad(_ why: String) -> Bool {
            say(["ok": false, "step": verb, "error": why])
            return false
        }
        func needsControl() -> Bool { session.header?.control != false }
        let s = session!
        switch verb {
        case "shot":
            guard !rest.isEmpty else { return bad("shot needs a file path") }
            // Take a frame that arrived after this step began, so it shows
            // what the earlier steps did. A still screen may send none; then
            // the newest one is what the screen looks like.
            let began = nowNs()
            var pick: (CVPixelBuffer, FrameTiming)?
            for _ in 0..<40 {
                lock.lock()
                pick = latest
                lock.unlock()
                if let p = pick, p.1.arrivedNs > began + 250_000_000 { break }
                pause(25)
            }
            guard let (pb, t) = pick else { return bad("no picture yet") }
            let url = URL(fileURLWithPath: (rest as NSString).expandingTildeInPath)
            guard Snapshot.write(pb, to: url) else { return bad("could not write \(url.path)") }
            say(["ok": true, "step": verb, "path": url.path, "w": CVPixelBufferGetWidth(pb), "h": CVPixelBufferGetHeight(pb),
                 "age_ms": Double(nowNs() - t.arrivedNs) / 1e6])
        case "move":
            guard a.count == 2, let (x, y) = pos(a[0], a[1]) else { return bad("move X Y, inside the picture") }
            guard needsControl() else { return bad("that computer does not allow control") }
            s.move(x: x, y: y)
            pointer = (x, y)
            say(["ok": true, "step": verb])
        case "click":
            guard a.count >= 2, let (x, y) = pos(a[0], a[1]) else { return bad("click X Y [right|middle] [double], inside the picture") }
            guard needsControl() else { return bad("that computer does not allow control") }
            let extra = Set(a.dropFirst(2).map { $0.lowercased() })
            guard extra.isSubset(of: ["left", "right", "middle", "double"]) else { return bad("unknown word after the position") }
            let b = extra.contains("right") ? 1 : extra.contains("middle") ? 2 : 0
            s.move(x: x, y: y)
            pointer = (x, y)
            pause(40)
            for _ in 0..<(extra.contains("double") ? 2 : 1) {
                s.button(b, down: true, x: x, y: y)
                pause(40)
                s.button(b, down: false, x: x, y: y)
                pause(60)
            }
            say(["ok": true, "step": verb])
        case "drag":
            guard a.count == 4, let (x1, y1) = pos(a[0], a[1]), let (x2, y2) = pos(a[2], a[3]) else { return bad("drag X1 Y1 X2 Y2, inside the picture") }
            guard needsControl() else { return bad("that computer does not allow control") }
            s.move(x: x1, y: y1)
            pause(40)
            s.button(0, down: true, x: x1, y: y1)
            for i in 1...12 {
                pause(20)
                let f = Double(i) / 12
                s.move(x: x1 + (x2 - x1) * f, y: y1 + (y2 - y1) * f)
            }
            pause(40)
            s.button(0, down: false, x: x2, y: y2)
            pointer = (x2, y2)
            say(["ok": true, "step": verb])
        case "scroll":
            guard a.count == 2, let dx = Double(a[0]), let dy = Double(a[1]) else { return bad("scroll DX DY") }
            guard needsControl() else { return bad("that computer does not allow control") }
            s.scroll(dx: dx, dy: dy)
            say(["ok": true, "step": verb])
        case "type":
            guard !rest.isEmpty else { return bad("type needs text") }
            guard needsControl() else { return bad("that computer does not allow control") }
            // In pieces, so a long text does not arrive faster than the
            // computer takes it.
            var chunk = ""
            for ch in rest {
                chunk.append(ch)
                if chunk.count >= 20 { s.text(chunk); chunk = ""; pause(30) }
            }
            if !chunk.isEmpty { s.text(chunk) }
            pause(30)
            say(["ok": true, "step": verb, "chars": rest.count])
        case "key":
            guard a.count == 1, let presses = Keys.combo(a[0]) else { return bad("unknown key or shortcut: \(rest)") }
            guard needsControl() else { return bad("that computer does not allow control") }
            for p in presses {
                s.key(p.code, down: p.down, meta: p.meta)
                pause(25)
            }
            say(["ok": true, "step": verb])
        case "wait":
            guard a.count == 1, let n = Int(a[0]), n >= 0, n <= 600_000 else { return bad("wait MS") }
            pause(n)
            say(["ok": true, "step": verb])
        default:
            return bad("unknown step; see unafk-mac --help")
        }
        return true
    }
}
