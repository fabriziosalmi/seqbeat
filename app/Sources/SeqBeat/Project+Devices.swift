import AudioToolbox
import CSeqbeat
import Foundation

/// Instruments and effects of a track.
@MainActor
extension Project {
    // MARK: devices

    func setBuiltinInstrument(_ t: TrackModel, kind: UInt32) {
        guard t.holdsInstrument, let spec = engine.spec(kind), spec.isInstrument else { return }
        let d = DeviceModel(source: .builtin(kind), name: spec.name, isInstrument: true, params: spec.params.map(\.def))
        replaceInstrument(t, with: d, state: nil)
    }

    /// Puts `d` (or nothing) in the instrument slot. The device that was there is kept
    /// with its plugin state, so undo can bring it back as it was.
    func replaceInstrument(_ t: TrackModel, with d: DeviceModel?, state: Data?) {
        let old = t.instrument
        let oldState = auState(old)
        if let old { PluginWindows.shared.close(old) }
        if let d, instantiate(t, d, fxIndex: nil, state: state) {
            t.instrument = d
        } else {
            engine.setBuiltinInstrument(t.bus, kind: -1)
            t.instrument = nil
        }
        old?.unit = nil
        record(d == nil ? "Remove Device" : "Instrument") { $0.replaceInstrument(t, with: old, state: oldState) }
    }

    /// Adds a built-in effect at the end of its chain: a MIDI effect before the
    /// instrument, an audio effect after it.
    @discardableResult
    func addBuiltinFx(_ t: TrackModel, kind: UInt32) -> DeviceModel? {
        guard let spec = engine.spec(kind), !spec.isInstrument else { return nil }
        let d = DeviceModel(source: .builtin(kind), name: spec.name, isInstrument: false, params: spec.params.map(\.def))
        if spec.isMidi {
            insertMidiFx(t, d, at: t.midiFx.count)
            return t.midiFx.contains { $0 === d } ? d : nil
        }
        guard t.fx.count < Int(SB_MAX_FX) else { return nil }
        insertFx(t, d, at: t.fx.count, state: nil)
        return d
    }

    /// Inserts an existing MIDI effect model, with a new engine instance, at `index`.
    func insertMidiFx(_ t: TrackModel, _ d: DeviceModel, at index: Int) {
        guard t.holdsInstrument, t.midiFx.count < Int(SB_MAX_MIDI_FX) else { return }
        let i = min(max(index, 0), t.midiFx.count)
        guard instantiateMidi(t, d, at: i) else { return }
        t.midiFx.insert(d, at: i)
        record("Add Device") { $0.removeDevice(t, d) }
    }

    /// Inserts an existing effect model, with a new engine instance, at `index`.
    func insertFx(_ t: TrackModel, _ d: DeviceModel, at index: Int, state: Data?) {
        guard t.fx.count < Int(SB_MAX_FX) else { return }
        let i = min(max(index, 0), t.fx.count)
        guard instantiate(t, d, fxIndex: i, state: state) else { return }
        t.fx.insert(d, at: i)
        record("Add Device") { $0.removeDevice(t, d) }
    }

    @discardableResult
    func loadPlugin(_ t: TrackModel, _ p: PluginInfo, openEditor: Bool = true) -> DeviceModel? {
        let isInstrument = p.isInstrument
        if isInstrument && !t.holdsInstrument {
            lastError = "Instruments go on MIDI tracks"
            return nil
        }
        if !isInstrument && t.fx.count >= Int(SB_MAX_FX) { return nil }
        let d = DeviceModel(source: .plugin(p.desc, manufacturer: p.manufacturer), name: p.name,
                            isInstrument: isInstrument, params: [])
        if isInstrument {
            replaceInstrument(t, with: d, state: nil)
            guard t.instrument === d else { return nil }
            if d.preferredChannel != t.midiChannel { setMidiChannel(t, d.preferredChannel) }
        } else {
            let n = t.fx.count
            insertFx(t, d, at: n, state: nil)
            guard t.fx.count > n else { return nil }
        }
        if openEditor { PluginWindows.shared.open(d, title: "\(t.name) / \(p.name)") }
        return d
    }

    /// Adds a device from the browser to `t`: an instrument replaces the track's one, an
    /// effect goes at the end of its chain. Says why in `lastError` when it cannot.
    @discardableResult
    func addDevice(_ d: DeviceDrag, to t: TrackModel) -> Bool {
        if d.instrument && !t.holdsInstrument {
            lastError = "\(d.name) is an instrument: instruments go on MIDI tracks"
            return false
        }
        if d.midi && !t.holdsInstrument {
            lastError = "\(d.name) is a MIDI effect: MIDI effects go on MIDI tracks"
            return false
        }
        if d.midi && t.midiFx.count >= Int(SB_MAX_MIDI_FX) {
            lastError = "\(t.name) has \(SB_MAX_MIDI_FX) MIDI effects at most"
            return false
        }
        if !d.instrument && !d.midi && t.fx.count >= Int(SB_MAX_FX) {
            lastError = "\(t.name) has \(SB_MAX_FX) effects at most"
            return false
        }
        if let kind = d.builtin {
            if d.instrument {
                let before = t.instrument
                setBuiltinInstrument(t, kind: kind)
                return t.instrument !== before
            }
            return addBuiltinFx(t, kind: kind) != nil
        }
        guard let p = d.plugin else { return false }
        return loadPlugin(t, p) != nil
    }

    func removeDevice(_ t: TrackModel, _ d: DeviceModel) {
        if stageLock {
            lastError = "Stage Lock is on (Cmd-L): device removal disabled"
            return
        }
        if t.instrument?.id == d.id {
            replaceInstrument(t, with: nil, state: nil)
        } else if let i = t.fx.firstIndex(where: { $0.id == d.id }) {
            let state = auState(d)
            PluginWindows.shared.close(d)
            t.fx.remove(at: i)
            engine.removeFx(t.bus, i)
            d.unit = nil
            record("Remove Device") { $0.insertFx(t, d, at: i, state: state) }
        } else if let i = t.midiFx.firstIndex(where: { $0.id == d.id }) {
            t.midiFx.remove(at: i)
            engine.removeMidiFx(t.bus, i)
            record("Remove Device") { $0.insertMidiFx(t, d, at: i) }
        }
    }

    func moveFx(_ t: TrackModel, _ d: DeviceModel, by delta: Int) {
        if let i = t.midiFx.firstIndex(where: { $0.id == d.id }) {
            let j = i + delta
            guard t.midiFx.indices.contains(j) else { return }
            t.midiFx.swapAt(i, j)
            engine.moveMidiFx(t.bus, from: i, to: j)
            record("Move Device") { $0.moveFx(t, d, by: -delta) }
            return
        }
        guard let i = t.fx.firstIndex(where: { $0.id == d.id }) else { return }
        let j = i + delta
        guard t.fx.indices.contains(j) else { return }
        t.fx.swapAt(i, j)
        engine.moveFx(t.bus, from: i, to: j)
        record("Move Device") { $0.moveFx(t, d, by: -delta) }
    }

    fileprivate func slot(_ t: TrackModel, _ d: DeviceModel) -> Int? {
        if t.instrument?.id == d.id { return -1 }
        if let i = t.midiFx.firstIndex(where: { $0.id == d.id }) { return -2 - i }
        return t.fx.firstIndex { $0.id == d.id }
    }

    func setParam(_ t: TrackModel, _ d: DeviceModel, _ i: Int, _ v: Float) {
        guard let s = slot(t, d), d.params.indices.contains(i) else { return }
        let old = d.params[i]
        d.params[i] = v
        engine.setParam(t.bus, slot: s, i, v)
        record("Change \(d.name)", key: "param-\(d.id)-\(i)") { $0.setParam(t, d, i, old) }
    }

    /// Parameters of one device that move together (a handle on EQ Eight's curve sets its
    /// band's frequency and gain). Changes with the same `key` less than a second apart are
    /// one undo step, which puts back every value given here from before the first of them.
    /// Values that do not change are not sent and record nothing.
    func setParams(_ t: TrackModel, _ d: DeviceModel, _ values: [(Int, Float)], key: String) {
        guard let s = slot(t, d) else { return }
        let given = values.filter { d.params.indices.contains($0.0) }
        guard given.contains(where: { d.params[$0.0] != $0.1 }) else { return }
        let old = given.map { ($0.0, d.params[$0.0]) }
        for (i, v) in given where d.params[i] != v {
            d.params[i] = v
            engine.setParam(t.bus, slot: s, i, v)
        }
        record("Change \(d.name)", key: key) { $0.setParams(t, d, old, key: key) }
    }

    func toggleDevice(_ t: TrackModel, _ d: DeviceModel) {
        guard let s = slot(t, d) else { return }
        d.on.toggle()
        engine.setDeviceOn(t.bus, slot: s, d.on)
        record("Device On/Off") { $0.toggleDevice(t, d) }
    }
}
