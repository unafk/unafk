import Foundation
import UnafkKit

/// Checks that need no host: the stream splitter, key names and JSON output.
/// The command line tools alone have no XCTest, so this stands in for it.
enum SelfTest {
    static func run() -> Never {
        var failures = 0
        func check(_ name: String, _ ok: Bool) {
            if !ok { failures += 1 }
            print("\(ok ? "ok  " : "FAIL") \(name)")
        }

        // A stream of: SPS, PPS, key picture in two slices, SEI, then two
        // one-slice pictures, with both start code lengths.
        let units: [[UInt8]] = [
            [0x67, 1, 2, 3], [0x68, 4, 5],
            [0x65, 0x88, 9, 9, 9], [0x65, 0x08, 7, 7],
            [0x06, 1, 1],
            [0x41, 0x9A, 5, 5, 0, 0, 3, 1], [0x41, 0x9B, 6],
            [0x09, 0xF0],
        ]
        var stream = [UInt8]()
        for (i, u) in units.enumerated() { stream += (i % 2 == 0 ? [0, 0, 0, 1] : [0, 0, 1]) + u }
        for chunk in [1, 2, 3, 5, 7, 64, stream.count] {
            let sp = AnnexBSplitter()
            var got = [[UInt8]]()
            var next = [(Int, Bool)]()
            var off = 0
            while off < stream.count {
                let end = min(stream.count, off + chunk)
                sp.feed(Data(stream[off..<end]), at: UInt64(off + 1)) { nal, _, t, first in
                    got.append(Array(nal))
                    next.append((t, first))
                }
                off = end
            }
            // The last unit has nothing after it to end it.
            check("splitter, \(chunk)-byte chunks: units", got == Array(units.dropLast()))
            check("splitter, \(chunk)-byte chunks: what follows",
                  next.map(\.0) == [8, 5, 5, 6, 1, 1, 9] && next[1].1 && !next[2].1 && next[4].1 && next[5].1)
        }

        check("key: letter", Keys.code("a") == 29 && Keys.code("Z") == 54)
        check("key: digit", Keys.code("0") == 7 && Keys.code("9") == 16)
        check("key: names", Keys.code("enter") == 66 && Keys.code("f12") == 142 && Keys.code("nope") == nil)
        let want: [Keys.Press] = [
            Keys.Press(code: 117, down: true, meta: 0x10000), Keys.Press(code: 59, down: true, meta: 0x10001),
            Keys.Press(code: 44, down: true, meta: 0x10001), Keys.Press(code: 44, down: false, meta: 0x10001),
            Keys.Press(code: 59, down: false, meta: 0x10000), Keys.Press(code: 117, down: false, meta: 0),
        ]
        let gotCombo: [Keys.Press]? = Keys.combo("cmd+shift+p")
        check("combo: cmd+shift+p", gotCombo == want)
        check("combo: lone modifier", Keys.combo("super")?.count == 2)
        check("combo: unknown", Keys.combo("cmd+nope") == nil && Keys.combo("p+cmd") == nil && Keys.combo("") == nil)

        let arr: [Any] = [1, true, 2.25]
        let obj: [String: Any] = ["t": 1.5, "ev": "x", "b": "a\"b\n", "a": arr]
        let line: String = jsonLine(obj)
        let expect: String = "{\"ev\":\"x\",\"t\":1.50,\"a\":[1,true,2.25],\"b\":\"a\\\"b\\n\"}"
        check("json: order and escapes", line == expect)
        check("json: whole doubles", jsonLine(60.0) == "60" && jsonLine(Double.nan) == "null")

        var pc = Computer(name: "a", address: "192.0.2.1", os: "linux")
        let old = try? JSONDecoder().decode(StreamHeader.self, from: Data(#"{"w":1920,"h":1080,"screen":false}"#.utf8))
        let new = try? JSONDecoder().decode(StreamHeader.self, from: Data(#"{"w":1920,"h":1080,"screen":false,"why":"no monitor"}"#.utf8))
        check("header: why", old?.screen == false && old?.why == nil && new?.why == "no monitor")
        check("computer: checking", pc.openable && pc.detail == "LINUX · CHECKING…")
        pc.answers = false
        pc.ssh = true
        check("computer: terminal only", pc.openable && pc.terminalOnly && pc.detail == "LINUX · TERMINAL ONLY")
        pc.ssh = false
        check("computer: neither", !pc.openable && pc.detail == "LINUX · NO HOST")
        pc.answers = true
        pc.ms = 12
        check("computer: host", pc.openable && !pc.terminalOnly && pc.detail == "LINUX · HOST INSTALLED · 12 MS")
        check("ssh: target", pc.sshTarget == "192.0.2.1")
        check("ssh: user names", SSH.valid("kim") && SSH.valid("a.b-c_d") && !SSH.valid("") && !SSH.valid("-oProxyCommand=x")
              && !SSH.valid("a b") && !SSH.valid("a@b") && !SSH.valid(String(repeating: "a", count: 65)))

        print(failures == 0 ? "all passed" : "\(failures) failed")
        exit(failures == 0 ? 0 : 1)
    }
}
