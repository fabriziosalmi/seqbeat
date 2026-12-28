@preconcurrency import AVFoundation
import CSeqbeat
import Foundation

/// The thread that reads streamed files. The engine says which window needs which
/// frames; this thread decodes them with the macOS decoders and hands them over.
/// It owns its open files; the main thread only registers which file a source reads.
final class DiskReader: @unchecked Sendable {
    static let shared = DiskReader()

    /// Open files kept per reader: two windows per track, sixteen tracks.
    static let maxOpenFiles = 32

    private let lock = NSLock()
    private let wake = NSCondition()
    private var urls: [UInt64: URL] = [:]
    private var streamer: OpaquePointer?
    private var thread: Thread?
    private var stopping = false
    private let exitSem = DispatchSemaphore(value: 0)
    // Counters, read by the self test and the status bar.
    private var _reads: UInt64 = 0
    private var _frames: UInt64 = 0
    private var _failures: UInt64 = 0
    private var _lastFailedPath: String?

    var lastFailedPath: String? {
        lock.lock()
        defer { lock.unlock() }
        return _lastFailedPath
    }

    private init() {}

    func start(_ streamer: OpaquePointer) {
        lock.lock()
        defer { lock.unlock() }
        guard thread == nil else { return }
        stopping = false
        self.streamer = streamer
        let t = Thread { [unowned self] in self.run(streamer) }
        t.name = "seqbeat.disk"
        t.qualityOfService = .userInitiated
        thread = t
        t.start()
    }

    /// Stops the reader thread, waits for it to finish, and releases its streamer handle.
    func stopAndWait() {
        lock.lock()
        guard thread != nil else {
            lock.unlock()
            return
        }
        stopping = true
        lock.unlock()
        _ = exitSem.wait(timeout: .now() + 2.0)
        lock.lock()
        if let st = streamer {
            sb_streamer_free(st)
            streamer = nil
        }
        urls.removeAll()
        thread = nil
        stopping = false
        lock.unlock()
    }

    func register(_ id: UInt64, _ url: URL) {
        lock.lock()
        urls[id] = url
        lock.unlock()
    }

    func unregister(_ id: UInt64) {
        lock.lock()
        urls[id] = nil
        lock.unlock()
    }

    /// (reads, frames decoded, reads that failed and were filled with silence)
    var counters: (reads: UInt64, frames: UInt64, failures: UInt64) {
        lock.lock()
        defer { lock.unlock() }
        return (_reads, _frames, _failures)
    }

    private func url(_ id: UInt64) -> URL? {
        lock.lock()
        defer { lock.unlock() }
        return urls[id]
    }

    private func run(_ st: OpaquePointer) {
        var files: [UInt64: AVAudioFile] = [:]
        var recent: [UInt64] = []
        while true {
            lock.lock()
            let shouldStop = stopping
            lock.unlock()
            if shouldStop { break }
            var req = SBStreamRequest()
            guard sb_streamer_next(st, &req) else {
                wake.lock()
                wake.wait(until: Date().addingTimeInterval(0.0015))
                wake.unlock()
                continue
            }
            autoreleasepool {
                let file: AVAudioFile?
                if let f = files[req.source] {
                    file = f
                    recent.removeAll { $0 == req.source }
                } else if let u = url(req.source), let f = try? AVAudioFile(forReading: u) {
                    file = f
                    files[req.source] = f
                    if recent.count >= Self.maxOpenFiles {
                        files[recent.removeFirst()] = nil
                    }
                } else {
                    file = nil
                }
                if file != nil { recent.append(req.source) }
                serve(st, req, file)
            }
        }
        files.removeAll()
        exitSem.signal()
    }

    private func serve(_ st: OpaquePointer, _ req: SBStreamRequest, _ file: AVAudioFile?) {
        var req = req
        var got: UInt32 = 0
        if let file, let buf = AVAudioPCMBuffer(pcmFormat: file.processingFormat, frameCapacity: req.frames) {
            file.framePosition = AVAudioFramePosition(req.start)
            if (try? file.read(into: buf, frameCount: req.frames)) != nil, buf.frameLength > 0, let d = buf.floatChannelData {
                got = buf.frameLength
                _ = sb_streamer_write(st, &req, d[0], file.processingFormat.channelCount > 1 ? d[1] : nil, got)
            }
        }
        if got == 0 {
            // A file that cannot be read, or that ends before it said it would: silence,
            // so the window moves on instead of asking for the same frames forever.
            var zeros = [Float](repeating: 0, count: Int(req.frames))
            _ = sb_streamer_write(st, &req, &zeros, nil, req.frames)
        }
        lock.lock()
        _reads += 1
        _frames += UInt64(got)
        if got == 0 {
            _failures += 1
            _lastFailedPath = urls[req.source]?.lastPathComponent
        }
        lock.unlock()
    }
}
