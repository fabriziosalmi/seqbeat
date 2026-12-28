import AppKit
import AudioToolbox
import Foundation

/// Undo and redo. Every change to the project goes through a method that records its
/// inverse here; the inverse is again such a method, so redo comes for free.
@MainActor
extension Project {
    /// Records the inverse of a change that was just made. Changes with the same `key` made
    /// less than a second apart (a knob drag, typing a name) become one undo step that goes
    /// back to the value before the first of them.
    func record(_ name: String, key: String? = nil, _ inverse: @escaping @MainActor (Project) -> Void) {
        guard undoSuspended == 0 else { return }
        let um = undoManager
        let now = ProcessInfo.processInfo.systemUptime
        if um.isUndoing || um.isRedoing {
            coalesceKey = nil
            changeCount += um.isUndoing ? -1 : 1
        } else {
            if let key, key == coalesceKey, now - coalesceTime < 1 {
                coalesceTime = now
                undoVersion += 1
                return
            }
            coalesceKey = key
            coalesceTime = now
            // A new change drops the redo steps; if the saved state was among them it is gone.
            if savedChangeCount > changeCount { savedChangeCount = -1 }
            changeCount += 1
        }
        um.registerUndo(withTarget: self) { p in MainActor.assumeIsolated { inverse(p) } }
        um.setActionName(name)
        undoVersion += 1
    }

    var isDirty: Bool { changeCount != savedChangeCount }

    func markSaved() {
        savedChangeCount = changeCount
        coalesceKey = nil
    }

    /// An imported set has no file yet: it counts as unsaved, so closing asks first.
    func markImported() {
        savedChangeCount = -1
        undoVersion += 1
    }

    /// Forgets the history: after opening a file, starting a new project or building the demo.
    func resetHistory() {
        undoManager.removeAllActions()
        coalesceKey = nil
        changeCount = 0
        savedChangeCount = 0
        undoVersion += 1
    }

    /// Runs `body` without recording anything.
    func withoutUndo(_ body: () throws -> Void) rethrows {
        undoSuspended += 1
        defer { undoSuspended -= 1 }
        try body()
    }

    /// Replaces MIDI mappings with undo support.
    func restoreMidiMappings(_ mappings: [MidiMapping]) {
        let old = midiMappings
        midiMappings = mappings
        record("MIDI Mapping") { $0.restoreMidiMappings(old) }
    }

    func undo() {
        guard undoManager.canUndo else { return }
        coalesceKey = nil
        undoManager.undo()
        undoVersion += 1
    }

    func redo() {
        guard undoManager.canRedo else { return }
        coalesceKey = nil
        undoManager.redo()
        undoVersion += 1
    }

    var undoTitle: String { _ = undoVersion; return undoManager.canUndo ? undoManager.undoMenuItemTitle : "Undo" }
    var redoTitle: String { _ = undoVersion; return undoManager.canRedo ? undoManager.redoMenuItemTitle : "Redo" }
    var canUndo: Bool { _ = undoVersion; return undoManager.canUndo }
    var canRedo: Bool { _ = undoVersion; return undoManager.canRedo }

    // MARK: devices kept across undo

    /// The saved states of a track's Audio Units, read while they still run.
    func deviceStates(_ t: TrackModel) -> [UUID: Data] {
        var out: [UUID: Data] = [:]
        for d in [t.instrument].compactMap({ $0 }) + t.fx {
            if let u = d.unit, let s = AUState.get(u) { out[d.id] = s }
        }
        return out
    }

    func auState(_ d: DeviceModel?) -> Data? {
        d?.unit.flatMap { AUState.get($0) }
    }

    /// Creates the engine instance of an existing device model: the instrument when
    /// `fxIndex` is nil, otherwise an effect inserted at that index. Parameters, the on
    /// state and, for plugins, the saved state are applied. Returns false when a plugin
    /// does not load.
    func instantiate(_ t: TrackModel, _ d: DeviceModel, fxIndex: Int?, state: Data?) -> Bool {
        let slot = fxIndex ?? -1
        switch d.source {
        case let .builtin(k):
            if let fxIndex {
                engine.insertBuiltinFx(t.bus, at: fxIndex, kind: k)
            } else {
                engine.setBuiltinInstrument(t.bus, kind: Int32(k))
            }
            for (i, v) in d.params.enumerated() { engine.setParam(t.bus, slot: slot, i, v) }
        case let .plugin(desc, _):
            switch engine.loadPlugin(t.bus, fxIndex: fxIndex, desc: desc) {
            case let .success(unit):
                d.unit = unit
                if let state, !AUState.set(unit, state) { lastError = "\(d.name): its saved state was refused" }
            case let .failure(e):
                d.unit = nil
                lastError = "\(d.name): \(e.message)"
                return false
            }
        }
        engine.setDeviceOn(t.bus, slot: slot, d.on)
        return true
    }

    /// Creates the engine instance of an existing MIDI effect model at `index` of the
    /// track's MIDI chain, with its parameters and on state.
    func instantiateMidi(_ t: TrackModel, _ d: DeviceModel, at index: Int) -> Bool {
        guard case let .builtin(k) = d.source, engine.insertMidiFx(t.bus, at: index, kind: k) else {
            lastError = "\(d.name) did not load"
            return false
        }
        let slot = -2 - index
        for (i, v) in d.params.enumerated() { engine.setParam(t.bus, slot: slot, i, v) }
        engine.setDeviceOn(t.bus, slot: slot, d.on)
        return true
    }
}
