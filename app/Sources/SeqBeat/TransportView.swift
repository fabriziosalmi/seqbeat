import SwiftUI

struct TransportBar: View {
    @Environment(Project.self) private var project
    @Environment(Status.self) private var status
    @State private var bpmText = ""
    @State private var editingBpm = false
    @State private var bpmDrag: Double?
    @State private var tapTimes: [TimeInterval] = []
    @AppStorage("globalQuantTicks") private var quantTicks: Int = BAR
    @FocusState private var bpmFocused: Bool

    private static let quantChoices: [(ticks: Int, label: String)] = [
        (0, "None"),
        (PPQ, "1/4"),
        (PPQ * 2, "1/2"),
        (BAR, "1 Bar"),
        (BAR * 2, "2 Bars"),
        (BAR * 4, "4 Bars"),
    ]

    /// Output latency in milliseconds, flagged when compensation was cut short.
    private var latencyText: String {
        let ms = status.sampleRate > 0 ? Double(status.latencyFrames) * 1000 / Double(status.sampleRate) : 0
        return String(format: "%.1fms", ms) + (status.pdcClamped ? "!" : "")
    }

    private func commitBpm() {
        guard editingBpm else { return }
        let normalized = bpmText.trimmingCharacters(in: .whitespaces).replacingOccurrences(of: ",", with: ".")
        if let v = Double(normalized) {
            project.setBpm(v.rounded(toPlaces: 2))
        }
        editingBpm = false
        bpmFocused = false
    }

    private func cancelBpm() {
        editingBpm = false
        bpmFocused = false
    }

    private func handleTap() {
        let now = ProcessInfo.processInfo.systemUptime
        if let last = tapTimes.last, now - last > 2.0 {
            tapTimes.removeAll()
        }
        tapTimes.append(now)
        if tapTimes.count > 5 { tapTimes.removeFirst(tapTimes.count - 5) }
        guard tapTimes.count >= 2 else { return }
        let span = tapTimes.last! - tapTimes.first!
        let intervals = Double(tapTimes.count - 1)
        let avg = span / intervals
        guard avg > 0 else { return }
        let bpm = (60.0 / avg).rounded(toPlaces: 2)
        project.setBpm(bpm)
    }

    var body: some View {
        HStack(spacing: 6) {
            BrowserToggle()
            MixerToggle()

            HStack(spacing: 3) {
                Group {
                    if editingBpm {
                        TextField("", text: $bpmText)
                            .textFieldStyle(.plain)
                            .multilineTextAlignment(.center)
                            .font(.ui(.display, .semibold).monospacedDigit())
                            .focused($bpmFocused)
                            .onAppear { bpmFocused = true }
                            .onSubmit { commitBpm() }
                            .onExitCommand { cancelBpm() }
                            .onChange(of: bpmFocused) { _, focused in
                                if !focused && editingBpm { commitBpm() }
                            }
                    } else {
                        Text(String(format: "%.2f", project.bpm))
                            .font(.ui(.display, .semibold).monospacedDigit())
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                            .contentShape(Rectangle())
                            .onTapGesture(count: 2) {
                                bpmText = String(format: "%.2f", project.bpm)
                                editingBpm = true
                            }
                            .gesture(
                                DragGesture(minimumDistance: 1)
                                    .onChanged { g in
                                        if bpmDrag == nil { bpmDrag = project.bpm }
                                        let fine = NSEvent.modifierFlags.contains(.shift) ? 0.05 : 0.5
                                        project.setBpm((bpmDrag! - Double(g.translation.height) * fine).rounded(toPlaces: 2))
                                    }
                                    .onEnded { _ in bpmDrag = nil }
                            )
                    }
                }
                .frame(width: 66, height: 24)
                .background(RoundedRectangle(cornerRadius: Theme.radius).fill(Theme.well))
                .overlay(
                    RoundedRectangle(cornerRadius: Theme.radius)
                        .stroke(editingBpm ? Theme.accent : .clear, lineWidth: 1)
                )
                .help("Tempo: drag up or down (Shift for fine), or double-click to type")
                Button("TAP") { handleTap() }
                    .buttonStyle(FlatButtonStyle(compact: true))
                    .fixedSize()
                    .midiMappable(.tapTempo)
                    .help("Tap tempo (averages the last 4 taps; resets after 2 s)")
                    .onReceive(NotificationCenter.default.publisher(for: .seqbeatTapTempo)) { _ in
                        handleTap()
                    }
                NudgeButton(label: "-", amount: -0.03)
                    .midiMappable(.nudgeDown)
                    .help("Hold to nudge tempo down by 3% (CDJ-style, does not change set BPM)")
                NudgeButton(label: "+", amount: 0.03)
                    .midiMappable(.nudgeUp)
                    .help("Hold to nudge tempo up by 3% (CDJ-style, does not change set BPM)")
            }

            HStack(spacing: 3) {
                Button { Engine.shared.play() } label: {
                    Image(systemName: "play.fill").frame(width: 20, height: 20)
                }
                .buttonStyle(FlatButtonStyle(active: status.playing, tint: Theme.play, compact: true))
                .midiMappable(.play)
                .help("Play (Space)")
                Button { Engine.shared.stop() } label: {
                    Image(systemName: "stop.fill").frame(width: 20, height: 20)
                }
                .buttonStyle(FlatButtonStyle(compact: true))
                .midiMappable(.stop)
                .help("Stop. Press again to return to the start.")
            }

            Text(status.positionText)
                .font(.ui(.display, .semibold).monospacedDigit())
                .frame(width: 72, height: 22)
                .background(RoundedRectangle(cornerRadius: Theme.radius).fill(Theme.well))

            let detached = project.tracks.contains { !status.buses[$0.bus].followsArr }
            Button { Engine.shared.backToArrangement() } label: {
                Image(systemName: "arrow.uturn.backward").frame(width: 18, height: 18)
            }
            .buttonStyle(FlatButtonStyle(active: detached, compact: true))
            .disabled(!detached)
            .help("Back to Arrangement: return all tracks playing session clips to the arrangement")

            PopupField(
                title: Self.quantChoices.first { $0.ticks == project.quantTicks }?.label ?? "1 Bar",
                items: Self.quantChoices.map { ($0.label, $0.ticks == project.quantTicks) },
                width: 60, compact: true
            ) { idx in
                let t = Self.quantChoices[idx].ticks
                project.quantTicks = t
                quantTicks = t
                Engine.shared.setQuantization(ticks: t)
            }
            .help("Global launch quantization for clips and scenes")
            .onAppear {
                if project.quantTicks == BAR && quantTicks != BAR {
                    project.quantTicks = quantTicks
                }
                Engine.shared.setQuantization(ticks: project.quantTicks)
            }
            .onChange(of: project.quantTicks) { _, v in
                quantTicks = v
                Engine.shared.setQuantization(ticks: v)
            }

            Spacer(minLength: 4)

            Segmented(items: [(MainView.session, "Sess"), (MainView.arrangement, "Arr")],
                      selection: project.mainView) { project.mainView = $0 }
                .fixedSize()
                .help("Tab switches between Session and Arrangement")

            Button("A/B") { project.showPerfBar.toggle() }
                .buttonStyle(FlatButtonStyle(active: project.showPerfBar, tint: Theme.accent, compact: true))
                .help("Show or hide the Octatrack-style A/B Performance Crossfader bar")

            Button {
                project.stageLock.toggle()
            } label: {
                Image(systemName: project.stageLock ? "lock.fill" : "lock.open")
                    .font(.system(size: 10, weight: .bold))
            }
            .buttonStyle(FlatButtonStyle(active: project.stageLock, tint: Theme.accent, compact: true))
            .help(project.stageLock ? "Stage Lock ON (Cmd-L): destructive actions guarded" : "Enable Stage Lock (Cmd-L)")

            Button("STAGE") { project.showStageOverlay.toggle() }
                .buttonStyle(FlatButtonStyle(active: project.showStageOverlay, tint: Theme.play, compact: true))
                .help("Open anti-panic Stage Performance Overlay (Cmd-Shift-P)")

            let midi = MidiMapper.shared
            Button("MIDI") { midi.toggleMapMode() }
                .buttonStyle(FlatButtonStyle(active: midi.mapMode, tint: Theme.solo, compact: true))
                .help(midi.mapMode
                      ? "MIDI Map Mode on: click any highlighted control, then move a knob or press a pad on your controller. (\(midi.inputCount) input(s))"
                      : "Enter MIDI Map Mode (\(midi.inputCount) MIDI input(s) connected)")

            VStack(alignment: .trailing, spacing: 1) {
                HStack(spacing: 6) {
                    Text(latencyText)
                        .foregroundStyle(status.pdcClamped ? Color.red : Theme.dim)
                        .help(status.pdcClamped
                              ? "A device reports more latency than delay compensation can cover (16384 frames): some tracks play late."
                              : "Output latency: PDC, master chain and limiter lookahead.")
                    Text(String(format: "%.0f%% (pk %.0f%%)", status.cpu * 100, status.cpuPeak * 100))
                        .foregroundStyle(status.cpuPeak > 0.7 ? Color.red : Theme.text)
                }
                let hasAlert = status.overruns > 0 || status.streamMisses > 0 || status.diskFailures > 0
                let hasDeviceAlert = status.pendingSampleRate != nil || status.outputDeviceChanged
                let rateLabel: String = {
                    if let next = status.pendingSampleRate {
                        return "\(status.sampleRate / 1000)k->\(next / 1000)k"
                    }
                    return "\(status.sampleRate / 1000)k/\(status.frames)"
                }()
                Text(rateLabel
                    + (status.outputDeviceChanged ? " DEV" : "")
                    + (status.overruns > 0 ? " OV:\(status.overruns)" : "")
                    + (status.streamMisses > 0 ? " LATE" : "")
                    + (status.diskFailures > 0 ? " ERR:\(status.diskFailures)" : ""))
                    .foregroundStyle(hasAlert ? Color.red : (hasDeviceAlert ? Color.orange : Theme.dim))
                    .contentShape(Rectangle())
                    .onTapGesture {
                        if hasDeviceAlert {
                            project.reloadForAudioDeviceChange()
                        } else if hasAlert {
                            status.resetHealthAlerts()
                        }
                    }
                    .help(hasDeviceAlert
                          ? "Output device or sample rate changed. Click to reopen the audio device and reload the current project."
                          : (hasAlert
                             ? "Click to clear overruns, disk late and read failure alerts."
                             : "Sample rate and buffer size."))
            }
            .font(.system(size: 10).monospacedDigit())
            .fixedSize()
            .help("Audio callback load against buffer period. Overruns = dropouts. LATE = disk reader missed deadline.")
        }
        .padding(.horizontal, 8)
        .frame(height: 36)
        .background(Theme.panel)
    }
}

extension Double {
    func rounded(toPlaces p: Int) -> Double {
        let m = pow(10, Double(p))
        return (self * m).rounded() / m
    }
}

/// Momentary CDJ-style tempo nudge button: active only while held down.
private struct NudgeButton: View {
    let label: String
    let amount: Float
    @State private var held = false

    var body: some View {
        Text(label)
            .font(.ui(.small, .bold))
            .frame(width: 18, height: 18)
            .foregroundStyle(held ? Color.black : Theme.text)
            .background(RoundedRectangle(cornerRadius: Theme.radius).fill(held ? Theme.accent : Theme.slot))
            .contentShape(Rectangle())
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { _ in
                        if !held {
                            held = true
                            Engine.shared.setNudge(amount)
                        }
                    }
                    .onEnded { _ in
                        held = false
                        Engine.shared.setNudge(0)
                    }
            )
    }
}

/// Shows and hides the Session view's mixer (View > Mixer, Cmd+Option+M).
struct MixerToggle: View {
    @AppStorage(SessionPrefs.mixer) private var shown = true

    var body: some View {
        Button { shown.toggle() } label: { Image(systemName: "slider.vertical.3").font(.ui(.title)) }
            .buttonStyle(IconButtonStyle(active: shown))
            .help(shown ? "Hide the mixer (Cmd+Option+M)" : "Show the mixer (Cmd+Option+M)")
    }
}

/// Shows and hides the browser (View > Browser, Cmd+Option+B).
private struct BrowserToggle: View {
    @AppStorage(BrowserPrefs.shown) private var shown = true

    var body: some View {
        Button { shown.toggle() } label: { Image(systemName: "sidebar.left").font(.ui(.title)) }
            .buttonStyle(IconButtonStyle(active: shown))
            .help(shown ? "Hide the browser (Cmd+Option+B)" : "Show the browser (Cmd+Option+B)")
    }
}
