import AppKit
import CSeqbeat
import Foundation

/// `SEQBEAT_SELFTEST_MODE=fx`: the newer stock audio effects through the Project API.
/// The browser lists them under Audio Effects, all of them go on one track and play without
/// overruns, the Limiter effect's latency reaches the output latency and leaves it when
/// switched off, and a project with them saves and opens the same. Writes `state.json`
/// and `devices.png` (the Devices panel with them) into the self-test directory.
@MainActor
enum SelfTestFx {
    static let names = ["Limiter", "Utility", "Saturator", "Drum Buss", "Auto Filter", "EQ Eight"]

    static func run(_ p: Project, out: URL, status: Status?, log: [String]) {
        var log = log
        var r: [String: Any] = [:]
        try? FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        let catalog = Engine.shared.catalog
        let specs = names.compactMap { n in catalog.first { $0.name == n } }
        r["kinds_found"] = specs.map(\.name)

        // The browser: all of them under Audio Effects (grouped by category).
        let b = BrowserModel.shared
        b.query = ""
        let wasOpen = b.isOpen("sec:effects")
        b.setOpen("sec:effects", true)
        let rows = b.lines
        let fxGroups = Set(rows.filter { $0.parent == "sec:effects" }.map(\.id))
        let inAudio = rows.filter { l in
            l.parent == "sec:effects" || (l.parent.map(fxGroups.contains) ?? false)
        }.compactMap { l -> String? in
            if case .device = l.kind { return l.title } else { return nil }
        }
        b.setOpen("sec:effects", wasOpen)
        r["browser_has_all"] = names.allSatisfy(inAudio.contains)

        guard specs.count == names.count, let drums = p.tracks.first(where: { $0.holdsInstrument }) else {
            r["setup_error"] = "needs every kind and the demo's MIDI track"
            return finish(out, r, log)
        }
        if drums.clips[0] == nil {
            p.createClip(drums, scene: 0)
            for s in [0, 4, 8, 12] { p.setStep(drums, 0, step: s, pitch: 36, on: true, vel: 110) }
        }
        let latency0 = Engine.shared.state().map { Int($0.output_latency_frames) } ?? -1
        p.lastError = nil
        r["all_added"] = specs.map { p.addDevice(DeviceDrag($0), to: drums) }.allSatisfy { $0 } && drums.fx.count == names.count
        r["errors_after_add"] = p.lastError ?? "none"
        r["chain"] = chain(drums)
        p.selectedTrackID = drums.id
        p.detail = .devices

        // Prediction: the master limiter of a new project is 3 ms True Peak (177 frames) and
        // so is the Limiter effect by default: 354 with it on the MIDI track, 177 with it
        // switched off, 354 again once they are also on the audio track.
        r["latency_before"] = latency0
        r["latency_expected"] = [177, 354, 177, 354]
        let before = Engine.shared.state()
        Engine.shared.locate(0)
        Engine.shared.launchScene(0)
        SelfTestM2.after(2.0) {
            r["latency_with_limiter"] = Engine.shared.state().map { Int($0.output_latency_frames) } ?? -1
            snapshot(out.appendingPathComponent("devices.png"))
            // The self tests run with the master at zero (silent): the track's own meter.
            r["drums_meter_dbfs"] = Double(gainToDb(max(status?.buses[drums.bus].meterL ?? 0, status?.buses[drums.bus].meterR ?? 0)))
            if let lim = drums.fx.first(where: { $0.name == "Limiter" }) { p.toggleDevice(drums, lim) }
            SelfTestM2.after(0.5) {
                r["latency_limiter_off"] = Engine.shared.state().map { Int($0.output_latency_frames) } ?? -1
                // The cards side by side: on the audio track, which has no instrument card.
                if let audio = p.tracks.first(where: \.isAudio) {
                    r["audio_all_added"] = specs.map { p.addDevice(DeviceDrag($0), to: audio) }.allSatisfy { $0 }
                    p.selectedTrackID = audio.id
                }
            SelfTestM2.after(0.5) {
                snapshot(out.appendingPathComponent("cards.png"))
                r["latency_audio_limiter_on"] = Engine.shared.state().map { Int($0.output_latency_frames) } ?? -1
                // Drum Buss, Auto Filter and EQ Eight in view: the first three cards off the audio track.
                if let audio = p.tracks.first(where: \.isAudio) {
                    for d in audio.fx.prefix(3) { p.removeDevice(audio, d) }
                    // EQ Eight with a 48 dB low cut at 100 Hz (band 1), a bell of +6 dB, Q 1, at
                    // 1 kHz (band 5) and a high shelf of -4 dB at 8 kHz (band 7), for its card.
                    if let eq = audio.fx.first(where: { $0.name == "EQ Eight" }) {
                        for (i, v) in [(0, 1), (1, 0), (2, 100), (4, 0.7071), (20, 1), (21, 3), (22, 1000), (23, 6), (24, 1),
                                       (30, 1), (31, 5), (32, 8000), (33, -4)] as [(Int, Float)] {
                            p.setParam(audio, eq, i, v)
                        }
                        // The card's curve against the engine's measured response (audio_fx
                        // tests): the bell +6.000 dB at 1 kHz; the low cut -48.16 dB at 50 Hz
                        // and -3.01 dB at 100 Hz (the other bands add a little there).
                        let sr = 48_000.0
                        let one = { (b: Int, f: Double) in EqEightResponse.db(EqEightResponse.band(eq.params, b, sr: sr), f: f, sr: sr) }
                        r["eq8_curve_bell_1k"] = one(4, 1000)
                        r["eq8_curve_cut_50"] = one(0, 50)
                        r["eq8_curve_cut_100"] = one(0, 100)
                        r["eq8_curve_shelf_8k"] = one(6, 8000)
                    }
                }
            SelfTestM2.after(0.3) {
                snapshot(out.appendingPathComponent("cards2.png"))
                // EQ Eight's card whole: the two cards before it off.
                if let audio = p.tracks.first(where: \.isAudio) {
                    for d in audio.fx.prefix(2) { p.removeDevice(audio, d) }
                }
            SelfTestM2.after(0.3) {
                snapshot(out.appendingPathComponent("eq8.png"))
            dragHandle(p) { d in
                r.merge(d) { $1 }
                Engine.shared.stopAll()
                Engine.shared.stop()
                let after = Engine.shared.state()
                r["overruns_during_play"] = Int(after?.overruns ?? 0) - Int(before?.overruns ?? 0)
                r["nonfinite_during_play"] = Int(after?.nonfinite ?? 0) - Int(before?.nonfinite ?? 0)
                r["callbacks_during_play"] = Int(after?.callbacks ?? 0) - Int(before?.callbacks ?? 0)
                // The chain as it is now, with the Limiter switched off, for the reopen check.
                r["chain"] = chain(drums)

                let file = out.appendingPathComponent("fx.seqbeat")
                do {
                    try p.save(to: file)
                    let a = try encoded(p.snapshot(relativeTo: out))
                    try p.open(file)
                    let b = try encoded(p.snapshot(relativeTo: out))
                    r["roundtrip_identical"] = a == b
                    if a != b {
                        try? a.write(to: out.appendingPathComponent("roundtrip_a.json"))
                        try? b.write(to: out.appendingPathComponent("roundtrip_b.json"))
                    }
                    let reopened = p.tracks.first(where: { $0.holdsInstrument && $0.fx.count == names.count }).map(chain) ?? []
                    r["reopened_chain_matches"] = reopened == (r["chain"] as? [String])
                    r["reopen_error"] = p.lastError ?? "none"
                } catch {
                    log.append("save/open: \(error)")
                }
                finish(out, r, log)
            }
            }
            }
            }
            }
        }
    }

    /// Drags band 5's handle on EQ Eight's curve as the card does (EqEightDrag, then
    /// Project.setParams per pointer move): grabbed 5 pt right of and 3 pt under its centre,
    /// moved in 20 steps, each in its own main-queue turn as mouse events come, to 60 pt
    /// right and 20 pt down. Reports where the band went and how many undo steps it left.
    /// Posted mouse events do not reach a SwiftUI gesture in an inactive app, so the
    /// gesture's own wiring is not driven here.
    private static func dragHandle(_ p: Project, _ done: @escaping ([String: Any]) -> Void) {
        guard let audio = p.tracks.first(where: \.isAudio), let eq = audio.fx.first(where: { $0.name == "EQ Eight" }),
              let specs = Engine.shared.catalog.first(where: { $0.name == "EQ Eight" })?.params
        else { return done(["eq8_drag_error": "no EQ Eight"]) }
        let i = 20, sr = 48_000.0
        let before = (eq.params[i + 2], eq.params[i + 3])
        let centre = EqEightBody.handle(eq.params, 4, sr: sr)
        let start = CGPoint(x: centre.x + 5, y: centre.y + 3)
        var r: [String: Any] = ["eq8_drag_before": [before.0, before.1]]
        guard let drag = EqEightDrag(eq.params, start: start, sr: sr) else { return done(["eq8_drag_error": "no band under the pointer"]) }
        r["eq8_drag_band"] = drag.band
        // One undo group per pointer move, as AppKit makes one per event; in a self test the
        // automatic group stays open across main-queue turns (as in the undo self test).
        let um = p.undoManager
        p.resetHistory()
        um.groupsByEvent = false
        func step(_ k: Int) {
            guard k > 20 else {
                let at = CGPoint(x: start.x + 3 * CGFloat(k), y: start.y + CGFloat(k))
                um.beginUndoGrouping()
                p.setParams(audio, eq, drag.values(eq.params, at: at, specs: specs), key: drag.key(eq))
                um.endUndoGrouping()
                return SelfTestM2.after(0.025) { step(k + 1) }
            }
            r["eq8_drag_freq"] = eq.params[i + 2]
            r["eq8_drag_gain"] = eq.params[i + 3]
            // The same values again, under a key of their own so no grouping hides a record:
            // nothing is recorded.
            let changes = p.changeCount
            um.beginUndoGrouping()
            p.setParams(audio, eq, [(i + 2, eq.params[i + 2]), (i + 3, eq.params[i + 3])], key: "eq8-unchanged")
            um.endUndoGrouping()
            r["eq8_unchanged_records"] = p.changeCount - changes
            // Undo until the band is back where it was. The drag's undo steps are the named
            // ones: the groups this test opens around moves that record nothing stay empty.
            var names: [String] = []
            while names.count < 100, (eq.params[i + 2], eq.params[i + 3]) != before, um.canUndo { names.append(um.undoActionName); p.undo() }
            r["eq8_drag_undo_steps"] = names.filter { !$0.isEmpty }.count
            r["eq8_drag_undo_restores"] = (eq.params[i + 2], eq.params[i + 3]) == before
            // Predicted from the curve's geometry: the handle's centre moved 60 pt right and 20
            // pt down is 2154 Hz and -0.4 dB; at the pointer it would be 2297 Hz and -1.4 dB.
            let f = r["eq8_drag_freq"] as? Float ?? 0, g = r["eq8_drag_gain"] as? Float ?? 0
            r["eq8_drag_ok"] = drag.band == 4 && abs(f - 2154.43) < 1 && abs(g + 0.4) < 0.05
                && r["eq8_drag_undo_steps"] as? Int == 1 && r["eq8_drag_undo_restores"] as? Bool == true
                && r["eq8_unchanged_records"] as? Int == 0
            um.groupsByEvent = true
            done(r)
        }
        step(1)
    }

    /// "Name on|off p0,p1,..." for each audio effect, in order.
    private static func chain(_ t: TrackModel) -> [String] {
        t.fx.map { d in "\(d.name) \(d.on ? "on" : "off") \(d.params.map { String(format: "%g", $0) }.joined(separator: ","))" }
    }

    private static func snapshot(_ url: URL) {
        guard let w = NSApp.windows.first(where: { $0.isVisible }), let v = w.contentView?.superview ?? w.contentView,
              let rep = v.bitmapImageRepForCachingDisplay(in: v.bounds) else { return }
        v.cacheDisplay(in: v.bounds, to: rep)
        try? rep.representation(using: .png, properties: [:])?.write(to: url)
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
        json["overruns"] = st?.overruns ?? 0
        json["nonfinite"] = st?.nonfinite ?? 0
        if let data = try? JSONSerialization.data(withJSONObject: json, options: [.prettyPrinted, .sortedKeys]) {
            try? data.write(to: out.appendingPathComponent("state.json"))
        }
        Engine.shared.stop()
        NSApp.terminate(nil)
    }
}
