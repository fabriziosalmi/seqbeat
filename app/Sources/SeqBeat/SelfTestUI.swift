import AppKit
import Foundation

/// `SEQBEAT_SELFTEST_MODE=ui`: drives the browser sidebar the way the user does. Shows and
/// hides it from the View menu and measures where the Session view starts, sets its width,
/// searches, walks the rows with the keyboard actions, opens a sample folder tree, adds
/// devices the way a drop does, and writes screenshots. The user's browser settings are
/// put back before it quits.
@MainActor
enum SelfTestUI {
    static func run(_ p: Project, out: URL, status: Status?, log: [String]) {
        var r: [String: Any] = [:]
        var log = log
        let d = UserDefaults.standard
        let keys = [BrowserPrefs.shown, BrowserPrefs.width, BrowserPrefs.closed, BrowserPrefs.folder]
        let saved = keys.map { d.object(forKey: $0) }
        d.set(true, forKey: BrowserPrefs.shown)
        d.set(BrowserPrefs.defaultWidth, forKey: BrowserPrefs.width)

        // A sample folder with two subfolders and a file at its top.
        let lib = out.appendingPathComponent("lib")
        try? FileManager.default.removeItem(at: lib)
        for (dir, names) in [("kicks", ["k1.wav", "k2.wav"]), ("loops/170", ["break170.wav"]), ("", ["top.wav"])] {
            let u = dir.isEmpty ? lib : lib.appendingPathComponent(dir)
            try? FileManager.default.createDirectory(at: u, withIntermediateDirectories: true)
            for n in names {
                do { try SelfTestM2.writeSine(u.appendingPathComponent(n), seconds: 0.2, rate: 48_000, amp: 0.3) } catch { log.append("wav: \(error)") }
            }
        }
        let m = BrowserModel.shared
        m.load()
        m.setFolder(lib.path)
        p.mainView = .session
        let win = NSApp.windows.first { $0.isVisible && $0.title != "" }

        func lines() -> [String] { m.lines.map { "\(String(repeating: "  ", count: $0.depth))\($0.title) [\($0.detail)]\($0.isContainer ? ($0.open ? " open" : " closed") : "")" } }
        func gridX() -> Double { Double(ScrollSyncRegistry.shared.views("scenes").first.map { $0.convert($0.bounds, to: nil).minX } ?? -1) }
        func snap(_ name: String) {
            guard let w = win, let v = w.contentView?.superview ?? w.contentView,
                  let rep = v.bitmapImageRepForCachingDisplay(in: v.bounds) else { return }
            v.cacheDisplay(in: v.bounds, to: rep)
            try? rep.representation(using: .png, properties: [:])?.write(to: out.appendingPathComponent(name))
        }
        func menu(_ title: String) {
            if let v = NSApp.mainMenu?.items.first(where: { $0.title == "View" })?.submenu,
               let i = v.items.firstIndex(where: { $0.title == title }) { v.performActionForItem(at: i) }
        }

        // The name the user sees.
        r["bundle_name"] = Bundle.main.object(forInfoDictionaryKey: "CFBundleName") as? String ?? ""
        r["window_title"] = win?.title ?? ""
        r["app_menu"] = NSApp.mainMenu?.items.first?.submenu?.items.map(\.title).filter { !$0.isEmpty } ?? []
        func items(_ mn: NSMenu?) -> [NSMenuItem] { (mn?.items ?? []).flatMap { [$0] + items($0.submenu) } }
        r["cmd_opt_b_owners"] = items(NSApp.mainMenu)
            .filter { $0.keyEquivalent.lowercased() == "b" && $0.keyEquivalentModifierMask.contains([.command, .option]) }
            .map { "\($0.menu?.title ?? "?") > \($0.title)" }

        var ev: [String] = []
        var tracksBefore = 0
        func click(_ x: Double, _ yFromTop: Double) {
            guard let w = win else { return }
            let at = NSPoint(x: x, y: w.frame.height - yFromTop)
            for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
                if let e = NSEvent.mouseEvent(with: type, location: at, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                              windowNumber: w.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1) {
                    NSApp.postEvent(e, atStart: false)
                }
            }
        }
        func key(_ code: UInt16, _ chars: String) {
            guard let w = win else { return }
            for type in [NSEvent.EventType.keyDown, .keyUp] {
                if let e = NSEvent.keyEvent(with: type, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                            windowNumber: w.windowNumber, context: nil, characters: chars,
                                            charactersIgnoringModifiers: chars, isARepeat: false, keyCode: code) {
                    NSApp.postEvent(e, atStart: false)
                }
            }
        }

        let steps: [(String, @MainActor () -> Void)] = [
            ("default", {
                r["lines_default"] = lines()
                r["grid_x_shown"] = gridX()
                snap("browser_default.png")
                m.query = "delay"
            }),
            ("search", {
                r["lines_search_delay"] = lines()
                snap("browser_search.png")
                m.query = "zzzz-none"
            }),
            ("search_none", {
                r["lines_search_none"] = m.lines.count
                m.query = ""
                // Keyboard actions, as the arrow keys and Return call them.
                m.selection = nil
                var walk: [String] = []
                m.move(1); walk.append(m.selection ?? "nil")
                m.move(1); walk.append(m.selection ?? "nil")
                m.openSelected(false); walk.append(m.selection ?? "nil")
                let before = m.lines.count
                m.openSelected(false); walk.append("closed: \(!m.isOpen("sec:instruments")) rows \(before) -> \(m.lines.count)")
                m.openSelected(true); walk.append("open again: \(m.isOpen("sec:instruments")) rows \(m.lines.count)")
                m.move(-1); walk.append("top stays: \(m.selection ?? "nil")")
                r["keyboard_walk"] = walk
                r["keyboard_ok"] = walk[0] == "sec:instruments" && walk[1].hasPrefix("dev:") && walk[2] == "sec:instruments"
                    && walk[3] == "closed: true rows \(before) -> \(before - Engine.shared.catalog.filter(\.isInstrument).count)"
                    && walk[4] == "open again: true rows \(before)" && walk[5] == "top stays: sec:instruments"
                // Folders open from the samples tree.
                m.setOpen("dir:\(m.samples.root)/loops", true)
                m.setOpen("dir:\(m.samples.root)/loops/170", true)
                m.setOpen("sec:plugins", false)
                m.selection = "file:\(m.samples.root)/loops/170/break170.wav"
            }),
            ("tree", {
                r["lines_tree"] = lines()
                r["samples_total"] = m.samples.all.count
                snap("browser_tree.png")
                m.setOpen("sec:plugins", true)
                // Devices, the way a drop on a track header adds them.
                var drops: [String: Any] = [:]
                if let audio = p.tracks.first(where: \.isAudio) ?? p.addTrack(kind: .audio),
                   let midi = p.tracks.first(where: \.holdsInstrument) ?? p.addTrack() {
                    let cat = Engine.shared.catalog
                    if let fx = cat.first(where: { !$0.isInstrument }) {
                        let n = audio.fx.count
                        drops["builtin_fx_on_audio"] = [p.addDevice(DeviceDrag(fx), to: audio), audio.fx.count == n + 1]
                    }
                    if let inst = cat.first(where: \.isInstrument) {
                        p.lastError = nil
                        drops["instrument_on_audio_refused"] = [!p.addDevice(DeviceDrag(inst), to: audio), p.lastError ?? "no message"]
                        p.lastError = nil
                    }
                    if let au = m.plugins.first(where: { !$0.isInstrument && $0.manufacturer == "Apple" }) {
                        // Through the drag payload's own encoding, as a real drag carries it.
                        let data = try? JSONEncoder().encode(DeviceDrag(au))
                        let back = data.flatMap { try? JSONDecoder().decode(DeviceDrag.self, from: $0) }
                        let same = back?.plugin.map {
                            $0.desc.componentType == au.desc.componentType && $0.desc.componentSubType == au.desc.componentSubType
                                && $0.desc.componentManufacturer == au.desc.componentManufacturer
                        } ?? false
                        let n = midi.fx.count
                        let ok = back.map { p.addDevice($0, to: midi) } ?? false
                        drops["plugin_fx_on_midi"] = [au.name, same, ok, midi.fx.count == n + 1]
                        if let dev = midi.fx.last { PluginWindows.shared.close(dev) }
                    }
                    p.selectedTrackID = audio.id
                    p.detail = .devices
                }
                r["drops"] = drops
                // Real input from here: events posted to the app's queue, as the mouse and
                // the keyboard deliver them. The points are those of the 1512x948 window.
                tracksBefore = p.tracks.count
                click(100, 156) // the Drum Synth row
            }),
            ("ev_click", {
                ev.append("click row: \(m.selection ?? "nil")")
                key(125, "\u{F701}") // down
            }),
            ("ev_down", {
                ev.append("down: \(m.selection ?? "nil")")
                key(126, "\u{F700}") // up
            }),
            ("ev_up", {
                ev.append("up: \(m.selection ?? "nil")")
                key(123, "\u{F702}") // left
            }),
            ("ev_left", {
                ev.append("left: \(m.selection ?? "nil")")
                key(124, "\u{F703}") // right
            }),
            ("ev_right", {
                ev.append("right: \(m.selection ?? "nil")")
                key(36, "\r") // return
            }),
            ("ev_return", {
                ev.append("return: tracks \(tracksBefore) -> \(p.tracks.count), last \(p.tracks.last?.instrument?.name ?? "none")")
                click(100, 95) // the search field
            }),
            ("ev_search_click", {
                for (code, c) in [(15, "r"), (14, "e"), (9, "v"), (14, "e"), (15, "r"), (11, "b")] { key(UInt16(code), c) }
            }),
            ("ev_typed", {
                ev.append("typed: \(m.query)")
                key(36, "\r")
            }),
            ("ev_search_return", {
                ev.append("search return: \(m.selection ?? "nil")")
                click(100, 95)
            }),
            ("ev_search_click_again", {
                key(53, "\u{1B}") // esc
            }),
            ("ev_esc", {
                ev.append("esc: query '\(m.query)'")
                let reverb = Engine.shared.catalog.first { $0.name == "Reverb" }.map { "dev:\($0.id)" } ?? "?"
                let want = ["click row: dev:0", "down: sec:midiEffects", "up: dev:0", "left: sec:instruments", "right: dev:0",
                            "return: tracks \(tracksBefore) -> \(tracksBefore + 1), last Drum Synth",
                            "typed: reverb", "search return: \(reverb)", "esc: query ''"]
                r["events"] = ev
                r["events_ok"] = ev == want
            }),
            ("devices", {
                snap("browser_devices.png")
                menu("Browser")
            }),
            ("hidden", {
                r["pref_after_hide"] = d.bool(forKey: BrowserPrefs.shown)
                r["grid_x_hidden"] = gridX()
            }),
            ("hidden_later", {
                r["grid_x_hidden_later"] = gridX()
                snap("browser_hidden.png")
                menu("Browser")
            }),
            ("shown_again", {
                r["grid_x_shown_again"] = gridX()
            }),
            ("shown_again_later", {
                r["grid_x_shown_again_later"] = gridX()
                d.set(320.0, forKey: BrowserPrefs.width)
            }),
            ("width_320", {
                r["grid_x_width_320"] = gridX()
                d.set(1000.0, forKey: BrowserPrefs.width)
            }),
            ("width_1000", {
                r["grid_x_width_1000"] = gridX()
                d.set(50.0, forKey: BrowserPrefs.width)
            }),
            ("width_50", {
                r["grid_x_width_50"] = gridX()
                d.set(BrowserPrefs.defaultWidth, forKey: BrowserPrefs.width)
            }),
        ]

        func step(_ k: Int) {
            guard k < steps.count else {
                for (key, v) in zip(keys, saved) {
                    if let v { d.set(v, forKey: key) } else { d.removeObject(forKey: key) }
                }
                let x = { (k: String) -> Double in (r[k] as? Double) ?? -99 }
                // The Session view starts right of the browser and its divider, at x 0 when
                // the browser is hidden, and the width stays within 180...400.
                r["layout_ok"] = x("grid_x_shown") == BrowserPrefs.defaultWidth + 1 && x("grid_x_hidden") == 0 && x("grid_x_hidden_later") == 0
                    && x("grid_x_shown_again") == x("grid_x_shown") && x("grid_x_shown_again_later") == x("grid_x_shown") && x("grid_x_width_320") == 321
                    && x("grid_x_width_1000") == 401 && x("grid_x_width_50") == 181
                    && (r["pref_after_hide"] as? Bool) == false
                r["log"] = log
                let st = Engine.shared.state()
                r["overruns"] = st?.overruns ?? 0
                if let data = try? JSONSerialization.data(withJSONObject: r, options: [.prettyPrinted, .sortedKeys]) {
                    try? data.write(to: out.appendingPathComponent("state.json"))
                }
                NSApp.terminate(nil)
                return
            }
            steps[k].1()
            // The readings named "later" come 1.5 s after the toggle, the others 0.6 s
            // after the previous step: the layout must be final at both.
            // A click on a row waits out the double-click interval before it counts.
            let next = k + 1 < steps.count ? steps[k + 1].0 : ""
            let gap = next.hasSuffix("_later") ? 0.9 : (next.hasPrefix("ev_") ? NSEvent.doubleClickInterval + 0.5 : 0.6)
            DispatchQueue.main.asyncAfter(deadline: .now() + gap) { MainActor.assumeIsolated { step(k + 1) } }
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.8) { MainActor.assumeIsolated { step(0) } }
    }
}
