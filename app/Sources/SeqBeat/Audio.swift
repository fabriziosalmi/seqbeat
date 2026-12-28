@preconcurrency import AVFoundation
import CSeqbeat
import CryptoKit
import Foundation

/// Audio held by the engine. Every clip that plays the file shares one handle; the
/// engine keeps its own references, so freeing this one never frees audio in use.
/// Short files are decoded whole at the engine rate; long ones are streamed from disk
/// at their own rate, with only a head in memory.
@MainActor
@Observable
final class SampleRef {
    enum Handle {
        case resident(OpaquePointer)
        case streamed(OpaquePointer)
    }

    let url: URL
    /// Frames and rate of what the engine plays: the decoded copy, or the file itself.
    let frames: Int
    let sampleRate: Double
    /// Engine rate when this was loaded.
    let engineRate: Double
    /// Mono peak envelope, one (min, max) pair per `peakBlock` frames. Empty until a
    /// streamed file has been scanned in the background.
    private(set) var mins: [Float]
    private(set) var maxs: [Float]
    /// Where the envelope of a streamed file came from ("cache" or "scan") and how long it
    /// took after loading, in ms. Nil for resident samples and until it is ready.
    var peaksInfo: (source: String, ms: Double)?
    /// Attacks, in seconds from the file start, where beats-mode slices start. Nil until
    /// a streamed file has been scanned.
    private(set) var onsets: [Double]?
    nonisolated static let peakBlock = 256
    nonisolated(unsafe) let handle: Handle
    /// Streamed: frames of the head, from the file start.
    let headLength: Int
    /// Streamed: sources with a head somewhere else in the file, for clips that start
    /// there (see `streamSource(covering:)`).
    @ObservationIgnored nonisolated(unsafe) var extraSources: [Range<Int>: OpaquePointer] = [:]

    init(url: URL, frames: Int, sampleRate: Double, engineRate: Double, mins: [Float], maxs: [Float], handle: Handle,
         headLength: Int = 0, onsets: [Double]? = nil) {
        self.onsets = onsets
        self.url = url
        self.frames = frames
        self.sampleRate = sampleRate
        self.engineRate = engineRate
        self.mins = mins
        self.maxs = maxs
        self.handle = handle
        self.headLength = headLength
    }

    deinit {
        switch handle {
        case .resident(let h): sb_sample_free(h)
        case .streamed(let h):
            DiskReader.shared.unregister(sb_stream_source_id(h))
            sb_stream_source_free(h)
        }
        for s in extraSources.values {
            DiskReader.shared.unregister(sb_stream_source_id(s))
            sb_stream_source_free(s)
        }
    }

    var name: String { url.deletingPathExtension().lastPathComponent }
    var seconds: Double { Double(frames) / sampleRate }
    var isStreamed: Bool { if case .streamed = handle { true } else { false } }

    func setPeaks(_ mins: [Float], _ maxs: [Float], onsets: [Double]?) {
        self.mins = mins
        self.maxs = maxs
        if let onsets {
            self.onsets = onsets
            NotificationCenter.default.post(name: SampleRef.onsetsReady, object: self)
        }
    }

    /// Posted with the sample as object when a streamed file's attacks are known.
    static let onsetsReady = Notification.Name("seqbeat.sample.onsetsReady")

    /// Length in ticks at `bpm` when played at its own speed.
    func ticks(bpm: Double) -> Int { Int((seconds * bpm / 60 * Double(PPQ)).rounded(.up)) }
}

struct SampleError: Error, CustomStringConvertible {
    let description: String
}

@MainActor
enum SampleLoader {
    /// Files up to this length are decoded whole into memory; longer ones are streamed.
    static let residentSeconds = 30.0
    static let extensions: Set<String> = ["wav", "wave", "aif", "aiff", "aifc", "caf", "mp3", "m4a", "aac", "flac"]

    private final class Weak { weak var ref: SampleRef?; init(_ r: SampleRef) { ref = r } }
    private static var cache: [URL: Weak] = [:]
    /// Peak scans of streamed files run one at a time, so they leave the disk to the reader.
    private static let peakQueue = DispatchQueue(label: "seqbeat.peaks", qos: .utility)

    static func isAudio(_ url: URL) -> Bool { extensions.contains(url.pathExtension.lowercased()) }

    /// Loads a file with the macOS decoders. `bpm` sizes the head of a streamed file:
    /// one and a quarter bars, and at least one second.
    static func load(_ url: URL, bpm: Double) throws -> SampleRef {
        let url = url.standardizedFileURL
        let rate = Engine.shared.sampleRate
        if let r = cache[url]?.ref, r.engineRate == rate { return r }
        let file: AVAudioFile
        do { file = try AVAudioFile(forReading: url) } catch {
            throw SampleError(description: "\(url.lastPathComponent): not a readable audio file")
        }
        guard file.length > 1 else { throw SampleError(description: "\(url.lastPathComponent) is empty") }
        let seconds = Double(file.length) / file.fileFormat.sampleRate
        let ref = try seconds <= residentSeconds ? resident(file, url: url, rate: rate) : streamed(file, url: url, rate: rate, bpm: bpm)
        cache[url] = Weak(ref)
        return ref
    }

    /// Decodes the whole file and resamples it to the engine rate.
    private static func resident(_ file: AVAudioFile, url: URL, rate: Double) throws -> SampleRef {
        let src = file.processingFormat
        guard let input = AVAudioPCMBuffer(pcmFormat: src, frameCapacity: AVAudioFrameCount(file.length)) else {
            throw SampleError(description: "\(url.lastPathComponent): out of memory")
        }
        try file.read(into: input)
        let channels = min(Int(src.channelCount), 2)
        guard let dst = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: rate,
                                      channels: AVAudioChannelCount(channels), interleaved: false) else {
            throw SampleError(description: "no output format at \(rate) Hz")
        }
        let buffer: AVAudioPCMBuffer
        if src.sampleRate == rate, Int(src.channelCount) == channels, src.commonFormat == .pcmFormatFloat32, !src.isInterleaved {
            buffer = input
        } else {
            buffer = try convert(input, to: dst, name: url.lastPathComponent)
        }
        let n = Int(buffer.frameLength)
        guard n > 1, let data = buffer.floatChannelData else { throw SampleError(description: "\(url.lastPathComponent) decoded to nothing") }
        let l = data[0]
        let r: UnsafeMutablePointer<Float>? = channels > 1 ? data[1] : nil
        guard let handle = sb_sample_new(l, r, UInt32(n)) else { throw SampleError(description: "\(url.lastPathComponent): engine refused the sample") }
        var peaks = Peaks()
        peaks.add(l, r, n)
        peaks.flush()
        let found = OnsetFinder(rate: rate)
        found.push(l, r, n)
        return SampleRef(url: url, frames: n, sampleRate: rate, engineRate: rate, mins: peaks.mins, maxs: peaks.maxs,
                         handle: .resident(handle), onsets: found.finish())
    }

    /// Decodes only the head and hands the rest to the disk reader. The engine plays
    /// the file at its own rate. A 16-bit PCM head is kept as 16-bit integers.
    private static func streamed(_ file: AVAudioFile, url: URL, rate: Double, bpm: Double) throws -> SampleRef {
        let fmt = file.processingFormat
        let fileRate = fmt.sampleRate
        let head = AVAudioFrameCount(min(Int(file.length), SampleRef.headFrames(bpm: bpm, rate: fileRate)))
        guard let buf = AVAudioPCMBuffer(pcmFormat: fmt, frameCapacity: head) else {
            throw SampleError(description: "\(url.lastPathComponent): out of memory")
        }
        try file.read(into: buf, frameCount: head)
        guard buf.frameLength == head, let data = buf.floatChannelData else {
            throw SampleError(description: "\(url.lastPathComponent): the start of the file did not decode")
        }
        let d = file.fileFormat.streamDescription.pointee
        let pcm16 = d.mFormatID == kAudioFormatLinearPCM && d.mBitsPerChannel == 16 && d.mFormatFlags & kAudioFormatFlagIsFloat == 0
        let r: UnsafeMutablePointer<Float>? = fmt.channelCount > 1 ? data[1] : nil
        guard let handle = sb_stream_source_new(Engine.shared.ptr, UInt64(file.length), fileRate, 0, data[0], r, head, pcm16) else {
            throw SampleError(description: "\(url.lastPathComponent): engine refused the stream")
        }
        DiskReader.shared.register(sb_stream_source_id(handle), url)
        let ref = SampleRef(url: url, frames: Int(file.length), sampleRate: fileRate, engineRate: rate, mins: [], maxs: [],
                            handle: .streamed(handle), headLength: Int(head))
        let blocks = (Int(file.length) + SampleRef.peakBlock - 1) / SampleRef.peakBlock
        let t0 = Date()
        peakQueue.async { [weak ref] in
            var source = "cache"
            var peaks = PeakCache.read(url, blocks: blocks)
            if peaks == nil {
                source = "scan"
                peaks = Peaks.scan(url)
                if let p = peaks, p.mins.count == blocks { PeakCache.write(url, p) }
            }
            guard let peaks else { return }
            let ms = Date().timeIntervalSince(t0) * 1000
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    ref?.setPeaks(peaks.mins, peaks.maxs, onsets: peaks.onsets)
                    ref?.peaksInfo = (source, ms)
                }
            }
        }
        return ref
    }

    /// A stream source of `url` whose head holds the file frames in `range`.
    static func headSource(_ url: URL, range: Range<Int>) -> OpaquePointer? {
        guard let file = try? AVAudioFile(forReading: url), range.lowerBound < Int(file.length) else { return nil }
        let fmt = file.processingFormat
        let count = AVAudioFrameCount(min(range.count, Int(file.length) - range.lowerBound))
        guard count > 1, let buf = AVAudioPCMBuffer(pcmFormat: fmt, frameCapacity: count) else { return nil }
        file.framePosition = AVAudioFramePosition(range.lowerBound)
        guard (try? file.read(into: buf, frameCount: count)) != nil, buf.frameLength == count,
              let data = buf.floatChannelData else { return nil }
        let d = file.fileFormat.streamDescription.pointee
        let pcm16 = d.mFormatID == kAudioFormatLinearPCM && d.mBitsPerChannel == 16 && d.mFormatFlags & kAudioFormatFlagIsFloat == 0
        let r: UnsafeMutablePointer<Float>? = fmt.channelCount > 1 ? data[1] : nil
        guard let h = sb_stream_source_new(Engine.shared.ptr, UInt64(file.length), fmt.sampleRate, UInt64(range.lowerBound),
                                           data[0], r, count, pcm16) else { return nil }
        DiskReader.shared.register(sb_stream_source_id(h), url)
        return h
    }

    private static func convert(_ input: AVAudioPCMBuffer, to dst: AVAudioFormat, name: String) throws -> AVAudioPCMBuffer {
        guard let conv = AVAudioConverter(from: input.format, to: dst) else {
            throw SampleError(description: "\(name): cannot convert \(input.format) to \(dst)")
        }
        if input.format.channelCount > 2 { conv.channelMap = [0, 1] }
        conv.sampleRateConverterQuality = AVAudioQuality.max.rawValue
        let cap = AVAudioFrameCount(Double(input.frameLength) * dst.sampleRate / input.format.sampleRate) + 1024
        guard let out = AVAudioPCMBuffer(pcmFormat: dst, frameCapacity: cap) else { throw SampleError(description: "\(name): out of memory") }
        var fed = false
        var err: NSError?
        let status = conv.convert(to: out, error: &err) { _, st in
            if fed { st.pointee = .endOfStream; return nil }
            fed = true
            st.pointee = .haveData
            return input
        }
        if status == .error { throw SampleError(description: "\(name): \(err?.localizedDescription ?? "conversion failed")") }
        return out
    }
}

/// The engine's attack finder, fed in chunks.
final class OnsetFinder {
    private let ptr: OpaquePointer?

    init(rate: Double) { ptr = sb_onsets_new(rate) }
    deinit { sb_onsets_free(ptr) }

    func push(_ l: UnsafePointer<Float>, _ r: UnsafePointer<Float>?, _ n: Int) {
        sb_onsets_push(ptr, l, r, UInt32(clamping: n))
    }

    /// The attacks, in seconds from the file start.
    func finish() -> [Double] {
        let n = Int(sb_onsets_finish(ptr))
        var out = [Double](repeating: 0, count: n)
        let got = out.withUnsafeMutableBufferPointer { Int(sb_onsets_get(ptr, $0.baseAddress, UInt32(n))) }
        return Array(out.prefix(got))
    }
}

/// Builds the mono peak envelope block by block, so a file can be scanned in chunks.
struct Peaks {
    var mins: [Float] = []
    var maxs: [Float] = []
    /// Attacks found by a scan, in seconds.
    var onsets: [Double]?
    private var lo: Float = 0
    private var hi: Float = 0
    private var count = 0

    init() {}

    init(mins: [Float], maxs: [Float], onsets: [Double]? = nil) {
        self.mins = mins
        self.maxs = maxs
        self.onsets = onsets
    }

    mutating func add(_ l: UnsafePointer<Float>, _ r: UnsafePointer<Float>?, _ n: Int) {
        for i in 0..<n {
            let v = r.map { (l[i] + $0[i]) * 0.5 } ?? l[i]
            lo = min(lo, v)
            hi = max(hi, v)
            count += 1
            if count == SampleRef.peakBlock { flush() }
        }
    }

    mutating func flush() {
        guard count > 0 else { return }
        mins.append(lo)
        maxs.append(hi)
        lo = 0
        hi = 0
        count = 0
    }

    /// Reads a whole file in one-second chunks, for its envelope and its attacks. Nil if
    /// it cannot be read.
    static func scan(_ url: URL) -> Peaks? {
        guard let file = try? AVAudioFile(forReading: url) else { return nil }
        let fmt = file.processingFormat
        let chunk = AVAudioFrameCount(max(4096, fmt.sampleRate))
        guard let buf = AVAudioPCMBuffer(pcmFormat: fmt, frameCapacity: chunk) else { return nil }
        var p = Peaks()
        p.mins.reserveCapacity(Int(file.length) / SampleRef.peakBlock + 1)
        p.maxs.reserveCapacity(Int(file.length) / SampleRef.peakBlock + 1)
        let found = OnsetFinder(rate: fmt.sampleRate)
        while file.framePosition < file.length {
            guard (try? file.read(into: buf, frameCount: chunk)) != nil, buf.frameLength > 0, let d = buf.floatChannelData else { break }
            p.add(d[0], fmt.channelCount > 1 ? d[1] : nil, Int(buf.frameLength))
            found.push(d[0], fmt.channelCount > 1 ? d[1] : nil, Int(buf.frameLength))
        }
        p.flush()
        p.onsets = found.finish()
        return p
    }
}

/// Waveforms and attacks of streamed files, kept between launches in
/// ~/Library/Caches/seqbeat/Peaks (never next to the samples, which may sit on a
/// read-only share). An entry is used only if the file still has the size and
/// modification date it had when it was scanned. Version 2 adds the attacks after the
/// envelope: a count, then that many seconds.
enum PeakCache {
    private static let magic: UInt32 = 0x4B50_4253 // "SBPK"
    private static let version: UInt32 = 2
    private static let headerSize = 32

    static let directory: URL =
        FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0].appendingPathComponent("seqbeat/Peaks", isDirectory: true)

    private static func stamp(_ url: URL) -> (size: UInt64, mtime: Double)? {
        guard let a = try? FileManager.default.attributesOfItem(atPath: url.path),
              let size = (a[.size] as? NSNumber)?.uint64Value,
              let date = a[.modificationDate] as? Date else { return nil }
        return (size, date.timeIntervalSince1970)
    }

    static func entry(_ url: URL) -> URL {
        let digest = SHA256.hash(data: Data(url.standardizedFileURL.path.utf8))
        return directory.appendingPathComponent(digest.map { String(format: "%02x", $0) }.joined() + ".peaks")
    }

    /// The cached envelope, or nil if there is none, the file changed or the entry is damaged.
    /// Checks the app cache first, then a sibling `Peaks/<filename>.peaks` inside a Stage Bundle.
    static func read(_ url: URL, blocks: Int) -> Peaks? {
        guard let st = stamp(url) else { return nil }
        let bundlePeak = url.deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Peaks", isDirectory: true)
            .appendingPathComponent(url.lastPathComponent + ".peaks")
        let candidates = [entry(url), bundlePeak]
        guard let data = candidates.lazy.compactMap({ try? Data(contentsOf: $0) }).first(where: { $0.count >= headerSize + blocks * 8 + 4 }) else {
            return nil
        }
        let at = headerSize + blocks * 8
        let count = Int(data.withUnsafeBytes { $0.loadUnaligned(fromByteOffset: at, as: UInt32.self) })
        guard data.count == at + 4 + count * 8 else { return nil }
        return data.withUnsafeBytes { raw -> Peaks? in
            guard raw.loadUnaligned(fromByteOffset: 0, as: UInt32.self) == magic,
                  raw.loadUnaligned(fromByteOffset: 4, as: UInt32.self) == version,
                  raw.loadUnaligned(fromByteOffset: 8, as: UInt32.self) == UInt32(SampleRef.peakBlock),
                  raw.loadUnaligned(fromByteOffset: 12, as: UInt32.self) == UInt32(blocks),
                  raw.loadUnaligned(fromByteOffset: 16, as: UInt64.self) == st.size,
                  raw.loadUnaligned(fromByteOffset: 24, as: Double.self) == st.mtime,
                  let base = raw.baseAddress else { return nil }
            let floats = base.advanced(by: headerSize)
            var mins = [Float](repeating: 0, count: blocks)
            var maxs = [Float](repeating: 0, count: blocks)
            mins.withUnsafeMutableBytes { $0.copyMemory(from: UnsafeRawBufferPointer(start: floats, count: blocks * 4)) }
            maxs.withUnsafeMutableBytes { $0.copyMemory(from: UnsafeRawBufferPointer(start: floats.advanced(by: blocks * 4), count: blocks * 4)) }
            var onsets = [Double](repeating: 0, count: count)
            onsets.withUnsafeMutableBytes { $0.copyMemory(from: UnsafeRawBufferPointer(start: base.advanced(by: at + 4), count: count * 8)) }
            return Peaks(mins: mins, maxs: maxs, onsets: onsets)
        }
    }

    static func write(_ url: URL, _ p: Peaks) {
        guard let st = stamp(url), p.mins.count == p.maxs.count, let onsets = p.onsets else { return }
        var data = Data(capacity: headerSize + p.mins.count * 8)
        func put<T>(_ v: T) { withUnsafeBytes(of: v) { data.append(contentsOf: $0) } }
        put(magic)
        put(version)
        put(UInt32(SampleRef.peakBlock))
        put(UInt32(p.mins.count))
        put(st.size)
        put(st.mtime)
        p.mins.withUnsafeBytes { data.append(contentsOf: $0) }
        p.maxs.withUnsafeBytes { data.append(contentsOf: $0) }
        put(UInt32(onsets.count))
        onsets.withUnsafeBytes { data.append(contentsOf: $0) }
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try? data.write(to: entry(url), options: .atomic)
    }
}
