import CoreMedia
import Foundation
import Network
import VideoToolbox

/// Splits an Annex B byte stream into NAL units.
///
/// A NAL unit ends where the next start code begins, so a unit is only handed
/// on once the next one's first bytes are here. The caller is told when the
/// unit's last byte actually arrived, to show how long that took.
public final class AnnexBSplitter {
    public init() {}
    private var buf = [UInt8]()
    private var scan = 0
    private var nal = -1       // index of the current unit's first byte; -1 before the first start code
    private var boundary = 0   // bytes before this index came in earlier chunks
    private var prevAt: UInt64 = 0

    /// - Parameter emit: the unit, when its last byte arrived, the type of the
    ///   unit that follows, and whether that one starts a new picture.
    public func feed(_ data: Data, at: UInt64, emit: (ArraySlice<UInt8>, UInt64, Int, Bool) -> Void) {
        boundary = buf.count
        buf.append(contentsOf: data)
        let n = buf.count
        while scan + 3 <= n {
            if buf[scan] == 0 && buf[scan + 1] == 0 && buf[scan + 2] == 1 {
                // The next unit's header and first payload byte say whether the
                // picture before it is complete.
                guard scan + 5 <= n else { break }
                if nal >= 0 {
                    var end = scan
                    while end > nal && buf[end - 1] == 0 { end -= 1 }
                    emit(buf[nal..<end], end <= boundary ? prevAt : at, Int(buf[scan + 3] & 0x1F), buf[scan + 4] & 0x80 != 0)
                }
                nal = scan + 3
                scan += 3
            } else {
                scan += 1
            }
        }
        let drop = nal >= 0 ? nal : max(0, scan - 2)
        if drop > 0 {
            buf.removeFirst(drop)
            scan -= drop
            boundary = max(0, boundary - drop)
            if nal >= 0 { nal = 0 }
        }
        boundary = buf.count
        prevAt = at
    }

    /// Bytes held while waiting for a unit to end. A real unit is far smaller
    /// than a few megabytes, so much more than that means this is not H.264.
    public var pending: Int { buf.count }
}

/// One video connection to a host: connects, decodes, measures, and carries
/// input the other way.
public final class StreamSession {
    public let host: String
    public let request: StreamRequest
    public let log: SessionLog
    public let metrics: Metrics

    /// All three are called on background queues.
    public var onHeader: ((StreamHeader) -> Void)?
    public var onFrame: ((CVPixelBuffer, FrameTiming) -> Void)?
    public var onEnd: ((String) -> Void)?

    public private(set) var header: StreamHeader?
    var probe: LatencyProbe?

    private let q = DispatchQueue(label: "unafk.session")
    private var conn: NWConnection?
    private var startNs: UInt64 = 0
    private var ended = false
    private var head = Data()
    private var headerDone = false
    private let splitter = AnnexBSplitter()

    private var sps: [UInt8]?
    private var pps: [UInt8]?
    private var format: CMVideoFormatDescription?
    private var decoder: VTDecompressionSession?
    private var au = [UInt8]()
    private var auKey = false
    private var auHasPicture = false
    private var auArrived: UInt64 = 0
    private var frameIndex = 0
    private var lastArrived: UInt64 = 0

    public init(host: String, request: StreamRequest = StreamRequest(), log: SessionLog) {
        self.host = host
        self.request = request
        self.log = log
        metrics = Metrics(log: log)
    }

    public func start(info: [String: Any] = [:]) {
        q.async { [self] in
            startNs = nowNs()
            var d = info
            d["host"] = host
            d["request"] = ["h": request.height, "fps": request.fps, "kbps": request.kbps,
                            "display": request.display, "cursor": request.cursor] as [String: Any]
            log.event("start", d)
            let tcp = NWProtocolTCP.Options()
            tcp.noDelay = true
            tcp.connectionTimeout = 8
            let c = NWConnection(host: NWEndpoint.Host(host), port: NWEndpoint.Port(rawValue: unafkPort)!,
                                 using: NWParameters(tls: nil, tcp: tcp))
            conn = c
            c.stateUpdateHandler = { [weak self] st in
                guard let self, !self.ended else { return }
                switch st {
                case .ready:
                    self.log.event("connected", ["ms": ms(self.startNs, nowNs())])
                    self.sendLine(self.request.line)
                    self.receive()
                    // A host starts its capture before it answers, which
                    // takes a second or two. Much longer means it never will.
                    self.q.asyncAfter(deadline: .now() + 15) { [weak self] in
                        guard let self, !self.ended, !self.headerDone else { return }
                        self.finish("The computer did not answer.", error: true)
                    }
                case .failed(let e), .waiting(let e):
                    self.finish("Could not reach \(self.host): \(e.localizedDescription)", error: true)
                default: break
                }
            }
            c.start(queue: q)
        }
    }

    public func stop() {
        q.async { self.finish("stopped") }
    }

    private func finish(_ why: String, error: Bool = false) {
        if ended { return }
        ended = true
        conn?.cancel()
        conn = nil
        if let d = decoder { VTDecompressionSessionInvalidate(d) }
        decoder = nil
        if error { log.event("error", ["message": why]) }
        if headerDone { metrics.finish() }
        log.event("end", ["reason": why])
        onEnd?(why)
    }

    // MARK: Input

    private func sendLine(_ s: String) {
        conn?.send(content: (s + "\n").data(using: .utf8), completion: .contentProcessed { _ in })
    }

    private func send(_ s: String) {
        q.async { if !self.ended && self.headerDone { self.sendLine(s) } }
    }

    private func f(_ v: Double) -> String { String(format: "%.5f", v) }

    /// Positions are 0–1 across the streamed display.
    public func move(x: Double, y: Double) { send("{\"t\":\"m\",\"x\":\(f(x)),\"y\":\(f(y))}") }

    /// Button 0 is left, 1 right, 2 middle.
    public func button(_ b: Int, down: Bool, x: Double, y: Double) {
        send("{\"t\":\"b\",\"b\":\(b),\"d\":\(down),\"x\":\(f(x)),\"y\":\(f(y))}")
    }

    public func scroll(dx: Double, dy: Double) { send("{\"t\":\"s\",\"dx\":\(f(dx)),\"dy\":\(f(dy))}") }

    /// `code` is an Android key code and `meta` an Android meta state, which
    /// is what every host expects.
    public func key(_ code: Int, down: Bool, meta: Int) { send("{\"t\":\"k\",\"c\":\(code),\"d\":\(down),\"m\":\(meta)}") }

    public func text(_ s: String) { send("{\"t\":\"u\",\"s\":\(jsonLine(s))}") }

    // MARK: Receiving

    private func receive() {
        conn?.receive(minimumIncompleteLength: 1, maximumLength: 1 << 18) { [weak self] data, _, complete, error in
            guard let self, !self.ended else { return }
            if let data, !data.isEmpty { self.got(data, at: nowNs()) }
            if self.ended { return }
            if complete || error != nil {
                self.finish(self.headerDone ? "The computer closed the connection." : "The computer did not answer.", error: !self.headerDone)
                return
            }
            self.receive()
        }
    }

    private func got(_ data: Data, at: UInt64) {
        if headerDone {
            splitter.feed(data, at: at, emit: nal)
            if splitter.pending > 32 << 20 { finish("The computer sent a picture this app cannot read.", error: true) }
            return
        }
        head.append(data)
        guard let nl = head.firstIndex(of: 0x0A) else {
            if head.count > 1 << 16 { finish("The computer sent something that is not an unafk answer.", error: true) }
            return
        }
        let line = head[head.startIndex..<nl]
        let rest = head[head.index(after: nl)...]
        guard let h = try? JSONDecoder().decode(StreamHeader.self, from: line) else {
            finish("The computer sent something that is not an unafk answer.", error: true)
            return
        }
        header = h
        if h.error != nil || h.ended == true || h.w == nil {
            let why: String
            switch h.error {
            case "paused": why = "The host is paused on that computer."
            case "ended": why = "The session was ended at the computer."
            case let e?: why = e
            default: why = "The computer refused the connection."
            }
            log.event("header", ["error": h.error ?? "refused"])
            onHeader?(h)
            finish(why, error: true)
            return
        }
        headerDone = true
        var fields: [String: Any] = [
            "ms": ms(startNs, at), "w": h.w ?? 0, "h": h.h ?? 0, "fps": h.fps ?? 0, "display": h.display ?? 0,
            "screen": h.screen ?? false, "control": h.control ?? false, "nopointer": h.nopointer ?? false,
        ]
        if let why = h.why, !why.isEmpty { fields["why"] = why }
        log.event("header", fields)
        metrics.begin(at: startNs)
        onHeader?(h)
        if !rest.isEmpty { splitter.feed(Data(rest), at: at, emit: nal) }
    }

    private func nal(_ b: ArraySlice<UInt8>, at: UInt64, nextType: Int, nextStartsPicture: Bool) {
        guard let first = b.first else { return }
        let type = Int(first & 0x1F)
        switch type {
        case 7:
            let v = Array(b)
            if sps != v { sps = v; format = nil }
        case 8:
            let v = Array(b)
            if pps != v { pps = v; format = nil }
        case 1, 5:
            var len = UInt32(b.count).bigEndian
            withUnsafeBytes(of: &len) { au.append(contentsOf: $0) }
            au.append(contentsOf: b)
            auKey = auKey || type == 5
            auHasPicture = true
            auArrived = at
        default:
            break // SEI, access unit delimiters, filler
        }
        // A picture may come as several slices. It is complete when what
        // follows is not another slice of the same picture.
        let moreSlices = (nextType == 1 || nextType == 5) && !nextStartsPicture
        if auHasPicture && !moreSlices { submit() }
    }

    private func submit() {
        defer {
            au.removeAll(keepingCapacity: true)
            auKey = false
            auHasPicture = false
        }
        guard let sps, let pps else { return }
        if format == nil {
            var fmt: CMVideoFormatDescription?
            let st = sps.withUnsafeBufferPointer { s in
                pps.withUnsafeBufferPointer { p -> OSStatus in
                    let ptrs = [s.baseAddress!, p.baseAddress!]
                    let sizes = [s.count, p.count]
                    return CMVideoFormatDescriptionCreateFromH264ParameterSets(
                        allocator: kCFAllocatorDefault, parameterSetCount: 2, parameterSetPointers: ptrs,
                        parameterSetSizes: sizes, nalUnitHeaderLength: 4, formatDescriptionOut: &fmt)
                }
            }
            guard st == noErr, let fmt else {
                log.event("error", ["message": "bad parameter sets", "status": Int(st)])
                return
            }
            format = fmt
            if let d = decoder { VTDecompressionSessionInvalidate(d) }
            decoder = nil
        }
        guard let format else { return }
        if decoder == nil {
            // BGRA on an IOSurface: a layer can show it as it is, and the
            // latency probe can read its pixels.
            let attrs: [CFString: Any] = [
                kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_32BGRA,
                kCVPixelBufferIOSurfacePropertiesKey: [:] as CFDictionary,
            ]
            var s: VTDecompressionSession?
            let st = VTDecompressionSessionCreate(
                allocator: kCFAllocatorDefault, formatDescription: format, decoderSpecification: nil,
                imageBufferAttributes: attrs as CFDictionary, outputCallback: nil, decompressionSessionOut: &s)
            guard st == noErr, let s else {
                log.event("error", ["message": "no decoder", "status": Int(st)])
                return
            }
            VTSessionSetProperty(s, key: kVTDecompressionPropertyKey_RealTime, value: kCFBooleanTrue)
            decoder = s
            if !auKey { return } // a new decoder has to start at a key frame
        }
        guard let decoder else { return }

        let n = au.count
        var bb: CMBlockBuffer?
        guard CMBlockBufferCreateWithMemoryBlock(
            allocator: kCFAllocatorDefault, memoryBlock: nil, blockLength: n, blockAllocator: kCFAllocatorDefault,
            customBlockSource: nil, offsetToData: 0, dataLength: n, flags: kCMBlockBufferAssureMemoryNowFlag,
            blockBufferOut: &bb) == kCMBlockBufferNoErr, let bb else { return }
        _ = au.withUnsafeBytes { CMBlockBufferReplaceDataBytes(with: $0.baseAddress!, blockBuffer: bb, offsetIntoDestination: 0, dataLength: n) }
        var sb: CMSampleBuffer?
        var sizes = [n]
        guard CMSampleBufferCreateReady(
            allocator: kCFAllocatorDefault, dataBuffer: bb, formatDescription: format, sampleCount: 1,
            sampleTimingEntryCount: 0, sampleTimingArray: nil, sampleSizeEntryCount: 1, sampleSizeArray: &sizes,
            sampleBufferOut: &sb) == noErr, let sb else { return }

        var t = FrameTiming()
        t.index = frameIndex
        t.bytes = n
        t.key = auKey
        t.arrivedNs = auArrived
        t.submittedNs = nowNs()
        t.gapMs = lastArrived == 0 ? 0 : ms(lastArrived, auArrived)
        frameIndex += 1
        lastArrived = auArrived
        if t.gapMs > 1000 { log.event("stall", ["ms": t.gapMs]) }

        let st = VTDecompressionSessionDecodeFrame(
            decoder, sampleBuffer: sb, flags: [._EnableAsynchronousDecompression], infoFlagsOut: nil
        ) { [weak self] status, _, image, _, _ in
            guard let self else { return }
            guard status == noErr, let image else {
                self.metrics.decodeError()
                return
            }
            var done = t
            done.decodedNs = nowNs()
            self.metrics.frame(done)
            self.probe?.frame(image, done)
            self.onFrame?(image, done)
        }
        if st != noErr {
            metrics.decodeError()
            if st == kVTInvalidSessionErr { self.decoder = nil }
        }
    }
}
