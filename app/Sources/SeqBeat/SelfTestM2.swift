@preconcurrency import AVFoundation
import AppKit
import Foundation

/// `SEQBEAT_SELFTEST_MODE=m2`: audio tracks, the Metal arrangement and project files,
/// driven through the same code paths as the mouse and the menus. Writes `state.json`,
/// `session.png`, `window.png`, `arrangement_metal.png` and `test.seqbeat` into the
/// self-test directory, then quits.
@MainActor
enum SelfTestM2 {
    static func run(_ project: Project, out: URL, status: Status?, log: [String]) {
        var log = log
        var result: [String: Any] = [:]
        try? FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)

        // A 0.5 s, 440 Hz sine at -6 dBFS, 44.1 kHz stereo: loading it also tests resampling.
        let wav = out.appendingPathComponent("sine440_44k.wav")
        do { try writeSine(wav, seconds: 0.5, rate: 44_100, amp: 0.5) } catch { log.append("wav: \(error)") }

        // Every file of SEQBEAT_SELFTEST_FILES through the real loader.
        if let dir = ProcessInfo.processInfo.environment["SEQBEAT_SELFTEST_FILES"],
           let names = try? FileManager.default.contentsOfDirectory(atPath: dir) {
            var formats: [String: String] = [:]
            for n in names.sorted() {
                let u = URL(fileURLWithPath: dir).appendingPathComponent(n)
                do {
                    let ref = try SampleLoader.load(u, bpm: project.bpm)
                    formats[n] = "\(ref.frames) frames at \(Int(ref.sampleRate)) Hz, \(String(format: "%.3f", ref.seconds)) s"
                } catch {
                    formats[n] = "error: \(error)"
                }
            }
            result["formats"] = formats
        }

        guard let audio = project.tracks.first(where: \.isAudio) ?? project.addTrack(kind: .audio) else { return }
        project.loadSample(wav, into: audio, scene: 0)
        if let c = audio.clips[0] {
            result["sample_frames"] = c.sample?.frames ?? -1
            result["sample_rate"] = c.sample?.sampleRate ?? -1
            project.addArrClip(audio, start: BAR, clip: c)
        }
        result["load_error"] = project.lastError ?? "none"

        project.mainView = .session
        Engine.shared.locate(0)
        Engine.shared.play()

        var peak = [Float](repeating: 0, count: masterBus + 1)
        let meterTimer = Timer(timeInterval: 0.02, repeats: true) { _ in
            MainActor.assumeIsolated {
                guard let st = status else { return }
                for i in 0...masterBus { peak[i] = max(peak[i], st.buses[i].meterL, st.buses[i].meterR) }
            }
        }
        RunLoop.main.add(meterTimer, forMode: .common)

        after(0.6) {
            snapshotWindow(out.appendingPathComponent("session.png"))
            project.mainView = .arrangement
        }
        after(4.2) {
            meterTimer.invalidate()
            Engine.shared.stop()
            result["meters_dbfs"] = Dictionary(uniqueKeysWithValues: project.tracks.map { ($0.name, Double(gainToDb(peak[$0.bus]))) })
            result["song_pos_at_stop"] = Engine.shared.state()?.song_pos ?? -1
        }
        after(4.6) {
            guard let canvas = ArrangementCanvas.current else {
                log.append("no arrangement canvas")
                finish(out, result, log)
                return
            }
            snapshotWindow(out.appendingPathComponent("window.png"))
            write(canvas.snapshot(), out.appendingPathComponent("arrangement_metal.png"))
            result["metal_frames"] = ArrViewState.sharedForTest?.frames ?? -1
            result["metal_last_instances"] = ArrViewState.sharedForTest?.lastInstances ?? -1
            result["metal_last_frame_ms"] = ArrViewState.sharedForTest?.lastFrameMs ?? -1
            interact(project, canvas, &result, &log)

            // Save, reopen, compare.
            let file = out.appendingPathComponent("test.seqbeat")
            do {
                try project.save(to: file)
                let a = try encoded(project.snapshot(relativeTo: out))
                try project.open(file)
                let b = try encoded(project.snapshot(relativeTo: out))
                result["roundtrip_identical"] = a == b
                if a != b {
                    try? a.write(to: out.appendingPathComponent("roundtrip_a.json"))
                    try? b.write(to: out.appendingPathComponent("roundtrip_b.json"))
                }
                result["reopened_tracks"] = project.tracks.map { "\($0.name):\($0.kind.rawValue):arr=\($0.arrangement.count)" }
                result["reopen_error"] = project.lastError ?? "none"
            } catch {
                log.append("save/open: \(error)")
            }
            project.mainView = .arrangement
            after(0.4) {
                write(ArrangementCanvas.current?.snapshot(), out.appendingPathComponent("arrangement_metal_reopened.png"))
                finish(out, result, log)
            }
        }
    }

    /// Mouse gestures on the canvas, as AppKit would deliver them.
    private static func interact(_ project: Project, _ c: ArrangementCanvas, _ r: inout [String: Any], _ log: inout [String]) {
        guard let state = ArrViewState.sharedForTest, let drums = project.tracks.first(where: { !$0.isAudio }),
              let lane = project.tracks.firstIndex(where: { $0.id == drums.id }) else { return }
        state.scrollX = 0
        state.scrollY = 0
        state.pxPerTick = 20.0 / Double(PPQ) // 80 points per bar, beat grid
        let y = state.laneY(lane) + Double(ArrViewState.laneH) / 2
        func x(_ tick: Int) -> Double { state.x(Double(tick)) }
        func ev(_ type: NSEvent.EventType, _ px: Double, _ py: Double, clicks: Int = 1) -> NSEvent {
            NSEvent.mouseEvent(with: type, location: c.windowPoint(CGPoint(x: px, y: py)), modifierFlags: [], timestamp: 0,
                               windowNumber: c.window?.windowNumber ?? 0, context: nil, eventNumber: 0, clickCount: clicks, pressure: 1)!
        }
        // 1. Double-click an empty spot half a beat into bar 5: a one-bar clip at the bar's first beat.
        let before = Set(drums.arrangement.map(\.id))
        c.mouseDown(with: ev(.leftMouseDown, x(4 * BAR + PPQ / 2), y, clicks: 2))
        c.mouseUp(with: ev(.leftMouseUp, x(4 * BAR + PPQ / 2), y, clicks: 2))
        let created = drums.arrangement.first { !before.contains($0.id) }
        r["dblclick_clip_start"] = created?.start ?? -1
        // 2. Drag it by its body to bar 7.
        c.mouseDown(with: ev(.leftMouseDown, x(4 * BAR + PPQ), y))
        c.mouseDragged(with: ev(.leftMouseDragged, x(5 * BAR + PPQ), y))
        c.mouseDragged(with: ev(.leftMouseDragged, x(6 * BAR + PPQ), y))
        c.mouseUp(with: ev(.leftMouseUp, x(6 * BAR + PPQ), y))
        r["dragged_clip_start"] = created?.start ?? -1
        // 3. Drag on the ruler from bar 2 to bar 4: loop on, bars 2 to 4.
        c.mouseDown(with: ev(.leftMouseDown, x(BAR), 10))
        c.mouseDragged(with: ev(.leftMouseDragged, x(2 * BAR), 10))
        c.mouseDragged(with: ev(.leftMouseDragged, x(3 * BAR), 10))
        c.mouseUp(with: ev(.leftMouseUp, x(3 * BAR), 10))
        r["loop"] = [project.loopOn ? 1 : 0, project.loopStart, project.loopEnd]
        // 4. Resize the moved clip by its right edge to two bars.
        if let m = created {
            let edge = x(m.end) - 2
            c.mouseDown(with: ev(.leftMouseDown, edge, y))
            c.mouseDragged(with: ev(.leftMouseDragged, x(m.start + 2 * BAR), y))
            c.mouseUp(with: ev(.leftMouseUp, x(m.start + 2 * BAR), y))
            r["resized_clip_len"] = m.len
        }
        r["drums_arrangement"] = drums.arrangement.sorted { $0.start < $1.start }.map { [$0.start, $0.len, $0.slot] }
    }

    static func after(_ s: Double, _ f: @escaping @MainActor () -> Void) {
        DispatchQueue.main.asyncAfter(deadline: .now() + s) { MainActor.assumeIsolated { f() } }
    }

    private static func encoded(_ f: ProjectFile) throws -> Data {
        let e = JSONEncoder()
        e.outputFormatting = [.prettyPrinted, .sortedKeys]
        return try e.encode(f)
    }

    private static func finish(_ out: URL, _ result: [String: Any], _ log: [String]) {
        var json = result
        json["log"] = log
        let st = Engine.shared.state()
        json["callbacks"] = st?.callbacks ?? 0
        json["overruns"] = st?.overruns ?? 0
        json["nonfinite"] = st?.nonfinite ?? 0
        json["cpu_peak"] = Double(st?.cpu_peak ?? -1)
        if let data = try? JSONSerialization.data(withJSONObject: json, options: [.prettyPrinted, .sortedKeys]) {
            try? data.write(to: out.appendingPathComponent("state.json"))
        }
        NSApp.terminate(nil)
    }

    private static func snapshotWindow(_ url: URL) {
        guard let w = NSApp.windows.first(where: { $0.isVisible && $0.title != "" }),
              let v = w.contentView?.superview ?? w.contentView,
              let rep = v.bitmapImageRepForCachingDisplay(in: v.bounds) else { return }
        v.cacheDisplay(in: v.bounds, to: rep)
        try? rep.representation(using: .png, properties: [:])?.write(to: url)
    }

    private static func write(_ img: CGImage?, _ url: URL) {
        guard let img else { return }
        try? NSBitmapImageRep(cgImage: img).representation(using: .png, properties: [:])?.write(to: url)
    }

    static func writeSine(_ url: URL, seconds: Double, rate: Double, amp: Float) throws {
        let settings: [String: Any] = [AVFormatIDKey: kAudioFormatLinearPCM, AVSampleRateKey: rate, AVNumberOfChannelsKey: 2,
                                       AVLinearPCMBitDepthKey: 16, AVLinearPCMIsFloatKey: false]
        let f = try AVAudioFile(forWriting: url, settings: settings)
        let n = AVAudioFrameCount(seconds * rate)
        guard let buf = AVAudioPCMBuffer(pcmFormat: f.processingFormat, frameCapacity: n), let d = buf.floatChannelData else { return }
        buf.frameLength = n
        for i in 0..<Int(n) {
            let v = amp * sinf(2 * .pi * 440 * Float(i) / Float(rate))
            d[0][i] = v
            d[1][i] = v
        }
        try f.write(from: buf)
    }
}
