import Foundation
import SwiftUI

/// High-contrast, anti-panic Performance Overlay for live sets (Cmd-Shift-P).
/// Shows huge position/countdown, set timer, health meters, chapter jumps across
/// large scene lists, and the A/B crossfader.
struct StageOverlayView: View {
    @Environment(Project.self) private var project
    @Environment(Status.self) private var status
    @State private var setStart: Date? = Date()
    @State private var selectedChapter = 0

    private var chapters: [(title: String, scenes: [(index: Int, name: String)])] {
        let all = (0..<project.sceneCount).map { (index: $0, name: project.sceneName($0)) }
        guard all.count > 16 else {
            return [("All Scenes", all)]
        }
        // Group scenes by prefix before "-" / ":" / "|", or fall back to blocks of 16.
        var grouped: [(String, [(index: Int, name: String)])] = []
        var indexByKey: [String: Int] = [:]
        var hasMeaningfulPrefix = false
        for item in all {
            let trimmed = item.name.trimmingCharacters(in: .whitespaces)
            let parts = trimmed.split(maxSplits: 1, whereSeparator: { $0 == "-" || $0 == ":" || $0 == "|" })
            let key: String
            if parts.count == 2 {
                key = parts[0].trimmingCharacters(in: .whitespaces)
                hasMeaningfulPrefix = true
            } else {
                key = "Block \(item.index / 16 + 1)"
            }
            if let i = indexByKey[key] {
                grouped[i].1.append(item)
            } else {
                indexByKey[key] = grouped.count
                grouped.append((key, [item]))
            }
        }
        if hasMeaningfulPrefix && grouped.count <= 40 {
            return grouped.map { (title: $0.0, scenes: $0.1) }
        }
        var blocks: [(title: String, scenes: [(index: Int, name: String)])] = []
        for start in stride(from: 0, to: all.count, by: 16) {
            let end = min(start + 16, all.count)
            blocks.append((title: "\(start + 1)–\(end)", scenes: Array(all[start..<end])))
        }
        return blocks
    }

    private func setElapsed(_ now: Date) -> String {
        guard let setStart else { return "00:00" }
        let s = max(0, Int(now.timeIntervalSince(setStart)))
        return String(format: "%02d:%02d", s / 60, s % 60)
    }

    var body: some View {
        let chs = chapters
        let safeChapter = min(max(selectedChapter, 0), max(chs.count - 1, 0))
        VStack(spacing: 16) {
            // Top bar: title, lock indicator, close button
            HStack {
                Text("STAGE MODE")
                    .font(.system(size: 13, weight: .heavy))
                    .foregroundStyle(Theme.accent)
                if project.stageLock {
                    Label("LOCKED", systemImage: "lock.fill")
                        .font(.system(size: 11, weight: .bold))
                        .foregroundStyle(.black)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(RoundedRectangle(cornerRadius: 3).fill(Theme.accent))
                }
                Spacer()
                Button("PANIC") { Engine.shared.panic() }
                    .buttonStyle(FlatButtonStyle(active: false, tint: Theme.danger, compact: true))
                    .help("Send All Notes Off and clear queued clip triggers")
                Button {
                    project.stageLock.toggle()
                } label: {
                    Label(project.stageLock ? "Unlock (⌘L)" : "Lock (⌘L)", systemImage: project.stageLock ? "lock.open" : "lock")
                }
                .buttonStyle(FlatButtonStyle(active: project.stageLock, tint: Theme.accent, compact: true))
                Button("Exit Stage (⇧⌘P)") { project.showStageOverlay = false }
                    .buttonStyle(FlatButtonStyle(compact: true))
            }

            // Big live telemetry strip
            TimelineView(.periodic(from: .now, by: 0.2)) { ctx in
                HStack(spacing: 16) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("TEMPO")
                            .font(.system(size: 10, weight: .bold)).foregroundStyle(Theme.dim)
                        Text(String(format: "%.2f", project.bpm))
                            .font(.system(size: 42, weight: .heavy).monospacedDigit())
                            .lineLimit(1).minimumScaleFactor(0.5)
                            .foregroundStyle(Theme.text)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(12)
                    .background(RoundedRectangle(cornerRadius: 6).fill(Theme.panel))

                    VStack(alignment: .leading, spacing: 2) {
                        Text("POSITION")
                            .font(.system(size: 10, weight: .bold)).foregroundStyle(Theme.dim)
                        Text(status.positionText)
                            .font(.system(size: 42, weight: .heavy).monospacedDigit())
                            .lineLimit(1).minimumScaleFactor(0.5)
                            .foregroundStyle(status.playing ? Theme.play : Theme.text)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(12)
                    .background(RoundedRectangle(cornerRadius: 6).fill(Theme.panel))

                    VStack(alignment: .leading, spacing: 2) {
                        Text("SET TIMER")
                            .font(.system(size: 10, weight: .bold)).foregroundStyle(Theme.dim)
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Text(setElapsed(ctx.date))
                                .font(.system(size: 42, weight: .heavy).monospacedDigit())
                                .lineLimit(1).minimumScaleFactor(0.5)
                                .foregroundStyle(Theme.text)
                            Button("Reset") { setStart = Date() }
                                .buttonStyle(FlatButtonStyle(compact: true))
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(12)
                    .background(RoundedRectangle(cornerRadius: 6).fill(Theme.panel))

                    VStack(alignment: .leading, spacing: 4) {
                        Text("HEALTH")
                            .font(.system(size: 10, weight: .bold)).foregroundStyle(Theme.dim)
                        Text(String(format: "CPU %.0f%%  peak %.0f%%", status.cpu * 100, status.cpuPeak * 100))
                            .font(.system(size: 14, weight: .semibold).monospacedDigit())
                            .foregroundStyle(status.cpuPeak > 0.7 ? Theme.danger : Theme.text)
                        Text(String(format: "GR %.1f dB  lat %.1f ms", status.limiterGR,
                                    status.sampleRate > 0 ? Double(status.latencyFrames) * 1000 / Double(status.sampleRate) : 0))
                            .font(.system(size: 14, weight: .semibold).monospacedDigit())
                            .foregroundStyle(status.limiterGR >= 1 ? Theme.accent : Theme.dim)
                        let alerts = status.overruns > 0 || status.streamMisses > 0 || status.diskFailures > 0
                        Text(alerts ? "OVER: \(status.overruns)  LATE: \(status.streamMisses)  ERR: \(status.diskFailures)" : "AUDIO OK")
                            .font(.system(size: 12, weight: .bold).monospacedDigit())
                            .foregroundStyle(alerts ? Theme.danger : Theme.play)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(12)
                    .background(RoundedRectangle(cornerRadius: 6).fill(Theme.panel))
                }
            }

            // A/B Performance crossfader bar
            PerformanceBar()
                .clipShape(RoundedRectangle(cornerRadius: 6))

            // Chapters & scene launcher grid
            HStack(alignment: .top, spacing: 12) {
                VStack(alignment: .leading, spacing: 4) {
                    Text("CHAPTERS")
                        .font(.system(size: 10, weight: .bold)).foregroundStyle(Theme.dim)
                    ScrollView {
                        VStack(spacing: 3) {
                            ForEach(Array(chs.enumerated()), id: \.offset) { idx, ch in
                                Button {
                                    selectedChapter = idx
                                } label: {
                                    HStack {
                                        Text(ch.title).font(.ui(.body, .semibold)).lineLimit(1)
                                        Spacer()
                                        Text("\(ch.scenes.count)").font(.ui(.small).monospacedDigit())
                                            .foregroundStyle(idx == safeChapter ? Color.black.opacity(0.7) : Theme.dim)
                                    }
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 6)
                                    .foregroundStyle(idx == safeChapter ? Color.black : Theme.text)
                                    .background(RoundedRectangle(cornerRadius: 4).fill(idx == safeChapter ? Theme.accent : Theme.slot))
                                }
                                .buttonStyle(.plain)
                            }
                        }
                    }
                }
                .frame(width: 210)

                VStack(alignment: .leading, spacing: 4) {
                    Text("SCENES")
                        .font(.system(size: 10, weight: .bold)).foregroundStyle(Theme.dim)
                    ScrollView {
                        LazyVGrid(columns: [GridItem(.adaptive(minimum: 180), spacing: 6)], spacing: 6) {
                            if !chs.isEmpty {
                                ForEach(chs[safeChapter].scenes, id: \.index) { item in
                                    Button {
                                        if let bpm = MasterColumn.parseSceneBpm(item.name) { project.setBpm(bpm) }
                                        Engine.shared.launchScene(item.index)
                                    } label: {
                                        HStack(spacing: 8) {
                                            Text("\(item.index + 1)")
                                                .font(.ui(.body, .bold).monospacedDigit())
                                                .foregroundStyle(Theme.accent)
                                            Text(item.name)
                                                .font(.ui(.body, .semibold))
                                                .foregroundStyle(Theme.text)
                                                .lineLimit(1)
                                            Spacer()
                                            Image(systemName: "play.fill").font(.ui(.small)).foregroundStyle(Theme.play)
                                        }
                                        .padding(.horizontal, 10)
                                        .padding(.vertical, 10)
                                        .background(RoundedRectangle(cornerRadius: 5).fill(Theme.panel))
                                        .overlay(RoundedRectangle(cornerRadius: 5).stroke(Theme.line, lineWidth: 1))
                                    }
                                    .buttonStyle(.plain)
                                }
                            }
                        }
                    }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .padding(20)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Theme.stageBg)
    }
}
