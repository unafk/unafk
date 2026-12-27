import Foundation

public let unafkPort: UInt16 = 47800

/// Monotonic time in nanoseconds. Every measurement uses this clock.
public func nowNs() -> UInt64 { DispatchTime.now().uptimeNanoseconds }

func ms(_ from: UInt64, _ to: UInt64) -> Double { to >= from ? Double(to - from) / 1e6 : 0 }

/// The first line of a video connection.
public struct StreamRequest {
    public var height = 1440
    public var fps = 60
    public var kbps = 20000
    public var display: UInt32 = 0
    public var cursor = true
    public init() {}

    var line: String {
        "{\"h\":\(height),\"fps\":\(fps),\"kbps\":\(kbps),\"display\":\(display),\"cursor\":\(cursor)}"
    }
}

/// The host's answer to a video connection, or its refusal.
public struct StreamHeader: Decodable {
    public var w: Int?
    public var h: Int?
    public var fps: Int?
    public var display: UInt32?
    public var screen: Bool?
    public var control: Bool?
    public var nopointer: Bool?
    /// With `screen:false`: why the host shows a test pattern, in words for the user. Newer hosts only.
    public var why: String?
    public var error: String?
    public var ended: Bool?
}

public struct HostDisplay: Decodable, Identifiable {
    public var id: UInt32
    public var name: String?
    public var w: Int
    public var h: Int
    public var main: Bool?
    public var virtual: Bool?
    public var seen: Bool?
    public var x: Double?
    public var y: Double?
    public var pw: Double?
    public var ph: Double?

    public var label: String {
        let n = (name?.isEmpty == false) ? name! : "Screen \(id)"
        return "\(n) · \(w)×\(h)" + (main == true ? " · main" : "") + (virtual == true ? " · virtual" : "")
    }
}

struct DisplayList: Decodable { var displays: [HostDisplay] }

/// Writes a value as compact JSON with stable key order ("ev" and "t" first),
/// and decimals with a point whatever the locale.
public func jsonLine(_ v: Any) -> String {
    switch v {
    case let b as Bool: return b ? "true" : "false"
    case let i as Int: return String(i)
    case let i as UInt32: return String(i)
    case let i as UInt64: return String(i)
    case let d as Double:
        if !d.isFinite { return "null" }
        return d == d.rounded() && abs(d) < 1e15 ? String(Int64(d)) : String(format: "%.2f", d)
    case let s as String:
        var out = "\""
        for u in s.unicodeScalars {
            switch u {
            case "\"": out += "\\\""
            case "\\": out += "\\\\"
            case "\n": out += "\\n"
            case "\r": out += "\\r"
            case "\t": out += "\\t"
            default:
                if u.value < 0x20 { out += String(format: "\\u%04x", u.value) } else { out.unicodeScalars.append(u) }
            }
        }
        return out + "\""
    case let a as [Any]: return "[" + a.map(jsonLine).joined(separator: ",") + "]"
    case let d as [String: Any]:
        let first = ["ev", "t"]
        let keys = first.filter { d[$0] != nil } + d.keys.filter { !first.contains($0) }.sorted()
        return "{" + keys.map { jsonLine($0) + ":" + jsonLine(d[$0]!) }.joined(separator: ",") + "}"
    default: return "null"
    }
}
