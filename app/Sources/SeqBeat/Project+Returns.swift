import CSeqbeat
import Foundation
import SwiftUI

let maxReturns = Int(SB_MAX_RETURNS)
let return0Bus = Int(SB_RETURN0)

/// Return tracks and the tracks' sends to them.
@MainActor
extension Project {
    /// "A", "B", ... by position, as Live names them.
    func returnLetter(_ r: TrackModel) -> String {
        guard let i = returns.firstIndex(where: { $0.id == r.id }) else { return "?" }
        return String(UnicodeScalar(UInt8(65 + i)))
    }

    /// Adds a return track at the end, with one built-in effect at full wet if `effect`
    /// names one ("Reverb", "Delay").
    @discardableResult
    func addReturn(effect: String? = nil) -> TrackModel? {
        let used = Set(returns.map(\.bus))
        guard let bus = (return0Bus..<return0Bus + maxReturns).first(where: { !used.contains($0) }) else {
            lastError = "SeqBeat has \(maxReturns) return tracks at most"
            return nil
        }
        let letter = String(UnicodeScalar(UInt8(65 + returns.count)))
        let r = TrackModel(bus: bus, kind: .ret, name: effect.map { "\(letter) \($0)" } ?? "\(letter) Return",
                           color: Color(white: 0.62))
        engine.resetTrack(bus)
        engine.setVolume(bus, r.volume)
        returns.append(r)
        record("New Return Track") { $0.deleteReturn(r) }
        if let effect, let spec = engine.catalog.first(where: { $0.name == effect && !$0.isInstrument }),
           let d = addBuiltinFx(r, kind: spec.id), let mix = spec.params.firstIndex(where: { $0.name == "Mix" }) {
            setParam(r, d, mix, 1)
        }
        return r
    }

    func deleteReturn(_ r: TrackModel) {
        guard let index = returns.firstIndex(where: { $0.id == r.id }) else { return }
        let states = deviceStates(r)
        // The sends to it go with it, so a later return on the same bus starts silent.
        let sends = (tracks + returns).compactMap { t in t.sends[r.bus].map { (t, $0) } }
        for (t, _) in sends {
            t.sends[r.bus] = nil
            engine.setSend(t.bus, ret: r.bus - return0Bus, 0)
        }
        PluginWindows.shared.close(devicesOf: r)
        engine.resetTrack(r.bus)
        returns.remove(at: index)
        if selectedTrackID == r.id { selectedTrackID = tracks.first?.id }
        record("Delete Return Track") { $0.restoreReturn(r, at: index, states: states, sends: sends) }
    }

    func restoreReturn(_ r: TrackModel, at index: Int, states: [UUID: Data], sends: [(TrackModel, Float)]) {
        guard !returns.contains(where: { $0.bus == r.bus }) else {
            lastError = "Cannot restore \(r.name): its engine bus is in use"
            return
        }
        engine.resetTrack(r.bus)
        returns.insert(r, at: min(index, returns.count))
        engine.setVolume(r.bus, r.volume)
        engine.setPan(r.bus, r.pan)
        engine.setMute(r.bus, r.mute)
        engine.setReturnPreFader(r.bus - return0Bus, pre: r.preFader)
        for (i, d) in r.fx.enumerated() { _ = instantiate(r, d, fxIndex: i, state: states[d.id]) }
        pushSends(r)
        for (t, v) in sends {
            t.sends[r.bus] = v
            engine.setSend(t.bus, ret: r.bus - return0Bus, v)
        }
        selectedTrackID = r.id
        record("Restore Return Track") { $0.deleteReturn(r) }
    }

    /// Toggles whether a return track receives pre-fader or post-fader track sends.
    func setReturnPreFader(_ r: TrackModel, _ pre: Bool) {
        guard r.isReturn else { return }
        let old = r.preFader
        guard old != pre else { return }
        r.preFader = pre
        let retIndex = r.bus - return0Bus
        if retIndex >= 0 && retIndex < maxReturns {
            engine.setReturnPreFader(retIndex, pre: pre)
        }
        record("Return Pre/Post") { $0.setReturnPreFader(r, old) }
    }

    /// Post-fader send level, linear 0...1, from a track to a return.
    func setSend(_ t: TrackModel, _ r: TrackModel, _ v: Float) {
        let old = t.sends[r.bus] ?? 0
        let v = min(max(v, 0), 1)
        t.sends[r.bus] = v == 0 ? nil : v
        engine.setSend(t.bus, ret: r.bus - return0Bus, v)
        record("Send", key: "send-\(t.id)-\(r.bus)") { $0.setSend(t, r, old) }
    }

    /// Sends a track's send levels to the engine (after its bus was reset).
    func pushSends(_ t: TrackModel) {
        for (bus, v) in t.sends { engine.setSend(t.bus, ret: bus - return0Bus, v) }
    }
}
