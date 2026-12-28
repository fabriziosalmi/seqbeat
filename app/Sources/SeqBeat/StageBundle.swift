import AppKit
import Foundation
import UniformTypeIdentifiers

struct PreFlightReport {
    var lines: [String] = []
    var warnings = 0
    var failures = 0
    var missingSamples: [String] = []
    var uncachedStreamed: [String] = []
    var missingPlugins: [String] = []
    var totalSampleBytes: Int64 = 0

    var verdict: String {
        if failures > 0 { return "NOT READY (\(failures) fail, \(warnings) warn)" }
        if warnings > 0 { return "READY WITH WARNINGS (\(warnings) warn)" }
        return "READY FOR STAGE"
    }

    var text: String {
        (["VERDICT: \(verdict)", ""] + lines).joined(separator: "\n")
    }
}

@MainActor
enum StageBundle {
    /// Collects all checks needed before taking a project on stage.
    static func preflight(_ p: Project) -> PreFlightReport {
        let fm = FileManager.default
        var rep = PreFlightReport()
        let allTracks = p.tracks + p.returns + [p.master]

        var seenPaths = Set<String>()
        var audioClipCount = 0
        var midiClipCount = 0
        var streamedCount = 0
        var hotClips = 0

        func checkClip(_ c: ClipModel, trackName: String) {
            if !c.isAudio {
                midiClipCount += 1
                return
            }
            audioClipCount += 1
            if c.gain > 1.001 { hotClips += 1 }
            guard let path = c.sample?.url.path ?? c.samplePath, !path.isEmpty else {
                rep.missingSamples.append("\(trackName) / \(c.name) (no path)")
                return
            }
            let url = URL(fileURLWithPath: path).standardizedFileURL
            if !seenPaths.insert(url.path).inserted { return }
            guard fm.fileExists(atPath: url.path) else {
                rep.missingSamples.append("\(trackName) / \(c.name): \(url.lastPathComponent)")
                return
            }
            if let size = (try? fm.attributesOfItem(atPath: url.path)[.size]) as? NSNumber {
                rep.totalSampleBytes += size.int64Value
            }
            if let s = c.sample, s.isStreamed {
                streamedCount += 1
                let cached = fm.fileExists(atPath: PeakCache.entry(url).path)
                if !cached {
                    rep.uncachedStreamed.append(url.lastPathComponent)
                }
            }
        }

        for t in p.tracks {
            for case let c? in t.clips { checkClip(c, trackName: t.name) }
            for a in t.arrangement { checkClip(a.clip, trackName: t.name) }
        }

        for t in allTracks {
            let devices = t.midiFx + (t.instrument.map { [$0] } ?? []) + t.fx
            for d in devices {
                if case .plugin = d.source, d.unit == nil {
                    rep.missingPlugins.append("\(t.name) / \(d.name)")
                }
            }
        }

        // Samples check
        let mb = Double(rep.totalSampleBytes) / (1024 * 1024)
        if rep.missingSamples.isEmpty {
            rep.lines.append(String(format: "[OK] Samples: %d unique files found (%.1f MB)", seenPaths.count, mb))
        } else {
            rep.failures += rep.missingSamples.count
            rep.lines.append("[FAIL] Samples: \(rep.missingSamples.count) missing")
            for m in rep.missingSamples.prefix(10) { rep.lines.append("       - \(m)") }
        }

        // Streamed peaks/onsets cache check
        if streamedCount == 0 {
            rep.lines.append("[OK] Streamed cache: no streamed files")
        } else if rep.uncachedStreamed.isEmpty {
            rep.lines.append("[OK] Streamed cache: all \(streamedCount) streamed file(s) have Peaks + onsets cached")
        } else {
            rep.warnings += rep.uncachedStreamed.count
            rep.lines.append("[WARN] Streamed cache: \(rep.uncachedStreamed.count)/\(streamedCount) file(s) not yet cached")
            for u in rep.uncachedStreamed.prefix(6) { rep.lines.append("       - \(u)") }
        }

        // Plugins check
        if rep.missingPlugins.isEmpty {
            rep.lines.append("[OK] Audio Units: all loaded")
        } else {
            rep.failures += rep.missingPlugins.count
            rep.lines.append("[FAIL] Audio Units: \(rep.missingPlugins.count) missing or failed to load")
            for pl in rep.missingPlugins.prefix(10) { rep.lines.append("       - \(pl)") }
        }

        // Engine latency / PDC check
        if let st = Engine.shared.state() {
            let sr = Double(st.sample_rate)
            let latMs = sr > 0 ? Double(st.output_latency_frames) * 1000 / sr : 0
            if st.pdc_clamped != 0 {
                rep.failures += 1
                rep.lines.append(String(format: "[FAIL] Latency / PDC: %.1f ms (%d frames) — clamped!", latMs, st.output_latency_frames))
            } else {
                rep.lines.append(String(format: "[OK] Latency / PDC: %.1f ms (%d frames)", latMs, st.output_latency_frames))
            }
            if st.overruns > 0 || st.stream_misses > 0 {
                rep.warnings += 1
                rep.lines.append("[WARN] Runtime counters: \(st.overruns) overruns, \(st.stream_misses) stream misses")
            } else {
                rep.lines.append("[OK] Runtime counters: 0 overruns, 0 stream misses")
            }
        } else {
            rep.warnings += 1
            rep.lines.append("[WARN] Audio engine state unavailable")
        }

        let df = DiskReader.shared.counters.failures
        if df > 0 {
            rep.warnings += 1
            rep.lines.append("[WARN] Disk reader failures: \(df)")
        }

        if hotClips > 0 {
            rep.warnings += 1
            rep.lines.append("[WARN] Clip gain: \(hotClips) audio clip(s) boosted above 0.0 dB")
        } else {
            rep.lines.append("[OK] Clip gain: no clips above 0.0 dB")
        }

        rep.lines.append(String(format: "[INFO] Set: %d tracks, %d returns, %d scenes, %d audio clips, %d MIDI clips",
                                p.tracks.count, p.returns.count, p.sceneCount, audioClipCount, midiClipCount))
        rep.lines.append(String(format: "[INFO] Live: %d MIDI mapping(s), A/B snapshots: %@",
                                p.midiMappings.count,
                                (p.snapshotA != nil && p.snapshotB != nil) ? "ready" : "incomplete"))
        return rep
    }

    static func showPreflight(_ p: Project) {
        let rep = preflight(p)
        let alert = NSAlert()
        alert.messageText = "Pre-Flight Check: \(rep.verdict)"
        alert.informativeText = rep.text
        alert.alertStyle = rep.failures > 0 ? .critical : (rep.warnings > 0 ? .warning : .informational)
        alert.runModal()
    }

    /// Exports a self-contained `<Name>.seqbeat-stage/` directory with:
    /// - `<Name>.seqbeat` (relative `Samples/...` paths)
    /// - `Samples/` (only referenced files)
    /// - `Peaks/` (copied waveform + onset caches, also indexed for the new paths)
    /// - `preflight.txt` (stage readiness report)
    static func export(_ p: Project) {
        let baseName = p.fileURL?.deletingPathExtension().lastPathComponent ?? "SeqBeatSet"
        let panel = NSSavePanel()
        panel.nameFieldStringValue = "\(baseName).seqbeat-stage"
        panel.message = "Choose where to create the self-contained Stage Bundle (project + Samples + Peaks + preflight.txt)."
        guard panel.runModal() == .OK, let bundleURL = panel.url else { return }

        let fm = FileManager.default
        let samplesDir = bundleURL.appendingPathComponent("Samples", isDirectory: true)
        let peaksDir = bundleURL.appendingPathComponent("Peaks", isDirectory: true)
        let projectURL = bundleURL.appendingPathComponent("\(baseName).seqbeat")
        let reportURL = bundleURL.appendingPathComponent("preflight.txt")

        do {
            try fm.createDirectory(at: samplesDir, withIntermediateDirectories: true)
            try fm.createDirectory(at: peaksDir, withIntermediateDirectories: true)

            var file = p.snapshot(relativeTo: bundleURL)
            var mapped: [String: URL] = [:]
            var usedNames = Set<String>()
            var copied = 0
            var peaksCopied = 0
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
                guard fm.fileExists(atPath: src.path) else {
                    missing += 1
                    return
                }
                let stem = src.deletingPathExtension().lastPathComponent
                let ext = src.pathExtension
                var name = src.lastPathComponent
                var n = 2
                while usedNames.contains(name.lowercased()) {
                    name = ext.isEmpty ? "\(stem)-\(n)" : "\(stem)-\(n).\(ext)"
                    n += 1
                }
                let dst = samplesDir.appendingPathComponent(name)
                usedNames.insert(name.lowercased())
                if !fm.fileExists(atPath: dst.path) {
                    do {
                        try fm.copyItem(at: src, to: dst)
                        copied += 1
                        if let size = (try? fm.attributesOfItem(atPath: dst.path)[.size]) as? NSNumber {
                            bytesCopied += size.int64Value
                        }
                    } catch {
                        missing += 1
                    }
                }
                // Copy cached waveform + onsets if available, and also register under the new local path.
                let srcPeak = PeakCache.entry(src)
                if fm.fileExists(atPath: srcPeak.path) {
                    let bundlePeak = peaksDir.appendingPathComponent(dst.lastPathComponent + ".peaks")
                    let localPeak = PeakCache.entry(dst)
                    try? fm.createDirectory(at: PeakCache.directory, withIntermediateDirectories: true)
                    if !fm.fileExists(atPath: bundlePeak.path) {
                        try? fm.copyItem(at: srcPeak, to: bundlePeak)
                    }
                    if !fm.fileExists(atPath: localPeak.path) {
                        try? fm.copyItem(at: srcPeak, to: localPeak)
                    }
                    peaksCopied += 1
                }
                mapped[src.path] = dst
                clip.sample = dst.path
                clip.sampleRelative = "Samples/\(name)"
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
            try enc.encode(file).write(to: projectURL, options: .atomic)

            let rep = preflight(p)
            let mb = Double(bytesCopied) / (1024 * 1024)
            let bundleHeader = String(format: "STAGE BUNDLE: %@\nSamples copied: %d (%.1f MB)\nPeak/onset caches copied: %d\nMissing: %d\n",
                                      bundleURL.lastPathComponent, copied, mb, peaksCopied, missing)
            try (bundleHeader + "\n" + rep.text).write(to: reportURL, atomically: true, encoding: .utf8)

            let alert = NSAlert()
            alert.messageText = "Stage Bundle Exported — \(rep.verdict)"
            alert.informativeText = bundleHeader + "\n" + rep.text
            alert.alertStyle = rep.failures > 0 ? .warning : .informational
            alert.addButton(withTitle: "Show in Finder")
            alert.addButton(withTitle: "OK")
            if alert.runModal() == .alertFirstButtonReturn {
                NSWorkspace.shared.activateFileViewerSelecting([bundleURL])
            }
        } catch {
            p.lastError = "Stage Bundle: \(error)"
        }
    }
}
