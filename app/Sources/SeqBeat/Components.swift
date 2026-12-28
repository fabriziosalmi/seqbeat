import AppKit
import SwiftUI

/// Built-in visual skins for SeqBeat.
enum SkinID: String, CaseIterable, Identifiable {
    case darkStudio = "darkStudio"
    case highContrast = "highContrast"
    case classicWarm = "classicWarm"
    case slateBlue = "slateBlue"

    var id: String { rawValue }
    var title: String {
        switch self {
        case .darkStudio: return "Dark Studio"
        case .highContrast: return "High Contrast Stage"
        case .classicWarm: return "Classic Warm"
        case .slateBlue: return "Slate Blue"
        }
    }
}

/// Visual rendering styles for rotary knobs.
enum KnobStyle: String, CaseIterable, Identifiable {
    case arc = "arc"
    case filledCap = "filledCap"
    case dotRing = "dotRing"

    var id: String { rawValue }
    var title: String {
        switch self {
        case .arc: return "Arc"
        case .filledCap: return "Filled Cap"
        case .dotRing: return "Dot Ring"
        }
    }
}

/// Complete color and geometry tokens for one skin.
struct ThemePalette {
    let bg: Color
    let panel: Color
    let slot: Color
    let raised: Color
    let well: Color
    let panelSelected: Color
    let slotSelected: Color
    let line: Color
    let text: Color
    let dim: Color
    let accent: Color
    let play: Color
    let solo: Color
    let danger: Color
    let warning: Color
    let master: Color
    let stageBg: Color
    let accentPurple: Color
    let trackPalette: [Color]
    let radius: CGFloat
    let clearRGB: (r: Double, g: Double, b: Double)

    static let sharedTrackPalette: [Color] = [
        Color(red: 0.95, green: 0.64, blue: 0.23), Color(red: 0.35, green: 0.75, blue: 0.95),
        Color(red: 0.55, green: 0.85, blue: 0.40), Color(red: 0.92, green: 0.40, blue: 0.45),
        Color(red: 0.70, green: 0.55, blue: 0.95), Color(red: 0.95, green: 0.85, blue: 0.35),
        Color(red: 0.40, green: 0.85, blue: 0.75), Color(red: 0.95, green: 0.55, blue: 0.80),
    ]

    static func palette(for skin: SkinID) -> ThemePalette {
        switch skin {
        case .darkStudio:
            return ThemePalette(
                bg: Color(red: 0.13, green: 0.135, blue: 0.145),
                panel: Color(red: 0.17, green: 0.175, blue: 0.19),
                slot: Color(red: 0.22, green: 0.225, blue: 0.24),
                raised: Color(red: 0.27, green: 0.275, blue: 0.29),
                well: Color(red: 0.10, green: 0.105, blue: 0.115),
                panelSelected: Color(red: 0.205, green: 0.21, blue: 0.225),
                slotSelected: Color(red: 0.255, green: 0.26, blue: 0.275),
                line: Color.black.opacity(0.45),
                text: Color(white: 0.86),
                dim: Color(white: 0.66),
                accent: Color(red: 0.98, green: 0.66, blue: 0.20),
                play: Color(red: 0.40, green: 0.85, blue: 0.40),
                solo: Color(red: 0.35, green: 0.65, blue: 0.98),
                danger: Color(red: 0.95, green: 0.28, blue: 0.28),
                warning: Color(red: 0.98, green: 0.62, blue: 0.18),
                master: Color(white: 0.62),
                stageBg: Color(red: 0.08, green: 0.085, blue: 0.095),
                accentPurple: Color(red: 0.78, green: 0.56, blue: 0.96),
                trackPalette: sharedTrackPalette,
                radius: 3,
                clearRGB: (0.13, 0.135, 0.145)
            )
        case .highContrast:
            return ThemePalette(
                bg: Color(red: 0.05, green: 0.05, blue: 0.06),
                panel: Color(red: 0.09, green: 0.09, blue: 0.10),
                slot: Color(red: 0.15, green: 0.15, blue: 0.17),
                raised: Color(red: 0.24, green: 0.24, blue: 0.27),
                well: Color(red: 0.02, green: 0.02, blue: 0.03),
                panelSelected: Color(red: 0.13, green: 0.14, blue: 0.16),
                slotSelected: Color(red: 0.20, green: 0.21, blue: 0.24),
                line: Color.white.opacity(0.22),
                text: Color(white: 0.96),
                dim: Color(white: 0.74),
                accent: Color(red: 1.0, green: 0.78, blue: 0.10),
                play: Color(red: 0.20, green: 0.95, blue: 0.42),
                solo: Color(red: 0.28, green: 0.72, blue: 1.0),
                danger: Color(red: 1.0, green: 0.24, blue: 0.24),
                warning: Color(red: 1.0, green: 0.68, blue: 0.08),
                master: Color(white: 0.78),
                stageBg: Color.black,
                accentPurple: Color(red: 0.86, green: 0.62, blue: 1.0),
                trackPalette: sharedTrackPalette,
                radius: 2,
                clearRGB: (0.05, 0.05, 0.06)
            )
        case .classicWarm:
            return ThemePalette(
                bg: Color(red: 0.14, green: 0.125, blue: 0.115),
                panel: Color(red: 0.185, green: 0.17, blue: 0.155),
                slot: Color(red: 0.24, green: 0.22, blue: 0.20),
                raised: Color(red: 0.30, green: 0.275, blue: 0.25),
                well: Color(red: 0.105, green: 0.095, blue: 0.085),
                panelSelected: Color(red: 0.225, green: 0.205, blue: 0.185),
                slotSelected: Color(red: 0.275, green: 0.255, blue: 0.23),
                line: Color.black.opacity(0.5),
                text: Color(red: 0.92, green: 0.88, blue: 0.82),
                dim: Color(red: 0.72, green: 0.67, blue: 0.61),
                accent: Color(red: 0.95, green: 0.56, blue: 0.22),
                play: Color(red: 0.48, green: 0.82, blue: 0.42),
                solo: Color(red: 0.42, green: 0.70, blue: 0.88),
                danger: Color(red: 0.92, green: 0.30, blue: 0.26),
                warning: Color(red: 0.96, green: 0.68, blue: 0.22),
                master: Color(red: 0.66, green: 0.62, blue: 0.58),
                stageBg: Color(red: 0.09, green: 0.08, blue: 0.075),
                accentPurple: Color(red: 0.82, green: 0.58, blue: 0.86),
                trackPalette: sharedTrackPalette,
                radius: 4,
                clearRGB: (0.14, 0.125, 0.115)
            )
        case .slateBlue:
            return ThemePalette(
                bg: Color(red: 0.105, green: 0.125, blue: 0.155),
                panel: Color(red: 0.14, green: 0.165, blue: 0.205),
                slot: Color(red: 0.185, green: 0.215, blue: 0.26),
                raised: Color(red: 0.235, green: 0.27, blue: 0.325),
                well: Color(red: 0.08, green: 0.095, blue: 0.12),
                panelSelected: Color(red: 0.175, green: 0.205, blue: 0.25),
                slotSelected: Color(red: 0.22, green: 0.255, blue: 0.31),
                line: Color.black.opacity(0.45),
                text: Color(red: 0.88, green: 0.91, blue: 0.95),
                dim: Color(red: 0.64, green: 0.70, blue: 0.78),
                accent: Color(red: 0.36, green: 0.78, blue: 0.98),
                play: Color(red: 0.34, green: 0.86, blue: 0.56),
                solo: Color(red: 0.98, green: 0.72, blue: 0.28),
                danger: Color(red: 0.96, green: 0.34, blue: 0.38),
                warning: Color(red: 0.98, green: 0.68, blue: 0.24),
                master: Color(red: 0.62, green: 0.68, blue: 0.76),
                stageBg: Color(red: 0.06, green: 0.075, blue: 0.095),
                accentPurple: Color(red: 0.74, green: 0.58, blue: 0.98),
                trackPalette: sharedTrackPalette,
                radius: 3,
                clearRGB: (0.105, 0.125, 0.155)
            )
        }
    }
}

/// Persistent theme and control style store.
@Observable
@MainActor
final class ThemeStore {
    static let shared = ThemeStore()
    private static let skinKey = "uiSkinID"
    private static let knobKey = "uiKnobStyle"

    var skin: SkinID {
        didSet {
            UserDefaults.standard.set(skin.rawValue, forKey: Self.skinKey)
            palette = ThemePalette.palette(for: skin)
        }
    }

    var knobStyle: KnobStyle {
        didSet {
            UserDefaults.standard.set(knobStyle.rawValue, forKey: Self.knobKey)
        }
    }

    private(set) var palette: ThemePalette

    private init() {
        let rawSkin = UserDefaults.standard.string(forKey: Self.skinKey) ?? ""
        let initialSkin = SkinID(rawValue: rawSkin) ?? .darkStudio
        let rawKnob = UserDefaults.standard.string(forKey: Self.knobKey) ?? ""
        self.skin = initialSkin
        self.knobStyle = KnobStyle(rawValue: rawKnob) ?? .arc
        self.palette = ThemePalette.palette(for: initialSkin)
    }
}

/// Spacing and corner radius design tokens.
enum Spacing {
    static let xs: CGFloat = 2
    static let sm: CGFloat = 4
    static let md: CGFloat = 8
    static let lg: CGFloat = 12
    static let xl: CGFloat = 16
}

enum Radius {
    static let xs: CGFloat = 2
    static let sm: CGFloat = 3
    static let md: CGFloat = 4
    static let lg: CGFloat = 6
}

/// Colors and type. Backed by `ThemeStore.shared.palette` so skins update live across the app.
@MainActor
enum Theme {
    static var bg: Color { ThemeStore.shared.palette.bg }
    static var panel: Color { ThemeStore.shared.palette.panel }
    static var slot: Color { ThemeStore.shared.palette.slot }
    /// Hover and pressed surfaces.
    static var raised: Color { ThemeStore.shared.palette.raised }
    /// Inset wells: text fields, value displays.
    static var well: Color { ThemeStore.shared.palette.well }
    /// The selected track's column: panel and empty-slot surfaces.
    static var panelSelected: Color { ThemeStore.shared.palette.panelSelected }
    static var slotSelected: Color { ThemeStore.shared.palette.slotSelected }
    static var line: Color { ThemeStore.shared.palette.line }
    static var text: Color { ThemeStore.shared.palette.text }
    static var dim: Color { ThemeStore.shared.palette.dim }
    static var accent: Color { ThemeStore.shared.palette.accent }
    static var play: Color { ThemeStore.shared.palette.play }
    static var solo: Color { ThemeStore.shared.palette.solo }
    static var danger: Color { ThemeStore.shared.palette.danger }
    static var warning: Color { ThemeStore.shared.palette.warning }
    static var master: Color { ThemeStore.shared.palette.master }
    static var stageBg: Color { ThemeStore.shared.palette.stageBg }
    static var accentPurple: Color { ThemeStore.shared.palette.accentPurple }
    static var trackPalette: [Color] { ThemeStore.shared.palette.trackPalette }
    static var radius: CGFloat { ThemeStore.shared.palette.radius }
}

/// Five text sizes; everything in the interface uses one of them.
enum TypeSize: CGFloat {
    case micro = 10   // knob and meter values, sub-labels
    case small = 11   // secondary text, clip names, list subtitles
    case body = 12    // default
    case title = 13   // track and device names, section titles
    case display = 15 // tempo and song position
}

extension Font {
    static func ui(_ size: TypeSize, _ weight: Font.Weight = .regular) -> Font { .system(size: size.rawValue, weight: weight) }
}

func gainToDb(_ g: Float) -> Float { 20 * log10f(max(g, 1e-6)) }
func dbToGain(_ d: Float) -> Float { powf(10, d / 20) }

/// Rotary control: drag vertically, Shift for fine, double-click to reset,
/// double-click value readout to type a percentage (0-100).
struct Knob: View {
    var value: Double // 0...1
    var defaultValue: Double
    var label: String
    var text: String
    var size: CGFloat = 34
    var color: Color = Theme.accent
    var bipolar: Bool = false
    var styleOverride: KnobStyle? = nil
    var onChange: (Double) -> Void

    @Environment(\.isEnabled) private var enabled
    @State private var dragStart: Double?
    @State private var hovering = false
    @State private var editing = false
    @State private var editText = ""

    private var activeRange: (from: Double, to: Double) {
        if bipolar {
            let center = 0.5
            let lo = min(value, center)
            let hi = max(value, center)
            return (0.125 + 0.75 * lo, 0.125 + 0.75 * hi)
        }
        return (0.125, 0.125 + 0.75 * value)
    }

    var body: some View {
        let range = activeRange
        let active = enabled && (hovering || dragStart != nil)
        let knobStyle = styleOverride ?? ThemeStore.shared.knobStyle
        let angle = -135 + 270 * value
        VStack(spacing: 2) {
            ZStack {
                switch knobStyle {
                case .arc:
                    Circle().trim(from: 0.125, to: 0.875)
                        .stroke(active ? Theme.raised : Theme.slot, style: StrokeStyle(lineWidth: 3.5, lineCap: .round))
                        .rotationEffect(.degrees(90))
                    if bipolar {
                        Rectangle().fill(Theme.dim.opacity(0.6)).frame(width: 1, height: 4)
                            .offset(y: -size / 2)
                    }
                    Circle().trim(from: range.from, to: range.to)
                        .stroke(color.opacity(active ? 1.0 : 0.9), style: StrokeStyle(lineWidth: 3.5, lineCap: .round))
                        .rotationEffect(.degrees(90))
                    Rectangle().fill(active ? Color.white : Theme.text).frame(width: 2, height: size * 0.32)
                        .offset(y: -size * 0.16)
                        .rotationEffect(.degrees(angle))
                case .filledCap:
                    Circle().trim(from: 0.125, to: 0.875)
                        .stroke(Theme.well, style: StrokeStyle(lineWidth: 2.5, lineCap: .round))
                        .rotationEffect(.degrees(90))
                    Circle().trim(from: range.from, to: range.to)
                        .stroke(color.opacity(active ? 1.0 : 0.85), style: StrokeStyle(lineWidth: 2.5, lineCap: .round))
                        .rotationEffect(.degrees(90))
                    Circle()
                        .fill(active ? Theme.raised : Theme.slot)
                        .overlay(Circle().stroke(Theme.line, lineWidth: 1))
                        .frame(width: size * 0.72, height: size * 0.72)
                    Rectangle().fill(active ? Color.white : Theme.text)
                        .frame(width: 2, height: size * 0.24)
                        .offset(y: -size * 0.18)
                        .rotationEffect(.degrees(angle))
                case .dotRing:
                    Circle().trim(from: 0.125, to: 0.875)
                        .stroke(active ? Theme.raised : Theme.slot, style: StrokeStyle(lineWidth: 2, lineCap: .round))
                        .rotationEffect(.degrees(90))
                    if bipolar {
                        Rectangle().fill(Theme.dim.opacity(0.6)).frame(width: 1, height: 4)
                            .offset(y: -size / 2)
                    }
                    Circle().trim(from: range.from, to: range.to)
                        .stroke(color.opacity(active ? 0.9 : 0.65), style: StrokeStyle(lineWidth: 2, lineCap: .round))
                        .rotationEffect(.degrees(90))
                    Circle().fill(active ? Color.white : color)
                        .frame(width: max(5, size * 0.20), height: max(5, size * 0.20))
                        .offset(y: -size * 0.44)
                        .rotationEffect(.degrees(angle))
                }
            }
            .frame(width: size, height: size)
            .contentShape(Rectangle())
            .onHover { hovering = $0 }
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { g in
                        guard enabled else { return }
                        if dragStart == nil {
                            dragStart = value
                            NSCursor.resizeUpDown.push()
                        }
                        let fine = NSEvent.modifierFlags.contains(.shift) ? 0.2 : 1.0
                        onChange(min(max(dragStart! - Double(g.translation.height) / 150 * fine, 0), 1))
                    }
                    .onEnded { _ in
                        if dragStart != nil { NSCursor.pop() }
                        dragStart = nil
                    }
            )
            .onTapGesture(count: 2) {
                guard enabled else { return }
                onChange(defaultValue)
            }
            Text(label).font(.ui(.micro, .medium)).foregroundStyle(Theme.dim).lineLimit(1).minimumScaleFactor(0.8)
            if editing {
                TextField("", text: $editText)
                    .textFieldStyle(.plain)
                    .font(.ui(.micro).monospacedDigit())
                    .multilineTextAlignment(.center)
                    .frame(width: 44, height: 13)
                    .background(RoundedRectangle(cornerRadius: Radius.xs).fill(Theme.well))
                    .onSubmit {
                        if let pct = Double(editText.trimmingCharacters(in: .whitespaces)) {
                            onChange(min(max(pct / 100.0, 0), 1))
                        }
                        editing = false
                    }
                    .onExitCommand { editing = false }
            } else {
                Text(text).font(.ui(.micro).monospacedDigit()).foregroundStyle(Theme.text).lineLimit(1).minimumScaleFactor(0.8)
                    .onTapGesture(count: 2) {
                        guard enabled else { return }
                        editText = String(format: "%.0f", value * 100)
                        editing = true
                    }
            }
        }
        .opacity(enabled ? 1 : 0.45)
        .frame(width: max(size + 16, 50))
        .help("\(label): \(text). Drag to change, Shift for fine, double-click knob to reset, double-click value to enter %.")
    }
}

/// Peak meter for one channel, -60...0 dBFS, with optional peak-hold marker.
struct MeterBar: View {
    var level: Float
    var peak: Float = 0
    var body: some View {
        GeometryReader { g in
            let db = gainToDb(level)
            let frac = CGFloat(max(0, min(1, (db + 60) / 60)))
            let peakDb = gainToDb(peak)
            let peakFrac = CGFloat(max(0, min(1, (peakDb + 60) / 60)))
            ZStack(alignment: .bottom) {
                Rectangle().fill(Color.black.opacity(0.5))
                Rectangle()
                    .fill(db > -0.5 ? Theme.danger : (db > -6 ? Theme.accent : Theme.play))
                    .frame(height: g.size.height * frac)
                if peak > 0.001 {
                    Rectangle()
                        .fill(peakDb > -0.5 ? Theme.danger : Theme.text.opacity(0.85))
                        .frame(height: 1.5)
                        .offset(y: -g.size.height * peakFrac)
                }
            }
        }
        .frame(width: 5)
    }
}

/// Latched clip LED: red once the level went over 0 dBFS, until clicked.
struct ClipLED: View {
    let bus: BusStatus
    var body: some View {
        RoundedRectangle(cornerRadius: 1)
            .fill(bus.clipped ? Theme.danger : Color.black.opacity(0.5))
            .frame(height: 5)
            .contentShape(Rectangle())
            .onTapGesture { bus.clipped = false }
            .help(bus.clipped ? "This output went over 0 dBFS. Click to clear." : "Clip indicator: lights when this output goes over 0 dBFS")
    }
}

/// Gain reduction of the master limiter, drawn down from the top, 0...12 dB.
struct GainReductionBar: View {
    var db: Float
    var body: some View {
        GeometryReader { g in
            let frac = CGFloat(max(0, min(1, db / 12)))
            ZStack(alignment: .top) {
                Rectangle().fill(Color.black.opacity(0.5))
                Rectangle().fill(Theme.accent).frame(height: g.size.height * frac)
            }
        }
        .frame(width: 4)
        .help("Limiter gain reduction, 0 to 12 dB")
    }
}

/// Volume fader: -inf...+6 dB with 0 dB at 75% travel.
/// Drag vertically (Shift for fine), double-click for 0.0 dB.
struct Fader: View {
    var gain: Float
    var onChange: (Float) -> Void
    @Environment(\.isEnabled) private var enabled
    @State private var dragStart: CGFloat?

    // Piecewise dB mapping:
    //  0.00 -> -inf / -60 dB
    //  0.40 -> -24 dB
    //  0.75 ->   0 dB (unity gain)
    //  1.00 ->  +6 dB
    private func pos(_ g: Float) -> CGFloat {
        guard g > 0.001 else { return 0 }
        let db = Double(gainToDb(g))
        let p: Double
        if db <= -60 { p = 0 }
        else if db <= -24 { p = (db + 60) / 36 * 0.40 }
        else if db <= 0 { p = 0.40 + (db + 24) / 24 * 0.35 }
        else { p = min(1, 0.75 + db / 6 * 0.25) }
        return CGFloat(max(0, min(1, p)))
    }

    private func gain(_ p: CGFloat) -> Float {
        if p <= 0.005 { return 0 }
        let x = Double(max(0, min(1, p)))
        let db: Double
        if x <= 0.40 { db = -60 + (x / 0.40) * 36 }
        else if x <= 0.75 { db = -24 + ((x - 0.40) / 0.35) * 24 }
        else { db = ((x - 0.75) / 0.25) * 6 }
        return abs(db) < 0.05 ? 1.0 : dbToGain(Float(db))
    }

    var body: some View {
        GeometryReader { g in
            let h = g.size.height - 10
            let y = (1 - pos(gain)) * h
            let zeroY = (1 - 0.75) * h + 5
            ZStack(alignment: .top) {
                Rectangle().fill(Color.black.opacity(0.5)).frame(width: 3).frame(maxWidth: .infinity)
                Rectangle().fill(Theme.dim.opacity(0.7)).frame(width: 14, height: 1).offset(y: zeroY)
                RoundedRectangle(cornerRadius: 2).fill(Theme.text).frame(width: 22, height: 10).offset(y: y)
            }
            .contentShape(Rectangle())
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { v in
                        guard enabled else { return }
                        if dragStart == nil {
                            dragStart = pos(gain)
                            NSCursor.resizeUpDown.push()
                        }
                        let fine: CGFloat = NSEvent.modifierFlags.contains(.shift) ? 0.2 : 1.0
                        onChange(gain(max(0, min(1, dragStart! - v.translation.height / h * fine))))
                    }
                    .onEnded { _ in
                        if dragStart != nil { NSCursor.pop() }
                        dragStart = nil
                    }
            )
            .onTapGesture(count: 2) {
                guard enabled else { return }
                onChange(1)
            }
            .contextMenu {
                Button("Unity (0.0 dB)") { onChange(1) }
                Button("-6.0 dB") { onChange(dbToGain(-6)) }
                Button("-12.0 dB") { onChange(dbToGain(-12)) }
                Button("-inf (Silence)") { onChange(0) }
            }
            .help("Volume: drag vertically (Shift for fine), double-click for 0.0 dB")
        }
        .opacity(enabled ? 1 : 0.45)
        .frame(width: 26)
    }
}

/// Flat horizontal crossfader matching `Theme` with center detent, Shift fine-drag,
/// and double-click reset to 0.5.
struct HorizontalCrossfader: View {
    var value: Double // 0...1
    var tint: Color = Theme.accent
    var onChange: (Double) -> Void

    @Environment(\.isEnabled) private var enabled
    @State private var dragStart: Double?
    @State private var hovering = false

    var body: some View {
        GeometryReader { g in
            let w = max(1, g.size.width - 14)
            let x = CGFloat(min(max(value, 0), 1)) * w
            ZStack(alignment: .leading) {
                RoundedRectangle(cornerRadius: Radius.xs)
                    .fill(Theme.well)
                    .frame(height: 6)
                    .frame(maxWidth: .infinity)
                Rectangle()
                    .fill(Theme.dim.opacity(0.6))
                    .frame(width: 1, height: 14)
                    .offset(x: g.size.width / 2 - 0.5)
                RoundedRectangle(cornerRadius: Radius.xs)
                    .fill(enabled ? (hovering || dragStart != nil ? Color.white : tint) : Theme.dim.opacity(0.5))
                    .frame(width: 14, height: 16)
                    .offset(x: x)
            }
            .frame(maxHeight: .infinity)
            .contentShape(Rectangle())
            .onHover { hovering = $0 }
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { v in
                        guard enabled else { return }
                        if dragStart == nil {
                            dragStart = value
                            NSCursor.resizeLeftRight.push()
                        }
                        let fine = NSEvent.modifierFlags.contains(.shift) ? 0.2 : 1.0
                        onChange(min(max(dragStart! + Double(v.translation.width) / Double(w) * fine, 0), 1))
                    }
                    .onEnded { _ in
                        if dragStart != nil { NSCursor.pop() }
                        dragStart = nil
                    }
            )
            .onTapGesture(count: 2) {
                guard enabled else { return }
                onChange(0.5)
            }
        }
        .opacity(enabled ? 1 : 0.45)
        .frame(height: 20)
    }
}

// MARK: flat controls

/// The one button look: flat surface, lighter on hover, accent (or `tint`) when `active`.
struct FlatButtonStyle: ButtonStyle {
    var active = false
    var tint: Color = Theme.accent
    var compact = false

    func makeBody(configuration: Configuration) -> some View {
        FlatButtonBody(configuration: configuration, active: active, tint: tint, compact: compact)
    }
}

private struct FlatButtonBody: View {
    let configuration: ButtonStyleConfiguration
    let active: Bool
    let tint: Color
    let compact: Bool
    @State private var hover = false
    @Environment(\.isEnabled) private var enabled

    var body: some View {
        let fill: Color = active ? tint : (configuration.isPressed ? Theme.raised.opacity(0.7) : (hover && enabled ? Theme.raised : Theme.slot))
        configuration.label
            .font(.ui(compact ? .small : .body))
            .lineLimit(1)
            .padding(.horizontal, compact ? 5 : 8)
            .frame(minHeight: compact ? 18 : 22)
            .foregroundStyle(active ? Color.black : (enabled ? Theme.text : Theme.dim))
            .background(RoundedRectangle(cornerRadius: Theme.radius).fill(fill))
            .opacity(enabled ? 1 : 0.5)
            .contentShape(Rectangle())
            .onHover { hover = $0 }
    }
}

/// Bare icon button: dim, brighter with a surface on hover.
struct IconButtonStyle: ButtonStyle {
    var active = false
    func makeBody(configuration: Configuration) -> some View { IconButtonBody(configuration: configuration, active: active) }
}

private struct IconButtonBody: View {
    let configuration: ButtonStyleConfiguration
    let active: Bool
    @State private var hover = false
    @Environment(\.isEnabled) private var enabled
    var body: some View {
        configuration.label
            .font(.ui(.small, .semibold))
            .frame(minWidth: 20, minHeight: 20)
            .foregroundStyle(active ? Theme.accent : (hover && enabled ? Theme.text : Theme.dim))
            .background(RoundedRectangle(cornerRadius: Theme.radius).fill((hover && enabled) || configuration.isPressed ? Theme.raised : .clear))
            .opacity(enabled ? 1 : 0.45)
            .contentShape(Rectangle())
            .onHover { hover = $0 }
    }
}

/// A row of mutually exclusive choices.
struct Segmented<T: Hashable>: View {
    let items: [(value: T, title: String)]
    let selection: T
    let onSelect: (T) -> Void

    var body: some View {
        HStack(spacing: 1) {
            ForEach(items, id: \.value) { item in
                SegmentButton(title: item.title, on: item.value == selection) { onSelect(item.value) }
            }
        }
        .padding(2)
        .background(RoundedRectangle(cornerRadius: Theme.radius + 1).fill(Theme.well))
    }
}

private struct SegmentButton: View {
    let title: String
    let on: Bool
    let action: () -> Void
    @State private var hover = false
    @Environment(\.isEnabled) private var enabled

    var body: some View {
        Button(action: action) {
            Text(title).font(.ui(.body, on ? .semibold : .regular))
                .padding(.horizontal, 12)
                .frame(height: 20)
                .foregroundStyle(on || (hover && enabled) ? Theme.text : Theme.dim)
                .background(RoundedRectangle(cornerRadius: Theme.radius).fill(on ? Theme.raised : (hover && enabled ? Theme.slot : .clear)))
                .overlay(alignment: .bottom) {
                    if on { Rectangle().fill(Theme.accent).frame(height: 2).padding(.horizontal, 6) }
                }
                .opacity(enabled ? 1 : 0.45)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
    }
}

/// A value with a menu of choices: the menu is the system one, the field is flat.
struct PopupField: View {
    let title: String
    let items: [(title: String, checked: Bool)]
    var width: CGFloat?
    var compact = false
    let onPick: (Int) -> Void

    var body: some View {
        Button {
            MenuTarget.shared.show(items, onPick)
        } label: {
            HStack(spacing: 4) {
                Text(title).lineLimit(1)
                Spacer(minLength: 0)
                Image(systemName: "chevron.down").font(.ui(.micro, .semibold)).foregroundStyle(Theme.dim)
            }
            .frame(width: width.map { $0 - (compact ? 10 : 16) })
        }
        .buttonStyle(FlatButtonStyle(compact: compact))
    }
}

@MainActor
final class MenuTarget: NSObject {
    static let shared = MenuTarget()
    private var handler: ((Int) -> Void)?

    func show(_ items: [(title: String, checked: Bool)], _ onPick: @escaping (Int) -> Void) {
        let menu = NSMenu()
        for (i, it) in items.enumerated() {
            let mi = NSMenuItem(title: it.title, action: #selector(pick(_:)), keyEquivalent: "")
            mi.target = self
            mi.tag = i
            mi.state = it.checked ? .on : .off
            menu.addItem(mi)
        }
        handler = onPick
        menu.popUp(positioning: menu.items.first { $0.state == .on }, at: NSEvent.mouseLocation, in: nil)
        handler = nil
    }

    @objc private func pick(_ item: NSMenuItem) { handler?(item.tag) }
}

/// On/off with a square light and a label.
struct LEDToggle: View {
    let label: String
    let on: Bool
    let action: () -> Void
    @State private var hover = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 6) {
                RoundedRectangle(cornerRadius: 2).fill(on ? Theme.accent : Theme.well)
                    .overlay(RoundedRectangle(cornerRadius: 2).stroke(hover ? Theme.text.opacity(0.6) : Theme.raised, lineWidth: 1))
                    .frame(width: 12, height: 12)
                Text(label).font(.ui(.body)).foregroundStyle(Theme.text)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
    }
}

extension View {
    /// Flat inset text field.
    func flatField(_ size: TypeSize = .body) -> some View {
        textFieldStyle(.plain)
            .font(.ui(size))
            .padding(.horizontal, 6)
            .frame(height: 22)
            .background(RoundedRectangle(cornerRadius: Theme.radius).fill(Theme.well))
    }

    /// Lighter surface while the pointer is over the view.
    func hoverHighlight(_ color: Color = Color.white.opacity(0.06)) -> some View { modifier(HoverHighlight(color: color)) }
}

private struct HoverHighlight: ViewModifier {
    let color: Color
    @State private var hover = false
    func body(content: Content) -> some View {
        content.overlay(hover ? color : .clear).onHover { hover = $0 }
    }
}

struct SmallButton: View {
    var label: String
    var on: Bool
    var onColor: Color
    var action: () -> Void
    @State private var hover = false
    @Environment(\.isEnabled) private var enabled
    var body: some View {
        Button(action: action) {
            Text(label).font(.ui(.small, .bold))
                .frame(width: 24, height: 16)
                .background(on ? onColor : (hover && enabled ? Theme.raised : Theme.slot))
                .foregroundStyle(on ? Color.black : (hover && enabled ? Theme.text : Theme.dim))
                .clipShape(RoundedRectangle(cornerRadius: Radius.xs))
                .opacity(enabled ? 1 : 0.45)
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
    }
}
