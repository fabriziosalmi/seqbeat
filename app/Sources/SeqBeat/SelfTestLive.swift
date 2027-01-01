import AppKit
import CSeqbeat
import Foundation

/// Self test of the Live set import (SEQBEAT_SELFTEST_MODE=live, SEQBEAT_SELFTEST_ALS=set):
/// imports the set, reports what was kept and left out, the time and the memory it took,
/// plays a few scenes (meters per track, disk misses), then saves the result as a seqbeat
/// project, opens it again and compares. Then it waits for the attacks of the files that
/// beats-mode clips slice at (the background scan finds them; SEQBEAT_SELFTEST_WAIT
/// seconds at most, 900 by default) and plays the scenes with the most beats-mode clips
/// off the set tempo. The master stays at -inf: nothing is heard.
@MainActor
enum SelfTestLive {
    static func run(_ p: Project, out: URL, status: Status?, log: [String]) {
        var r: [String: Any] = [:]
        guard let path = ProcessInfo.processInfo.environment["SEQBEAT_SELFTEST_ALS"] else {
            return finish(out, ["error": "SEQBEAT_SELFTEST_ALS is not set"], log)
        }
        r["footprint_start_mb"] = SelfTestStream.footprintMB()
        let t0 = Date()
        let rep: LiveImportReport
        do {
            rep = try LiveSetImport.run(URL(fileURLWithPath: path), into: p, instrument: LiveSetImport.oldSchoolBox())
        } catch {
            return finish(out, ["error": "\(error)"], log)
        }
        r["import_ms"] = ms(t0)
        r["summary"] = rep.summary
        // Each chain as imported: "Name on|off p0,p1,...".
        let chain = { (t: TrackModel) in t.fx.map { d in "\(d.name) \(d.on ? "on" : "off") \(d.params.map { String(format: "%g", $0) }.joined(separator: ","))" } }
        var chains: [String: [String]] = ["Master": chain(p.master)]
        for t in p.tracks + p.returns { chains[t.name] = chain(t) }
        r["chains"] = chains
        r["master_volume_db"] = Double(gainToDb(p.master.volume))
        r["limiter"] = ["lookahead_ms": Double(p.limiter.lookaheadMs), "release_ms": Double(p.limiter.releaseMs),
                        "ceiling_db": Double(p.limiter.ceilingDb), "gain_db": Double(p.limiter.gainDb)]
        let masterGain = p.master.volume
        p.master.volume = 0
        Engine.shared.setVolume(masterBus, 0)
        if let d = try? JSONEncoder().encode(rep), let j = try? JSONSerialization.jsonObject(with: d) { r["report"] = j }
        r["footprint_imported_mb"] = SelfTestStream.footprintMB()
        r["memory"] = memory(p)
        r["regions_by_kind"] = regions(p)
        // The Session view as imported, once the layout has settled.
        RunLoop.main.run(until: Date().addingTimeInterval(0.5))
        snapshot(out.appendingPathComponent("live_session.png"))
        // The master's Devices panel with the limiter as imported.
        let selected = p.selectedTrackID
        p.selectedTrackID = p.master.id
        p.detail = .devices
        RunLoop.main.run(until: Date().addingTimeInterval(0.5))
        snapshot(out.appendingPathComponent("master_limiter.png"))
        p.selectedTrackID = selected
        r.merge(roundtrip(p, out)) { a, _ in a }
        // Audition: every track at 0 dB and unmuted, so a meter shows whether its clip
        // sounds (the set keeps most faders at -70 dB, below the meter's -60 dB floor).
        // The master stays at -inf.
        p.master.volume = 0
        Engine.shared.setVolume(masterBus, 0)
        for t in p.tracks {
            Engine.shared.setVolume(t.bus, 1)
            Engine.shared.setMute(t.bus, false)
        }

        // Scenes where the two long-track decks (the tracks at full volume in the set) both
        // have a clip, and the scene with the most clips.
        let full = p.tracks.filter { $0.volume >= 0.99 && !$0.mute }
        let both = (0..<p.sceneCount).filter { s in full.filter { $0.clips[s] != nil }.count >= 2 }
        let busiest = (0..<p.sceneCount).max { a, b in p.tracks.filter { $0.clips[a] != nil }.count < p.tracks.filter { $0.clips[b] != nil }.count }
        let scenes = Array(both.prefix(3)) + [busiest].compactMap { $0 }
        r["played_scenes"] = scenes.map { p.sceneName($0) }
        var plays: [[String: Any]] = []
        r["beats_at_import"] = beats(p)
        r["complex_at_import"] = complex(p)
        func next(_ i: Int) {
            guard i < scenes.count else {
                r["plays"] = plays
                r["stream_misses"] = Engine.shared.state().map { Int($0.stream_misses) } ?? -1
                r["footprint_played_mb"] = SelfTestStream.footprintMB()
                return waitForAttacks(p, Date()) { waited in
                    r["attacks_wait_s"] = waited
                    r["beats_after_scan"] = beats(p)
                    r["complex_after_scan"] = complex(p)
                    // The scenes with the most beats-mode clips off the set tempo.
                    let off = { (s: Int) in p.tracks.filter { t in t.clips[s].map { isOffBeats($0, p) } ?? false }.count }
                    let picks = (0..<p.sceneCount).filter { off($0) > 0 }.sorted { off($0) > off($1) }.prefix(2)
                    r["beats_scenes"] = picks.map { p.sceneName($0) }
                    var beatsPlays: [[String: Any]] = []
                    @MainActor func again(_ k: Int) {
                        guard k < picks.count else {
                            r["beats_plays"] = beatsPlays
                            return playComplex(p, status, r) { done in
                                var done = done
                                done["stream_misses"] = Engine.shared.state().map { Int($0.stream_misses) } ?? -1
                                finish(out, done, log)
                            }
                        }
                        // Sent again with the attacks now known, as the app does when they arrive.
                        play(p, picks[picks.index(picks.startIndex, offsetBy: k)], status) { m in
                            beatsPlays.append(m)
                            again(k + 1)
                        }
                    }
                    again(0)
                }
            }
            play(p, scenes[i], status, masterGain) { m in
                plays.append(m)
                next(i + 1)
            }
        }
        // Give the disk reader and the peak scans a moment before the first launch.
        SelfTestM2.after(1.0) { next(0) }
    }

    /// Launches `scene`, keeps the loudest reading of each track for 4 s, stops.
    private static func play(_ p: Project, _ scene: Int, _ status: Status?, _ masterGain: Float = 1,
                             _ then: @escaping @MainActor ([String: Any]) -> Void) {
        let misses0 = Engine.shared.state().map { Int($0.stream_misses) } ?? 0
        let errors0 = Engine.shared.state().map { Int($0.device_errors) } ?? 0
        let overruns0 = Engine.shared.state().map { Int($0.overruns) } ?? 0
        sb_reset_master_stats(Engine.shared.ptr)
        Engine.shared.stop()
        Engine.shared.launchScene(scene)
        Engine.shared.play()
        var peak = [Float](repeating: 0, count: p.tracks.count)
        var slots = [Int](repeating: -1, count: p.tracks.count)
        var armed = false
        let timer = Timer(timeInterval: 0.02, repeats: true) { _ in
            MainActor.assumeIsolated {
                guard armed, let st = status else { return }
                for (i, t) in p.tracks.enumerated() {
                    let b = st.buses[t.bus]
                    peak[i] = max(peak[i], b.meterL, b.meterR)
                    if b.playingSlot >= 0 { slots[i] = b.playingSlot }
                }
            }
        }
        RunLoop.main.add(timer, forMode: .common)
        // Launches from a stopped transport start at once; short one-shots end within a second.
        SelfTestM2.after(0.05) { armed = true }
        SelfTestM2.after(4.0) {
            timer.invalidate()
            Engine.shared.stop()
            var tracks: [[String: Any]] = []
            for (i, t) in p.tracks.enumerated() {
                let c = t.clips[scene]
                tracks.append(["track": t.name, "clip": c?.name ?? "", "volume_db": Double(gainToDb(t.volume)),
                               "slot_seen": slots[i], "peak_dbfs": (Double(gainToDb(peak[i])) * 100).rounded() / 100,
                               "streamed": c?.sample?.isStreamed ?? false, "region": c?.region != nil])
            }
            let st = Engine.shared.state()
            let misses = (st.map { Int($0.stream_misses) } ?? 0) - misses0
            // The master is muted here: what reaches it, and where that would put the
            // limiter with the master at the set's own volume.
            let pre = Double(gainToDb(st?.master_in_peak ?? 0))
            let master = ["in_peak_dbfs": (pre * 100).rounded() / 100,
                          "limiter_would_cut_db": (max(0, pre + Double(gainToDb(masterGain)) + Double(p.limiter.gainDb)
                                                       - Double(p.limiter.ceilingDb)) * 100).rounded() / 100]
            let errors = (st.map { Int($0.device_errors) } ?? 0) - errors0
            let overruns = (st.map { Int($0.overruns) } ?? 0) - overruns0
            SelfTestM2.after(0.3) {
                then(["scene": p.sceneName(scene), "index": scene, "tracks": tracks, "stream_misses": misses, "master": master,
                      "device_errors": errors, "overruns": overruns])
            }
        }
    }

    /// Plays the two scenes with the most Complex-mode clips off the set tempo, then
    /// calls `then` with the report.
    private static func playComplex(_ p: Project, _ status: Status?, _ r: [String: Any],
                                    _ then: @escaping @MainActor ([String: Any]) -> Void) {
        let off = { (s: Int) in p.tracks.filter { t in t.clips[s].map { isOffComplex($0, p) } ?? false }.count }
        let picks = Array((0..<p.sceneCount).filter { off($0) > 0 }.sorted { off($0) > off($1) }.prefix(2))
        var report = r
        report["complex_scenes"] = picks.map { p.sceneName($0) }
        report["complex_scenes_off_tempo_clips"] = picks.map { off($0) }
        var plays: [[String: Any]] = []
        @MainActor func step(_ k: Int) {
            guard k < picks.count else {
                report["complex_plays"] = plays
                return then(report)
            }
            play(p, picks[k], status) { m in
                plays.append(m)
                step(k + 1)
            }
        }
        step(0)
    }

    private static func isOffComplex(_ c: ClipModel, _ p: Project) -> Bool {
        guard let g = c.region, g.stretched else { return false }
        return !g.atTempo(bpm: p.bpm)
    }

    /// Complex-mode clips: how many, off the set tempo, streamed, and with the file's
    /// attacks known.
    private static func complex(_ p: Project) -> [String: Any] {
        var n = 0, off = 0, streamed = 0, known = 0, attacks = 0
        for t in p.tracks {
            for c in t.clips.compactMap({ $0 }) {
                guard let g = c.region, g.stretched else { continue }
                n += 1
                if !g.atTempo(bpm: p.bpm) { off += 1 }
                if c.sample?.isStreamed == true { streamed += 1 }
                if let o = c.sample?.onsets {
                    known += 1
                    attacks += o.count
                }
            }
        }
        return ["clips": n, "off_tempo": off, "streamed": streamed, "attacks_known": known, "attacks": attacks]
    }

    private static func isOffBeats(_ c: ClipModel, _ p: Project) -> Bool {
        guard let g = c.region, g.beats != nil else { return false }
        return !g.atTempo(bpm: p.bpm)
    }

    /// Beats-mode clips: how many, sliced how, off the set tempo, and with their slices
    /// known (a grid always is; attacks once the file has been scanned), with the slice
    /// lengths of those off tempo.
    private static func beats(_ p: Project) -> [String: Any] {
        var n = 0, grid = 0, attacks = 0, off = 0, sliced = 0, offSliced = 0, slices = 0
        var lengths: [Double] = []
        for t in p.tracks {
            for c in t.clips.compactMap({ $0 }) {
                guard let g = c.region, let b = g.beats else { continue }
                n += 1
                if b.preserve == ClipRegion.Beats.transients { attacks += 1 } else { grid += 1 }
                let isOff = !g.atTempo(bpm: p.bpm)
                if isOff { off += 1 }
                guard let s = c.sample, let sl = g.slices(lenTicks: c.lenTicks, bpm: p.bpm, engineRate: Engine.shared.sampleRate, onsets: s.onsets) else { continue }
                sliced += 1
                slices += sl.count
                if isOff {
                    offSliced += 1
                    lengths += zip(sl, sl.dropFirst()).map { ($1.tick - $0.tick) / Double(PPQ) * 60 / p.bpm * 1000 }
                }
            }
        }
        lengths.sort()
        let q = { (f: Double) in lengths.isEmpty ? 0 : (lengths[min(lengths.count - 1, Int(f * Double(lengths.count)))] * 10).rounded() / 10 }
        return ["clips": n, "grid": grid, "attacks": attacks, "off_tempo": off, "with_slices": sliced, "off_tempo_with_slices": offSliced,
                "slices": slices, "off_tempo_slice_ms_p10_p50_p90": [q(0.1), q(0.5), q(0.9)]]
    }

    /// Calls `then` with the seconds waited once every file sliced at its attacks has
    /// them, or when the wait runs out.
    private static func waitForAttacks(_ p: Project, _ t0: Date, _ then: @escaping @MainActor (Double) -> Void) {
        let limit = Double(ProcessInfo.processInfo.environment["SEQBEAT_SELFTEST_WAIT"] ?? "") ?? 900
        let clips: [ClipModel] = p.tracks.flatMap { $0.clips.compactMap { $0 } }
        let waiting = clips.filter { (c: ClipModel) -> Bool in
            let sliced: Bool = c.region?.beats?.preserve == ClipRegion.Beats.transients || c.region?.stretched == true
            return sliced && c.sample != nil && c.sample?.onsets == nil
        }
        let waited = Date().timeIntervalSince(t0)
        if waiting.isEmpty || waited > limit { return then((waited * 10).rounded() / 10) }
        SelfTestM2.after(1.0) { waitForAttacks(p, t0, then) }
    }

    /// Bytes the samples hold in memory: decoded resident files, and the heads of streamed
    /// ones (their own and the extra ones for clips that start inside them).
    private static func memory(_ p: Project) -> [String: Any] {
        var seen = Set<ObjectIdentifier>()
        var resident = 0, residentBytes = 0, streamed = 0, headBytes: UInt64 = 0, extraHeads = 0
        for t in p.tracks {
            for c in t.clips.compactMap({ $0 }) {
                guard let s = c.sample, seen.insert(ObjectIdentifier(s)).inserted else { continue }
                switch s.handle {
                case .resident:
                    resident += 1
                    residentBytes += s.frames * 2 * 4
                case .streamed(let h):
                    streamed += 1
                    headBytes += sb_stream_source_head_bytes(h)
                    for x in s.extraSources.values {
                        extraHeads += 1
                        headBytes += sb_stream_source_head_bytes(x)
                    }
                }
            }
        }
        return ["resident_files": resident, "resident_mb": Double(residentBytes) / 1_048_576, "streamed_files": streamed,
                "extra_heads": extraHeads, "head_mb": Double(headBytes) / 1_048_576,
                "window_mb": Double(Engine.shared.streamerWindowBytes) / 1_048_576]
    }

    private static func regions(_ p: Project) -> [String: Int] {
        var r: [String: Int] = [:]
        for t in p.tracks {
            for c in t.clips.compactMap({ $0 }) where c.isAudio {
                let g = c.region
                r[g == nil ? "none" : (g!.warp.isEmpty ? "unwarped" : "warped"), default: 0] += 1
                if g?.oneShot == true { r["one_shot", default: 0] += 1 }
            }
        }
        return r
    }

    /// Saves the import as a seqbeat project, opens it and compares the two.
    private static func roundtrip(_ p: Project, _ out: URL) -> [String: Any] {
        let url = out.appendingPathComponent("imported.seqbeat")
        let before = encoded(p)
        do {
            try p.save(to: url)
            let t0 = Date()
            try p.open(url)
            let after = encoded(p)
            return ["roundtrip_identical": before == after, "reopen_ms": ms(t0), "roundtrip_bytes": before.count]
        } catch {
            return ["roundtrip_error": "\(error)"]
        }
    }

    private static func encoded(_ p: Project) -> Data {
        let e = JSONEncoder()
        e.outputFormatting = [.sortedKeys]
        return (try? e.encode(p.snapshot(relativeTo: nil))) ?? Data()
    }

    private static func snapshot(_ url: URL) {
        guard let w = NSApp.windows.first(where: { $0.isVisible }), let v = w.contentView?.superview ?? w.contentView,
              let rep = v.bitmapImageRepForCachingDisplay(in: v.bounds) else { return }
        v.cacheDisplay(in: v.bounds, to: rep)
        try? rep.representation(using: .png, properties: [:])?.write(to: url)
    }

    private static func ms(_ t: Date) -> Double { (Date().timeIntervalSince(t) * 10000).rounded() / 10 }

    private static func finish(_ out: URL, _ r: [String: Any], _ log: [String]) {
        var json = r
        json["log"] = log
        let st = Engine.shared.state()
        json["overruns"] = st?.overruns ?? 0
        json["nonfinite"] = st?.nonfinite ?? 0
        json["output_latency_frames"] = st.map { Int($0.output_latency_frames) } ?? -1
        json["limiter_latency_frames"] = st.map { Int($0.limiter_latency_frames) } ?? -1
        json["pdc_clamped"] = (st?.pdc_clamped ?? 0) != 0
        if let data = try? JSONSerialization.data(withJSONObject: json, options: [.prettyPrinted, .sortedKeys]) {
            try? data.write(to: out.appendingPathComponent("state.json"))
        }
        NSApp.terminate(nil)
    }
}
