import SwiftUI

enum StripDensity: String, CaseIterable, Identifiable {
    case compact = "compact"
    case normal = "normal"
    case wide = "wide"

    var id: String { rawValue }
    var title: String {
        switch self {
        case .compact: return "Compact"
        case .normal: return "Normal"
        case .wide: return "Wide"
        }
    }
    var width: CGFloat {
        switch self {
        case .compact: return 84
        case .normal: return 112
        case .wide: return 136
        }
    }
}

private let headerH: CGFloat = 24
private let stopH: CGFloat = 22
private let maxSendsH: CGFloat = 110

private func computeMixerBaseHeight(showIO: Bool, showPan: Bool, showMeters: Bool) -> CGFloat {
    let topH: CGFloat = showIO ? 20 : 0
    let panH: CGFloat = showPan ? 46 : 0
    let bodyH: CGFloat = showMeters ? 84 : 74
    let readoutH: CGFloat = 14
    let bottomH: CGFloat = 26
    return topH + panH + bodyH + readoutH + bottomH + 10
}

/// Session grid. The stop buttons and the mixer are pinned under the slots and always
/// visible; slot rows shrink (down to 18 points) to fit the scenes before they scroll.
/// Rows are built lazily, so hundreds of scenes cost only what is on screen, and the
/// scene launchers scroll together with the slots.
struct SessionView: View {
    @Environment(Project.self) private var project
    @AppStorage(SessionPrefs.mixer) private var showMixer = true
    @AppStorage(SessionPrefs.sends) private var showSends = true
    @AppStorage(SessionPrefs.io) private var showIO = true
    @AppStorage(SessionPrefs.pan) private var showPan = true
    @AppStorage(SessionPrefs.meters) private var showMeters = true
    @AppStorage(SessionPrefs.returns) private var showReturns = true
    @AppStorage(SessionPrefs.density) private var densityRaw = StripDensity.normal.rawValue

    var body: some View {
        let colW = (StripDensity(rawValue: densityRaw) ?? .normal).width
        GeometryReader { g in
            let rawSendsH = showSends ? sendsHeight(project.returns.count) : 0
            let sendsH = min(rawSendsH, maxSendsH)
            let mixerH = computeMixerBaseHeight(showIO: showIO, showPan: showPan, showMeters: showMeters)
            // The mixer row and its spacing go away with the mixer.
            let mixer = showMixer ? mixerH + (sendsH > 0 ? sendsH + 3 : 0) + 1 : 0
            let slotsH = max(0, g.size.height - headerH - stopH - mixer - 2)
            let rowH = min(28, max(18, slotsH / CGFloat(max(project.sceneCount, 1)) - 1))
            let showRetCol = showReturns && (!project.returns.isEmpty || showMixer)
            let maxReturnsW = min(max(colW, g.size.width * 0.34), CGFloat(max(project.returns.count, 1)) * (colW + 1) + 30)
            let reservedW = colW + (showRetCol ? maxReturnsW + 6 : 0) + 12
            // Top-aligned, so the scene launchers stay level with the slot rows whatever the
            // two sides' heights.
            HStack(alignment: .top, spacing: 0) {
                ScrollView(.horizontal) {
                    VStack(alignment: .leading, spacing: 1) {
                        HStack(spacing: 1) {
                            ForEach(project.tracks) { t in TrackHeader(track: t, colW: colW) }
                            AddTrackButtons(returnButton: false)
                        }
                        ScrollView(.vertical) {
                            LazyVStack(alignment: .leading, spacing: 1) {
                                ForEach(0..<project.sceneCount, id: \.self) { s in
                                    HStack(spacing: 1) {
                                        ForEach(project.tracks) { t in ClipSlot(track: t, scene: s, slotH: rowH).frame(width: colW) }
                                    }
                                }
                            }
                            .background(ScrollSync(group: "scenes"))
                        }
                        .frame(height: slotsH)
                        HStack(spacing: 1) {
                            ForEach(project.tracks) { t in StopButton(track: t, colW: colW) }
                        }
                        if showMixer {
                            HStack(spacing: 1) {
                                ForEach(project.tracks) { t in
                                    MixerStrip(track: t, colW: colW, mixerH: mixerH, sendsH: sendsH,
                                               showIO: showIO, showPan: showPan, showMeters: showMeters)
                                }
                            }
                        }
                    }
                    .frame(minWidth: max(0, g.size.width - reservedW), alignment: .topLeading)
                }
                if showRetCol {
                    Divider()
                    ScrollView(.horizontal) {
                        VStack(alignment: .leading, spacing: 1) {
                            HStack(spacing: 1) {
                                ForEach(project.returns) { r in ReturnHeader(track: r, colW: colW) }
                                Button { project.addReturn() } label: { Image(systemName: "plus") }
                                    .buttonStyle(FlatButtonStyle(compact: true))
                                    .frame(width: 24, height: headerH)
                                    .help("New return track (Cmd+Option+Shift+T). Every track gets a send knob for it.")
                            }
                            Color.clear.frame(height: slotsH)
                            Color.clear.frame(height: stopH)
                            if showMixer {
                                HStack(spacing: 1) {
                                    ForEach(project.returns) { r in
                                        ReturnStrip(track: r, colW: colW, mixerH: mixerH, sendsH: sendsH,
                                                    showIO: showIO, showPan: showPan, showMeters: showMeters)
                                    }
                                }
                            }
                        }
                        .padding(.horizontal, 2)
                    }
                    .frame(maxWidth: maxReturnsW)
                }
                Divider()
                MasterColumn(colW: colW, rowH: rowH, slotsH: slotsH, mixerH: mixerH, sendsH: sendsH,
                             showMixer: showMixer, showIO: showIO, showPan: showPan, showMeters: showMeters)
                    .frame(width: colW, height: g.size.height, alignment: .top)
            }
        }
        .background(Theme.bg)
    }
}

/// View preferences of the Session view, kept in the app's settings (not in the project).
enum SessionPrefs {
    static let mixer = "sessionShowMixer"
    static let sends = "sessionShowSends"
    static let io = "sessionShowIO"
    static let pan = "sessionShowPan"
    static let meters = "sessionShowMeters"
    static let returns = "sessionShowReturns"
    static let density = "sessionStripDensity"
}

/// Height of the send knobs in a mixer strip: two knobs per row.
private func sendsHeight(_ returns: Int) -> CGFloat { CGFloat((returns + 1) / 2) * 52 }

/// Send knob position (0...1) and level: -60...0 dB, and off at the bottom.
private func sendGain(_ pos: Double) -> Float { pos <= 0.001 ? 0 : powf(10, Float(-60 + 60 * pos) / 20) }
private func sendPos(_ gain: Float) -> Double { gain <= 0 ? 0 : min(max(Double(gainToDb(gain) + 60) / 60, 0), 1) }

struct AddTrackButtons: View {
    @Environment(Project.self) private var project
    /// The arrangement has no return lanes, and no room for a third button.
    var returnButton = true

    var body: some View {
        HStack(spacing: 4) {
            Button { project.addTrack() } label: { Label("MIDI", systemImage: "plus") }
                .help("New MIDI track with a Drum Synth (Cmd+Shift+T). Double-click a plugin in the browser to replace it.")
            Button { project.addTrack(kind: .audio) } label: { Label("Audio", systemImage: "plus") }
                .help("New audio track (Cmd+Option+T). Drop audio files on its slots.")
            if returnButton {
                Button { project.addReturn() } label: { Label("Return", systemImage: "plus") }
                    .help("New return track (Cmd+Option+Shift+T). Every track gets a send knob for it.")
            }
        }
        .buttonStyle(FlatButtonStyle(compact: true))
        .padding(.horizontal, 4)
        .frame(height: headerH)
    }
}

private struct InlineRenameField: View {
    let original: String
    let onCommit: (String) -> Void
    let onCancel: () -> Void
    @State private var draft = ""
    @State private var finished = false
    @FocusState private var focused: Bool

    private func commit() {
        guard !finished else { return }
        finished = true
        let trimmed = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty && trimmed != original {
            onCommit(trimmed)
        } else {
            onCancel()
        }
    }

    private func cancel() {
        guard !finished else { return }
        finished = true
        onCancel()
    }

    var body: some View {
        TextField("", text: $draft)
            .textFieldStyle(.plain)
            .font(.ui(.body, .semibold))
            .background(Color.white.opacity(0.35))
            .focused($focused)
            .onAppear {
                draft = original
                focused = true
            }
            .onSubmit { commit() }
            .onExitCommand { cancel() }
            .onChange(of: focused) { _, isFocused in
                if !isFocused { commit() }
            }
    }
}

private struct TrackHeader: View {
    @Environment(Project.self) private var project
    let track: TrackModel
    let colW: CGFloat
    @State private var renaming = false

    var body: some View {
        let selected = project.selectedTrackID == track.id
        HStack(spacing: 4) {
            Image(systemName: track.isAudio ? "waveform" : "pianokeys").font(.ui(.micro))
            if renaming {
                InlineRenameField(
                    original: track.name,
                    onCommit: { project.renameTrack(track, $0); renaming = false },
                    onCancel: { renaming = false }
                )
            } else {
                Text(track.name).font(.ui(.body, .semibold)).lineLimit(1)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 6)
        .frame(width: colW, height: headerH)
        .background(track.color.opacity(selected ? 1 : 0.7))
        .overlay(alignment: .bottom) { if selected { Rectangle().fill(Color.black.opacity(0.55)).frame(height: 2) } }
        .foregroundStyle(Color.black)
        .hoverHighlight(Color.white.opacity(selected ? 0 : 0.12))
        .contentShape(Rectangle())
        .onTapGesture(count: 2) { renaming = true }
        .onTapGesture { project.selectedTrackID = track.id; project.detail = .devices }
        .deviceDrop(track)
        .contextMenu {
            Button("Rename") { renaming = true }
            if !project.stageLock {
                Button("Delete Track", role: .destructive) { project.deleteTrack(track) }
            }
        }
    }
}

/// Header of a return track: its letter and name. Selecting it shows its effects.
private struct ReturnHeader: View {
    @Environment(Project.self) private var project
    let track: TrackModel
    let colW: CGFloat
    @State private var renaming = false

    var body: some View {
        let selected = project.selectedTrackID == track.id
        HStack(spacing: 4) {
            Image(systemName: "arrow.uturn.backward").font(.ui(.micro))
            if renaming {
                InlineRenameField(
                    original: track.name,
                    onCommit: { project.renameTrack(track, $0); renaming = false },
                    onCancel: { renaming = false }
                )
            } else {
                Text(track.name).font(.ui(.body, .semibold)).lineLimit(1)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 6)
        .frame(width: colW, height: headerH)
        .background(track.color.opacity(selected ? 1 : 0.7))
        .overlay(alignment: .bottom) { if selected { Rectangle().fill(Color.black.opacity(0.55)).frame(height: 2) } }
        .foregroundStyle(Color.black)
        .hoverHighlight(Color.white.opacity(selected ? 0 : 0.12))
        .contentShape(Rectangle())
        .onTapGesture(count: 2) { renaming = true }
        .onTapGesture { project.selectedTrackID = track.id; project.detail = .devices }
        .deviceDrop(track)
        .contextMenu {
            Button("Rename") { renaming = true }
            if !project.stageLock {
                Button("Delete Return Track", role: .destructive) { project.deleteReturn(track) }
            }
        }
        .help("Return track \(project.returnLetter(track)): effects fed by the tracks' send \(project.returnLetter(track)) knobs")
    }
}

private struct StopButton: View {
    @Environment(Status.self) private var status
    let track: TrackModel
    let colW: CGFloat

    @Environment(Project.self) private var project

    var body: some View {
        let active = status.buses[track.bus].playingSlot >= 0
        Button {
            Engine.shared.stopTrack(track.bus)
        } label: {
            Image(systemName: "stop.fill").font(.ui(.micro))
                .foregroundStyle(active ? Theme.text : Theme.dim)
                .frame(width: colW, height: stopH)
                .background(project.selectedTrackID == track.id ? Theme.slotSelected : Theme.slot)
                .hoverHighlight()
        }
        .buttonStyle(.plain)
        .help("Stop this track's clip at the next bar")
    }
}

private struct ClipSlot: View {
    @Environment(Project.self) private var project
    @Environment(Status.self) private var status
    let track: TrackModel
    let scene: Int
    let slotH: CGFloat
    @State private var dropTarget = false

    var body: some View {
        let bus = status.buses[track.bus]
        let playing = bus.playingSlot == scene
        let queued = bus.queuedSlot == scene
        let selected = project.isSelected(track, scene)
        let column = project.selectedTrackID == track.id
        ZStack {
            if let clip = track.clips[scene] {
                HStack(spacing: 4) {
                    Button { Engine.shared.launch(track.bus, scene) } label: {
                        Image(systemName: "play.fill").font(.ui(.micro))
                            .foregroundStyle(playing ? Theme.play : Color.black.opacity(0.75))
                            .frame(width: 18, height: slotH)
                    }
                    .buttonStyle(.plain)
                    if clip.isAudio {
                        Image(systemName: clip.sample == nil ? "exclamationmark.triangle" : "waveform")
                            .font(.ui(.micro)).foregroundStyle(.black.opacity(0.7))
                    }
                    Text(clip.name).font(.ui(.small, .medium)).lineLimit(1).foregroundStyle(.black)
                    Spacer(minLength: 0)
                    if clip.followAction != 0 {
                        Image(systemName: clip.followAction == 4 ? "stop.fill" : "arrow.turn.down.right")
                            .font(.system(size: 7, weight: .bold))
                            .foregroundStyle(.black.opacity(0.65))
                            .padding(.trailing, 4)
                    }
                }
                .background(clip.color.opacity(playing ? 1 : 0.7))
                .overlay(alignment: .bottomLeading) {
                    if playing, bus.clipTick >= 0 {
                        GeometryReader { g in
                            Rectangle().fill(Color.black.opacity(0.45))
                                .frame(width: g.size.width * CGFloat(bus.clipTick + STEP) / CGFloat(clip.lenTicks), height: 2)
                                .frame(maxHeight: .infinity, alignment: .bottom)
                        }
                    }
                }
                .modifier(Blink(on: queued))
                .hoverHighlight(Color.white.opacity(0.14))
                .contentShape(Rectangle())
                .onTapGesture { project.selectSlot(track, scene) }
                .contextMenu {
                    Button("Launch") { Engine.shared.launch(track.bus, scene) }
                    Menu("Follow Action") {
                        ForEach([(UInt32(0), "None"), (1, "Next"), (2, "Previous"), (3, "First"), (4, "Stop"), (5, "Any"), (6, "Again")], id: \.0) { code, label in
                            Button {
                                project.setFollowAction(track, scene: scene, action: code)
                            } label: {
                                if clip.followAction == code {
                                    Label(label, systemImage: "checkmark")
                                } else {
                                    Text(label)
                                }
                            }
                        }
                    }
                    Button("Copy to Arrangement") { project.copyToArrangement(track, scene: scene, at: status.songTicks) }
                    if !project.stageLock {
                        Button("Duplicate") { project.duplicateClip(track, scene: scene) }
                        Button("Delete", role: .destructive) { project.deleteClip(track, scene: scene) }
                    }
                }
            } else {
                Rectangle().fill(column ? Theme.slotSelected : Theme.slot)
                    .overlay(RoundedRectangle(cornerRadius: 1).fill(Theme.dim.opacity(0.3)).frame(width: 5, height: 5))
                    .hoverHighlight()
                    .contentShape(Rectangle())
                    .onTapGesture(count: 2) {
                        if track.isAudio {
                            if let url = chooseAudioFile() { project.loadSample(url, into: track, scene: scene) }
                        } else {
                            project.createClip(track, scene: scene)
                        }
                    }
                    .onTapGesture { project.selectSlot(track, scene) }
                    .help(track.isAudio ? "Double-click to load a sample, or drop an audio file here" : "Double-click to create a clip")
            }
        }
        .frame(height: slotH)
        .overlay(Rectangle().stroke(selected || dropTarget ? Color.white : Color.clear, lineWidth: 1))
        .dropDestination(for: URL.self) { urls, _ in
            guard let url = urls.first(where: SampleLoader.isAudio) else { return false }
            project.loadSample(url, into: track, scene: scene)
            return true
        } isTargeted: { dropTarget = $0 && track.isAudio }
    }
}

/// Asks for one audio file.
@MainActor
func chooseAudioFile() -> URL? {
    let p = NSOpenPanel()
    p.allowedContentTypes = [.audio]
    p.allowsMultipleSelection = false
    p.message = "Choose an audio file"
    return p.runModal() == .OK ? p.url : nil
}

private struct Blink: ViewModifier {
    var on: Bool
    func body(content: Content) -> some View {
        if on {
            TimelineView(.periodic(from: .now, by: 0.2)) { ctx in
                content.opacity(Int(ctx.date.timeIntervalSinceReferenceDate * 5) % 2 == 0 ? 1 : 0.45)
            }
        } else {
            content
        }
    }
}

/// One channel strip layout shared by tracks and master, so their controls line up.
private struct Strip<Top: View, Bottom: View>: View {
    let busID: Int
    let bus: BusStatus
    let pan: Float
    let volume: Float
    let onPan: (Float) -> Void
    let onVolume: (Float) -> Void
    var colW: CGFloat = 112
    var mixerH: CGFloat = 204
    var showIO = true
    var showPan = true
    var showMeters = true
    var accentColor: Color = .clear
    var selected = false
    var sendsH: CGFloat = 0
    var sends: AnyView = AnyView(Color.clear)
    /// The master's limiter gain reduction in dB, shown as a third bar.
    var gainReduction: Float?
    @ViewBuilder let top: Top
    @ViewBuilder let bottom: Bottom

    var body: some View {
        VStack(spacing: 2) {
            if showIO {
                top.frame(height: 18)
            }
            if sendsH > 0 {
                ScrollView(.vertical) {
                    sends
                }
                .frame(height: sendsH, alignment: .top)
                Rectangle().fill(Theme.line.opacity(0.45)).frame(height: 1).padding(.horizontal, 6)
            }
            if showPan {
                Knob(value: Double(pan + 1) / 2, defaultValue: 0.5, label: "Pan",
                     text: pan == 0 ? "C" : String(format: "%@%.0f", pan < 0 ? "L" : "R", abs(pan) * 50),
                     size: 22, color: Theme.solo, bipolar: true) { v in
                    onPan(Float(v * 2 - 1))
                }
                .frame(height: 44)
                .midiMappable(.pan(bus: busID))
            }
            HStack(spacing: 6) {
                Fader(gain: volume, onChange: onVolume)
                    .midiMappable(.volume(bus: busID))
                if showMeters {
                    VStack(spacing: 2) {
                        let peak = max(bus.peakL, bus.peakR)
                        Text(peak <= 0.001 ? "-inf" : String(format: "%.1f", gainToDb(peak)))
                            .font(.system(size: 7.5, weight: .semibold).monospacedDigit())
                            .foregroundStyle(bus.clipped ? Theme.danger : (peak > 0.5 ? Theme.text : Theme.dim))
                            .frame(height: 9)
                            .contentShape(Rectangle())
                            .onTapGesture {
                                bus.clipped = false
                                bus.peakL = 0
                                bus.peakR = 0
                            }
                            .help("Peak hold in dBFS (click to reset)")
                        ClipLED(bus: bus)
                        HStack(spacing: 4) {
                            MeterBar(level: bus.meterL, peak: bus.peakL)
                            MeterBar(level: bus.meterR, peak: bus.peakR)
                        }
                    }
                    .fixedSize(horizontal: true, vertical: false)
                    if let gr = gainReduction {
                        VStack(alignment: .leading, spacing: 0) {
                            Text("0").frame(maxHeight: .infinity, alignment: .top)
                            Text("-3").frame(maxHeight: .infinity, alignment: .center)
                            Text("-6").frame(maxHeight: .infinity, alignment: .center)
                            Text("-12").frame(maxHeight: .infinity, alignment: .bottom)
                        }
                        .font(.system(size: 7).monospacedDigit())
                        .foregroundStyle(Theme.dim.opacity(0.8))
                        .padding(.top, 7)
                        GainReductionBar(db: gr).padding(.top, 7)
                    }
                }
            }
            .frame(height: showMeters ? 82 : 72)
            Text(volume <= 0.001 ? "-inf" : String(format: "%.1f dB", gainToDb(volume)))
                .font(.ui(.micro).monospacedDigit()).foregroundStyle(Theme.dim)
                .frame(height: 12)
            bottom.frame(height: 20).padding(.bottom, 4)
        }
        .padding(.top, 4)
        .frame(width: colW, height: mixerH + sendsH, alignment: .top)
        .background(selected ? Theme.panelSelected : Theme.panel)
        .overlay(alignment: .bottom) {
            Rectangle().fill(accentColor).frame(height: 3)
        }
    }
}

private struct MixerStrip: View {
    @Environment(Project.self) private var project
    @Environment(Status.self) private var status
    let track: TrackModel
    let colW: CGFloat
    let mixerH: CGFloat
    let sendsH: CGFloat
    let showIO: Bool
    let showPan: Bool
    let showMeters: Bool

    var body: some View {
        Strip(busID: track.bus, bus: status.buses[track.bus], pan: track.pan, volume: track.volume,
              onPan: { project.setPan(track, $0) }, onVolume: { project.setVolume(track, $0) },
              colW: colW, mixerH: mixerH, showIO: showIO, showPan: showPan, showMeters: showMeters,
              accentColor: track.color,
              selected: project.selectedTrackID == track.id,
              sendsH: sendsH, sends: AnyView(Sends(track: track))) {
            if track.isAudio {
                Text("Audio clips").font(.ui(.small)).foregroundStyle(Theme.dim)
            } else {
                PopupField(title: "MIDI ch \(track.midiChannel + 1)",
                           items: (0..<16).map { ("Channel \($0 + 1)", $0 == track.midiChannel) },
                           width: max(56, colW - 20), compact: true) { project.setMidiChannel(track, $0) }
                    .help("MIDI channel this track's clips play on")
            }
        } bottom: {
            HStack(spacing: 4) {
                SmallButton(label: "\(track.bus + 1)", on: !track.mute, onColor: Theme.accent) { project.toggleMute(track) }
                    .help("Track activator (mute)")
                    .midiMappable(.mute(bus: track.bus))
                SmallButton(label: "S", on: track.solo, onColor: Theme.solo) { project.toggleSolo(track) }
                    .midiMappable(.solo(bus: track.bus))
            }
        }
        .contentShape(Rectangle())
        .onTapGesture { project.selectedTrackID = track.id }
    }
}

/// Send knobs of a track, one per return track, labelled by the return's letter.
private struct Sends: View {
    @Environment(Project.self) private var project
    let track: TrackModel

    var body: some View {
        let targets = track.isReturn ? project.returns.filter { $0.bus > track.bus } : project.returns
        LazyVGrid(columns: [GridItem(.fixed(50), spacing: 2), GridItem(.fixed(50), spacing: 2)], spacing: 2) {
            ForEach(targets) { r in
                let g = track.sends[r.bus] ?? 0
                Knob(value: sendPos(g), defaultValue: 0, label: project.returnLetter(r),
                     text: g <= 0 ? "-inf" : String(format: "%.0f dB", gainToDb(g)), size: 20, color: Theme.accent) { v in
                    project.setSend(track, r, sendGain(v))
                }
                .midiMappable(.send(trackBus: track.bus, returnBus: r.bus))
            }
        }
    }
}

private struct ReturnStrip: View {
    @Environment(Project.self) private var project
    @Environment(Status.self) private var status
    let track: TrackModel
    let colW: CGFloat
    let mixerH: CGFloat
    let sendsH: CGFloat
    let showIO: Bool
    let showPan: Bool
    let showMeters: Bool

    var body: some View {
        Strip(busID: track.bus, bus: status.buses[track.bus], pan: track.pan, volume: track.volume,
              onPan: { project.setPan(track, $0) }, onVolume: { project.setVolume(track, $0) },
              colW: colW, mixerH: mixerH, showIO: showIO, showPan: showPan, showMeters: showMeters,
              accentColor: track.color,
              selected: project.selectedTrackID == track.id, sendsH: sendsH, sends: AnyView(Sends(track: track))) {
            Button(track.preFader ? "Pre" : "Post") {
                project.setReturnPreFader(track, !track.preFader)
            }
            .buttonStyle(FlatButtonStyle(active: track.preFader, tint: Theme.solo, compact: true))
            .help("Toggle Pre-fader vs Post-fader send routing into this return")
        } bottom: {
            SmallButton(label: project.returnLetter(track), on: !track.mute, onColor: Theme.accent) { project.toggleMute(track) }
                .help("Return activator (mute)")
                .midiMappable(.mute(bus: track.bus))
        }
        .contentShape(Rectangle())
        .onTapGesture { project.selectedTrackID = track.id; project.detail = .devices }
    }
}

struct MasterColumn: View {
    @Environment(Project.self) private var project
    @Environment(Status.self) private var status
    let colW: CGFloat
    let rowH: CGFloat
    let slotsH: CGFloat
    let mixerH: CGFloat
    let sendsH: CGFloat
    let showMixer: Bool
    let showIO: Bool
    let showPan: Bool
    let showMeters: Bool
    @AppStorage(SessionPrefs.mixer) private var mixerPref = true
    @AppStorage(SessionPrefs.sends) private var sendsPref = true

    /// Parses tempos like "128 BPM", "128.5 bpm" or "128bpm" from a scene name.
    static func parseSceneBpm(_ name: String) -> Double? {
        guard let range = name.range(of: #"\b(\d{2,3}(?:[.,]\d{1,2})?)\s*bpm\b"#,
                                     options: [.regularExpression, .caseInsensitive]) else { return nil }
        let raw = name[range].replacingOccurrences(of: "(?i)\\s*bpm", with: "", options: .regularExpression)
            .replacingOccurrences(of: ",", with: ".")
        guard let v = Double(raw), (40.0...300.0).contains(v) else { return nil }
        return v.rounded(toPlaces: 2)
    }

    var body: some View {
        VStack(spacing: 1) {
            HStack(spacing: 3) {
                Text("Master").font(.ui(.body, .semibold)).padding(.leading, 6)
                Spacer(minLength: 0)
                Button { sendsPref.toggle() } label: {
                    Image(systemName: "arrow.triangle.branch")
                }
                .buttonStyle(IconButtonStyle(active: sendsPref))
                .help("Show or hide the send knobs (Cmd-Option-S)")
                Button { mixerPref.toggle() } label: {
                    Image(systemName: "slider.vertical.3")
                }
                .buttonStyle(IconButtonStyle(active: mixerPref))
                .help("Show or hide the mixer (Cmd-Option-M)")
                .padding(.trailing, 4)
            }
            .frame(maxWidth: .infinity, minHeight: headerH)
            .background(Color.gray.opacity(project.selectedTrackID == project.master.id ? 0.9 : 0.6)).foregroundStyle(.black)
            .contentShape(Rectangle())
            .onTapGesture { project.selectedTrackID = project.master.id; project.detail = .devices }
            .help("Select the master to edit its effects")
            ScrollView(.vertical) {
                LazyVStack(spacing: 1) {
                    ForEach(0..<project.sceneCount, id: \.self) { s in
                        let sceneTitle = project.sceneName(s)
                        Button {
                            if let bpm = Self.parseSceneBpm(sceneTitle) { project.setBpm(bpm) }
                            Engine.shared.launchScene(s)
                        } label: {
                            HStack {
                                Image(systemName: "play.fill").font(.ui(.micro))
                                Text(sceneTitle).font(.ui(.small)).lineLimit(1)
                                Spacer()
                            }
                            .padding(.horizontal, 6)
                            .frame(height: rowH)
                            .background(Theme.slot)
                            .hoverHighlight()
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .midiMappable(.scene(index: s))
                        .help(Self.parseSceneBpm(sceneTitle).map { String(format: "Launch scene (sets %.2f BPM)", $0) } ?? "Launch scene")
                    }
                }
                .background(ScrollSync(group: "scenes"))
            }
            .frame(height: slotsH)
            HStack(spacing: 1) {
                Button { Engine.shared.stopAll() } label: {
                    Text("Stop Clips").font(.ui(.small)).frame(maxWidth: .infinity, minHeight: stopH).background(Theme.slot).hoverHighlight()
                }
                .buttonStyle(.plain)
                .midiMappable(.stopAll)
                Button { project.addScene() } label: {
                    Image(systemName: "plus").font(.ui(.micro)).frame(width: 24, height: stopH).background(Theme.slot).hoverHighlight()
                }
                .buttonStyle(.plain)
                .help("Add a scene")
            }
            if showMixer {
            Strip(busID: masterBus, bus: status.buses[masterBus], pan: project.master.pan, volume: project.master.volume,
                  onPan: { project.setPan(project.master, $0) }, onVolume: { project.setVolume(project.master, $0) },
                  colW: colW, mixerH: mixerH, showIO: showIO, showPan: showPan, showMeters: showMeters,
                  accentColor: Theme.master,
                  selected: project.selectedTrackID == project.master.id, sendsH: sendsH,
                  gainReduction: status.limiterGR) {
                Text("Master").font(.ui(.small)).foregroundStyle(Theme.dim)
            } bottom: {
                HStack(spacing: 4) {
                    SmallButton(label: "M", on: !project.master.mute, onColor: Theme.accent) { project.toggleMute(project.master) }
                        .help("Master activator (mute)")
                        .midiMappable(.mute(bus: masterBus))
                    Text(status.limiterGR >= 0.1 ? String(format: "GR %.1f", status.limiterGR)
                         : String(format: "lim %.1f", project.limiter.ceilingDb))
                        .font(.ui(.micro).monospacedDigit())
                        .foregroundStyle(status.limiterGR >= 0.1 ? Theme.accent : Theme.dim)
                }
                .help(String(format: "The master limiter keeps the output at or below %.2f dBFS. Select the master to set it.", project.limiter.ceilingDb))
            }
            }
        }
        .frame(width: colW)
        .padding(.horizontal, 6)
        .frame(maxHeight: .infinity, alignment: .top)
    }
}
