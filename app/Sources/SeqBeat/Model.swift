import AppKit
import AudioToolbox
import CSeqbeat
import Foundation
import Observation
import SwiftUI

let PPQ = Int(SB_PPQ)
let STEP = Int(SB_STEP_TICKS)
let BAR = Int(SB_BAR_TICKS)
let maxTracks = Int(SB_MAX_TRACKS)
let maxScenes = Int(SB_MAX_SCENES)
let maxSlots = Int(SB_MAX_SLOTS)
let masterBus = Int(SB_MASTER)

enum DeviceSource: Equatable {
    case builtin(UInt32)
    case plugin(AudioComponentDescription, manufacturer: String)

    static func == (a: DeviceSource, b: DeviceSource) -> Bool {
        switch (a, b) {
        case let (.builtin(x), .builtin(y)): return x == y
        case let (.plugin(x, _), .plugin(y, _)):
            return x.componentType == y.componentType && x.componentSubType == y.componentSubType
                && x.componentManufacturer == y.componentManufacturer
        default: return false
        }
    }
}

@MainActor
@Observable
final class DeviceModel: Identifiable {
    let id = UUID()
    let source: DeviceSource
    let name: String
    let isInstrument: Bool
    var params: [Float]
    var on = true
    /// The running Audio Unit instance, for plugins.
    @ObservationIgnored var unit: AudioUnit?

    init(source: DeviceSource, name: String, isInstrument: Bool, params: [Float], unit: AudioUnit? = nil) {
        self.source = source
        self.name = name
        self.isInstrument = isInstrument
        self.params = params
        self.unit = unit
    }

    var spec: DeviceSpec? {
        if case let .builtin(k) = source { return Engine.shared.spec(k) }
        return nil
    }

    var isPlugin: Bool { if case .plugin = source { return true } else { return false } }
    var isMidi: Bool { spec?.isMidi ?? false }

    /// Named drum rows for the clip editor, when the instrument has a known drum map.
    var drumRows: [(name: String, pitch: UInt8)]? {
        switch source {
        case let .builtin(k):
            let lanes = Engine.shared.spec(k)?.lanes ?? []
            return lanes.isEmpty ? nil : lanes.sorted { $0.pitch < $1.pitch }
        case let .plugin(d, _):
            // OldSchoolBox drum map (README "MIDI Routing"): any channel except 1 and 2.
            if d.componentSubType == fourCC("Osb0") && d.componentManufacturer == fourCC("Fblb") {
                return [("Kick", 36), ("Snare", 38), ("Hats", 42), ("Tom", 45), ("Perc 1", 48), ("Perc 2", 50)]
            }
            return nil
        }
    }

    /// MIDI channel (0-based) a fresh track with this instrument should use.
    var preferredChannel: Int {
        if case let .plugin(d, _) = source, d.componentSubType == fourCC("Osb0") { return 9 }
        return 0
    }
}

struct NoteModel: Hashable {
    var start: Int
    var len: Int
    var pitch: UInt8
    var vel: UInt8
}

@MainActor
@Observable
final class ClipModel: Identifiable {
    let id = UUID()
    var name: String
    var color: Color
    var lenTicks: Int
    var notes: [NoteModel]
    /// Audio clips: the decoded sample, or only its path when the file could not be loaded.
    var sample: SampleRef?
    var samplePath: String?
    var gain: Float = 1
    /// Re-pitch the whole sample to fill the clip.
    var fit = false
    /// Where the clip plays in its file; nil plays it from the start, looping the clip.
    var region: ClipRegion?
    /// Session Follow Action: 0=None, 1=Next, 2=Previous, 3=First, 4=Stop.
    var followAction: UInt32 = 0
    /// Ticks after which the Follow Action fires (0 = end of clip length).
    var followAfterTicks: Int = 0

    init(name: String, color: Color, lenTicks: Int = BAR, notes: [NoteModel] = []) {
        self.name = name
        self.color = color
        self.lenTicks = lenTicks
        self.notes = notes
    }

    var isAudio: Bool { sample != nil || samplePath != nil }
    var steps: Int { lenTicks / STEP }

    func note(at step: Int, pitch: UInt8) -> Int? {
        notes.firstIndex { $0.pitch == pitch && $0.start == step * STEP }
    }

    func copy() -> ClipModel {
        let c = ClipModel(name: name, color: color, lenTicks: lenTicks, notes: notes)
        c.followAction = followAction
        c.followAfterTicks = followAfterTicks
        c.sample = sample
        c.samplePath = samplePath
        c.gain = gain
        c.fit = fit
        c.region = region
        return c
    }
}

/// A clip on the arrangement. It owns its clip (a copy, independent of the session) and
/// the engine pool slot that holds it.
@MainActor
@Observable
final class ArrClipModel: Identifiable {
    let id = UUID()
    var start: Int
    var len: Int
    let slot: Int
    let clip: ClipModel

    init(start: Int, len: Int, slot: Int, clip: ClipModel) {
        self.start = start
        self.len = len
        self.slot = slot
        self.clip = clip
    }

    var end: Int { start + len }
}

enum TrackKind: String, Codable {
    case midi, audio
    /// A return track: effects fed by the tracks' sends.
    case ret
    case master
}

@MainActor
@Observable
final class TrackModel: Identifiable {
    let id = UUID()
    /// Engine bus this track owns. Stable for the track's lifetime, independent of display order.
    let bus: Int
    let kind: TrackKind
    var name: String
    var color: Color
    var instrument: DeviceModel?
    /// MIDI effects, in order, before the instrument (MIDI tracks only).
    var midiFx: [DeviceModel] = []
    var fx: [DeviceModel] = []
    var clips: [ClipModel?] = Array(repeating: nil, count: maxScenes)
    var arrangement: [ArrClipModel] = []
    var volume: Float = 1.0
    var pan: Float = 0
    var mute = false
    var solo = false
    var midiChannel = 0
    /// Post-fader send levels (linear) by return bus. Missing means off.
    var sends: [Int: Float] = [:]
    /// Return tracks: true when fed pre-fader (ignores track volume/mute/solo).
    var preFader = false

    init(bus: Int, kind: TrackKind = .midi, name: String, color: Color) {
        self.bus = bus
        self.kind = kind
        self.name = name
        self.color = color
    }

    var isAudio: Bool { kind == .audio }
    var isReturn: Bool { kind == .ret }
    /// MIDI tracks hold an instrument; audio, return and master tracks only effects.
    var holdsInstrument: Bool { kind == .midi }
}

enum MainView { case session, arrangement }
enum DetailView { case clip, devices }

/// The clip shown in the detail panel: a session slot or an arrangement clip.
enum ClipSelection: Equatable {
    case session(track: UUID, scene: Int)
    case arrangement(track: UUID, clip: UUID)

    var track: UUID {
        switch self {
        case let .session(t, _), let .arrangement(t, _): return t
        }
    }
}

let palette: [Color] = ThemePalette.sharedTrackPalette

func fourCC(_ s: String) -> UInt32 {
    s.utf8.reduce(0) { ($0 << 8) | UInt32($1) }
}

/// The master limiter's settings (the engine clamps each to its range).
struct LimiterSettings: Codable, Equatable {
    /// One of `lookaheadChoices`.
    var lookaheadMs: Float = 3
    var releaseMs: Float = 100
    var ceilingDb: Float = -0.3
    /// Gain into the limiter.
    var gainDb: Float = 0
    /// Limits the peak between samples (4x interpolated) instead of the sample peak; adds
    /// the detector's 33 samples to the output delay.
    var truePeak = true

    static let lookaheadChoices: [Float] = [1.5, 3, 6]
    static let ceilingRange: ClosedRange<Float> = -24...0
    static let gainRange: ClosedRange<Float> = -24...24
    static let releaseRange: ClosedRange<Float> = 1...1000
    /// Samples the true-peak detector adds to the delay (engine TruePeak::DELAY).
    static let truePeakDelay = 33

    init(lookaheadMs: Float = 3, releaseMs: Float = 100, ceilingDb: Float = -0.3, gainDb: Float = 0, truePeak: Bool = true) {
        self.lookaheadMs = lookaheadMs
        self.releaseMs = releaseMs
        self.ceilingDb = ceilingDb
        self.gainDb = gainDb
        self.truePeak = truePeak
    }

    /// A missing field takes its default, so files from before a field existed open.
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let d = LimiterSettings()
        lookaheadMs = try c.decodeIfPresent(Float.self, forKey: .lookaheadMs) ?? d.lookaheadMs
        releaseMs = try c.decodeIfPresent(Float.self, forKey: .releaseMs) ?? d.releaseMs
        ceilingDb = try c.decodeIfPresent(Float.self, forKey: .ceilingDb) ?? d.ceilingDb
        gainDb = try c.decodeIfPresent(Float.self, forKey: .gainDb) ?? d.gainDb
        truePeak = try c.decodeIfPresent(Bool.self, forKey: .truePeak) ?? d.truePeak
    }

    /// Output delay in frames at `rate`.
    func latencyFrames(rate: Double) -> Int {
        Int((Double(lookaheadMs) / 1000 * rate).rounded()) + (truePeak ? Self.truePeakDelay : 0)
    }
}

@MainActor
@Observable
final class Project {
    var bpm: Double = 128
    var limiter = LimiterSettings()
    var midiMappings: [MidiMapping] = []
    var quantTicks: Int = BAR
    /// Octatrack-style performance snapshots (A/B crossfader).
    var snapshotA: ParamSnapshot?
    var snapshotB: ParamSnapshot?
    var xfade: Double = 0
    var showPerfBar = false
    var stageLock = false
    var showStageOverlay = false
    var tracks: [TrackModel] = []
    var sceneCount = 8
    /// Scene names; a missing or empty one shows the scene number.
    var sceneNames: [Int: String] = [:]
    var master = TrackModel(bus: masterBus, kind: .master, name: "Master", color: .gray)
    var returns: [TrackModel] = []
    var selectedTrackID: UUID?
    var selection: ClipSelection?
    var mainView: MainView = .session
    var detail: DetailView = .devices
    var showSceneJump = false
    var lastError: String?
    var loopOn = false
    var loopStart = 0
    var loopEnd = 4 * BAR
    /// The file this project was last saved to or opened from.
    var fileURL: URL?
    /// Recorded changes: up on a change or a redo, down on an undo. The project is dirty
    /// when it differs from the count at the last save.
    var changeCount = 0
    var savedChangeCount = 0
    /// Bumped on every undo registration, undo and redo, so menus refresh their titles.
    var undoVersion = 0

    @ObservationIgnored let undoManager = UndoManager()
    /// While above zero, changes are not recorded (loading a file, building the demo).
    @ObservationIgnored var undoSuspended = 0
    @ObservationIgnored var coalesceKey: String?
    @ObservationIgnored var coalesceTime = 0.0

    let engine = Engine.shared
    @ObservationIgnored private var onsetsObserver: NSObjectProtocol?

    init() {
        engine.setBpm(bpm)
        engine.setLimiter(limiter)
        engine.setVolume(masterBus, master.volume)
        undoManager.levelsOfUndo = 500
        onsetsObserver = NotificationCenter.default.addObserver(forName: SampleRef.onsetsReady, object: nil, queue: .main) { [weak self] n in
            MainActor.assumeIsolated {
                if let s = n.object as? SampleRef { self?.pushSlices(of: s) }
            }
        }
    }

    /// Sends again the clips that use `s`'s attacks, now that they are known: in beats
    /// mode sliced at them, and in Complex mode.
    func pushSlices(of s: SampleRef) {
        for t in tracks {
            let slots = t.clips.indices.filter { t.clips[$0] != nil } + t.arrangement.map(\.slot)
            for slot in slots {
                guard let c = clip(t, slot: slot), c.sample === s,
                      c.region?.beats?.preserve == ClipRegion.Beats.transients || c.region?.stretched == true else { continue }
                push(t, slot)
            }
        }
    }

    // MARK: selection

    /// The selected track, return track or master.
    var selectedTrack: TrackModel? {
        tracks.first { $0.id == selectedTrackID } ?? returns.first { $0.id == selectedTrackID }
            ?? (master.id == selectedTrackID ? master : nil)
    }
    func track(_ id: UUID) -> TrackModel? { tracks.first { $0.id == id } }

    /// The selected clip with its track and engine slot.
    var editing: (track: TrackModel, clip: ClipModel, slot: Int)? {
        switch selection {
        case let .session(tid, scene):
            guard let t = track(tid), let c = t.clips[scene] else { return nil }
            return (t, c, scene)
        case let .arrangement(tid, cid):
            guard let t = track(tid), let a = t.arrangement.first(where: { $0.id == cid }) else { return nil }
            return (t, a.clip, a.slot)
        case nil:
            return nil
        }
    }

    var selectedArrClip: ArrClipModel? {
        guard case let .arrangement(tid, cid) = selection else { return nil }
        return track(tid)?.arrangement.first { $0.id == cid }
    }

    func isSelected(_ t: TrackModel, _ scene: Int) -> Bool { selection == .session(track: t.id, scene: scene) }

    func selectSlot(_ t: TrackModel, _ scene: Int) {
        selection = .session(track: t.id, scene: scene)
        selectedTrackID = t.id
        if t.clips[scene] != nil { detail = .clip }
    }

    func selectArr(_ t: TrackModel, _ a: ArrClipModel?) {
        selectedTrackID = t.id
        if let a {
            selection = .arrangement(track: t.id, clip: a.id)
            detail = .clip
        } else if case .arrangement = selection {
            selection = nil
        }
    }

    // MARK: transport

    func setBpm(_ v: Double) {
        let old = bpm
        bpm = min(max(v, 20), 400)
        engine.setBpm(bpm)
        record("Tempo", key: "bpm") { $0.setBpm(old) }
    }

    func setLimiter(_ l: LimiterSettings) {
        let old = limiter
        var l = l
        l.ceilingDb = min(max(l.ceilingDb, LimiterSettings.ceilingRange.lowerBound), LimiterSettings.ceilingRange.upperBound)
        l.gainDb = min(max(l.gainDb, LimiterSettings.gainRange.lowerBound), LimiterSettings.gainRange.upperBound)
        l.releaseMs = min(max(l.releaseMs, LimiterSettings.releaseRange.lowerBound), LimiterSettings.releaseRange.upperBound)
        if !LimiterSettings.lookaheadChoices.contains(l.lookaheadMs) { l.lookaheadMs = 3 }
        limiter = l
        engine.setLimiter(l)
        // One control dragged is one step; another control starts a new one.
        let field = old.truePeak != l.truePeak ? "tp" : old.lookaheadMs != l.lookaheadMs ? "look" : old.gainDb != l.gainDb ? "gain"
            : old.ceilingDb != l.ceilingDb ? "ceiling" : "release"
        record("Limiter", key: "limiter-\(field)") { $0.setLimiter(old) }
    }

    func setLoop(on: Bool? = nil, start: Int? = nil, end: Int? = nil) {
        let old = (loopOn, loopStart, loopEnd)
        if let on { loopOn = on }
        if let start { loopStart = max(0, start) }
        if let end { loopEnd = end }
        if loopEnd <= loopStart { loopEnd = loopStart + BAR }
        engine.setLoop(loopOn, start: loopStart, end: loopEnd)
        record("Loop", key: "loop") { $0.setLoop(on: old.0, start: old.1, end: old.2) }
    }

    // MARK: tracks

    @discardableResult
    func addTrack(kind: TrackKind = .midi, withDrumSynth: Bool = true) -> TrackModel? {
        let used = Set(tracks.map(\.bus))
        guard let bus = (0..<maxTracks).first(where: { !used.contains($0) }) else {
            lastError = "SeqBeat has \(maxTracks) tracks at most"
            return nil
        }
        let n = tracks.count + 1
        let t = TrackModel(bus: bus, kind: kind, name: kind == .audio ? "\(n) Audio" : "\(n) MIDI",
                           color: palette[tracks.count % palette.count])
        engine.resetTrack(bus)
        engine.setVolume(bus, t.volume)
        tracks.append(t)
        selectedTrackID = t.id
        record("New Track") { $0.deleteTrack(t) }
        if kind == .midi, withDrumSynth, let ds = engine.catalog.first(where: { $0.isInstrument }) {
            setBuiltinInstrument(t, kind: ds.id)
        }
        return t
    }

    func deleteTrack(_ t: TrackModel) {
        guard let index = tracks.firstIndex(where: { $0.id == t.id }) else { return }
        // Audio Unit states are read before the engine disposes of the instances.
        let states = deviceStates(t)
        PluginWindows.shared.close(devicesOf: t)
        engine.resetTrack(t.bus)
        tracks.remove(at: index)
        if selectedTrackID == t.id { selectedTrackID = tracks.first?.id }
        if selection?.track == t.id { selection = nil }
        record("Delete Track") { $0.restoreTrack(t, at: index, states: states) }
    }

    /// Puts a deleted track back: the same objects, with new engine instances of its devices.
    func restoreTrack(_ t: TrackModel, at index: Int, states: [UUID: Data]) {
        guard !tracks.contains(where: { $0.bus == t.bus }) else {
            lastError = "Cannot restore \(t.name): its engine bus is in use"
            return
        }
        engine.resetTrack(t.bus)
        tracks.insert(t, at: min(index, tracks.count))
        engine.setVolume(t.bus, t.volume)
        engine.setPan(t.bus, t.pan)
        engine.setMute(t.bus, t.mute)
        engine.setSolo(t.bus, t.solo)
        engine.setMidiChannel(t.bus, t.midiChannel)
        for (i, d) in t.midiFx.enumerated() { _ = instantiateMidi(t, d, at: i) }
        if let d = t.instrument { _ = instantiate(t, d, fxIndex: nil, state: states[d.id]) }
        for (i, d) in t.fx.enumerated() { _ = instantiate(t, d, fxIndex: i, state: states[d.id]) }
        for s in 0..<maxScenes where t.clips[s] != nil { push(t, s) }
        for a in t.arrangement { push(t, a.slot) }
        pushArrangement(t)
        pushSends(t)
        selectedTrackID = t.id
        record("Restore Track") { $0.deleteTrack(t) }
    }

    /// Removes every track and resets the engine, the transport and the loop. Not undoable.
    func clear() {
        for t in tracks + returns { PluginWindows.shared.close(devicesOf: t) }
        PluginWindows.shared.close(devicesOf: master)
        engine.resetAll()
        tracks = []
        returns = []
        master = TrackModel(bus: masterBus, kind: .master, name: "Master", color: .gray)
        engine.setVolume(masterBus, master.volume)
        limiter = LimiterSettings()
        engine.setLimiter(limiter)
        selection = nil
        selectedTrackID = nil
        sceneCount = 8
        sceneNames = [:]
        loopOn = false
        loopStart = 0
        loopEnd = 4 * BAR
        engine.setLoop(false, start: 0, end: loopEnd)
        fileURL = nil
        resetHistory()
    }

    func setVolume(_ t: TrackModel, _ v: Float) {
        let old = t.volume
        t.volume = v
        engine.setVolume(t.bus, v)
        record("Volume", key: "vol-\(t.id)") { $0.setVolume(t, old) }
    }

    func setPan(_ t: TrackModel, _ v: Float) {
        let old = t.pan
        t.pan = v
        engine.setPan(t.bus, v)
        record("Pan", key: "pan-\(t.id)") { $0.setPan(t, old) }
    }

    func toggleMute(_ t: TrackModel) {
        t.mute.toggle()
        engine.setMute(t.bus, t.mute)
        record("Track Activator") { $0.toggleMute(t) }
    }

    func toggleSolo(_ t: TrackModel) {
        t.solo.toggle()
        engine.setSolo(t.bus, t.solo)
        record("Solo") { $0.toggleSolo(t) }
    }

    func setMidiChannel(_ t: TrackModel, _ ch: Int) {
        let old = t.midiChannel
        t.midiChannel = ch
        engine.setMidiChannel(t.bus, ch)
        record("MIDI Channel") { $0.setMidiChannel(t, old) }
    }

    func renameTrack(_ t: TrackModel, _ name: String) {
        let old = t.name
        t.name = name
        record("Rename Track", key: "tname-\(t.id)") { $0.renameTrack(t, old) }
    }

    // MARK: clips (session slots and arrangement pool slots)

    func clip(_ t: TrackModel, slot: Int) -> ClipModel? {
        slot < maxScenes ? t.clips[slot] : t.arrangement.first { $0.slot == slot }?.clip
    }

    /// Sends a clip's current content to the engine slot.
    func push(_ t: TrackModel, _ slot: Int) {
        guard let c = clip(t, slot: slot) else {
            engine.deleteClip(t.bus, slot)
            return
        }
        if c.isAudio {
            if let s = c.sample {
                let slices = c.region?.slices(lenTicks: c.lenTicks, bpm: bpm, engineRate: engine.sampleRate, onsets: s.onsets)
                engine.setAudioClip(t.bus, slot, lenTicks: c.lenTicks, sample: s, gain: c.gain, fit: c.fit,
                                    region: c.region, slices: slices, attacks: c.region?.stretchAttacks(onsets: s.onsets),
                                    source: streamSource(c, s))
                if slot < maxScenes {
                    engine.setFollowAction(bus: t.bus, slot: slot, action: c.followAction, afterTicks: c.followAfterTicks)
                }
            } else {
                engine.deleteClip(t.bus, slot)
            }
            return
        }
        let notes = c.notes.map { n in
            SBNote(start: UInt32(n.start), len: UInt32(n.len), pitch: n.pitch, vel: n.vel, _pad: (0, 0))
        }
        engine.setClip(t.bus, slot, lenTicks: c.lenTicks, notes: notes)
        if slot < maxScenes {
            engine.setFollowAction(bus: t.bus, slot: slot, action: c.followAction, afterTicks: c.followAfterTicks)
        }
    }

    func setFollowAction(_ t: TrackModel, scene: Int, action: UInt32, afterTicks: Int = 0) {
        guard let c = t.clips[scene] else { return }
        let oldAction = c.followAction
        let oldAfter = c.followAfterTicks
        c.followAction = action
        c.followAfterTicks = max(0, afterTicks)
        engine.setFollowAction(bus: t.bus, slot: scene, action: c.followAction, afterTicks: c.followAfterTicks)
        record("Follow Action") { $0.setFollowAction(t, scene: scene, action: oldAction, afterTicks: oldAfter) }
    }

    /// Puts `clip` (or nothing) in a session slot. Every slot change goes through here.
    func setSlot(_ t: TrackModel, _ scene: Int, _ clip: ClipModel?, action: String) {
        let old = t.clips[scene]
        t.clips[scene] = clip
        push(t, scene)
        if clip == nil, selection == .session(track: t.id, scene: scene) { detail = .devices }
        record(action) { $0.setSlot(t, scene, old, action: action) }
    }

    func createClip(_ t: TrackModel, scene: Int) {
        guard !t.isAudio else { return }
        setSlot(t, scene, ClipModel(name: "Clip \(scene + 1)", color: t.color), action: "New Clip")
        selectSlot(t, scene)
    }

    func deleteClip(_ t: TrackModel, scene: Int) {
        setSlot(t, scene, nil, action: "Delete Clip")
    }

    func duplicateClip(_ t: TrackModel, scene: Int) {
        guard let c = t.clips[scene], let free = (scene + 1..<sceneCount).first(where: { t.clips[$0] == nil }) else { return }
        setSlot(t, free, c.copy(), action: "Duplicate Clip")
    }

    /// Replaces a clip's length and notes together.
    func setClipContent(_ t: TrackModel, _ slot: Int, len: Int, notes: [NoteModel], action: String, key: String? = nil) {
        guard let c = clip(t, slot: slot) else { return }
        let old = (c.lenTicks, c.notes)
        c.lenTicks = max(STEP, len)
        c.notes = notes.filter { $0.start < c.lenTicks }
        push(t, slot)
        record(action, key: key) { $0.setClipContent(t, slot, len: old.0, notes: old.1, action: action) }
    }

    func setStep(_ t: TrackModel, _ slot: Int, step: Int, pitch: UInt8, on: Bool, vel: UInt8) {
        guard let c = clip(t, slot: slot) else { return }
        var notes = c.notes
        let existing = c.note(at: step, pitch: pitch)
        if on, existing == nil {
            notes.append(NoteModel(start: step * STEP, len: STEP, pitch: pitch, vel: vel))
        } else if !on, let i = existing {
            notes.remove(at: i)
        } else {
            return
        }
        setClipContent(t, slot, len: c.lenTicks, notes: notes, action: "Edit Notes")
    }

    func setClipLength(_ t: TrackModel, _ slot: Int, ticks: Int) {
        guard let c = clip(t, slot: slot) else { return }
        setClipContent(t, slot, len: ticks, notes: c.notes, action: "Clip Length")
    }

    func setClipGain(_ t: TrackModel, _ slot: Int, _ g: Float) {
        guard let c = clip(t, slot: slot) else { return }
        let old = c.gain
        c.gain = g
        push(t, slot)
        record("Clip Gain", key: "gain-\(c.id)") { $0.setClipGain(t, slot, old) }
    }

    func setClipFit(_ t: TrackModel, _ slot: Int, _ fit: Bool) {
        guard let c = clip(t, slot: slot) else { return }
        let old = c.fit
        c.fit = fit
        push(t, slot)
        record("Fit Sample") { $0.setClipFit(t, slot, old) }
    }

    func renameClip(_ c: ClipModel, _ name: String) {
        let old = c.name
        c.name = name
        record("Rename Clip", key: "cname-\(c.id)") { $0.renameClip(c, old) }
    }

    /// Builds an audio clip from a file. Errors go to `lastError`.
    func audioClip(_ url: URL, color: Color) -> ClipModel? {
        do {
            let s = try SampleLoader.load(url, bpm: bpm)
            let c = ClipModel(name: s.name, color: color, lenTicks: max(STEP, s.ticks(bpm: bpm)))
            c.sample = s
            c.samplePath = s.url.path
            return c
        } catch {
            lastError = "\(error)"
            return nil
        }
    }

    /// Loads a sample into a session slot of an audio track.
    func loadSample(_ url: URL, into t: TrackModel, scene: Int) {
        guard t.isAudio else {
            lastError = "Drop audio files on an audio track"
            return
        }
        guard let c = audioClip(url, color: t.color) else { return }
        setSlot(t, scene, c, action: "Load Sample")
        selectSlot(t, scene)
    }

    // MARK: scenes

    func addScene() {
        if sceneCount < maxScenes { setSceneCount(sceneCount + 1) }
    }

    func setSceneCount(_ n: Int) {
        let old = sceneCount
        sceneCount = min(max(n, 1), maxScenes)
        record("Scenes") { $0.setSceneCount(old) }
    }

    /// Live's default pair: A Reverb and B Delay, both at full wet.
    func addDefaultReturns() {
        addReturn(effect: "Reverb")
        addReturn(effect: "Delay")
    }

    // MARK: demo content

    func loadDemo() {
        undoSuspended += 1
        defer {
            undoSuspended -= 1
            resetHistory()
        }
        buildDemo()
    }

    private func buildDemo() {
        guard let t = addTrack() else { return }
        t.name = "Drums"
        createClip(t, scene: 0)
        let kick: UInt8 = 36, clap: UInt8 = 39, ch: UInt8 = 42, oh: UInt8 = 46
        if let c = t.clips[0] {
            c.name = "Four"
            for s in stride(from: 0, to: 16, by: 4) { c.notes.append(NoteModel(start: s * STEP, len: STEP, pitch: kick, vel: 110)) }
            for s in [4, 12] { c.notes.append(NoteModel(start: s * STEP, len: STEP, pitch: clap, vel: 100)) }
            for s in stride(from: 2, to: 16, by: 4) { c.notes.append(NoteModel(start: s * STEP, len: STEP, pitch: oh, vel: 90)) }
            for s in stride(from: 0, to: 16, by: 2) where s % 4 != 2 { c.notes.append(NoteModel(start: s * STEP, len: STEP, pitch: ch, vel: 70)) }
            push(t, 0)
            addArrClip(t, start: 0, clip: c, len: 4 * BAR)
        }
        if let a = addTrack(kind: .audio) { a.name = "Audio" }
        addDefaultReturns()
        selectedTrackID = t.id
        selection = nil
        detail = .devices
    }
}

@MainActor
extension Project {
    /// Longest distance between the launch and loop points of a streamed clip that one
    /// head still covers; past it only the launch point is covered.
    nonisolated static let maxHeadSpanSeconds = 20.0

    /// The stream source a streamed region clip plays: one whose head covers where it
    /// starts (and loops back to). Nil keeps the sample's own.
    func streamSource(_ c: ClipModel, _ s: SampleRef) -> OpaquePointer? {
        guard s.isStreamed, let region = c.region else { return nil }
        let head = SampleRef.headFrames(bpm: bpm, rate: s.sampleRate)
        let r = region.headRange(lenTicks: c.lenTicks, bpm: bpm, rate: s.sampleRate, head: head, fileFrames: s.frames,
                                 maxSpan: Int(Project.maxHeadSpanSeconds * s.sampleRate), reach: region.headReach)
        return s.streamSource(covering: r.range)
    }
}

extension Project {
    func sceneName(_ s: Int) -> String {
        if let n = sceneNames[s], !n.isEmpty { return n }
        return "Scene \(s + 1)"
    }
}
