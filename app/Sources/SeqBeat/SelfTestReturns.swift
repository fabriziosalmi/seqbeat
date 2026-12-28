import AppKit
import Foundation

/// `SEQBEAT_SELFTEST_MODE=returns`: a set the size of the benchmark (13 tracks, about 730
/// clips over 300 scenes), a sine in scene 280 sending to a return with no effects, the
/// scene column scrolling with the grid, and the send surviving save and reopen, a change
/// to zero, deleting the return, and the undo of each. Writes state.json, then quits.
@MainActor
enum SelfTestReturns {
    static func run(_ p: Project, out: URL, status: Status?, log: [String]) {
        var log = log
        var r: [String: Any] = [:]
        let wav = out.appendingPathComponent("sine440_44k.wav")
        do { try SelfTestM2.writeSine(wav, seconds: 2, rate: 44_100, amp: 0.5) } catch { log.append("wav: \(error)") }

        let t0 = Date()
        p.setSceneCount(300)
        while p.tracks.count < 12 { p.addTrack() }
        var clips = 0
        for (i, t) in p.tracks.enumerated() where !t.isAudio {
            for s in 0..<266 where (s * 7 + i * 3) % 4 == 0 && t.clips[s] == nil {
                p.setSlot(t, s, ClipModel(name: "C\(s + 1)", color: t.color, lenTicks: BAR), action: "test")
                clips += 1
            }
        }
        guard let sine = p.addTrack(kind: .audio), let c = p.addReturn() else { return finish(out, r, log + ["no room"]) }
        sine.name = "Sine"
        p.loadSample(wav, into: sine, scene: 279)
        p.setSend(sine, c, 0.5)
        r["tracks"] = p.tracks.count
        r["returns"] = p.returns.map(\.name)
        r["clips"] = clips + 1
        r["build_ms"] = ms(t0)
        p.mainView = .session

        settle(0.5)
        let win = NSApp.windows.first { $0.isVisible && $0.title != "" }

        // The slot grid and the scene column scroll as one.
        let views = ScrollSyncRegistry.shared.views("scenes")
        r["synced_views"] = views.count
        r["scroll_synced"] = false
        let frames = views.map { $0.convert($0.bounds, to: nil) }
        r["scroll_aligned"] = frames.count == 2 && frames[0].minY == frames[1].minY && frames[0].height == frames[1].height
        r["scroll_views"] = views.map { v in
            let w = v.convert(v.bounds, to: nil)
            return "window y \(w.minY)...\(w.maxY) x \(Int(w.minX)) size \(Int(w.width))x\(Int(w.height)) doc \(Int(v.documentView?.frame.height ?? -1))"
        }
        if views.count == 2 {
            let (a, b) = (views[0], views[1])
            let bottom = (a.documentView?.frame.height ?? 0) - a.contentView.bounds.height
            var steps: [Double] = []
            var y = 0.0
            while y < bottom {
                y = min(bottom, y + 240)
                let t = Date()
                a.contentView.scroll(to: NSPoint(x: 0, y: y))
                a.reflectScrolledClipView(a.contentView)
                win?.displayIfNeeded()
                steps.append(ms(t))
            }
            r["scroll_steps"] = steps.count
            r["scroll_step_ms_max"] = steps.max() ?? -1
            r["scroll_step_ms_mean"] = steps.isEmpty ? -1 : steps.reduce(0, +) / Double(steps.count)
            r["grid_y_bottom"] = a.contentView.bounds.origin.y
            r["scenes_y_bottom"] = b.contentView.bounds.origin.y
            b.contentView.scroll(to: NSPoint(x: 0, y: bottom / 2))
            b.reflectScrolledClipView(b.contentView)
            r["scenes_y_middle"] = b.contentView.bounds.origin.y
            r["grid_y_middle"] = a.contentView.bounds.origin.y
            r["scroll_synced"] = bottom > 0 && a.contentView.bounds.origin.y == bottom / 2 && b.contentView.bounds.origin.y == bottom / 2
                && (r["grid_y_bottom"] as? CGFloat) == bottom && (r["scenes_y_bottom"] as? CGFloat) == bottom
            settle(0.3)
            snapshot(out.appendingPathComponent("session_scrolled.png"))
        }

        // Menu items that answer the same key equivalents as the View toggles.
        func items(_ m: NSMenu?) -> [NSMenuItem] { (m?.items ?? []).flatMap { [$0] + items($0.submenu) } }
        r["key_owners"] = items(NSApp.mainMenu)
            .filter { ["m", "s"].contains($0.keyEquivalent.lowercased()) && $0.keyEquivalentModifierMask.contains(.option) }
            .map { "\($0.menu?.title ?? "?") > \($0.title) [\($0.keyEquivalent) \($0.keyEquivalentModifierMask.rawValue)]\($0.isAlternate ? " alternate" : "")" }

        // Levels: the sine track, and return C through a 0.5 send (both faders at 0.8).
        let buses = [sine.bus, c.bus] + p.returns.filter { $0 !== c }.map(\.bus)
        let names = ["sine", "return_c"] + p.returns.filter { $0 !== c }.map { "return_\(p.returnLetter($0).lowercased())" }
        var levels: [String: [String: Double]] = [:]
        play(279, buses, names, status) { m in
            levels["playing"] = m
            let file = out.appendingPathComponent("returns_test.seqbeat")
            let before = encoded(p)
            do { try p.save(to: file); try p.open(file) } catch { log.append("roundtrip: \(error)") }
            r["roundtrip_identical"] = before == encoded(p)
            r["sends_after_open"] = p.tracks.first { $0.name == "Sine" }.map { t in p.returns.map { Double(t.sends[$0.bus] ?? 0) } } ?? []
            guard let sine = p.tracks.first(where: { $0.name == "Sine" }), let c = p.returns.last else {
                return finish(out, r, log + ["lost after open"])
            }
            play(279, buses, names, status) { m in
                levels["reopened"] = m
                p.setSend(sine, c, 0)
                play(279, buses, names, status) { m in
                    levels["send_zero"] = m
                    p.undo()
                    play(279, buses, names, status) { m in
                        levels["send_undone"] = m
                        p.deleteReturn(c)
                        play(279, buses, names, status) { m in
                            levels["return_deleted"] = m
                            r["undo_title_before_return_undo"] = p.undoTitle
                            r["returns_before_return_undo"] = p.returns.count
                            p.undo()
                            r["returns_after_return_undo"] = p.returns.count
                            play(279, buses, names, status) { m in
                                levels["return_undone"] = m
                                r["levels_dbfs"] = levels
                                toggles(out) { t in
                                    r.merge(t) { a, _ in a }
                                    finish(out, r, log)
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Launches a scene, keeps the loudest reading of each bus from 1 s to 3 s (the meters
    /// of the previous play have fallen to zero by then), stops. Also reports the slot the
    /// first bus played and how often the 50 Hz reading timer actually ran.
    private static func play(_ scene: Int, _ buses: [Int], _ names: [String], _ status: Status?,
                             _ then: @escaping @MainActor ([String: Double]) -> Void) {
        Engine.shared.stop()
        Engine.shared.launchScene(scene)
        var peak = [Float](repeating: 0, count: buses.count)
        var armed = false
        var ticks = 0
        var slot = -1
        let timer = Timer(timeInterval: 0.02, repeats: true) { _ in
            MainActor.assumeIsolated {
                guard armed, let st = status else { return }
                ticks += 1
                slot = max(slot, st.buses[buses[0]].playingSlot)
                for (i, b) in buses.enumerated() { peak[i] = max(peak[i], st.buses[b].meterL, st.buses[b].meterR) }
            }
        }
        RunLoop.main.add(timer, forMode: .common)
        SelfTestM2.after(1.0) { armed = true }
        SelfTestM2.after(3.0) {
            timer.invalidate()
            Engine.shared.stop()
            var m = Dictionary(uniqueKeysWithValues: zip(names, peak.map { (Double(gainToDb($0)) * 100).rounded() / 100 }))
            m["timer_hz"] = Double(ticks) / 2
            m["playing_slot"] = Double(slot)
            SelfTestM2.after(0.3) { then(m) }
        }
    }

    private static func encoded(_ p: Project) -> Data {
        let e = JSONEncoder()
        e.outputFormatting = [.sortedKeys]
        return (try? e.encode(p.snapshot(relativeTo: nil))) ?? Data()
    }

    private static func ms(_ t: Date) -> Double { (Date().timeIntervalSince(t) * 10000).rounded() / 10 }

    private static func settle(_ s: Double) { RunLoop.main.run(until: Date().addingTimeInterval(s)) }

    private static func snapshot(_ url: URL) {
        guard let w = NSApp.windows.first(where: { $0.isVisible && $0.title != "" }),
              let v = w.contentView?.superview ?? w.contentView,
              let rep = v.bitmapImageRepForCachingDisplay(in: v.bounds) else { return }
        v.cacheDisplay(in: v.bounds, to: rep)
        try? rep.representation(using: .png, properties: [:])?.write(to: url)
    }

    /// Slot area height with the mixer and the send knobs shown and hidden, switched through
    /// the View menu as the user does it. Each state is measured from a fresh main-queue turn:
    /// SwiftUI applies a settings change only after the current main-queue block returns, so a
    /// nested run loop would measure the old layout. The user's own settings are put back.
    private static func toggles(_ out: URL, _ done: @escaping ([String: Any]) -> Void) {
        let d = UserDefaults.standard
        let saved = (d.object(forKey: SessionPrefs.mixer), d.object(forKey: SessionPrefs.sends))
        d.set(true, forKey: SessionPrefs.mixer); d.set(true, forKey: SessionPrefs.sends)
        d.set(false, forKey: DetailPrefs.folded)
        // The divider over the clip and device panel moved 100 pt down, as a user drags it:
        // folding and opening the panel must bring it back there, not to its default.
        let split = NSApp.windows.lazy.compactMap { splitView($0.contentView) }.first
        let before = split?.subviews.map { Double($0.frame.height) } ?? []
        if let split, split.subviews.count >= 2 {
            split.setPosition(split.subviews[0].frame.height + 100, ofDividerAt: 0)
        }
        let moved = split?.subviews.map { Double($0.frame.height) } ?? []
        var overrunsBy: [String: Int] = [:]
        var heights: [String: Double] = [:], prefs: [String: [Bool]] = [:], aligned: [String: Bool] = [:]
        // The last field is the clip and device panel: false folds it to its tab bar.
        let states = [("all", true, true, true), ("no_sends", true, false, true), ("no_mixer", false, true, true),
                      ("none", false, false, true), ("all_again", true, true, true),
                      ("folded", true, true, false), ("unfolded", true, true, true)]
        func step(_ k: Int) {
            guard k < states.count else {
                for (key, v) in [(SessionPrefs.mixer, saved.0), (SessionPrefs.sends, saved.1)] {
                    if let v { d.set(v, forKey: key) } else { d.removeObject(forKey: key) }
                }
                let h = { heights[$0] ?? -1 }
                // Hiding the sends or the mixer must give the slots more room, and showing
                // them again must give the same layout as before.
                let ok = h("no_sends") > h("all") && h("no_mixer") > h("no_sends") && h("none") == h("no_mixer")
                    && h("all_again") == h("all") && !aligned.values.contains(false)
                    // Folding the panel gives the slots its height, and unfolding gives it back.
                    && h("folded") > h("all") && h("unfolded") == h("all")
                return done(["overruns_by_state": overrunsBy, "split_before": before, "split_moved": moved, "slot_area_heights": heights, "slot_area_prefs": prefs,
                             "scroll_aligned_by_state": aligned, "toggles_ok": ok])
            }
            let (name, mixer, sends, panel) = states[k]
            for (title, key, want) in [("Mixer", SessionPrefs.mixer, mixer), ("Sends", SessionPrefs.sends, sends),
                                       ("Clip and Device Panel", DetailPrefs.folded, !panel)] where d.bool(forKey: key) != want {
                if let m = NSApp.mainMenu?.items.first(where: { $0.title == "View" })?.submenu,
                   let i = m.items.firstIndex(where: { $0.title == title }) { m.performActionForItem(at: i) }
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) {
                MainActor.assumeIsolated {
                    let views = ScrollSyncRegistry.shared.views("scenes")
                    let f = views.map { $0.convert($0.bounds, to: nil) }
                    prefs[name] = [d.bool(forKey: SessionPrefs.mixer), d.bool(forKey: SessionPrefs.sends), !d.bool(forKey: DetailPrefs.folded)]
                    heights[name] = Double(views.first?.frame.height ?? -1)
                    overrunsBy[name] = Int(Engine.shared.state()?.overruns ?? 0)
                    aligned[name] = f.count == 2 && f[0].minY == f[1].minY && f[0].height == f[1].height
                    snapshot(out.appendingPathComponent("session_\(name).png"))
                    step(k + 1)
                }
            }
        }
        step(0)
    }

    private static func splitView(_ v: NSView?) -> NSSplitView? {
        guard let v else { return nil }
        if let s = v as? NSSplitView, !s.isVertical { return s }
        for c in v.subviews { if let s = splitView(c) { return s } }
        return nil
    }

    private static func finish(_ out: URL, _ r: [String: Any], _ log: [String]) {
        var json = r
        json["log"] = log
        let st = Engine.shared.state()
        json["overruns"] = st?.overruns ?? 0
        json["nonfinite"] = st?.nonfinite ?? 0
        if let data = try? JSONSerialization.data(withJSONObject: json, options: [.prettyPrinted, .sortedKeys]) {
            try? data.write(to: out.appendingPathComponent("state.json"))
        }
        NSApp.terminate(nil)
    }
}
