import Foundation
import SwiftUI

/// Snapshot of live mix and built-in device parameters for Octatrack-style A/B morphing.
/// Keys use stable bus/chain/index coordinates so snapshots survive save/reopen.
struct ParamSnapshot: Codable, Equatable {
    var volumes: [Int: Float] = [:]
    var pans: [Int: Float] = [:]
    /// Key: "\(trackBus):\(returnBus)"
    var sends: [String: Float] = [:]
    /// Key: "\(bus):\(chain):\(deviceIndex)" where chain 0=MIDI, 1=instrument, 2=audio fx
    var deviceParams: [String: [Float]] = [:]

    @MainActor
    static func capture(from project: Project) -> ParamSnapshot {
        var snap = ParamSnapshot()
        let allTracks = project.tracks + project.returns + [project.master]
        for t in allTracks {
            snap.volumes[t.bus] = t.volume
            snap.pans[t.bus] = t.pan
            if !t.isReturn && t.kind != .master {
                for r in project.returns {
                    snap.sends["\(t.bus):\(r.bus)"] = t.sends[r.bus] ?? 0
                }
            }
            for (i, d) in t.midiFx.enumerated() where d.spec != nil {
                snap.deviceParams["\(t.bus):0:\(i)"] = d.params
            }
            if let inst = t.instrument, inst.spec != nil {
                snap.deviceParams["\(t.bus):1:0"] = inst.params
            }
            for (i, d) in t.fx.enumerated() where d.spec != nil {
                snap.deviceParams["\(t.bus):2:\(i)"] = d.params
            }
        }
        return snap
    }

    /// Number of parameters that differ between this snapshot and `other`.
    func diffCount(against other: ParamSnapshot) -> Int {
        var n = 0
        for (k, v) in volumes where abs((other.volumes[k] ?? v) - v) > 1e-4 { n += 1 }
        for (k, v) in pans where abs((other.pans[k] ?? v) - v) > 1e-4 { n += 1 }
        for (k, v) in sends where abs((other.sends[k] ?? v) - v) > 1e-4 { n += 1 }
        for (k, arr) in deviceParams {
            guard let o = other.deviceParams[k], o.count == arr.count else { continue }
            for (a, b) in zip(arr, o) where abs(a - b) > 1e-4 { n += 1 }
        }
        return n
    }
}

@MainActor
extension Project {
    func captureSnapshotA() {
        snapshotA = ParamSnapshot.capture(from: self)
        xfade = 0
        changeCount += 1
    }

    func captureSnapshotB() {
        snapshotB = ParamSnapshot.capture(from: self)
        xfade = 1
        changeCount += 1
    }

    func clearSnapshots() {
        snapshotA = nil
        snapshotB = nil
        xfade = 0
        changeCount += 1
    }

    func reloadSnapshotA() {
        guard let a = snapshotA else { return }
        xfade = 0
        applyMorph(a: a, b: snapshotB ?? a, t: 0)
    }

    /// Morphs every parameter that differs between Snapshot A and Snapshot B.
    /// Runs outside Undo recording so continuous live crossfader moves do not flood history.
    func setCrossfade(_ value: Double) {
        let t = min(max(value, 0), 1)
        xfade = t
        guard let a = snapshotA, let b = snapshotB else { return }
        applyMorph(a: a, b: b, t: Float(t))
    }

    private func applyMorph(a: ParamSnapshot, b: ParamSnapshot, t: Float) {
        let lerp = { (x: Float, y: Float) -> Float in x + (y - x) * t }
        let findTrack: (Int) -> TrackModel? = { bus in
            if bus == masterBus { return self.master }
            return self.tracks.first(where: { $0.bus == bus }) ?? self.returns.first(where: { $0.bus == bus })
        }

        withoutUndo {
            for (bus, va) in a.volumes {
                guard let vb = b.volumes[bus], abs(va - vb) > 1e-4, let tr = findTrack(bus) else { continue }
                setVolume(tr, lerp(va, vb))
            }
            for (bus, pa) in a.pans {
                guard let pb = b.pans[bus], abs(pa - pb) > 1e-4, let tr = findTrack(bus) else { continue }
                setPan(tr, lerp(pa, pb))
            }
            for (key, sa) in a.sends {
                guard let sb = b.sends[key], abs(sa - sb) > 1e-4 else { continue }
                let parts = key.split(separator: ":")
                guard parts.count == 2, let tb = Int(parts[0]), let rb = Int(parts[1]),
                      let tr = findTrack(tb), let ret = findTrack(rb) else { continue }
                setSend(tr, ret, lerp(sa, sb))
            }
            for (key, arrA) in a.deviceParams {
                guard let arrB = b.deviceParams[key], arrA.count == arrB.count else { continue }
                let parts = key.split(separator: ":")
                guard parts.count == 3, let bus = Int(parts[0]), let chain = Int(parts[1]), let idx = Int(parts[2]),
                      let tr = findTrack(bus) else { continue }
                let dev: DeviceModel?
                switch chain {
                case 0: dev = tr.midiFx.indices.contains(idx) ? tr.midiFx[idx] : nil
                case 1: dev = tr.instrument
                default: dev = tr.fx.indices.contains(idx) ? tr.fx[idx] : nil
                }
                guard let d = dev, let spec = d.spec else { continue }
                for pi in arrA.indices where abs(arrA[pi] - arrB[pi]) > 1e-4 && spec.params.indices.contains(pi) {
                    let p = spec.params[pi]
                    let v = p.log && arrA[pi] > 0 && arrB[pi] > 0
                        ? arrA[pi] * powf(arrB[pi] / arrA[pi], t)
                        : lerp(arrA[pi], arrB[pi])
                    setParam(tr, d, pi, v)
                }
            }
        }
    }
}

/// Octatrack-style performance bar: capture Scene A, tweak anything across tracks/FX,
/// capture Scene B, morph continuously with the crossfader, or hit Drop A to snap back.
struct PerformanceBar: View {
    @Environment(Project.self) private var project
    @State private var freezeBars: Float = 0

    var body: some View {
        let ready = project.snapshotA != nil && project.snapshotB != nil
        let diffs = ready ? (project.snapshotA!.diffCount(against: project.snapshotB!)) : 0
        HStack(spacing: 10) {
            Text("PERF A/B")
                .font(.system(size: 10, weight: .bold))
                .foregroundStyle(Theme.accent)

            Button(project.snapshotA == nil ? "Set A" : "A ✓") { project.captureSnapshotA() }
                .buttonStyle(FlatButtonStyle(active: project.snapshotA != nil, tint: Theme.play, compact: true))
                .help("Capture current mix and device parameters as Snapshot A")

            HorizontalCrossfader(value: project.xfade, tint: Theme.accent) {
                project.setCrossfade($0)
            }
            .disabled(!ready)
            .frame(minWidth: 160, maxWidth: 320)
            .midiMappable(.crossfader)
            .help(ready ? "Morph continuously between Snapshot A and Snapshot B (\(diffs) parameter(s) mapped). Shift for fine, double-click for center." : "Set both Snapshot A and Snapshot B to enable morphing")

            Button(project.snapshotB == nil ? "Set B" : "B ✓") { project.captureSnapshotB() }
                .buttonStyle(FlatButtonStyle(active: project.snapshotB != nil, tint: Theme.solo, compact: true))
                .help("Capture current mix and device parameters as Snapshot B")

            Button("Drop A") { project.reloadSnapshotA() }
                .buttonStyle(FlatButtonStyle(active: false, tint: Theme.accent, compact: true))
                .disabled(project.snapshotA == nil)
                .midiMappable(.reloadA)
                .help("Instantly snap all morphed parameters back to Snapshot A")

            if ready {
                Text("\(Int((project.xfade * 100).rounded()))% · \(diffs) diff")
                    .font(.ui(.small).monospacedDigit())
                    .foregroundStyle(Theme.dim)
            } else {
                Text("Capture A, tweak knobs/faders, capture B")
                    .font(.ui(.small))
                    .foregroundStyle(Theme.dim)
            }

            Spacer()

            HStack(spacing: 4) {
                Button("FRZ 2B") {
                    if freezeBars == 2 {
                        freezeBars = 0
                        Engine.shared.setFreeze(on: false, bars: 2)
                    } else {
                        freezeBars = 2
                        Engine.shared.setFreeze(on: true, bars: 2)
                    }
                }
                .buttonStyle(FlatButtonStyle(active: freezeBars == 2, tint: Color.red, compact: true))
                .help("Freeze & loop the last 2 bars of the master output (click again to return live)")

                Button("FRZ 4B") {
                    if freezeBars == 4 {
                        freezeBars = 0
                        Engine.shared.setFreeze(on: false, bars: 4)
                    } else {
                        freezeBars = 4
                        Engine.shared.setFreeze(on: true, bars: 4)
                    }
                }
                .buttonStyle(FlatButtonStyle(active: freezeBars == 4, tint: Color.red, compact: true))
                .help("Freeze & loop the last 4 bars of the master output (click again to return live)")

                if freezeBars > 0 {
                    Button("LIVE") {
                        freezeBars = 0
                        Engine.shared.setFreeze(on: false, bars: 2)
                    }
                    .buttonStyle(FlatButtonStyle(active: true, tint: Theme.play, compact: true))
                    .help("Release freeze looper and return to the live master signal")
                }
            }

            if project.snapshotA != nil || project.snapshotB != nil {
                Button("Clear") { project.clearSnapshots() }
                    .buttonStyle(FlatButtonStyle(compact: true))
                    .help("Clear Snapshots A and B")
            }
        }
        .padding(.horizontal, 12)
        .frame(height: 30)
        .background(Theme.panel.opacity(0.95))
    }
}
