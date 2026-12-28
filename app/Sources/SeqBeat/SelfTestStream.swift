@preconcurrency import AVFoundation
import AppKit
import CSeqbeat
import Darwin

/// `SEQBEAT_SELFTEST_MODE=stream`: long files played from disk.
/// A generated 90 s, 16-bit, 44.1 kHz WAV (looped as a 16-bar clip) and every path of
/// `SEQBEAT_SELFTEST_STREAM_FILES` (separated by `|`) play on their own audio tracks,
/// with a relaunch and a stop and relaunch. Writes state.json with stream misses,
/// meters, reader counters, peaks and process memory.
@MainActor
enum SelfTestStream {
    static func run(_ project: Project, out: URL, status: Status?, log: [String]) {
        var log = log
        var r: [String: Any] = [:]
        let seconds = Double(ProcessInfo.processInfo.environment["SEQBEAT_SELFTEST_SECONDS"] ?? "") ?? 40
        r["footprint_start_mb"] = footprintMB()

        let wav = out.appendingPathComponent("long_44k16.wav")
        do { try SelfTestM2.writeSine(wav, seconds: 90, rate: 44_100, amp: 0.5) } catch { log.append("wav: \(error)") }
        var files = [wav]
        if let extra = ProcessInfo.processInfo.environment["SEQBEAT_SELFTEST_STREAM_FILES"] {
            files += extra.split(separator: "|").map { URL(fileURLWithPath: String($0)) }
        }

        var tracks: [TrackModel] = []
        var loaded: [[String: Any]] = []
        for (i, u) in files.enumerated() {
            guard let t = project.addTrack(kind: .audio) else { log.append("no free track for \(u.lastPathComponent)"); continue }
            t.name = "Stream \(i)"
            let t0 = Date()
            project.loadSample(u, into: t, scene: 0)
            let ms = Date().timeIntervalSince(t0) * 1000
            guard let s = t.clips[0]?.sample else {
                log.append("\(u.lastPathComponent): \(project.lastError ?? "not loaded")")
                continue
            }
            if i == 0 { project.setClipLength(t, 0, ticks: 16 * BAR) }
            var info: [String: Any] = ["file": u.lastPathComponent, "streamed": s.isStreamed, "frames": s.frames,
                                       "rate": s.sampleRate, "seconds": s.seconds, "load_ms": ms, "bus": t.bus,
                                       "volume": t.volume, "pan": t.pan, "gain": t.clips[0]?.gain ?? -1, "clip_ticks": t.clips[0]?.lenTicks ?? -1]
            if case .streamed(let h) = s.handle { info["head_bytes"] = sb_stream_source_head_bytes(h) }
            loaded.append(info)
            tracks.append(t)
        }
        r["files"] = loaded
        r["footprint_loaded_mb"] = footprintMB()
        r["load_error"] = project.lastError ?? "none"

        project.mainView = .session
        // Starts once the new tracks' faders have settled: the engine ramps a new bus
        // from unity to its volume, and a clip launched within that ramp peaks higher.
        SelfTestM2.after(0.2) {
            Engine.shared.locate(0)
            Engine.shared.play()
            for t in tracks { Engine.shared.launch(t.bus, 0) }
        }

        var peak = [Float](repeating: 0, count: masterBus + 1)
        // Per tenth of a second, the loudest reading of the first track, in dBFS.
        var first: [Double] = []
        var tick = 0
        var slice: Float = 0
        var maxFootprint = 0.0
        var timeline: [Int] = []
        var missesAt: [String: UInt64] = [:]
        let timer = Timer(timeInterval: 0.02, repeats: true) { _ in
            MainActor.assumeIsolated {
                guard let st = status else { return }
                for t in tracks { peak[t.bus] = max(peak[t.bus], st.buses[t.bus].meterL, st.buses[t.bus].meterR) }
                if let t = tracks.first { slice = max(slice, st.buses[t.bus].meterL, st.buses[t.bus].meterR) }
                tick += 1
                if tick % 5 == 0 {
                    first.append((Double(gainToDb(slice)) * 100).rounded() / 100)
                    slice = 0
                }
            }
        }
        RunLoop.main.add(timer, forMode: .common)
        let memTimer = Timer(timeInterval: 1, repeats: true) { _ in
            MainActor.assumeIsolated {
                let f = footprintMB()
                maxFootprint = max(maxFootprint, f)
                timeline.append(Int(f.rounded()))
            }
        }
        RunLoop.main.add(memTimer, forMode: .common)

        // Relaunch (back to the head), then stop and launch again.
        SelfTestM2.after(seconds * 0.4) {
            missesAt["before_relaunch"] = Engine.shared.state()?.stream_misses ?? 0
            for t in tracks { Engine.shared.launch(t.bus, 0) }
        }
        SelfTestM2.after(seconds * 0.7) { for t in tracks { Engine.shared.stopTrack(t.bus) } }
        SelfTestM2.after(seconds * 0.7 + 3) { for t in tracks { Engine.shared.launch(t.bus, 0) } }

        SelfTestM2.after(seconds) {
            timer.invalidate()
            memTimer.invalidate()
            let st = Engine.shared.state()
            missesAt["end"] = st?.stream_misses ?? 0
            r["stream_misses"] = missesAt
            r["meters_dbfs"] = Dictionary(uniqueKeysWithValues: tracks.map { ($0.name, Double(gainToDb(peak[$0.bus]))) })
            let c = DiskReader.shared.counters
            r["reader"] = ["reads": c.reads, "frames": c.frames, "failures": c.failures]
            r["window_bytes"] = Engine.shared.streamerWindowBytes
            r["footprint_max_mb"] = maxFootprint
            r["first_track_dbfs_per_100ms"] = first
            r["footprint_timeline_mb"] = timeline
            r["peaks"] = tracks.compactMap { t -> [String: Any]? in
                guard let s = t.clips[0]?.sample else { return nil }
                // A checksum of the envelope, to compare a cached one with a scanned one across runs.
                var h: UInt64 = 0xcbf2_9ce4_8422_2325
                for v in s.mins + s.maxs { h = (h ^ UInt64(v.bitPattern)) &* 0x100_0000_01b3 }
                return ["track": t.name, "file": s.url.lastPathComponent, "blocks": s.mins.count,
                        "expected": (s.frames + SampleRef.peakBlock - 1) / SampleRef.peakBlock,
                        "source": s.peaksInfo?.source ?? "none", "ready_ms": s.peaksInfo?.ms ?? -1, "checksum": String(h, radix: 16)]
            }
            r["log"] = log
            r["callbacks"] = st?.callbacks ?? 0
            r["overruns"] = st?.overruns ?? 0
            r["nonfinite"] = st?.nonfinite ?? 0
            if let data = try? JSONSerialization.data(withJSONObject: r, options: [.prettyPrinted, .sortedKeys]) {
                try? data.write(to: out.appendingPathComponent("state.json"))
            }
            NSApp.terminate(nil)
        }
    }

    /// Physical footprint of this process in MB, as Activity Monitor shows it.
    static func footprintMB() -> Double {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<natural_t>.size)
        let kr = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) { task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count) }
        }
        return kr == KERN_SUCCESS ? Double(info.phys_footprint) / 1_048_576 : -1
    }
}
