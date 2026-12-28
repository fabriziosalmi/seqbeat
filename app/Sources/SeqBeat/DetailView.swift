import SwiftUI

enum DetailPrefs {
    /// The panel folded to its tab bar, so the view above gets the height.
    static let folded = "detailFolded"
    /// The folded panel's height: its tab bar and the line under it.
    static let foldedHeight: CGFloat = 33

    /// Shows the panel: after a device is added, so the user sees where it went. Selecting
    /// or launching a clip leaves a folded panel folded.
    static func unfold() { UserDefaults.standard.set(false, forKey: folded) }
}

struct DetailPanel: View {
    @Environment(Project.self) private var project
    @AppStorage(DetailPrefs.folded) private var folded = false

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Segmented(items: [(DetailView.clip, "Clip"), (DetailView.devices, "Devices")],
                          selection: project.detail) { project.detail = $0; folded = false }
                if let t = project.selectedTrack {
                    Text(t.name).font(.ui(.title, .semibold)).foregroundStyle(t.color).padding(.leading, 4)
                }
                Spacer()
                Button { folded.toggle() } label: { Image(systemName: folded ? "chevron.up" : "chevron.down") }
                    .buttonStyle(IconButtonStyle())
                    .help(folded ? "Show the clip and device panel (Cmd+Option+D)" : "Fold the panel, for more scenes or lanes above (Cmd+Option+D)")
            }
            .padding(.horizontal, 8)
            .frame(height: 32)
            .background(Theme.panel)
            Divider()
            if !folded {
                Group {
                    switch project.detail {
                    case .clip: ClipEditor()
                    case .devices: DeviceChain()
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(Theme.bg)
    }
}

// MARK: clip editor

private struct ClipEditor: View {
    @Environment(Project.self) private var project
    @Environment(Status.self) private var status
    @State private var paint: Bool?

    var body: some View {
        if let (t, clip, slot) = project.editing {
            if clip.isAudio {
                AudioClipEditor(track: t, clip: clip, slot: slot)
            } else {
                let rows = t.instrument?.drumRows ?? (36...51).reversed().map { (noteName($0), UInt8($0)) }
                HStack(spacing: 0) {
                    VStack(alignment: .leading, spacing: 8) {
                        TextField("Name", text: Binding(get: { clip.name }, set: { project.renameClip(clip, $0) }))
                            .flatField()
                        let lens = [(BAR, "1 bar"), (2 * BAR, "2 bars"), (4 * BAR, "4 bars")]
                            + ([BAR, 2 * BAR, 4 * BAR].contains(clip.lenTicks) ? [] : [(clip.lenTicks, "\(clip.steps) steps")])
                        LengthField(lengths: lens, current: clip.lenTicks) { project.setClipLength(t, slot, ticks: $0) }
                        Text("\(clip.notes.count) notes, MIDI ch \(t.midiChannel + 1)").font(.ui(.small)).foregroundStyle(Theme.dim)
                        Text(slot < maxScenes ? "Session clip" : "Arrangement clip (its own copy)")
                            .font(.ui(.small)).foregroundStyle(Theme.dim)
                        Text("Click or drag to paint. Option-click: accent.").font(.ui(.small)).foregroundStyle(Theme.dim)
                        Spacer()
                    }
                    .frame(width: 170)
                    .padding(8)
                    Divider()
                    grid(t, slot, clip, rows)
                }
            }
        } else {
            Text("Select a clip, or double-click an empty slot to create one.")
                .foregroundStyle(Theme.dim).frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private func grid(_ t: TrackModel, _ scene: Int, _ clip: ClipModel, _ rows: [(name: String, pitch: UInt8)]) -> some View {
        let labelW: CGFloat = 70
        let playTick = scene < maxScenes && status.buses[t.bus].playingSlot == scene ? status.buses[t.bus].clipTick : -1
        return GeometryReader { g in
            let steps = clip.steps
            let cw = (g.size.width - labelW) / CGFloat(steps)
            let rh = min(22, g.size.height / CGFloat(max(rows.count, 1)))
            ZStack(alignment: .topLeading) {
                Canvas { ctx, size in
                    for (ri, row) in rows.enumerated() {
                        let y = CGFloat(ri) * rh
                        ctx.draw(Text(row.name).font(.ui(.small)).foregroundColor(Theme.text),
                                 at: CGPoint(x: 6, y: y + rh / 2), anchor: .leading)
                        for s in 0..<steps {
                            let r = CGRect(x: labelW + CGFloat(s) * cw + 1, y: y + 1, width: cw - 2, height: rh - 2)
                            let beat = (s / 4) % 2 == 0
                            var fill = beat ? Theme.slot : Theme.slot.opacity(0.65)
                            if s * STEP == playTick { fill = Color.white.opacity(0.25) }
                            ctx.fill(Path(r), with: .color(fill))
                            if let i = clip.note(at: s, pitch: row.pitch) {
                                let v = Double(clip.notes[i].vel) / 127
                                ctx.fill(Path(r.insetBy(dx: 1, dy: 1)), with: .color(clip.color.opacity(0.45 + 0.55 * v)))
                            }
                        }
                    }
                    for b in stride(from: 0, through: steps, by: 16) {
                        let x = labelW + CGFloat(b) * cw
                        ctx.fill(Path(CGRect(x: x - 1, y: 0, width: 2, height: CGFloat(rows.count) * rh)), with: .color(.black))
                    }
                }
                .contentShape(Rectangle())
                .gesture(
                    DragGesture(minimumDistance: 0)
                        .onChanged { v in
                            let s = Int((v.location.x - labelW) / cw)
                            let ri = Int(v.location.y / rh)
                            guard s >= 0, s < steps, ri >= 0, ri < rows.count else { return }
                            let pitch = rows[ri].pitch
                            let accent = NSEvent.modifierFlags.contains(.option)
                            if paint == nil { paint = clip.note(at: s, pitch: pitch) == nil }
                            project.setStep(t, scene, step: s, pitch: pitch, on: paint!, vel: accent ? 127 : 100)
                        }
                        .onEnded { _ in paint = nil }
                )
            }
        }
        .padding(6)
    }

    private func noteName(_ p: Int) -> String {
        let names = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"]
        return "\(names[p % 12])\(p / 12 - 2) (\(p))"
    }
}

/// Clip length as a popup of named lengths in ticks.
private struct LengthField: View {
    let lengths: [(Int, String)]
    let current: Int
    let onPick: (Int) -> Void

    var body: some View {
        HStack(spacing: 6) {
            Text("Length").font(.ui(.body)).foregroundStyle(Theme.dim)
            PopupField(title: lengths.first { $0.0 == current }?.1 ?? "\(current) ticks",
                       items: lengths.map { ($0.1, $0.0 == current) }, width: 100) { onPick(lengths[$0].0) }
        }
    }
}

// MARK: device chain

private struct DeviceChain: View {
    @Environment(Project.self) private var project

    var body: some View {
        if let t = project.selectedTrack {
            let ordered = t.midiFx + (t.instrument.map { [$0] } ?? []) + t.fx
            ScrollViewReader { proxy in
                VStack(spacing: 0) {
                    ScrollView(.horizontal) {
                        HStack(alignment: .top, spacing: 6) {
                            ForEach(t.midiFx) { d in DeviceCard(track: t, device: d).id(d.id) }
                            if let i = t.instrument { DeviceCard(track: t, device: i).id(i.id) }
                            ForEach(t.fx) { d in DeviceCard(track: t, device: d).id(d.id) }
                            if t.kind == .master {
                                if t.fx.isEmpty { hint(t) }
                                MasterLimiterCard()
                            } else if (t.holdsInstrument && t.instrument == nil) || t.fx.isEmpty {
                                hint(t)
                            }
                        }
                        .padding(8)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                    .scrollIndicators(.automatic)
                    .contentShape(Rectangle())
                    .deviceDrop(t)

                    if ordered.count > 1 {
                        Divider()
                        HStack(spacing: 4) {
                            ForEach(ordered) { d in
                                let dotColor: Color = d.isInstrument ? Theme.play : ((d.spec?.isMidi ?? false) ? Theme.solo : Theme.accent)
                                Button {
                                    withAnimation(.easeOut(duration: 0.15)) {
                                        proxy.scrollTo(d.id, anchor: .leading)
                                    }
                                } label: {
                                    HStack(spacing: 4) {
                                        Circle().fill(d.on ? dotColor : Theme.slot).frame(width: 6, height: 6)
                                        Text(d.name).font(.system(size: 10, weight: .medium)).lineLimit(1)
                                            .foregroundStyle(d.on ? Theme.text : Theme.dim)
                                    }
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 2)
                                    .background(RoundedRectangle(cornerRadius: 3).fill(Theme.slot.opacity(0.75)))
                                }
                                .buttonStyle(.plain)
                                .help("Jump to \(d.name)")
                            }
                            Spacer()
                        }
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(Theme.panel)
                    }
                }
            }
        } else {
            Text("Select a track.").foregroundStyle(Theme.dim).frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    /// One line on what the chain is missing and how to add it.
    private func hint(_ t: TrackModel) -> some View {
        let what = t.holdsInstrument && t.instrument == nil
            ? (t.fx.isEmpty ? "an instrument or audio effects" : "an instrument")
            : "audio effects"
        let lead = t.isAudio && t.fx.isEmpty ? "Audio track: its clips play straight to the mixer. " : ""
        return HStack(alignment: .firstTextBaseline, spacing: 6) {
            Image(systemName: "arrow.left.circle").foregroundStyle(Theme.dim)
            Text("\(lead)Drag \(what) here from the browser, or double-click one there.")
                .foregroundStyle(Theme.dim)
                .fixedSize(horizontal: false, vertical: true)
        }
        .font(.ui(.body))
        .frame(width: 230, alignment: .leading)
        .padding(.horizontal, 6)
        .padding(.top, 6)
    }
}

/// The master limiter: always last on the master, after its effects and fader.
private struct MasterLimiterCard: View {
    @Environment(Project.self) private var project
    @Environment(Status.self) private var status

    var body: some View {
        let l = project.limiter
        let rate = Double(status.sampleRate > 0 ? status.sampleRate : 48000)
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 6) {
                Circle().fill(Theme.accent).frame(width: 10, height: 10)
                Text("Master Limiter").font(.ui(.title, .semibold)).lineLimit(1)
                Spacer(minLength: 8)
                Text(status.limiterGR >= 0.1 ? String(format: "GR %.1f dB", status.limiterGR) : "")
                    .font(.ui(.micro).monospacedDigit()).foregroundStyle(Theme.accent)
                    .padding(.trailing, 4)
            }
            .padding(.leading, 8)
            .frame(height: 26)
            .background(Theme.slot)
            .help("Always on, after the master fader: no output sample goes over the ceiling")

            HStack(alignment: .top, spacing: 10) {
                knob("Gain", l.gainDb, LimiterSettings.gainRange, 0, "%+.1f dB") { v in var n = l; n.gainDb = v; return n }
                knob("Ceiling", l.ceilingDb, LimiterSettings.ceilingRange, -0.3, "%.2f dB") { v in var n = l; n.ceilingDb = v; return n }
                Knob(value: logPos(l.releaseMs), defaultValue: logPos(100), label: "Release",
                     text: l.releaseMs < 10 ? String(format: "%.1f ms", l.releaseMs) : String(format: "%.0f ms", l.releaseMs)) { pos in
                    var n = l
                    n.releaseMs = (logValue(pos) * 10).rounded() / 10
                    project.setLimiter(n)
                }
                VStack(spacing: 4) {
                    Segmented(items: LimiterSettings.lookaheadChoices.map { ($0, $0 == 1.5 ? "1.5" : String(format: "%.0f", $0)) },
                              selection: l.lookaheadMs) { v in var n = l; n.lookaheadMs = v; project.setLimiter(n) }
                        .help("How far ahead the limiter sees a peak. The whole output comes that much later; changing it restarts the limiter (a few ms of silence).")
                    Text("Lookahead ms").font(.ui(.micro)).foregroundStyle(Theme.dim)
                    Segmented(items: [(false, "Sample"), (true, "True Peak")], selection: l.truePeak) { v in
                        var n = l; n.truePeak = v; project.setLimiter(n)
                    }
                    .help("True Peak also holds the peaks between samples at the ceiling (4x interpolated, as a DAC or a converter rebuilds them), 33 samples later. Changing it restarts the limiter.")
                    Text(String(format: "Output %.1f ms late", Double(l.latencyFrames(rate: rate)) / rate * 1000))
                        .font(.ui(.micro).monospacedDigit()).foregroundStyle(Theme.dim)
                }
            }
            .padding(8)
        }
        .background(Theme.panel)
        .clipShape(RoundedRectangle(cornerRadius: 4))
    }

    private func knob(_ name: String, _ v: Float, _ r: ClosedRange<Float>, _ def: Float, _ fmt: String,
                      _ make: @escaping (Float) -> LimiterSettings) -> some View {
        let lo: Float = r.lowerBound
        let span: Float = r.upperBound - lo
        let pos = Double((v - lo) / span)
        let defPos = Double((def - lo) / span)
        return Knob(value: pos, defaultValue: defPos, label: name, text: String(format: fmt, v)) { p in
            let raw: Float = lo + Float(p) * span
            project.setLimiter(make((raw * 10).rounded() / 10))
        }
    }

    private func logPos(_ ms: Float) -> Double {
        let r = LimiterSettings.releaseRange
        return Double(log(ms / r.lowerBound) / log(r.upperBound / r.lowerBound))
    }

    private func logValue(_ pos: Double) -> Float {
        let r = LimiterSettings.releaseRange
        return r.lowerBound * pow(r.upperBound / r.lowerBound, Float(pos))
    }
}

private struct DeviceCard: View {
    @Environment(Project.self) private var project
    let track: TrackModel
    let device: DeviceModel
    @State private var collapsed = false

    private var isMidi: Bool { device.spec?.isMidi ?? false }
    private var isPlugin: Bool {
        if case .plugin = device.source { return true }
        return false
    }
    private var roleColor: Color {
        if device.isInstrument { return Theme.play }
        if isMidi { return Theme.solo }
        return Theme.accent
    }
    private var roleTag: String? {
        if isMidi { return "MIDI" }
        if device.isInstrument { return "INST" }
        if isPlugin { return "AU" }
        return nil
    }
    private var moveBounds: (left: Bool, right: Bool) {
        if let i = track.midiFx.firstIndex(where: { $0.id == device.id }) {
            return (i > 0, i < track.midiFx.count - 1)
        }
        if let i = track.fx.firstIndex(where: { $0.id == device.id }) {
            return (i > 0, i < track.fx.count - 1)
        }
        return (false, false)
    }

    var body: some View {
        let canMove = moveBounds
        if collapsed {
            VStack(spacing: 6) {
                Button { project.toggleDevice(track, device) } label: {
                    Circle().fill(device.on ? roleColor : Theme.slot).frame(width: 10, height: 10)
                }
                .buttonStyle(.plain)
                .help(device.on ? "Bypass \(device.name)" : "Enable \(device.name)")
                Text(device.name)
                    .font(.ui(.small, .semibold))
                    .foregroundStyle(device.on ? Theme.text : Theme.dim)
                    .lineLimit(1)
                    .fixedSize()
                    .rotationEffect(.degrees(-90))
                    .frame(width: 18, height: 130)
                Spacer(minLength: 0)
                Button { collapsed = false } label: {
                    Image(systemName: "chevron.right").font(.system(size: 9, weight: .bold))
                }
                .buttonStyle(IconButtonStyle())
                .help("Expand \(device.name)")
            }
            .padding(.vertical, 6)
            .frame(width: 30)
            .frame(minHeight: 196)
            .background(Theme.panel)
            .clipShape(RoundedRectangle(cornerRadius: 4))
            .contentShape(Rectangle())
            .onTapGesture(count: 2) { collapsed = false }
            .help("Double-click to expand \(device.name)")
        } else {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 6) {
                Button { project.toggleDevice(track, device) } label: {
                    Circle().fill(device.on ? roleColor : Theme.slot).frame(width: 10, height: 10)
                }
                .buttonStyle(.plain)
                .help(device.on ? "Bypass \(device.name)" : "Enable \(device.name)")
                Text(device.name).font(.ui(.title, .semibold)).lineLimit(1)
                if let roleTag {
                    Text(roleTag)
                        .font(.system(size: 8, weight: .bold))
                        .foregroundStyle(roleColor)
                        .padding(.horizontal, 4)
                        .padding(.vertical, 1)
                        .background(RoundedRectangle(cornerRadius: 2).fill(roleColor.opacity(0.14)))
                }
                Spacer(minLength: 8)
                Group {
                    Button { collapsed = true } label: { Image(systemName: "chevron.down") }
                        .help("Collapse \(device.name)")
                    if !device.isInstrument {
                        Button { project.moveFx(track, device, by: -1) } label: { Image(systemName: "chevron.left") }
                            .disabled(!canMove.left)
                            .opacity(canMove.left ? 1 : 0.3)
                            .help("Move left")
                        Button { project.moveFx(track, device, by: 1) } label: { Image(systemName: "chevron.right") }
                            .disabled(!canMove.right)
                            .opacity(canMove.right ? 1 : 0.3)
                            .help("Move right")
                    }
                    Button { project.removeDevice(track, device) } label: { Image(systemName: "xmark") }
                        .help("Remove device")
                }
                .buttonStyle(IconButtonStyle())
            }
            .padding(.leading, 8)
            .padding(.trailing, 4)
            .frame(height: 26)
            .background(Theme.slot)
            .contentShape(Rectangle())
            .onTapGesture(count: 2) { collapsed = true }

            Group {
                if let spec = device.spec, spec.name == "EQ Eight" {
                    EqEightBody(track: track, device: device, spec: spec)
                } else if let spec = device.spec, spec.name == "Drum Synth" {
                    DrumSynthBody(track: track, device: device, spec: spec)
                } else if let spec = device.spec, spec.name == "Delay" {
                    DelayBody(track: track, device: device, spec: spec)
                } else if let spec = device.spec {
                    params(spec)
                } else {
                    pluginBody
                }
            }
            .padding(8)
            .opacity(device.on ? 1 : 0.45)
        }
        .background(Theme.panel)
        .overlay(RoundedRectangle(cornerRadius: 4).stroke(Theme.line, lineWidth: 1))
        .clipShape(RoundedRectangle(cornerRadius: 4))
        }
    }

    private var pluginBody: some View {
        VStack(alignment: .leading, spacing: 8) {
            if case let .plugin(_, maker) = device.source {
                Text(maker).font(.ui(.small)).foregroundStyle(Theme.dim)
            }
            Text("Audio Unit").font(.ui(.small)).foregroundStyle(Theme.dim)
            Button("Open Editor") { PluginWindows.shared.open(device, title: "\(track.name) / \(device.name)") }
                .buttonStyle(FlatButtonStyle())
        }
        .frame(width: 150, height: 150, alignment: .topLeading)
    }

    private func params(_ spec: DeviceSpec) -> some View {
        let groups = spec.params.indices.reduce(into: [(String, [Int])]()) { acc, i in
            let g = spec.params[i].group
            if let last = acc.indices.last, acc[last].0 == g { acc[last].1.append(i) } else { acc.append((g, [i])) }
        }
        return HStack(alignment: .top, spacing: 10) {
            ForEach(groups, id: \.0) { group in
                // Knobs two to a row; choices below them, each as wide as the two columns, so
                // names like "True Peak" and "Ping-Pong" are not cut.
                let knobs = group.1.filter { spec.params[$0].unit != 8 }
                let choices = group.1.filter { spec.params[$0].unit == 8 }
                VStack(spacing: 4) {
                    Text(group.0).font(.ui(.micro, .bold)).foregroundStyle(Theme.dim)
                    LazyVGrid(columns: [GridItem(.fixed(50)), GridItem(.fixed(50))], spacing: 4) {
                        ForEach(knobs, id: \.self) { i in control(spec.params[i], i) }
                    }
                    ForEach(choices, id: \.self) { i in choice(spec.params[i], i) }
                }
            }
        }
    }

    private func midiTarget(_ paramIndex: Int) -> MidiTarget {
        if let i = track.midiFx.firstIndex(where: { $0.id == device.id }) {
            return .deviceParam(bus: track.bus, chain: 0, deviceIndex: i, paramIndex: paramIndex)
        }
        if device.isInstrument {
            return .deviceParam(bus: track.bus, chain: 1, deviceIndex: 0, paramIndex: paramIndex)
        }
        let i = track.fx.firstIndex(where: { $0.id == device.id }) ?? 0
        return .deviceParam(bus: track.bus, chain: 2, deviceIndex: i, paramIndex: paramIndex)
    }

    @ViewBuilder
    private func control(_ p: ParamSpec, _ i: Int) -> some View {
        let v = device.params[i]
        Knob(value: p.position(of: v), defaultValue: p.position(of: p.def), label: p.name, text: p.format(v), bipolar: p.min < 0 && p.max > 0) { pos in
            project.setParam(track, device, i, p.value(at: pos))
        }
        .midiMappable(midiTarget(i))
    }

    /// A choice parameter: its name, then a menu of the choices, across both columns.
    private func choice(_ p: ParamSpec, _ i: Int) -> some View {
        let v = device.params[i]
        return VStack(alignment: .leading, spacing: 2) {
            Text(p.name).font(.ui(.micro)).foregroundStyle(Theme.dim).lineLimit(1)
            PopupField(title: p.format(v), items: p.choices.indices.map { (p.choices[$0], Float($0) == v) },
                       width: 104, compact: true) { project.setParam(track, device, i, Float($0)) }
        }
        .frame(width: 104, alignment: .leading)
    }
}

/// Delay body with quick 16th-note step buttons (inspired by Live's Delay grid).
private struct DelayBody: View {
    @Environment(Project.self) private var project
    let track: TrackModel
    let device: DeviceModel
    let spec: DeviceSpec
    private static let stepChoices = [1, 2, 3, 4, 5, 6, 8, 16]

    private var fxIndex: Int { track.fx.firstIndex(where: { $0.id == device.id }) ?? 0 }

    var body: some View {
        let curStep = Int(device.params[0].rounded())
        HStack(alignment: .top, spacing: 10) {
            VStack(alignment: .leading, spacing: 4) {
                Text("Time (1/16)").font(.ui(.micro, .bold)).foregroundStyle(Theme.dim)
                LazyVGrid(columns: [GridItem(.fixed(26), spacing: 3), GridItem(.fixed(26), spacing: 3)], spacing: 3) {
                    ForEach(Self.stepChoices, id: \.self) { s in
                        Button("\(s)") {
                            project.setParam(track, device, 0, Float(s))
                        }
                        .font(.system(size: 10, weight: .semibold).monospacedDigit())
                        .frame(width: 26, height: 18)
                        .foregroundStyle(curStep == s ? Color.black : Theme.text)
                        .background(RoundedRectangle(cornerRadius: 2).fill(curStep == s ? Theme.accent : Theme.slot))
                        .buttonStyle(.plain)
                    }
                }
            }
            VStack(spacing: 4) {
                Text("Delay").font(.ui(.micro, .bold)).foregroundStyle(Theme.dim)
                HStack(spacing: 4) {
                    knob(1) // Feedback
                    knob(3) // Tone
                    knob(4) // Mix
                }
                let p = spec.params[2], v = device.params[2]
                Segmented(items: p.choices.indices.map { (Float($0), p.choices[$0]) }, selection: v) { nv in
                    project.setParam(track, device, 2, nv)
                }
            }
        }
    }

    private func knob(_ i: Int) -> some View {
        let p = spec.params[i], v = device.params[i]
        return Knob(value: p.position(of: v), defaultValue: p.position(of: p.def),
                    label: p.name, text: p.format(v), bipolar: p.min < 0 && p.max > 0) { pos in
            project.setParam(track, device, i, p.value(at: pos))
        }
        .midiMappable(.deviceParam(bus: track.bus, chain: 2, deviceIndex: fxIndex, paramIndex: i))
    }
}

/// Drum Synth body: each voice in its own bordered card with a color-coded header and
/// a quick mute toggle (M) that remembers the voice's previous Level.
private struct DrumSynthBody: View {
    @Environment(Project.self) private var project
    let track: TrackModel
    let device: DeviceModel
    let spec: DeviceSpec
    @State private var savedLevels: [Int: Float] = [:]

    private func accent(for group: String) -> Color {
        switch group {
        case "Kick": Theme.accent
        case "Snare", "Clap", "Rim": Theme.solo
        case "Closed Hat", "Open Hat": Theme.play
        case "Box": Theme.dim
        default: Color(red: 0.78, green: 0.56, blue: 0.96)
        }
    }

    private func shortTitle(for group: String) -> String {
        switch group {
        case "Closed Hat": "CH"
        case "Open Hat": "OH"
        case "Low Tom": "LT"
        case "Hi Tom": "HT"
        default: group
        }
    }

    var body: some View {
        let groups = spec.params.indices.reduce(into: [(String, [Int])]()) { acc, i in
            let g = spec.params[i].group
            if let last = acc.indices.last, acc[last].0 == g { acc[last].1.append(i) } else { acc.append((g, [i])) }
        }
        return HStack(alignment: .top, spacing: 4) {
            ForEach(groups, id: \.0) { group in
                let tint = accent(for: group.0)
                let levelIndex = group.0 == "Box" ? nil : group.1.first { spec.params[$0].name == "Level" }
                let muted = levelIndex.map { device.params[$0] <= 0.0005 } ?? false
                let cols = group.1.count > 3 ? [GridItem(.fixed(46), spacing: 2), GridItem(.fixed(46), spacing: 2)] : [GridItem(.fixed(54), spacing: 2)]
                VStack(spacing: 4) {
                    HStack(spacing: 3) {
                        Circle().fill(muted ? Theme.slot : tint).frame(width: 6, height: 6)
                        Text(shortTitle(for: group.0))
                            .font(.system(size: 10, weight: .bold))
                            .foregroundStyle(muted ? Theme.dim : Theme.text)
                            .lineLimit(1)
                            .fixedSize()
                        Spacer(minLength: 2)
                        if let li = levelIndex {
                            Button {
                                if muted {
                                    let restore = savedLevels[li] ?? spec.params[li].def
                                    project.setParam(track, device, li, restore > 0.001 ? restore : spec.params[li].def)
                                } else {
                                    savedLevels[li] = device.params[li]
                                    project.setParam(track, device, li, 0)
                                }
                            } label: {
                                Text("M")
                                    .font(.system(size: 8, weight: .bold))
                                    .foregroundStyle(muted ? Color.black : Theme.dim)
                                    .frame(width: 13, height: 13)
                                    .background(RoundedRectangle(cornerRadius: 2).fill(muted ? Theme.accent : Theme.slot))
                            }
                            .buttonStyle(.plain)
                            .help(muted ? "Unmute \(group.0)" : "Mute \(group.0)")
                        }
                    }
                    .padding(.horizontal, 4)
                    .padding(.vertical, 3)
                    .background(tint.opacity(muted ? 0.08 : 0.16))
                    .help(group.0)

                    LazyVGrid(columns: cols, spacing: 3) {
                        ForEach(group.1, id: \.self) { i in
                            let p = spec.params[i], v = device.params[i]
                            Knob(value: p.position(of: v), defaultValue: p.position(of: p.def),
                                 label: p.name, text: p.format(v), size: 26, color: muted ? Theme.dim : tint,
                                 bipolar: p.min < 0 && p.max > 0) { pos in
                                project.setParam(track, device, i, p.value(at: pos))
                            }
                            .frame(width: 44)
                            .midiMappable(.deviceParam(bus: track.bus, chain: 1, deviceIndex: 0, paramIndex: i))
                        }
                    }
                    .padding(.horizontal, 3)
                    .padding(.bottom, 4)
                    .opacity(muted ? 0.45 : 1)
                }
                .frame(maxHeight: .infinity, alignment: .top)
                .background(RoundedRectangle(cornerRadius: 4).fill(Theme.well.opacity(0.6)))
                .overlay(RoundedRectangle(cornerRadius: 4).stroke(Theme.line, lineWidth: 1))
                .clipShape(RoundedRectangle(cornerRadius: 4))
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }
}

// MARK: audio clip editor

private struct AudioClipEditor: View {
    @Environment(Project.self) private var project
    @Environment(Status.self) private var status
    let track: TrackModel
    let clip: ClipModel
    let slot: Int

    var body: some View {
        HStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 8) {
                TextField("Name", text: Binding(get: { clip.name }, set: { project.renameClip(clip, $0) }))
                    .flatField()
                if let s = clip.sample {
                    Text(s.url.lastPathComponent).font(.ui(.small)).lineLimit(1).truncationMode(.middle)
                    Text(String(format: "%.2f s, %d Hz", s.seconds, Int(s.sampleRate))).font(.ui(.small)).foregroundStyle(Theme.dim)
                } else {
                    Text("Missing file: \(clip.samplePath ?? "?")").font(.ui(.small)).foregroundStyle(.red).lineLimit(3)
                }
                LengthField(lengths: lengthItems, current: clip.lenTicks) { project.setClipLength(track, slot, ticks: $0) }
                LEDToggle(label: "Fit sample to clip (re-pitch)", on: clip.fit) { project.setClipFit(track, slot, !clip.fit) }
                    .help("Off: the sample plays at its own speed from the clip start. On: it is sped up or slowed down to fill the clip.")
                HStack {
                    Knob(value: Double(gainToDb(clip.gain) + 36) / 48, defaultValue: 36.0 / 48, label: "Gain",
                         text: String(format: "%+.1f dB", gainToDb(clip.gain))) { v in
                        project.setClipGain(track, slot, dbToGain(Float(v * 48 - 36)))
                    }
                    Spacer()
                }
                Spacer()
            }
            .frame(width: 200)
            .padding(8)
            Divider()
            waveform
        }
    }

    private var lengthItems: [(Int, String)] {
        var l: [(Int, String)] = []
        if let s = clip.sample { l.append((max(STEP, s.ticks(bpm: project.bpm)), "Sample")) }
        l += [(PPQ, "1 beat"), (BAR, "1 bar"), (2 * BAR, "2 bars"), (4 * BAR, "4 bars"), (8 * BAR, "8 bars")]
        if !l.contains(where: { $0.0 == clip.lenTicks }) {
            l.append((clip.lenTicks, String(format: "%.2f bars", Double(clip.lenTicks) / Double(BAR))))
        }
        return l
    }

    /// The part of the sample the clip plays, with bar lines and the play position.
    private var waveform: some View {
        let bus = status.buses[track.bus]
        let playTick = slot < maxScenes && bus.playingSlot == slot ? bus.clipTick : -1
        return Canvas { ctx, size in
            ctx.fill(Path(CGRect(origin: .zero, size: size)), with: .color(Theme.panel))
            let len = Double(clip.lenTicks)
            for b in stride(from: 0, through: clip.lenTicks, by: PPQ) {
                let x = Double(b) / len * size.width
                ctx.fill(Path(CGRect(x: x, y: 0, width: b % BAR == 0 ? 1.5 : 0.5, height: size.height)), with: .color(Theme.line))
            }
            guard let s = clip.sample else { return }
            let mid = size.height / 2
            // Sample frames shown across the clip width.
            let framesInClip = clip.fit ? Double(s.frames) : len / Double(PPQ) * 60 / project.bpm * s.sampleRate
            let cols = Int(size.width)
            for x in 0..<cols {
                let f0 = Double(x) / Double(cols) * framesInClip
                let f1 = Double(x + 1) / Double(cols) * framesInClip
                let b0 = Int(f0) / SampleRef.peakBlock, b1 = max(b0 + 1, Int(f1) / SampleRef.peakBlock)
                guard b0 < s.mins.count else { break }
                var lo: Float = 0, hi: Float = 0
                for b in b0..<min(b1, s.mins.count) { lo = min(lo, s.mins[b]); hi = max(hi, s.maxs[b]) }
                let g = CGFloat(clip.gain)
                let y0 = mid - CGFloat(hi) * g * mid, y1 = mid - CGFloat(lo) * g * mid
                ctx.fill(Path(CGRect(x: CGFloat(x), y: y0, width: 1, height: max(1, y1 - y0))), with: .color(clip.color))
            }
            if playTick >= 0 {
                let x = Double(playTick) / len * size.width
                ctx.fill(Path(CGRect(x: x, y: 0, width: 1.5, height: size.height)), with: .color(.white))
            }
        }
        .padding(6)
    }
}
