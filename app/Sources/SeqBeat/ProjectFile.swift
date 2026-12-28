import AppKit
import AudioToolbox
import Foundation
import SwiftUI
import UniformTypeIdentifiers

/// On-disk project: JSON. Samples are referenced by path (relative to the project file
/// when possible, absolute as a fallback), never copied.
struct ProjectFile: Codable {
    var format = "seqbeat-project"
    var version = 7
    var bpm: Double
    var sceneCount: Int
    var loop: LoopFile
    var master: TrackFile
    var tracks: [TrackFile]
    /// Return tracks, in order (format 2).
    var returns: [TrackFile]? = nil
    /// Scene names by scene index, "" for none (format 3).
    var sceneNames: [String]? = nil
    /// Master limiter settings (format 7); missing means the defaults.
    var limiter: LimiterSettings? = nil
    /// MIDI controller bindings (optional, backward-compatible).
    var midiMappings: [MidiMapping]? = nil
    /// Performance snapshots A and B (optional, backward-compatible).
    var snapshotA: ParamSnapshot? = nil
    var snapshotB: ParamSnapshot? = nil
    /// Global launch quantization in ticks (optional, backward-compatible).
    var quantTicks: Int? = nil

    struct LoopFile: Codable {
        var on: Bool
        var start: Int
        var end: Int
    }

    struct TrackFile: Codable {
        var name: String
        var kind: TrackKind
        var color: [Double]
        var volume: Float
        var pan: Float
        var mute: Bool
        var solo: Bool
        var midiChannel: Int
        var instrument: DeviceFile?
        /// MIDI effects before the instrument, in order (format 6).
        var midiFx: [DeviceFile]? = nil
        var fx: [DeviceFile]
        var clips: [ClipFile?]
        var arrangement: [ArrFile]
        /// Send levels, one per return track in order (format 2).
        var sends: [Float]? = nil
        /// Return tracks: true when fed pre-fader (optional, default false).
        var preFader: Bool? = nil
    }

    struct DeviceFile: Codable {
        var name: String
        /// Built-in device kind, or nil for an Audio Unit.
        var builtin: UInt32?
        /// Audio Unit type, subtype and manufacturer.
        var au: [UInt32]?
        var manufacturer: String?
        var params: [Float]
        var on: Bool
        /// Audio Unit state (kAudioUnitProperty_ClassInfo as a binary property list).
        var state: Data?
    }

    struct ClipFile: Codable {
        var name: String
        var color: [Double]
        var len: Int
        /// start, length, pitch, velocity
        var notes: [[Int]]
        var sample: String?
        var sampleRelative: String?
        var gain: Float
        var fit: Bool
        /// Where the clip plays in its file (format 3).
        var region: ClipRegion? = nil
        /// Optional Session Follow Action (0=None, 1=Next, 2=Prev, 3=First, 4=Stop).
        var followAction: UInt32? = nil
        var followAfterTicks: Int? = nil
    }

    struct ArrFile: Codable {
        var start: Int
        var len: Int
        var clip: ClipFile
    }
}

extension UTType {
    static let seqbeatProject = UTType(exportedAs: "com.fabriziosalmi.seqbeat.project", conformingTo: .json)
}

// MARK: save

@MainActor
extension Project {
    func snapshot(relativeTo dir: URL?) -> ProjectFile {
        ProjectFile(bpm: bpm, sceneCount: sceneCount, loop: .init(on: loopOn, start: loopStart, end: loopEnd),
                    master: trackFile(master, dir), tracks: tracks.map { trackFile($0, dir) },
                    returns: returns.map { trackFile($0, dir) },
                    sceneNames: sceneNames.isEmpty ? nil : (0..<sceneCount).map { sceneNames[$0] ?? "" },
                    limiter: limiter == LimiterSettings() ? nil : limiter,
                    midiMappings: midiMappings.isEmpty ? nil : midiMappings,
                    snapshotA: snapshotA,
                    snapshotB: snapshotB,
                    quantTicks: quantTicks == BAR ? nil : quantTicks)
    }

    private func trackFile(_ t: TrackModel, _ dir: URL?) -> ProjectFile.TrackFile {
        ProjectFile.TrackFile(name: t.name, kind: t.kind, color: rgb(t.color), volume: t.volume, pan: t.pan, mute: t.mute,
                              solo: t.solo, midiChannel: t.midiChannel, instrument: t.instrument.map(deviceFile),
                              midiFx: t.midiFx.isEmpty ? nil : t.midiFx.map(deviceFile), fx: t.fx.map(deviceFile), clips: t.clips.map { $0.map { clipFile($0, dir) } },
                              arrangement: t.arrangement.sorted { $0.start < $1.start }
                                  .map { .init(start: $0.start, len: $0.len, clip: clipFile($0.clip, dir)) },
                              sends: t.kind == .master ? nil : returns.map { t.sends[$0.bus] ?? 0 },
                              preFader: t.isReturn && t.preFader ? true : nil)
    }

    private func deviceFile(_ d: DeviceModel) -> ProjectFile.DeviceFile {
        switch d.source {
        case let .builtin(k):
            return .init(name: d.name, builtin: k, au: nil, manufacturer: nil, params: d.params, on: d.on, state: nil)
        case let .plugin(desc, maker):
            return .init(name: d.name, builtin: nil, au: [desc.componentType, desc.componentSubType, desc.componentManufacturer],
                         manufacturer: maker, params: [], on: d.on, state: d.unit.flatMap(AUState.get))
        }
    }

    private func clipFile(_ c: ClipModel, _ dir: URL?) -> ProjectFile.ClipFile {
        let path = c.sample?.url.path ?? c.samplePath
        var rel: String?
        if let path, let dir { rel = relativePath(from: dir, to: URL(fileURLWithPath: path)) }
        return .init(name: c.name, color: rgb(c.color), len: c.lenTicks,
                     notes: c.notes.map { [$0.start, $0.len, Int($0.pitch), Int($0.vel)] },
                     sample: path, sampleRelative: rel, gain: c.gain, fit: c.fit, region: c.region,
                     followAction: c.followAction == 0 ? nil : c.followAction,
                     followAfterTicks: c.followAfterTicks == 0 ? nil : c.followAfterTicks)
    }

    func save(to url: URL) throws {
        let file = snapshot(relativeTo: url.deletingLastPathComponent())
        let enc = JSONEncoder()
        enc.outputFormatting = [.prettyPrinted, .sortedKeys]
        try enc.encode(file).write(to: url, options: .atomic)
        fileURL = url
        markSaved()
    }

    // MARK: open

    /// Replaces the current project with the file's content. Problems that do not stop the
    /// load (a missing sample or plugin) are collected and shown once.
    func open(_ url: URL) throws {
        let data = try Data(contentsOf: url)
        let file = try JSONDecoder().decode(ProjectFile.self, from: data)
        guard file.format == "seqbeat-project" else { throw SampleError(description: "\(url.lastPathComponent) is not a SeqBeat project") }
        guard file.version <= 7 else { throw SampleError(description: "\(url.lastPathComponent) needs a newer SeqBeat (format \(file.version))") }
        let problems = apply(file, relativeTo: url.deletingLastPathComponent())
        fileURL = url
        if !problems.isEmpty { lastError = problems.joined(separator: "; ") }
    }

    /// Reopens the CoreAudio output stream at the active device/sample rate and restores
    /// the current project in place without restarting the app.
    func reloadForAudioDeviceChange() {
        let savedURL = fileURL
        let wasDirty = isDirty
        let dir = savedURL?.deletingLastPathComponent() ?? FileManager.default.homeDirectoryForCurrentUser
        let snap = snapshot(relativeTo: savedURL?.deletingLastPathComponent())
        Engine.shared.stop()
        undoSuspended += 1
        defer {
            undoSuspended -= 1
            resetHistory()
            if wasDirty { changeCount += 1 }
        }
        clear()
        guard Engine.shared.restart() else {
            lastError = Engine.shared.startError ?? "Could not reopen the audio device"
            return
        }
        let problems = apply(snap, relativeTo: dir)
        fileURL = savedURL
        if !problems.isEmpty { lastError = problems.joined(separator: "; ") }
    }

    private func apply(_ file: ProjectFile, relativeTo dir: URL) -> [String] {
        Engine.shared.stop()
        undoSuspended += 1
        defer {
            undoSuspended -= 1
            resetHistory()
        }
        clear()
        var problems: [String] = []
        setBpm(file.bpm)
        setLimiter(file.limiter ?? LimiterSettings())
        midiMappings = file.midiMappings ?? []
        snapshotA = file.snapshotA
        snapshotB = file.snapshotB
        quantTicks = file.quantTicks ?? BAR
        Engine.shared.setQuantization(ticks: quantTicks)
        xfade = 0
        sceneCount = min(max(file.sceneCount, 1), maxScenes)
        sceneNames = [:]
        for (i, n) in (file.sceneNames ?? []).prefix(sceneCount).enumerated() where !n.isEmpty { sceneNames[i] = n }
        setLoop(on: file.loop.on, start: file.loop.start, end: file.loop.end)
        restoreMixer(master, file.master)
        file.master.fx.forEach { restoreDevice(master, $0, &problems) }
        let returnFiles = Array((file.returns ?? []).prefix(maxReturns))
        for rf in returnFiles {
            guard let r = addReturn() else { break }
            r.name = rf.name
            r.color = color(rf.color)
            restoreMixer(r, rf)
            if rf.preFader == true {
                r.preFader = true
                Engine.shared.setReturnPreFader(r.bus - return0Bus, pre: true)
            }
            rf.fx.forEach { restoreDevice(r, $0, &problems) }
        }
        // Restore forward-only return-to-return sends after all returns exist.
        for (ri, rf) in returnFiles.enumerated() where ri < returns.count {
            let src = returns[ri]
            for (di, v) in (rf.sends ?? []).enumerated() where di > ri && di < returns.count && v > 0 {
                setSend(src, returns[di], v)
            }
        }
        for tf in file.tracks.prefix(maxTracks) {
            guard let t = addTrack(kind: tf.kind, withDrumSynth: false) else { break }
            t.name = tf.name
            t.color = color(tf.color)
            restoreMixer(t, tf)
            setMidiChannel(t, tf.midiChannel)
            (tf.midiFx ?? []).forEach { restoreDevice(t, $0, &problems) }
            if let i = tf.instrument { restoreDevice(t, i, &problems) }
            tf.fx.forEach { restoreDevice(t, $0, &problems) }
            for (scene, cf) in tf.clips.prefix(maxScenes).enumerated() {
                guard let cf else { continue }
                t.clips[scene] = clipModel(cf, dir, &problems)
                push(t, scene)
            }
            for af in tf.arrangement {
                addArrClip(t, start: af.start, clip: clipModel(af.clip, dir, &problems), len: af.len)
            }
            for (i, v) in (tf.sends ?? []).enumerated() where i < returns.count && v > 0 { setSend(t, returns[i], v) }
        }
        selectedTrackID = tracks.first?.id
        selection = nil
        return problems
    }

    private func restoreMixer(_ t: TrackModel, _ f: ProjectFile.TrackFile) {
        setVolume(t, f.volume)
        setPan(t, f.pan)
        if t.mute != f.mute { toggleMute(t) }
        if t.solo != f.solo, !t.isReturn, t.kind != .master { toggleSolo(t) }
    }

    private func restoreDevice(_ t: TrackModel, _ f: ProjectFile.DeviceFile, _ problems: inout [String]) {
        var d: DeviceModel?
        if let k = f.builtin {
            guard let spec = Engine.shared.spec(k) else { problems.append("unknown device \(f.name)"); return }
            if spec.isInstrument {
                setBuiltinInstrument(t, kind: k)
                d = t.instrument
            } else {
                d = addBuiltinFx(t, kind: k)
            }
            if let d {
                for (i, v) in f.params.enumerated() where i < d.params.count { setParam(t, d, i, v) }
            }
        } else if let au = f.au, au.count == 3 {
            let desc = AudioComponentDescription(componentType: au[0], componentSubType: au[1], componentManufacturer: au[2],
                                                 componentFlags: 0, componentFlagsMask: 0)
            let info = PluginInfo(id: "\(au[0])-\(au[1])-\(au[2])", name: f.name, manufacturer: f.manufacturer ?? "", desc: desc)
            let err = lastError
            d = loadPlugin(t, info, openEditor: false)
            if d == nil {
                problems.append(lastError ?? "\(f.name) did not load")
                lastError = err
                return
            }
            if let state = f.state, let unit = d?.unit, !AUState.set(unit, state) {
                problems.append("\(f.name): its saved state was refused")
            }
        }
        if let d, d.on != f.on { toggleDevice(t, d) }
    }

    private func clipModel(_ f: ProjectFile.ClipFile, _ dir: URL, _ problems: inout [String]) -> ClipModel {
        let c = ClipModel(name: f.name, color: color(f.color), lenTicks: max(STEP, f.len),
                          notes: f.notes.compactMap { n in
                              n.count == 4 ? NoteModel(start: n[0], len: n[1], pitch: UInt8(clamping: n[2]), vel: UInt8(clamping: n[3])) : nil
                          })
        c.gain = f.gain
        c.fit = f.fit
        c.region = f.region
        c.followAction = f.followAction ?? 0
        c.followAfterTicks = f.followAfterTicks ?? 0
        if f.sample != nil || f.sampleRelative != nil {
            let candidates = [f.sampleRelative.map { dir.appendingPathComponent($0).standardizedFileURL },
                              f.sample.map { URL(fileURLWithPath: $0) }].compactMap { $0 }
            c.samplePath = candidates.last?.path
            if let url = candidates.first(where: { FileManager.default.fileExists(atPath: $0.path) }) {
                do {
                    c.sample = try SampleLoader.load(url, bpm: bpm)
                    c.samplePath = url.path
                } catch {
                    problems.append("\(error)")
                }
            } else {
                problems.append("missing sample \(f.sample ?? f.sampleRelative ?? "?")")
            }
        }
        return c
    }
}

// MARK: helpers

private func rgb(_ c: Color) -> [Double] {
    let n = NSColor(c).usingColorSpace(.sRGB) ?? .gray
    return [n.redComponent, n.greenComponent, n.blueComponent].map { (Double($0) * 1000).rounded() / 1000 }
}

private func color(_ v: [Double]) -> Color {
    v.count == 3 ? Color(red: v[0], green: v[1], blue: v[2]) : .gray
}

private func relativePath(from dir: URL, to file: URL) -> String? {
    let a = dir.standardizedFileURL.pathComponents, b = file.standardizedFileURL.pathComponents
    var i = 0
    while i < min(a.count, b.count), a[i] == b[i] { i += 1 }
    guard i > 1 else { return nil }
    return (Array(repeating: "..", count: a.count - i) + b[i...]).joined(separator: "/")
}

/// Audio Unit state through kAudioUnitProperty_ClassInfo.
enum AUState {
    static func get(_ unit: AudioUnit) -> Data? {
        var plist: Unmanaged<CFPropertyList>?
        var size = UInt32(MemoryLayout<Unmanaged<CFPropertyList>?>.size)
        guard AudioUnitGetProperty(unit, kAudioUnitProperty_ClassInfo, kAudioUnitScope_Global, 0, &plist, &size) == noErr,
              let obj = plist?.takeRetainedValue() else { return nil }
        return try? PropertyListSerialization.data(fromPropertyList: obj, format: .binary, options: 0)
    }

    static func set(_ unit: AudioUnit, _ data: Data) -> Bool {
        guard let obj = try? PropertyListSerialization.propertyList(from: data, format: nil) else { return false }
        // The property takes a pointer to a CFPropertyListRef.
        let cf = obj as CFPropertyList
        var ref = Unmanaged<CFPropertyList>.passUnretained(cf)
        let ok = withExtendedLifetime(cf) {
            AudioUnitSetProperty(unit, kAudioUnitProperty_ClassInfo, kAudioUnitScope_Global, 0, &ref,
                                 UInt32(MemoryLayout<Unmanaged<CFPropertyList>>.size)) == noErr
        }
        if ok {
            // Tell open editors that every parameter may have changed.
            var p = AudioUnitParameter(mAudioUnit: unit, mParameterID: kAUParameterListener_AnyParameter,
                                       mScope: kAudioUnitScope_Global, mElement: 0)
            AUParameterListenerNotify(nil, nil, &p)
        }
        return ok
    }
}

// MARK: file commands

@MainActor
enum FileCommands {
    static func newProject(_ p: Project) {
        guard Document.confirmDiscard(p, action: "starting a new project") else { return }
        Engine.shared.stop()
        p.clear()
        p.withoutUndo {
            p.addTrack()
            p.addTrack(kind: .audio)
            p.addDefaultReturns()
        }
        p.resetHistory()
        p.selectedTrackID = p.tracks.first?.id
    }

    static func open(_ p: Project) {
        guard Document.confirmDiscard(p, action: "opening another project") else { return }
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.seqbeatProject, .json]
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do { try p.open(url) } catch { p.lastError = "Open \(url.lastPathComponent): \(error)" }
    }

    /// Replaces the project with an Ableton Live set's Session view and says what was
    /// kept and left out.
    static func importLiveSet(_ p: Project) {
        guard Document.confirmDiscard(p, action: "importing a Live set") else { return }
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [UTType(filenameExtension: "als")].compactMap { $0 }
        panel.message = "Choose an Ableton Live set. It is only read: nothing is written next to it."
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do {
            let rep = try LiveSetImport.run(url, into: p, instrument: LiveSetImport.oldSchoolBox())
            p.markImported()
            let a = NSAlert()
            a.messageText = "Imported \(url.deletingPathExtension().lastPathComponent)"
            a.informativeText = rep.summary
            a.runModal()
        } catch {
            p.lastError = "Import \(url.lastPathComponent): \(error)"
        }
    }

    /// Copies every referenced audio sample into `Samples/` next to the chosen `.seqbeat`
    /// file, rewrites the saved clip paths to those local copies, and shows a summary.
    static func collectAndSave(_ p: Project) {
        let panel = NSSavePanel()
        panel.allowedContentTypes = [.seqbeatProject]
        panel.nameFieldStringValue = p.fileURL?.lastPathComponent ?? "Untitled.seqbeat"
        panel.message = "Choose where to save the project. Referenced audio files will be copied into a Samples folder next to it."
        guard panel.runModal() == .OK, let url = panel.url else { return }

        let fm = FileManager.default
        let projectDir = url.deletingLastPathComponent()
        let samplesDir = projectDir.appendingPathComponent("Samples", isDirectory: true)
        do {
            try fm.createDirectory(at: samplesDir, withIntermediateDirectories: true)

            var file = p.snapshot(relativeTo: projectDir)
            var mapped: [String: URL] = [:]
            var usedNames = Set<String>()
            var copied = 0
            var reused = 0
            var missing = 0
            var bytesCopied: Int64 = 0

            func localize(_ clip: inout ProjectFile.ClipFile) {
                guard let srcPath = clip.sample, !srcPath.isEmpty else { return }
                let src = URL(fileURLWithPath: srcPath).standardizedFileURL
                if let dst = mapped[src.path] {
                    clip.sample = dst.path
                    clip.sampleRelative = "Samples/\(dst.lastPathComponent)"
                    return
                }
                if src.deletingLastPathComponent().standardizedFileURL.path == samplesDir.standardizedFileURL.path {
                    mapped[src.path] = src
                    usedNames.insert(src.lastPathComponent.lowercased())
                    clip.sample = src.path
                    clip.sampleRelative = "Samples/\(src.lastPathComponent)"
                    reused += 1
                    return
                }
                guard fm.fileExists(atPath: src.path) else {
                    missing += 1
                    return
                }
                let base = src.deletingPathExtension().lastPathComponent
                let ext = src.pathExtension
                var candidateName = src.lastPathComponent
                var n = 2
                while usedNames.contains(candidateName.lowercased()) {
                    candidateName = ext.isEmpty ? "\(base)-\(n)" : "\(base)-\(n).\(ext)"
                    n += 1
                }
                let dst = samplesDir.appendingPathComponent(candidateName)
                usedNames.insert(candidateName.lowercased())
                if fm.fileExists(atPath: dst.path) {
                    reused += 1
                } else {
                    do {
                        try fm.copyItem(at: src, to: dst)
                        copied += 1
                        if let size = (try? fm.attributesOfItem(atPath: dst.path)[.size]) as? NSNumber {
                            bytesCopied += size.int64Value
                        }
                    } catch {
                        missing += 1
                        return
                    }
                }
                mapped[src.path] = dst
                clip.sample = dst.path
                clip.sampleRelative = "Samples/\(candidateName)"
            }

            for ti in file.tracks.indices {
                for si in file.tracks[ti].clips.indices {
                    if var c = file.tracks[ti].clips[si] {
                        localize(&c)
                        file.tracks[ti].clips[si] = c
                    }
                }
                for ai in file.tracks[ti].arrangement.indices {
                    var c = file.tracks[ti].arrangement[ai].clip
                    localize(&c)
                    file.tracks[ti].arrangement[ai].clip = c
                }
            }

            let enc = JSONEncoder()
            enc.outputFormatting = [.prettyPrinted, .sortedKeys]
            try enc.encode(file).write(to: url, options: .atomic)
            p.fileURL = url
            p.savedChangeCount = p.changeCount
            Document.removeAutosave()

            let mb = Double(bytesCopied) / (1024 * 1024)
            var summary = String(format: "Copied %d sample(s) (%.1f MB) into Samples/.", copied, mb)
            if reused > 0 { summary += "\nReused \(reused) already-local sample(s)." }
            if missing > 0 { summary += "\n\(missing) sample(s) could not be found or copied." }
            let alert = NSAlert()
            alert.messageText = "Collected & Saved"
            alert.informativeText = summary
            alert.runModal()
        } catch {
            p.lastError = "Collect & Save \(url.lastPathComponent): \(error)"
        }
    }

    /// Returns true when the project was written.
    @discardableResult
    static func save(_ p: Project, as: Bool = false) -> Bool {
        var url = p.fileURL
        if url == nil || `as` {
            let panel = NSSavePanel()
            panel.allowedContentTypes = [.seqbeatProject]
            panel.nameFieldStringValue = p.fileURL?.lastPathComponent ?? "Untitled.seqbeat"
            guard panel.runModal() == .OK, let u = panel.url else { return false }
            url = u
        }
        guard let url else { return false }
        do {
            try p.save(to: url)
            return true
        } catch {
            p.lastError = "Save \(url.lastPathComponent): \(error)"
            return false
        }
    }
}
