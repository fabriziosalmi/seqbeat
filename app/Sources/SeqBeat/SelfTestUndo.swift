import AudioToolbox
import AppKit
import Foundation

/// `SEQBEAT_SELFTEST_MODE=undo`: a long sequence of edits through the Project API, then
/// undo of all of it, redo of all of it and undo again. The project file snapshot must match
/// before and after, the tracks must sound as before, and the dirty flag and the autosave
/// recovery must behave. Writes `state.json` into the self-test directory, then quits.
@MainActor
enum SelfTestUndo {
    static func run(_ p: Project, out: URL, status: Status?, log: [String]) {
        var log = log
        var r: [String: Any] = [:]
        try? FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        let wav = out.appendingPathComponent("sine440_44k.wav")
        do { try SelfTestM2.writeSine(wav, seconds: 0.5, rate: 44_100, amp: 0.5) } catch { log.append("wav: \(error)") }

        // Starting point: the demo plus, with SEQBEAT_SELFTEST_AU, a plugin track; every
        // instrument track gets a sounding clip in scene 0.
        for t in p.tracks where !t.isAudio && t.clips[0] == nil {
            p.createClip(t, scene: 0)
            for s in [0, 4, 8, 12] { p.setStep(t, 0, step: s, pitch: 36, on: true, vel: 110) }
        }
        // A plugin parameter moved away from its default, so a restore that drops the plugin
        // state shows in the snapshot.
        for t in p.tracks { if let u = t.instrument?.unit { r["au_param_moved"] = moveFirstParameter(u) } }
        p.resetHistory()
        let um = p.undoManager
        um.groupsByEvent = false
        settle()
        let s0 = snap(p, out)
        r["dirty_after_reset"] = p.isDirty

        if let n = Int(ProcessInfo.processInfo.environment["SEQBEAT_UNDO_CONTROL"] ?? "") {
            repeatMeasure(p, status, n, []) { all in
                try? JSONSerialization.data(withJSONObject: ["control": all]).write(to: out.appendingPathComponent("control.json"))
                NSApp.terminate(nil)
            }
            return
        }
        measure(p, status) { control in
        r["meters_control"] = control
        measure(p, status) { before in
            r["meters_before"] = before
            // snaps[k] is the project after step k; names[k] the step that produced it.
            var snaps = [s0], names = ["start"]
            @MainActor func step(_ name: String, merge: Bool, _ body: () -> Void) {
                if merge {
                    // A change that must fold into the previous step: it registers nothing, and
                    // registering outside a group would raise.
                    body()
                } else {
                    um.beginUndoGrouping()
                    body()
                    um.endUndoGrouping()
                }
                if let e = p.lastError {
                    log.append("\(name): \(e)")
                    p.lastError = nil
                }
                settle()
                if merge {
                    snaps[snaps.count - 1] = snap(p, out)
                    names[names.count - 1] += " + \(name)"
                } else {
                    snaps.append(snap(p, out))
                    names.append(name)
                }
            }
            edits(p, wav) { step($0, merge: $1, $2) }
            let n = snaps.count - 1
            r["steps"] = n
            r["dirty_after_edits"] = p.isDirty
            r["changed"] = s0 != snaps[n]

            // Each undo must give back exactly the project before its step, each redo the one after.
            var undoBad: [String] = [], redoBad: [String] = []
            for k in stride(from: n, to: 0, by: -1) {
                guard um.canUndo else { undoBad.append("\(names[k]): nothing to undo"); break }
                p.undo()
                settle()
                if snap(p, out) != snaps[k - 1] {
                    undoBad.append(names[k])
                    diff(snaps[k - 1], snap(p, out), out.appendingPathComponent("undo_diff_\(k)"))
                }
            }
            r["undo_extra_steps"] = um.canUndo
            r["dirty_after_undo_all"] = p.isDirty
            for k in 1...max(n, 1) where n > 0 {
                guard um.canRedo else { redoBad.append("\(names[k]): nothing to redo"); break }
                p.redo()
                settle()
                if snap(p, out) != snaps[k] {
                    redoBad.append(names[k])
                    diff(snaps[k], snap(p, out), out.appendingPathComponent("redo_diff_\(k)"))
                }
            }
            r["redo_extra_steps"] = um.canRedo
            while um.canUndo { p.undo() }
            settle()
            r["undo_mismatch"] = undoBad
            r["redo_mismatch"] = redoBad
            r["second_undo_all_matches_start"] = snap(p, out) == s0

            repeatMeasure(p, status, 4, []) { all in
                let after = all.last ?? []
                r["meters_after_all"] = all
                r["meters_after"] = after
                // The first play after a burst of changes can peak differently (it does without undo
                // too: see meters_control); plays 2 to 4 are the steady state that must match.
                r["meters_match"] = all.dropFirst().allSatisfy { m in m.count == before.count && zip(before, m).allSatisfy { abs($0 - $1) < 0.5 } }
                r["limiter_latency_after_undo_all"] = Engine.shared.state().map { Int($0.limiter_latency_frames) } ?? -1
                dirtyAndAutosave(p, out, &r)
                limiterFile(p, out, &r)
                r["log"] = log
                r["errors"] = p.lastError ?? "none"
                if let data = try? JSONSerialization.data(withJSONObject: r, options: [.prettyPrinted, .sortedKeys]) {
                    try? data.write(to: out.appendingPathComponent("state.json"))
                }
                Engine.shared.stop()
                NSApp.terminate(nil)
            }
        }
        }
    }

    /// Plugins mirror host state (OldSchoolBox stores the host tempo) on the audio thread, in
    /// the next blocks: every snapshot waits for that, as a user would.
    private static func settle() {
        RunLoop.main.run(until: Date().addingTimeInterval(0.15))
    }

    /// The window's edited mark, once it shows `dirty` or after 1.5 s. The mark follows
    /// isDirty through a SwiftUI onChange, which a nested run loop delivers late at times.
    private static func windowEdited(matching dirty: Bool) -> Bool {
        let edited = { NSApp.windows.contains { $0.isVisible && $0.isDocumentEdited } }
        let end = Date().addingTimeInterval(1.5)
        repeat { settle() } while edited() != dirty && Date() < end
        return edited()
    }

    /// Moves the first parameter of an Audio Unit to another value. Returns a description.
    private static func moveFirstParameter(_ u: AudioUnit) -> String {
        var size: UInt32 = 0
        guard AudioUnitGetPropertyInfo(u, kAudioUnitProperty_ParameterList, kAudioUnitScope_Global, 0, &size, nil) == noErr,
              size >= 4 else { return "no parameters" }
        var ids = [AudioUnitParameterID](repeating: 0, count: Int(size) / 4)
        guard AudioUnitGetProperty(u, kAudioUnitProperty_ParameterList, kAudioUnitScope_Global, 0, &ids, &size) == noErr else { return "no list" }
        for id in ids {
            var info = AudioUnitParameterInfo()
            var isz = UInt32(MemoryLayout<AudioUnitParameterInfo>.size)
            guard AudioUnitGetProperty(u, kAudioUnitProperty_ParameterInfo, kAudioUnitScope_Global, id, &info, &isz) == noErr,
                  info.maxValue > info.minValue else { continue }
            var v: AudioUnitParameterValue = 0
            AudioUnitGetParameter(u, id, kAudioUnitScope_Global, 0, &v)
            let target = v > (info.minValue + info.maxValue) / 2 ? info.minValue + (info.maxValue - info.minValue) * 0.25
                                                                 : info.minValue + (info.maxValue - info.minValue) * 0.75
            guard AudioUnitSetParameter(u, id, kAudioUnitScope_Global, 0, target, 0) == noErr else { continue }
            return "parameter \(id) \(v) -> \(target)"
        }
        return "no settable parameter"
    }

    /// Every kind of edit, each as one undo step.
    private static func edits(_ p: Project, _ wav: URL, _ step: @MainActor (String, Bool, () -> Void) -> Void) {
        let fxKinds = Engine.shared.catalog.filter { !$0.isInstrument && !$0.isMidi }.map(\.id)
        let midiKinds = Engine.shared.catalog.filter(\.isMidi).map(\.id)
        let synth = Engine.shared.catalog.first { $0.isInstrument }?.id
        let drums = p.tracks.first { !$0.isAudio }!
        let audio = p.tracks.first { $0.isAudio }!

        step("bpm", false) { p.setBpm(140) }
        step("bpm coalesced", true) { p.setBpm(141) }
        step("loop", false) { p.setLoop(on: true, start: BAR, end: 3 * BAR) }
        step("scenes", false) { p.setSceneCount(10) }
        step("limiter ceiling", false) { var l = p.limiter; l.ceilingDb = -1; p.setLimiter(l) }
        step("limiter ceiling coalesced", true) { var l = p.limiter; l.ceilingDb = -1.5; p.setLimiter(l) }
        step("limiter lookahead", false) { var l = p.limiter; l.lookaheadMs = 6; p.setLimiter(l) }
        step("limiter gain", false) { var l = p.limiter; l.gainDb = 2; p.setLimiter(l) }
        step("limiter sample peak", false) { var l = p.limiter; l.truePeak = false; p.setLimiter(l) }
        var t3: TrackModel?
        step("add track", false) { t3 = p.addTrack() }
        guard let t3 else { return }
        step("create clip", false) { p.createClip(t3, scene: 1) }
        for s in [1, 3, 5] { step("note", false) { p.setStep(t3, 1, step: s, pitch: 38, on: true, vel: 90) } }
        step("note off", false) { p.setStep(t3, 1, step: 3, pitch: 38, on: false, vel: 90) }
        step("length", false) { p.setClipLength(t3, 1, ticks: 2 * BAR) }
        step("rename track", false) { p.renameTrack(t3, "Undo me") }
        step("rename clip", false) { if let c = t3.clips[1] { p.renameClip(c, "Renamed") } }
        step("volume", false) { p.setVolume(drums, 0.5) }
        step("pan", false) { p.setPan(drums, -0.3) }
        step("mute", false) { p.toggleMute(drums) }
        step("solo", false) { p.toggleSolo(audio) }
        step("channel", false) { p.setMidiChannel(drums, 4) }
        if fxKinds.count >= 2 {
            step("fx a", false) { p.addBuiltinFx(drums, kind: fxKinds[0]) }
            step("fx b", false) { p.addBuiltinFx(drums, kind: fxKinds[1]) }
            if let d = drums.fx.first, !d.params.isEmpty {
                step("param", false) { p.setParam(drums, d, 0, d.params[0] * 0.5 + 0.1) }
                step("param coalesced", true) { p.setParam(drums, d, 0, d.params[0] * 0.5 + 0.2) }
            }
            if let d = drums.fx.first {
                step("device off", false) { p.toggleDevice(drums, d) }
                step("move fx", false) { p.moveFx(drums, d, by: 1) }
                step("remove fx", false) { p.removeDevice(drums, d) }
            }
        }
        if midiKinds.count >= 2 {
            step("midi fx a", false) { p.addBuiltinFx(drums, kind: midiKinds[0]) }
            step("midi fx b", false) { p.addBuiltinFx(drums, kind: midiKinds[1]) }
            if let d = drums.midiFx.first {
                step("midi param", false) { p.setParam(drums, d, 1, 4) }
                step("midi param coalesced", true) { p.setParam(drums, d, 1, 5) }
                step("midi off", false) { p.toggleDevice(drums, d) }
                step("midi move", false) { p.moveFx(drums, d, by: 1) }
                step("midi remove", false) { p.removeDevice(drums, d) }
            }
        }
        if let synth { step("replace instrument", false) { p.setBuiltinInstrument(t3, kind: synth) } }
        if let i = t3.instrument { step("remove instrument", false) { p.removeDevice(t3, i) } }
        var a: ArrClipModel?
        step("arr add", false) { a = p.addArrClip(drums, start: 8 * BAR, clip: drums.clips[0]!) }
        if let a {
            step("arr move", false) { p.setArrClipFrame(drums, a, start: 9 * BAR, len: a.len) }
            step("arr resize", false) {
                // As the canvas does it: the model changes during the drag, the commit gets the old frame.
                let was = (a.start, a.len)
                a.len = 2 * BAR
                p.setArrClipFrame(drums, a, start: a.start, len: a.len, was: was)
            }
            step("arr dup", false) { p.duplicateArrClip(drums, a) }
            step("arr cross-track", false) {
                let was = (a.start, a.len)
                a.start = 12 * BAR
                p.moveArrClip(a, from: drums, to: t3, start: a.start, was: was)
            }
        }
        if let first = drums.arrangement.first { step("arr delete", false) { p.deleteArrClip(drums, first) } }
        step("sample", false) { p.loadSample(wav, into: audio, scene: 2) }
        step("gain", false) { p.setClipGain(audio, 2, 0.5) }
        step("fit", false) { p.setClipFit(audio, 2, true) }
        step("dup clip", false) { p.duplicateClip(audio, scene: 2) }
        step("delete clip", false) { p.deleteClip(audio, scene: 2) }
        step("dup drums clip", false) { p.duplicateClip(drums, scene: 0) }
        if let au = p.tracks.first(where: { $0.instrument?.isPlugin == true }) {
            step("au channel", false) { p.setMidiChannel(au, 3) }
            step("delete au track", false) { p.deleteTrack(au) }
        }
        var ret: TrackModel?
        step("return add", false) { ret = p.addReturn(effect: "Reverb") }
        if let ret {
            step("send", false) { p.setSend(drums, ret, 0.5) }
            step("send coalesced", true) { p.setSend(drums, ret, 0.6) }
            step("send audio", false) { p.setSend(audio, ret, 0.25) }
            step("return volume", false) { p.setVolume(ret, 0.5) }
            step("return rename", false) { p.renameTrack(ret, "Room") }
            step("return delete with sends", false) { p.deleteReturn(ret) }
        }
        if let a = p.returns.first { step("default return delete", false) { p.deleteReturn(a) } }
        step("scenes 300", false) { p.setSceneCount(300) }
        step("delete drums", false) { p.deleteTrack(drums) }
        step("delete new track", false) { p.deleteTrack(t3) }
    }

    /// The limiter settings go into the project file and come back; a format 6 file, which
    /// has none, opens with the defaults.
    private static func limiterFile(_ p: Project, _ out: URL, _ r: inout [String: Any]) {
        let file = out.appendingPathComponent("limiter_test.seqbeat")
        let set = LimiterSettings(lookaheadMs: 1.5, releaseMs: 250, ceilingDb: -0.48, gainDb: -2, truePeak: true)
        g(p) { p.setLimiter(set) }
        do {
            try p.save(to: file)
            g(p) { p.setLimiter(LimiterSettings()) }
            try p.open(file)
            r["limiter_reopened_matches"] = p.limiter == set
            settle()
            r["limiter_latency_after_reopen"] = Engine.shared.state().map { Int($0.limiter_latency_frames) } ?? -1
            var json = try JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any] ?? [:]
            r["limiter_in_file"] = json["limiter"] != nil
            json["limiter"] = nil
            json["version"] = 6
            let old = out.appendingPathComponent("format6.seqbeat")
            try JSONSerialization.data(withJSONObject: json).write(to: old)
            try p.open(old)
            r["format6_limiter_default"] = p.limiter == LimiterSettings()
            // A format 7 file written before True Peak existed: the setting takes its default.
            var early = try JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any] ?? [:]
            var lim = early["limiter"] as? [String: Any] ?? [:]
            lim["truePeak"] = nil
            early["limiter"] = lim
            let earlyFile = out.appendingPathComponent("format7_no_truepeak.seqbeat")
            try JSONSerialization.data(withJSONObject: early).write(to: earlyFile)
            try p.open(earlyFile)
            r["format7_without_truepeak_opens"] = p.limiter.truePeak && p.limiter.ceilingDb == set.ceilingDb
        } catch {
            r["limiter_file_error"] = "\(error)"
        }
    }

    /// Dirty flag through save, undo past the save point and redo, and autosave recovery.
    private static func dirtyAndAutosave(_ p: Project, _ out: URL, _ r: inout [String: Any]) {
        let file = out.appendingPathComponent("undo_test.seqbeat")
        var d: [String: Bool] = [:]
        g(p) { p.setBpm(150) }
        d["after_change"] = p.isDirty
        d["window_edited_after_change"] = windowEdited(matching: p.isDirty)
        try? p.save(to: file)
        d["after_save"] = p.isDirty
        d["window_edited_after_save"] = windowEdited(matching: p.isDirty)
        g(p) { p.setBpm(151) }
        d["after_change_2"] = p.isDirty
        p.undo()
        d["after_undo_to_save"] = p.isDirty
        p.undo()
        d["after_undo_past_save"] = p.isDirty
        p.redo()
        d["after_redo_to_save"] = p.isDirty
        g(p) { p.setBpm(152) }
        d["after_new_branch"] = p.isDirty
        p.undo()
        d["after_undo_new_branch"] = p.isDirty
        r["dirty"] = d

        // Autosave and recover: the recovered project is the same, keeps its file and stays dirty.
        Document.autosaveDirOverride = out.appendingPathComponent("Autosave")
        g(p) { p.setVolume(p.tracks[0], 0.3) }
        let before = snap(p, out)
        Document.autosave(p)
        r["autosave_written"] = FileManager.default.fileExists(atPath: Document.autosaveURL.path)
        p.clear()
        do {
            try Document.recover(p)
            r["recovered_matches"] = snap(p, out) == before
            r["recovered_file"] = p.fileURL?.lastPathComponent ?? "none"
            r["recovered_dirty"] = p.isDirty
            r["recovered_can_undo"] = p.canUndo
        } catch {
            r["recover_error"] = "\(error)"
        }
        try? p.save(to: file)
        Document.autosave(p)
        r["autosave_removed_when_clean"] = !FileManager.default.fileExists(atPath: Document.autosaveURL.path)
    }

    /// One undo group, as one menu action or mouse gesture makes.
    private static func g(_ p: Project, _ body: () -> Void) {
        p.undoManager.beginUndoGrouping()
        body()
        p.undoManager.endUndoGrouping()
    }

    private static func snap(_ p: Project, _ dir: URL) -> Data {
        let enc = JSONEncoder()
        enc.outputFormatting = [.prettyPrinted, .sortedKeys]
        return (try? enc.encode(p.snapshot(relativeTo: dir))) ?? Data()
    }

    private static func diff(_ a: Data, _ b: Data, _ base: URL) {
        try? a.write(to: base.appendingPathExtension("expected.json"))
        try? b.write(to: base.appendingPathExtension("actual.json"))
    }

    private static func repeatMeasure(_ p: Project, _ st: Status?, _ n: Int, _ acc: [[Double]], _ done: @escaping @MainActor ([[Double]]) -> Void) {
        guard n > 0 else { return done(acc) }
        measure(p, st) { m in repeatMeasure(p, st, n - 1, acc + [m], done) }
    }

    /// Plays scene 0 for two seconds and returns the peak meter of each track in dBFS.
    private static func measure(_ p: Project, _ status: Status?, _ done: @escaping @MainActor ([Double]) -> Void) {
        Engine.shared.locate(0)
        Engine.shared.launchScene(0)
        var peak = [Float](repeating: 0, count: masterBus + 1)
        let timer = Timer(timeInterval: 0.02, repeats: true) { _ in
            MainActor.assumeIsolated {
                guard let st = status else { return }
                for i in 0...masterBus { peak[i] = max(peak[i], st.buses[i].meterL, st.buses[i].meterR) }
            }
        }
        RunLoop.main.add(timer, forMode: .common)
        SelfTestM2.after(2.0) {
            timer.invalidate()
            Engine.shared.stopAll()
            Engine.shared.stop()
            let buses = p.tracks.map(\.bus)
            SelfTestM2.after(0.3) { done(buses.map { Double(gainToDb(peak[$0])) }) }
        }
    }
}
