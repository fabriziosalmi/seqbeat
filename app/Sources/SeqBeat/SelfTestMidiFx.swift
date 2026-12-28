import AppKit
import CSeqbeat
import Foundation

/// `SEQBEAT_SELFTEST_MODE=midifx`: MIDI effects through the Project API. The browser lists
/// them in their own section, they go only on MIDI tracks and four at most, the chain plays
/// without overruns, and a project with them saves and opens the same, as do format 5 files.
/// Writes `state.json` into the self-test directory, then quits.
@MainActor
enum SelfTestMidiFx {
    static func run(_ p: Project, out: URL, status: Status?, log: [String]) {
        var log = log
        var r: [String: Any] = [:]
        try? FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        let catalog = Engine.shared.catalog
        let midi = catalog.filter(\.isMidi)
        r["midi_kinds"] = midi.map(\.name)

        // The browser: a MIDI Effects section with exactly those, none in Audio Effects.
        let b = BrowserModel.shared
        b.query = ""
        let sections = ["sec:instruments", "sec:midiEffects", "sec:effects"]
        let wasOpen = sections.map(b.isOpen)
        for s in sections { b.setOpen(s, true) }
        let rows = b.lines
        for (s, o) in zip(sections, wasOpen) { b.setOpen(s, o) }
        let inMidi = rows.filter { $0.parent == "sec:midiEffects" }.map(\.title)
        let fxGroups = Set(rows.filter { $0.parent == "sec:effects" }.map(\.id))
        let inAudio = rows.filter { l in
            l.parent == "sec:effects" || (l.parent.map(fxGroups.contains) ?? false)
        }.compactMap { l -> DeviceSpec? in
            if case let .device(d) = l.kind { return d } else { return nil }
        }
        r["browser_midi_rows"] = inMidi
        r["browser_audio_has_midi"] = inAudio.contains(where: \.isMidi)
        r["browser_section_title"] = rows.first { $0.id == "sec:midiEffects" }?.title ?? "missing"

        // Where they may go.
        guard let drums = p.tracks.first(where: { $0.holdsInstrument }), let audio = p.tracks.first(where: \.isAudio),
              midi.count == 5 else {
            r["setup_error"] = "needs the demo's MIDI and audio tracks and five MIDI kinds"
            return finish(out, r, log)
        }
        if drums.clips[0] == nil {
            p.createClip(drums, scene: 0)
            for s in [0, 4, 8, 12] { p.setStep(drums, 0, step: s, pitch: 36, on: true, vel: 110) }
        }
        p.lastError = nil
        r["audio_track_refused"] = !p.addDevice(DeviceDrag(midi[0]), to: audio) && audio.midiFx.isEmpty && audio.fx.isEmpty
        r["audio_track_message"] = p.lastError ?? "none"
        p.lastError = nil
        // Arpeggiator, Chord, Scale, Note Length: four; the fifth (Velocity) is refused.
        let added = midi.prefix(4).map { p.addDevice(DeviceDrag($0), to: drums) }
        r["four_added"] = added.allSatisfy { $0 } && drums.midiFx.count == 4
        r["fifth_refused"] = !p.addDevice(DeviceDrag(midi[4]), to: drums) && drums.midiFx.count == 4
        r["fifth_message"] = p.lastError ?? "none"
        p.lastError = nil
        r["audio_fx_untouched"] = drums.fx.isEmpty

        // Edits: Chord first, Arpeggiator at 1/8, Scale off; Note Length out, Velocity in.
        if let chord = drums.midiFx.first(where: { $0.name == "Chord" }) {
            p.moveFx(drums, chord, by: -1)
        }
        if let arp = drums.midiFx.first(where: { $0.name == "Arpeggiator" }) { p.setParam(drums, arp, 1, 4) }
        if let scale = drums.midiFx.first(where: { $0.name == "Scale" }) { p.toggleDevice(drums, scale) }
        if let len = drums.midiFx.first(where: { $0.name == "Note Length" }) { p.removeDevice(drums, len) }
        r["velocity_added_after_remove"] = p.addDevice(DeviceDrag(midi[4]), to: drums)
        r["chain"] = chain(drums)
        r["errors_after_edits"] = p.lastError ?? "none"

        // Play the chain for two seconds.
        let before = Engine.shared.state()
        Engine.shared.locate(0)
        Engine.shared.launchScene(0)
        SelfTestM2.after(2.0) {
            Engine.shared.stopAll()
            Engine.shared.stop()
            let after = Engine.shared.state()
            r["overruns_during_play"] = Int(after?.overruns ?? 0) - Int(before?.overruns ?? 0)
            r["nonfinite_during_play"] = Int(after?.nonfinite ?? 0) - Int(before?.nonfinite ?? 0)
            r["callbacks_during_play"] = Int(after?.callbacks ?? 0) - Int(before?.callbacks ?? 0)

            // Save, open, compare; then the same project as format 5, without MIDI effects.
            let file = out.appendingPathComponent("midifx.seqbeat")
            do {
                try p.save(to: file)
                let a = try encoded(p.snapshot(relativeTo: out))
                let saved = try JSONDecoder().decode(ProjectFile.self, from: Data(contentsOf: file))
                r["saved_version"] = saved.version
                try p.open(file)
                let b = try encoded(p.snapshot(relativeTo: out))
                r["roundtrip_identical"] = a == b
                if a != b {
                    try? a.write(to: out.appendingPathComponent("roundtrip_a.json"))
                    try? b.write(to: out.appendingPathComponent("roundtrip_b.json"))
                }
                r["reopened_chain"] = p.tracks.first(where: { !$0.midiFx.isEmpty }).map(chain) ?? []
                r["reopened_chain_matches"] = (r["reopened_chain"] as? [String]) == (r["chain"] as? [String])
                r["reopen_error"] = p.lastError ?? "none"

                var old = saved
                old.version = 5
                for i in old.tracks.indices { old.tracks[i].midiFx = nil }
                let oldFile = out.appendingPathComponent("format5.seqbeat")
                try encoded(old).write(to: oldFile)
                p.lastError = nil
                try p.open(oldFile)
                r["format5_opens"] = p.tracks.count == saved.tracks.count && p.tracks.allSatisfy(\.midiFx.isEmpty)
                r["format5_error"] = p.lastError ?? "none"
            } catch {
                log.append("save/open: \(error)")
            }
            finish(out, r, log)
        }
    }

    /// "Name on|off p0,p1,..." for each MIDI effect, in order.
    private static func chain(_ t: TrackModel) -> [String] {
        t.midiFx.map { d in "\(d.name) \(d.on ? "on" : "off") \(d.params.map { String(format: "%g", $0) }.joined(separator: ","))" }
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
        if let data = try? JSONSerialization.data(withJSONObject: json, options: [.prettyPrinted, .sortedKeys]) {
            try? data.write(to: out.appendingPathComponent("state.json"))
        }
        Engine.shared.stop()
        NSApp.terminate(nil)
    }
}
