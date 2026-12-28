import AppKit
import AudioToolbox
import Foundation
import SwiftUI

/// What an Ableton Live set import kept, approximated and left out.
struct LiveImportReport: Codable {
    var file = ""
    var creator = ""
    var tempo = 0.0
    var tracks = 0
    var returns = 0
    var scenes = 0
    var namedScenes = 0
    var audioClips = 0
    var midiClips = 0
    var notes = 0
    /// Distinct sample files loaded, not found, protected Ableton pack content (only Live
    /// plays it), and unreadable for another reason (paths as the set gives them).
    var samplesFound = 0
    var samplesMissing: [String] = []
    var samplesProtected: [String] = []
    var samplesUnreadable: [String] = []
    var clipsMissingSample = 0
    var unwarped = 0
    /// Warped clips whose file runs at the set tempo, and those that do not: in Beats
    /// mode (sliced on a grid or at the file's attacks) and in the other modes, played
    /// re-pitched to the set tempo.
    var warpedAtTempo = 0
    var warpedRepitched = 0
    var beatsGrid = 0
    var beatsAttacks = 0
    var beatsOffTempo = 0
    /// Clips in Complex mode, time-stretched when off the set tempo.
    var complex = 0
    var complexOffTempo = 0
    var oneShots = 0
    /// Clips that start or loop somewhere other than their beginning.
    var regionClips = 0
    /// Streamed clips whose loop point is too far from their launch point for one head.
    var loopPointNotCovered = 0
    /// Clip transpositions and launch settings seqbeat does not play yet.
    var transposedIgnored = 0
    var nonTriggerLaunch = 0
    var instruments: [String] = []
    /// Live devices left out, by device name, and plugins Live loaded.
    var devicesLeftOut: [String: Int] = [:]
    /// How Live's master Limiter was carried over to SeqBeat's master limiter, if it was.
    var masterLimiter: String?
    /// Live devices played by SeqBeat's own effects, by effect; what of them does not carry
    /// over, with how many devices each note is about; and what each rack played.
    var devicesImported: [String: Int] = [:]
    var deviceNotes: [String: Int] = [:]
    var racks: [String] = []
    var tracksDropped: [String] = []
    var scenesDropped = 0
    var parseMs = 0.0
    var loadMs = 0.0

    var summary: String {
        var s = "\(tracks) tracks, \(returns) returns, \(scenes) scenes, \(audioClips) audio and \(midiClips) MIDI clips at \(tempo) BPM."
        s += "\n\(samplesFound) samples found"
        if !samplesMissing.isEmpty { s += ", \(samplesMissing.count) not found" }
        if !samplesProtected.isEmpty { s += ", \(samplesProtected.count) protected Ableton pack samples that only Live plays" }
        if !samplesUnreadable.isEmpty { s += ", \(samplesUnreadable.count) unreadable" }
        s += "."
        if clipsMissingSample > 0 { s += " \(clipsMissingSample) clips stay silent." }
        s += "\nWarped clips at the set tempo: \(warpedAtTempo); off it: \(beatsOffTempo + complexOffTempo + warpedRepitched)."
        s += "\nBeats mode: \(beatsGrid + beatsAttacks) clips, sliced on a grid (\(beatsGrid)) or at the file's attacks (\(beatsAttacks)); \(beatsOffTempo) of them off the set tempo."
        s += "\nComplex mode: \(complex) clips, time-stretched when off the set tempo; \(complexOffTempo) of them off it."
        if warpedRepitched > 0 { s += "\nOther warp modes off the set tempo, re-pitched to it: \(warpedRepitched)." }
        if transposedIgnored > 0 { s += "\nClip transpositions not played: \(transposedIgnored)." }
        if !instruments.isEmpty { s += "\nInstruments: \(instruments.joined(separator: ", "))." }
        if let masterLimiter { s += "\n\(masterLimiter)" }
        if !devicesImported.isEmpty {
            s += "\nLive devices played by SeqBeat's effects: " + devicesImported.sorted { $0.key < $1.key }.map { "\($0.key) x\($0.value)" }.joined(separator: ", ") + "."
        }
        for n in deviceNotes.sorted(by: { $0.key < $1.key }) { s += "\n- \(n.key)" + (n.value > 1 ? " (x\(n.value))" : "") + "." }
        for r in racks { s += "\nRack \(r)." }
        if !devicesLeftOut.isEmpty {
            s += "\nLive devices left out: " + devicesLeftOut.sorted { $0.key < $1.key }.map { "\($0.key) x\($0.value)" }.joined(separator: ", ") + "."
        }
        if !tracksDropped.isEmpty { s += "\nTracks over the limit, not imported: \(tracksDropped.joined(separator: ", "))." }
        if scenesDropped > 0 { s += "\nScenes over the limit, not imported: \(scenesDropped)." }
        return s
    }
}

struct LiveImportError: Error, CustomStringConvertible {
    let description: String
}

@MainActor
enum LiveSetImport {
    /// Two tempos closer than this (relative) count as the same: no re-pitch is heard.
    static let sameTempo = 0.0005

    // MARK: file

    /// The set's XML: the .als file is gzip-compressed.
    nonisolated static func xml(_ url: URL) throws -> XMLDocument {
        let data = try Data(contentsOf: url)
        let xml = try gunzip(data)
        do {
            return try XMLDocument(data: xml, options: [])
        } catch {
            throw LiveImportError(description: "\(url.lastPathComponent): the set's XML did not parse (\(error.localizedDescription))")
        }
    }

    /// Decompresses a gzip member (RFC 1952) and checks its stored length.
    nonisolated static func gunzip(_ d: Data) throws -> Data {
        let b = [UInt8](d)
        guard b.count > 18, b[0] == 0x1F, b[1] == 0x8B, b[2] == 8 else {
            throw LiveImportError(description: "not a gzip file: an Ableton Live set is gzip-compressed XML")
        }
        let flags = b[3]
        var i = 10
        if flags & 4 != 0 { i += 2 + Int(b[i]) + Int(b[i + 1]) << 8 }
        if flags & 8 != 0 { while i < b.count, b[i] != 0 { i += 1 }; i += 1 }
        if flags & 16 != 0 { while i < b.count, b[i] != 0 { i += 1 }; i += 1 }
        if flags & 2 != 0 { i += 2 }
        guard i < b.count - 8 else { throw LiveImportError(description: "truncated gzip header") }
        let raw = d.subdata(in: (d.startIndex + i)..<(d.endIndex - 8))
        let out: Data
        do {
            out = try (raw as NSData).decompressed(using: .zlib) as Data
        } catch {
            throw LiveImportError(description: "the set did not decompress (\(error.localizedDescription))")
        }
        let n = b.count
        let isize = UInt32(b[n - 4]) | UInt32(b[n - 3]) << 8 | UInt32(b[n - 2]) << 16 | UInt32(b[n - 1]) << 24
        guard UInt32(truncatingIfNeeded: out.count) == isize else {
            throw LiveImportError(description: "the set decompressed to \(out.count) bytes, its header says \(isize)")
        }
        return out
    }

    // MARK: import

    /// Replaces the project with the Session view of the Live set at `url`. Audio clips
    /// keep their file, start, loop and warp markers; MIDI clips their notes; MIDI tracks
    /// get `instrument` (OldSchoolBox when installed). Live's devices that SeqBeat has an
    /// effect for become that effect (see LiveDeviceMap), racks that play one chain become
    /// that chain, and the master's last Limiter sets the master limiter; the others are
    /// left out.
    static func run(_ url: URL, into p: Project, instrument: PluginInfo?) throws -> LiveImportReport {
        var rep = LiveImportReport()
        rep.file = url.path
        let t0 = Date()
        let doc = try xml(url)
        guard let root = doc.rootElement(), root.name == "Ableton", let set = root.child("LiveSet") else {
            throw LiveImportError(description: "\(url.lastPathComponent) is not an Ableton Live set")
        }
        rep.creator = root.attribute(forName: "Creator")?.stringValue ?? ""
        rep.parseMs = Date().timeIntervalSince(t0) * 1000
        let t1 = Date()
        let dir = url.deletingLastPathComponent()
        let tempo = set.num("MainTrack/DeviceChain/Mixer/Tempo/Manual") ?? 120
        rep.tempo = tempo

        Engine.shared.stop()
        p.undoSuspended += 1
        defer {
            p.undoSuspended -= 1
            p.resetHistory()
        }
        p.clear()
        p.setBpm(tempo)

        let scenes = set.child("Scenes")?.elements(forName: "Scene") ?? []
        rep.scenes = min(scenes.count, maxScenes)
        rep.scenesDropped = max(0, scenes.count - maxScenes)
        p.sceneCount = max(1, rep.scenes)
        for (i, s) in scenes.prefix(maxScenes).enumerated() {
            if let n = s.val("Name"), !n.isEmpty {
                p.sceneNames[i] = n
                rep.namedScenes += 1
            }
        }

        if let m = set.child("MainTrack") {
            mixer(m, p.master, p)
            let lim = masterLimiter(m, p, &rep)
            importChain(m, p.master, p, &rep, skip: lim)
        }
        let all = set.child("Tracks")?.children?.compactMap { $0 as? XMLElement } ?? []
        for r in all where r.name == "ReturnTrack" {
            guard let rt = p.addReturn() else {
                rep.tracksDropped.append(r.val("Name/EffectiveName") ?? "?")
                continue
            }
            rt.name = r.val("Name/EffectiveName") ?? rt.name
            rt.color = liveColor(r.num("Color").map(Int.init) ?? 0)
            mixer(r, rt, p)
            importChain(r, rt, p, &rep)
        }
        rep.returns = p.returns.count

        var samples: [String: SampleRef?] = [:]
        for e in all where e.name == "AudioTrack" || e.name == "MidiTrack" {
            let name = e.val("Name/EffectiveName") ?? "?"
            guard let t = p.addTrack(kind: e.name == "AudioTrack" ? .audio : .midi, withDrumSynth: false) else {
                rep.tracksDropped.append(name)
                continue
            }
            t.name = name
            t.color = liveColor(e.num("Color").map(Int.init) ?? 0)
            mixer(e, t, p)
            let sends = e.at("DeviceChain/Mixer/Sends")?.elements(forName: "TrackSendHolder") ?? []
            for (i, h) in sends.enumerated() where i < p.returns.count {
                p.setSend(t, p.returns[i], sendGain(h.num("Send/Manual") ?? 0))
            }
            importChain(e, t, p, &rep)
            if t.kind == .midi, let instrument {
                if p.loadPlugin(t, instrument, openEditor: false) != nil {
                    if !rep.instruments.contains(instrument.name) { rep.instruments.append(instrument.name) }
                } else {
                    p.lastError = nil
                }
            }
            let slots = e.at("DeviceChain/MainSequencer/ClipSlotList")?.elements(forName: "ClipSlot") ?? []
            for (scene, slot) in slots.prefix(maxScenes).enumerated() {
                guard let v = slot.at("ClipSlot/Value"), let c = v.children?.compactMap({ $0 as? XMLElement }).first else { continue }
                if c.val("LaunchMode").map({ $0 != "0" }) ?? false { rep.nonTriggerLaunch += 1 }
                let clip: ClipModel?
                if c.name == "AudioClip" {
                    clip = audioClip(c, t, tempo: tempo, dir: dir, samples: &samples, p, &rep)
                } else if c.name == "MidiClip" {
                    clip = midiClip(c, t, &rep)
                } else {
                    clip = nil
                }
                guard let clip else { continue }
                t.clips[scene] = clip
                p.push(t, scene)
            }
        }
        rep.tracks = p.tracks.count
        rep.samplesFound = samples.values.filter { $0 != nil }.count
        rep.loadMs = Date().timeIntervalSince(t1) * 1000
        p.selectedTrackID = p.tracks.first?.id
        p.selection = nil
        p.fileURL = nil
        return rep
    }

    // MARK: clips

    private static func audioClip(_ c: XMLElement, _ t: TrackModel, tempo: Double, dir: URL,
                                  samples: inout [String: SampleRef?], _ p: Project, _ rep: inout LiveImportReport) -> ClipModel? {
        let rel = c.val("SampleRef/FileRef/RelativePath") ?? ""
        let absPath = c.val("SampleRef/FileRef/Path") ?? ""
        let key = rel.isEmpty ? absPath : rel
        guard !key.isEmpty else { return nil }
        rep.audioClips += 1
        let warped = c.val("IsWarped") == "true"
        let loopOn = c.val("Loop/LoopOn") == "true"
        let ls = c.num("Loop/LoopStart") ?? 0
        let le = c.num("Loop/LoopEnd") ?? 0
        // Live keeps the start marker relative to the loop start; with the loop off the
        // loop brace is the start and end markers.
        let s = loopOn ? ls + (c.num("Loop/StartRelative") ?? 0) : ls
        let pitchSemi = (c.num("PitchCoarse") ?? 0) + (c.num("PitchFine") ?? 0) / 100.0
        let pitchFactor = pitchSemi != 0 ? pow(2.0, pitchSemi / 12.0) : 1.0
        let markers = (c.child("WarpMarkers")?.elements(forName: "WarpMarker") ?? []).compactMap { m -> (Double, Double)? in
            guard let b = m.attribute(forName: "BeatTime")?.stringValue.flatMap(Double.init),
                  let sec = m.attribute(forName: "SecTime")?.stringValue.flatMap(Double.init) else { return nil }
            return (b, sec)
        }
        var region = ClipRegion()
        let len: Int
        if warped, markers.count >= 2 {
            // Beats: the clip's ticks start at the earlier of the start and loop points.
            let a = loopOn ? min(s, ls) : s
            let tick = { (beats: Double) in (beats - a) * Double(PPQ) }
            len = Int(tick(le).rounded())
            region.start = Int(tick(s).rounded())
            region.loopStart = loopOn ? Int(tick(ls).rounded()) : region.start
            region.warp = markers.map { .init(tick: tick($0.0), sec: $0.1) }
            // At the set tempo only when every segment between markers is.
            let atTempo = zip(markers, markers.dropFirst()).allSatisfy { a, b in
                b.1 > a.1 && abs((b.0 - a.0) / (b.1 - a.1) * 60 / tempo - 1) < sameTempo
            }
            if c.val("WarpMode") == "0" {
                // Live's Beats mode: Preserve is 0 (1 bar) to 5 (1/32) or 6 (transients);
                // Transient Loop Mode 0 off, 1 forward, 2 back and forth.
                let preserve = min(max(Int(c.num("TransientResolution") ?? 6), 0), 6)
                region.beats = .init(preserve: preserve, loop: min(max(Int(c.num("TransientLoopMode") ?? 0), 0), 2), origin: tick(0))
                if preserve == ClipRegion.Beats.transients { rep.beatsAttacks += 1 } else { rep.beatsGrid += 1 }
                if !atTempo { rep.beatsOffTempo += 1 }
                if pitchSemi != 0 { rep.transposedIgnored += 1 }
            } else if c.val("WarpMode") == "4" {
                // Complex: time-stretched whenever the clip runs off its file's tempo.
                region.stretch = true
                rep.complex += 1
                if !atTempo { rep.complexOffTempo += 1 }
                if pitchSemi != 0 { rep.transposedIgnored += 1 }
            } else {
                if pitchFactor != 1.0, let firstSec = region.warp.first?.sec {
                    region.warp = region.warp.map { .init(tick: $0.tick, sec: firstSec + ($0.sec - firstSec) * pitchFactor) }
                }
                if !atTempo {
                    rep.warpedRepitched += 1
                }
            }
            if atTempo { rep.warpedAtTempo += 1 }
        } else {
            // Seconds from the file start; clip tick 0 is the file start.
            let tick = { (sec: Double) in sec * tempo / 60 * Double(PPQ) }
            len = Int(tick(le).rounded())
            region.start = Int(tick(s).rounded())
            region.loopStart = Int(tick(loopOn ? ls : s).rounded())
            if pitchFactor != 1.0 {
                let durSec = max(le, s + 1.0)
                region.warp = [
                    .init(tick: 0, sec: 0),
                    .init(tick: tick(durSec), sec: durSec * pitchFactor),
                ]
            }
            rep.unwarped += 1
        }
        region.oneShot = !loopOn
        if region.oneShot { rep.oneShots += 1 }
        if region.start != 0 || region.loopStart != region.start { rep.regionClips += 1 }

        let clip = ClipModel(name: c.val("Name") ?? "", color: t.color, lenTicks: max(STEP, len))
        clip.gain = Float(c.num("SampleVolume") ?? 1)
        clip.region = region == ClipRegion() ? nil : region
        let candidates = [rel.isEmpty ? nil : dir.appendingPathComponent(rel).standardizedFileURL,
                          absPath.isEmpty ? nil : URL(fileURLWithPath: absPath)].compactMap { $0 }
        clip.samplePath = candidates.first?.path
        if samples[key] == nil {
            var loaded: SampleRef?
            if let url = candidates.first(where: { FileManager.default.fileExists(atPath: $0.path) }) {
                do {
                    loaded = try SampleLoader.load(url, bpm: tempo)
                } catch {
                    if isAbletonContent(url) { rep.samplesProtected.append(key) } else { rep.samplesUnreadable.append("\(key): \(error)") }
                }
            } else {
                rep.samplesMissing.append(key)
            }
            samples[key] = .some(loaded)
        }
        if let s = samples[key] ?? nil {
            clip.sample = s
            clip.samplePath = s.url.path
            if s.isStreamed, let r = clip.region {
                let head = SampleRef.headFrames(bpm: tempo, rate: s.sampleRate)
                let h = r.headRange(lenTicks: clip.lenTicks, bpm: tempo, rate: s.sampleRate, head: head, fileFrames: s.frames,
                                    maxSpan: Int(Project.maxHeadSpanSeconds * s.sampleRate), reach: r.headReach)
                if !h.loopCovered { rep.loopPointNotCovered += 1 }
            }
        } else {
            rep.clipsMissingSample += 1
        }
        return clip
    }

    private static func midiClip(_ c: XMLElement, _ t: TrackModel, _ rep: inout LiveImportReport) -> ClipModel {
        rep.midiClips += 1
        let ls = c.num("Loop/LoopStart") ?? 0
        let le = c.num("Loop/LoopEnd") ?? 4
        let tick = { (beats: Double) in Int(((beats - ls) * Double(PPQ)).rounded()) }
        var notes: [NoteModel] = []
        for k in c.at("Notes/KeyTracks")?.elements(forName: "KeyTrack") ?? [] {
            guard let key = k.num("MidiKey").map(Int.init), (0...127).contains(key) else { continue }
            for n in k.child("Notes")?.elements(forName: "MidiNoteEvent") ?? [] {
                if n.attribute(forName: "IsEnabled")?.stringValue == "false" { continue }
                let a = { (name: String) in n.attribute(forName: name)?.stringValue.flatMap(Double.init) }
                guard let time = a("Time"), let dur = a("Duration"), let vel = a("Velocity") else { continue }
                let start = tick(ls + time)
                guard start >= 0 else { continue }
                notes.append(NoteModel(start: start, len: max(1, Int((dur * Double(PPQ)).rounded())), pitch: UInt8(key),
                                       vel: UInt8(clamping: Int(vel.rounded()))))
            }
        }
        rep.notes += notes.count
        return ClipModel(name: c.val("Name") ?? "", color: t.color, lenTicks: max(STEP, tick(le)), notes: notes.sorted { $0.start < $1.start })
    }

    /// AIFF-C with Ableton's own compression type: sample content of Ableton packs, which
    /// only Live decodes.
    nonisolated static func isAbletonContent(_ url: URL) -> Bool {
        guard let h = try? FileHandle(forReadingFrom: url) else { return false }
        defer { try? h.close() }
        guard let b = try? h.read(upToCount: 4096).map([UInt8].init), b.count > 12,
              b[0..<4] == [0x46, 0x4F, 0x52, 0x4D], b[8..<12] == [0x41, 0x49, 0x46, 0x43] else { return false }
        var i = 12
        while i + 8 <= b.count {
            let id = Array(b[i..<(i + 4)])
            let n = Int(b[i + 4]) << 24 | Int(b[i + 5]) << 16 | Int(b[i + 6]) << 8 | Int(b[i + 7])
            if id == [0x43, 0x4F, 0x4D, 0x4D] {
                let c = i + 8 + 18
                return c + 4 <= b.count && b[c..<(c + 4)] == [0x61, 0x62, 0x6C, 0x65]
            }
            i += 8 + n + (n & 1)
        }
        return false
    }

    // MARK: mixer and devices

    private static func mixer(_ e: XMLElement, _ t: TrackModel, _ p: Project) {
        if let v = e.num("DeviceChain/Mixer/Volume/Manual") { p.setVolume(t, Float(min(max(v, 0), 2))) }
        if let v = e.num("DeviceChain/Mixer/Pan/Manual") { p.setPan(t, Float(min(max(v, -1), 1))) }
        if e.val("DeviceChain/Mixer/Speaker/Manual") == "false", !t.mute { p.toggleMute(t) }
    }

    /// Live's send knob goes down to -inf at about -70 dB; seqbeat's stops at -60 dB.
    private static func sendGain(_ v: Double) -> Float { v < 0.001 ? 0 : Float(min(v, 1)) }

    /// Counts a device SeqBeat plays nothing for.
    private static func leftOut(_ d: XMLElement, _ rep: inout LiveImportReport) {
        var name = d.name ?? "?"
        if name == "PluginDevice", let info = d.child("PluginDesc")?.children?.compactMap({ $0 as? XMLElement }).first {
            name = "plugin " + (info.val("PlugName") ?? info.val("Name") ?? "?")
        }
        rep.devicesLeftOut[name, default: 0] += 1
    }

    /// A track's own chain, in order, onto `t`: devices SeqBeat has an effect for become
    /// that effect, racks the chain they play; `skip` (the master's Limiter, which sets the
    /// master limiter) is not added. Instruments and MIDI effects count as left out.
    private static func importChain(_ e: XMLElement, _ t: TrackModel, _ p: Project, _ rep: inout LiveImportReport, skip: XMLElement? = nil) {
        for d in devices(e) where d !== skip {
            if d.name == "AudioEffectGroupDevice" {
                importRack(d, t, p, &rep)
            } else if let ms = LiveDeviceMap.devices(d) {
                for m in ms { add(m, t, p, &rep) }
            } else {
                leftOut(d, &rep)
            }
        }
    }

    /// A rack plays as its one chain at full level, when every device in it maps;
    /// otherwise it is left out, and the report says why.
    private static func importRack(_ r: XMLElement, _ t: TrackModel, _ p: Project, _ rep: inout LiveImportReport) {
        let label = "\(t.name) / \(r.val("UserName").flatMap { $0.isEmpty ? nil : $0 } ?? "Audio Effect Rack")"
        if r.val("On/Manual") == "false" {
            rep.racks.append("\(label): switched off, nothing to add")
            return
        }
        guard let c = LiveDeviceMap.rackChain(r) else {
            rep.racks.append("\(label): its chains play mixed (Dry/Wet between its ends), left out")
            leftOut(r, &rep)
            return
        }
        let missing = c.devices.compactMap(\.name).filter { !LiveDeviceMap.mapped.contains($0) }
        if !missing.isEmpty {
            rep.racks.append("\(label): its chain holds \(missing.joined(separator: ", ")), which SeqBeat has no effect for, left out")
            leftOut(r, &rep)
            return
        }
        // A chain volume a macro sets off the known points of Live's fader is played at 0 dB.
        let gain = c.volumeDb ?? 0
        let unknown = c.volumeDb == nil ? "; its volume, set by a macro where Live's fader curve is not known, is played at 0 dB" : ""
        if c.devices.isEmpty, abs(gain) <= 0.01 {
            rep.racks.append("\(label): plays its empty chain \(c.name), nothing to add" + unknown)
            return
        }
        let before = t.fx.count
        for d in c.devices {
            for m in LiveDeviceMap.devices(d, macros: c.macros) ?? [] { add(m, t, p, &rep) }
        }
        let added = t.fx.count - before
        // The chain's own volume, after its devices.
        if abs(gain) > 0.01 {
            var u = MappedDevice(effect: "Utility")
            u.values[0] = Float(gain)
            add(u, t, p, &rep)
        }
        // Live names an unnamed chain after its devices: then the name says nothing more.
        let chain = c.name.contains(" | ") || c.name.isEmpty ? "its chain" : "its chain \(c.name)"
        rep.racks.append("\(label): plays \(chain): \(c.devices.count) devices as \(added) effects, with the values its macros give them" + (abs(gain) > 0.01 ? String(format: ", and a Utility for the chain's %+.1f dB", gain) : "") + unknown)
    }

    /// Adds one mapped device at the end of `t`'s chain.
    private static func add(_ m: MappedDevice, _ t: TrackModel, _ p: Project, _ rep: inout LiveImportReport) {
        if m.neutral {
            rep.deviceNotes["\(m.effect): at Dry/Wet 0 it passes its input unchanged, not added", default: 0] += 1
            return
        }
        guard let spec = Engine.shared.catalog.first(where: { $0.name == m.effect }), let d = p.addBuiltinFx(t, kind: spec.id) else {
            rep.deviceNotes["\(t.name): the chain is full (8 effects), \(m.effect) left out", default: 0] += 1
            p.lastError = nil
            return
        }
        for (i, v) in m.values.sorted(by: { $0.key < $1.key }) { p.setParam(t, d, i, v) }
        if !m.on { p.toggleDevice(t, d) }
        rep.devicesImported[m.effect, default: 0] += 1
        for n in m.notes { rep.deviceNotes[n, default: 0] += 1 }
    }

    /// The devices of a track's own chain, in order (racks are one device each).
    private static func devices(_ e: XMLElement) -> [XMLElement] {
        e.at("DeviceChain/DeviceChain/Devices")?.children?.compactMap { $0 as? XMLElement } ?? []
    }

    /// Live's last switched-on Limiter in the master chain becomes SeqBeat's master
    /// limiter. With Maximize on, Live's manual says the gain knob becomes Output and the
    /// ceiling becomes Threshold, and the gain is the inverse of the threshold. Live's
    /// lookahead choices are 1.5, 3 and 6 ms, stored as 0, 1, 2 (an assumption from the
    /// order, as is Mode 2 = True Peak). The release is not
    /// carried over: Auto Release has no counterpart, and the stored value's unit is not
    /// documented.
    @discardableResult
    private static func masterLimiter(_ m: XMLElement, _ p: Project, _ rep: inout LiveImportReport) -> XMLElement? {
        guard let d = devices(m).last(where: { $0.name == "Limiter" && $0.val("On/Manual") != "false" }) else { return nil }
        let maximize = d.val("Maximize/Manual") == "true"
        var l = LimiterSettings()
        if maximize {
            l.gainDb = Float(0 - (d.num("MaximizeThreshold/Manual") ?? 0))
            l.ceilingDb = Float(d.num("MaximizeOutput/Manual") ?? -0.3)
        } else {
            l.gainDb = Float(d.num("Gain/Manual") ?? 0)
            l.ceilingDb = Float(d.num("Ceiling/Manual") ?? -0.3)
        }
        // Live's ceiling modes, in its manual's order: Standard, Soft Clip, True Peak.
        let mode = d.val("Mode/Manual") ?? "0"
        l.truePeak = mode == "2"
        let look = Int(d.num("Lookahead/Manual") ?? 1)
        l.lookaheadMs = LimiterSettings.lookaheadChoices.indices.contains(look) ? LimiterSettings.lookaheadChoices[look] : 3
        p.setLimiter(l)
        let set = p.limiter
        var s = String(format: "Master limiter from Live's Limiter%@: gain %+.1f dB, ceiling %.2f dB, lookahead %@ ms, %@.",
                       maximize ? " (Maximize)" : "", set.gainDb, set.ceilingDb, set.lookaheadMs == 1.5 ? "1.5" : String(format: "%.0f", set.lookaheadMs),
                       set.truePeak ? "True Peak" : "sample peak (Live's Standard mode)")
        s += d.val("AutoRelease/Manual") == "true" ? " Live's Auto Release is played as a 100 ms release." : " Live's release is not carried over: 100 ms."
        if mode == "1" { s += " Live's Soft Clip mode is played as Standard." }
        if d.val("Routing/Manual").map({ $0 != "0" }) ?? false { s += " Live's M/S routing is played as L/R." }
        rep.masterLimiter = s
        return d
    }

    /// An approximation of Live's 70-colour palette (14 hues in 5 rows): Live does not
    /// store the colours themselves.
    static func liveColor(_ i: Int) -> Color {
        let i = min(max(i, 0), 69)
        let row = i / 14
        let hue = Double(i % 14) / 14
        let sat = [0.75, 0.45, 0.25, 0.55, 0.65][row]
        let bri = [0.85, 0.95, 0.95, 0.65, 0.5][row]
        return Color(hue: hue, saturation: sat, brightness: bri)
    }

    /// The OldSchoolBox instrument, when it is installed.
    static func oldSchoolBox() -> PluginInfo? {
        PluginCatalog.scan().instruments.first { $0.desc.componentSubType == fourCC("Osb0") && $0.desc.componentManufacturer == fourCC("Fblb") }
    }
}

extension XMLElement {
    func child(_ name: String) -> XMLElement? { elements(forName: name).first }
    func at(_ path: String) -> XMLElement? {
        path.split(separator: "/").reduce(Optional(self)) { $0?.child(String($1)) }
    }
    /// The Value attribute of the element at `path`.
    func val(_ path: String) -> String? { at(path)?.attribute(forName: "Value")?.stringValue }
    func num(_ path: String) -> Double? { val(path).flatMap(Double.init) }
}
