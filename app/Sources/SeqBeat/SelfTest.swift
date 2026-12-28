import AppKit
import AudioToolbox
import Foundation

/// Opt-in self test: `SEQBEAT_SELFTEST=<dir>` makes the app, after launch, mute the
/// master (nothing reaches the speakers), optionally load an Audio Unit on a new track
/// (`SEQBEAT_SELFTEST_AU=type:subtype:manufacturer`), play for a few seconds, then write
/// `window.png` and `state.json` into <dir> and quit.
@MainActor
enum SelfTest {
    static func runIfRequested(_ project: Project) {
        guard let dir = ProcessInfo.processInfo.environment["SEQBEAT_SELFTEST"] else { return }
        let out = URL(fileURLWithPath: dir)
        if let size = ProcessInfo.processInfo.environment["SEQBEAT_SELFTEST_SIZE"]?.split(separator: "x").compactMap({ Double($0) }),
           size.count == 2, let w = NSApp.windows.first(where: { $0.isVisible }) {
            w.setFrame(NSRect(x: 40, y: 40, width: size[0], height: size[1]), display: true)
        }
        project.master.volume = 0
        Engine.shared.setVolume(masterBus, 0)
        // The tests look at the clip and device panel: show it, and give the user's setting
        // back when the app quits.
        let folded = UserDefaults.standard.object(forKey: DetailPrefs.folded) as? Bool
        UserDefaults.standard.set(false, forKey: DetailPrefs.folded)
        NotificationCenter.default.addObserver(forName: NSApplication.willTerminateNotification, object: nil, queue: nil) { _ in
            let d = UserDefaults.standard
            if let folded { d.set(folded, forKey: DetailPrefs.folded) } else { d.removeObject(forKey: DetailPrefs.folded) }
        }
        var log: [String] = []
        if let au = ProcessInfo.processInfo.environment["SEQBEAT_SELFTEST_AU"] {
            let p = au.split(separator: ":").map(String.init)
            if p.count == 3 {
                let desc = AudioComponentDescription(componentType: fourCC(p[0]), componentSubType: fourCC(p[1]),
                                                     componentManufacturer: fourCC(p[2]), componentFlags: 0, componentFlagsMask: 0)
                if let t = project.addTrack(withDrumSynth: false) {
                    t.name = "AU"
                    let all = PluginCatalog.scan()
                    let info = (all.instruments + all.effects).first {
                        $0.desc.componentSubType == desc.componentSubType && $0.desc.componentManufacturer == desc.componentManufacturer
                    } ?? PluginInfo(id: au, name: p[1], manufacturer: p[2], desc: desc)
                    project.loadPlugin(t, info)
                    log.append("loaded \(au) on bus \(t.bus): instrument=\(t.instrument != nil) error=\(project.lastError ?? "none")")
                }
            }
        }
        if ProcessInfo.processInfo.environment["SEQBEAT_SELFTEST_MODE"] == "undo" {
            SelfTestUndo.run(project, out: out, status: statusRef, log: log)
            return
        }
        if ProcessInfo.processInfo.environment["SEQBEAT_SELFTEST_MODE"] == "returns" {
            SelfTestReturns.run(project, out: out, status: statusRef, log: log)
            return
        }
        if ProcessInfo.processInfo.environment["SEQBEAT_SELFTEST_MODE"] == "live" {
            SelfTestLive.run(project, out: out, status: statusRef, log: log)
            return
        }
        if ProcessInfo.processInfo.environment["SEQBEAT_SELFTEST_MODE"] == "stream" {
            SelfTestStream.run(project, out: out, status: statusRef, log: log)
            return
        }
        if ProcessInfo.processInfo.environment["SEQBEAT_SELFTEST_MODE"] == "ui" {
            SelfTestUI.run(project, out: out, status: statusRef, log: log)
            return
        }
        if ProcessInfo.processInfo.environment["SEQBEAT_SELFTEST_MODE"] == "fx" {
            SelfTestFx.run(project, out: out, status: statusRef, log: log)
            return
        }
        if ProcessInfo.processInfo.environment["SEQBEAT_SELFTEST_MODE"] == "livemap" {
            SelfTestLiveMap.run(out: out, log: log)
            return
        }
        if ProcessInfo.processInfo.environment["SEQBEAT_SELFTEST_MODE"] == "midifx" {
            SelfTestMidiFx.run(project, out: out, status: statusRef, log: log)
            return
        }
        if ProcessInfo.processInfo.environment["SEQBEAT_SELFTEST_MODE"] == "m2" {
            SelfTestM2.run(project, out: out, status: statusRef, log: log)
            return
        }
        if ProcessInfo.processInfo.environment["SEQBEAT_SELFTEST_DETAIL"] == "devices", let t = project.tracks.first {
            project.selectedTrackID = t.id
            project.detail = .devices
        }
        if ProcessInfo.processInfo.environment["SEQBEAT_SELFTEST_DETAIL"] == "clip", let t = project.tracks.first {
            project.selectSlot(t, 0)
        }
        Engine.shared.launchScene(0)
        var peaks = [Float](repeating: 0, count: masterBus + 1)
        var samples = 0
        let t = Timer(timeInterval: 0.05, repeats: true) { _ in
            MainActor.assumeIsolated {
                // Status.poll() resets the engine peaks; read the decayed meters instead.
                // (This samples every 50 ms over the run.)
                samples += 1
            }
        }
        RunLoop.main.add(t, forMode: .common)
        DispatchQueue.main.asyncAfter(deadline: .now() + 4) {
            MainActor.assumeIsolated {
                t.invalidate()
                let st = Engine.shared.state()
                let status = statusRef
                for i in 0...masterBus { peaks[i] = max(status?.buses[i].meterL ?? 0, status?.buses[i].meterR ?? 0) }
                let tracks = project.tracks.map { tr -> [String: Any] in
                    ["name": tr.name, "bus": tr.bus, "instrument": tr.instrument?.name ?? "none",
                     "meter_dbfs": Double(gainToDb(peaks[tr.bus])), "playing_slot": status?.buses[tr.bus].playingSlot ?? -99]
                }
                let json: [String: Any] = [
                    "playing": (st?.playing ?? 0) != 0,
                    "song_pos_ticks": st?.song_pos ?? -1,
                    "sample_rate": st?.sample_rate ?? 0,
                    "buffer_frames": st?.buffer_frames ?? 0,
                    "requested_frames": st?.requested_frames ?? 0,
                    "cpu_load": Double(st?.cpu_load ?? -1),
                    "callbacks": st?.callbacks ?? 0,
                    "overruns": st?.overruns ?? 0,
                    "nonfinite": st?.nonfinite ?? 0,
                    "output_latency_frames": Int(st?.output_latency_frames ?? 0),
                    "heard_pos_ticks": st?.heard_pos ?? -1,
                    "master_volume": Double(project.master.volume),
                    "master_meter_dbfs": Double(gainToDb(peaks[masterBus])),
                    "master_meter_raw": [Double(status?.buses[masterBus].meterL ?? -1), Double(status?.buses[masterBus].meterR ?? -1)],
                    "tracks": tracks,
                    "log": log,
                    "plugin_windows": NSApp.windows.filter { $0.isVisible }.map(\.title),
                ]
                try? FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
                if let data = try? JSONSerialization.data(withJSONObject: json, options: [.prettyPrinted, .sortedKeys]) {
                    try? data.write(to: out.appendingPathComponent("state.json"))
                }
                for (i, w) in NSApp.windows.filter({ $0.isVisible }).enumerated() {
                    guard let v = w.contentView?.superview ?? w.contentView,
                          let rep = v.bitmapImageRepForCachingDisplay(in: v.bounds) else { continue }
                    v.cacheDisplay(in: v.bounds, to: rep)
                    let name = i == 0 ? "window.png" : "window\(i).png"
                    try? rep.representation(using: .png, properties: [:])?.write(to: out.appendingPathComponent(name))
                }
                Engine.shared.stop()
                NSApp.terminate(nil)
            }
        }
    }

    static weak var statusRef: Status?
}
