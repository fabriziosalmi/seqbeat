import SwiftUI

/// EQ Eight's response, from the engine's own filter designs (RBJ cookbook biquads, the 48 dB
/// cuts as four Butterworth sections with the band's Q on the resonant one), so the curve
/// shows what plays.
enum EqEightResponse {
    struct Section {
        var b0, b1, b2, a0, a1, a2: Double
    }

    static let bands = 8
    static let perBand = 5
    static let channel = 40
    static let output = 41
    static let scale = 42
    /// Band types, as the engine numbers them.
    static let lowCut48 = 0, lowCut12 = 1, lowShelf = 2, bell = 3, notch = 4, highShelf = 5, highCut12 = 6, highCut48 = 7
    static let qBW8: [Double] = [0.509_795_6, 0.601_344_9, 0.899_976_2, 2.562_915_4]

    static func hasGain(_ type: Int) -> Bool { [lowShelf, bell, highShelf].contains(type) }

    static func sections(type: Int, f: Double, gain: Double, q: Double, sr: Double) -> [Section] {
        func pre(_ q: Double) -> (c: Double, a: Double) {
            let w = 2 * Double.pi * min(max(f, 10), sr * 0.49) / sr
            return (cos(w), sin(w) / (2 * max(q, 0.05)))
        }
        func lp(_ q: Double) -> Section {
            let (c, a) = pre(q), b = (1 - c) / 2
            return Section(b0: b, b1: 1 - c, b2: b, a0: 1 + a, a1: -2 * c, a2: 1 - a)
        }
        func hp(_ q: Double) -> Section {
            let (c, a) = pre(q), b = (1 + c) / 2
            return Section(b0: b, b1: -(1 + c), b2: b, a0: 1 + a, a1: -2 * c, a2: 1 - a)
        }
        let A = pow(10, gain / 40)
        switch type {
        case lowCut48, highCut48:
            return qBW8.enumerated().map { i, qi in
                let qq = i == 3 ? qi * q / 0.707_106_78 : qi
                return type == lowCut48 ? hp(qq) : lp(qq)
            }
        case lowCut12: return [hp(q)]
        case highCut12: return [lp(q)]
        case notch:
            let (c, a) = pre(q)
            return [Section(b0: 1, b1: -2 * c, b2: 1, a0: 1 + a, a1: -2 * c, a2: 1 - a)]
        case bell:
            let (c, a) = pre(q)
            return [Section(b0: 1 + a * A, b1: -2 * c, b2: 1 - a * A, a0: 1 + a / A, a1: -2 * c, a2: 1 - a / A)]
        case lowShelf:
            let (c, a) = pre(q), s = 2 * A.squareRoot() * a
            return [Section(b0: A * ((A + 1) - (A - 1) * c + s), b1: 2 * A * ((A - 1) - (A + 1) * c), b2: A * ((A + 1) - (A - 1) * c - s),
                            a0: (A + 1) + (A - 1) * c + s, a1: -2 * ((A - 1) + (A + 1) * c), a2: (A + 1) + (A - 1) * c - s)]
        default:
            let (c, a) = pre(q), s = 2 * A.squareRoot() * a
            return [Section(b0: A * ((A + 1) + (A - 1) * c + s), b1: -2 * A * ((A - 1) + (A + 1) * c), b2: A * ((A + 1) + (A - 1) * c - s),
                            a0: (A + 1) - (A - 1) * c + s, a1: 2 * ((A - 1) - (A + 1) * c), a2: (A + 1) - (A - 1) * c - s)]
        }
    }

    /// Gain in dB of sections `s` at `f`.
    static func db(_ s: [Section], f: Double, sr: Double) -> Double {
        let w = 2 * Double.pi * f / sr
        var total = 0.0
        for x in s {
            let nr = x.b0 + x.b1 * cos(w) + x.b2 * cos(2 * w), ni = -(x.b1 * sin(w) + x.b2 * sin(2 * w))
            let dr = x.a0 + x.a1 * cos(w) + x.a2 * cos(2 * w), di = -(x.a1 * sin(w) + x.a2 * sin(2 * w))
            total += 10 * log10(max((nr * nr + ni * ni) / max(dr * dr + di * di, 1e-30), 1e-30))
        }
        return total
    }

    /// Whether band `b` plays, as the engine decides: on, and not a bell or shelf at 0 dB.
    static func plays(_ p: [Float], _ b: Int) -> Bool {
        let i = b * perBand, type = Int(p[i + 1].rounded())
        return p[i] >= 0.5 && !(hasGain(type) && p[i + 3] * p[scale] == 0)
    }

    static func band(_ p: [Float], _ b: Int, sr: Double) -> [Section] {
        let i = b * perBand
        return sections(type: Int(p[i + 1].rounded()), f: Double(p[i + 2]), gain: Double(p[i + 3] * p[scale]), q: Double(p[i + 4]), sr: sr)
    }

    /// The whole EQ's gain in dB at `f`: the bands that play, then Output.
    static func gainDb(_ p: [Float], f: Double, sr: Double) -> Double {
        guard p.count > scale else { return 0 }
        var g = Double(p[output])
        for b in 0..<bands where plays(p, b) { g += db(band(p, b, sr: sr), f: f, sr: sr) }
        return g
    }
}

/// EQ Eight's card body: its response with a handle per band (drag it: across for the
/// frequency, up and down for the gain), the band picker, the picked band's controls, and
/// the channel, Output and Scale.
struct EqEightBody: View {
    @Environment(Project.self) private var project
    @Environment(Status.self) private var status
    let track: TrackModel
    let device: DeviceModel
    let spec: DeviceSpec
    @State private var band = 0
    @State private var drag: EqEightDrag?

    static let width: CGFloat = 540
    static let height: CGFloat = 120
    static let range = 18.0

    private var sr: Double { Double(status.sampleRate > 0 ? status.sampleRate : 48000) }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            curve
            HStack(spacing: 4) {
                ForEach(0..<EqEightResponse.bands, id: \.self) { b in bandButton(b) }
                Spacer(minLength: 8)
                Text(channelName).font(.ui(.micro)).foregroundStyle(Theme.dim)
            }
            .frame(width: Self.width)
            HStack(alignment: .top, spacing: 10) {
                let i = band * EqEightResponse.perBand
                let bandOn = device.params[i] >= 0.5
                VStack(alignment: .leading, spacing: 6) {
                    LEDToggle(label: "Band \(band + 1)", on: bandOn) {
                        project.setParam(track, device, i, bandOn ? 0 : 1)
                    }
                    choice(i + 1).opacity(bandOn ? 1 : 0.45)
                }
                knob(i + 2).opacity(bandOn ? 1 : 0.45)
                knob(i + 3).opacity(!bandOn ? 0.3 : (EqEightResponse.hasGain(Int(device.params[i + 1].rounded())) ? 1 : 0.35))
                knob(i + 4).opacity(bandOn ? 1 : 0.45)
                Spacer(minLength: 0)
                choice(EqEightResponse.channel)
                knob(EqEightResponse.output)
                knob(EqEightResponse.scale)
            }
            .frame(width: Self.width)
        }
    }

    private var channelName: String {
        let c = Int(device.params[EqEightResponse.channel].rounded())
        return c == 0 ? "" : "on the \(["", "left", "right", "mid", "side"][min(max(c, 0), 4)]) signal"
    }

    // MARK: curve

    static func x(_ f: Double, _ w: CGFloat) -> CGFloat { CGFloat(log(f / 20) / log(1000)) * w }
    static func freq(_ x: CGFloat, _ w: CGFloat) -> Double { 20 * pow(1000, Double(min(max(x / w, 0), 1))) }
    static func y(_ db: Double, _ h: CGFloat) -> CGFloat { h / 2 - CGFloat(min(max(db, -range), range) / range) * (h / 2 - 4) }
    static func dbAt(_ y: CGFloat, _ h: CGFloat) -> Double { Double((h / 2 - y) / (h / 2 - 4)) * range }
    private func x(_ f: Double, _ w: CGFloat) -> CGFloat { Self.x(f, w) }
    private func freq(_ x: CGFloat, _ w: CGFloat) -> Double { Self.freq(x, w) }
    private func y(_ db: Double, _ h: CGFloat) -> CGFloat { Self.y(db, h) }
    private func dbAt(_ y: CGFloat, _ h: CGFloat) -> Double { Self.dbAt(y, h) }

    /// Where band `b`'s handle sits: at its frequency, at its gain (or, for a cut or a
    /// notch, on its own curve there).
    static func handle(_ p: [Float], _ b: Int, sr: Double, _ w: CGFloat = width, _ h: CGFloat = height) -> CGPoint {
        let i = b * EqEightResponse.perBand
        let f = Double(p[i + 2]), type = Int(p[i + 1].rounded())
        let g = EqEightResponse.hasGain(type) ? Double(p[i + 3] * p[EqEightResponse.scale]) : EqEightResponse.db(EqEightResponse.band(p, b, sr: sr), f: f, sr: sr)
        return CGPoint(x: x(f, w), y: y(g, h))
    }
    private func handle(_ b: Int, _ w: CGFloat, _ h: CGFloat) -> CGPoint { Self.handle(device.params, b, sr: sr, w, h) }

    private var curve: some View {
        let p = device.params, sr = sr, picked = band
        return Canvas { ctx, size in
            let (w, h) = (size.width, size.height)
            for f in [50.0, 100, 200, 500, 1000, 2000, 5000, 10000] {
                let gx = x(f, w)
                ctx.stroke(Path { $0.move(to: CGPoint(x: gx, y: 0)); $0.addLine(to: CGPoint(x: gx, y: h)) },
                           with: .color(Theme.line.opacity([100.0, 1000, 10000].contains(f) ? 0.9 : 0.45)), lineWidth: 1)
            }
            for db in [-12.0, -6, 0, 6, 12] {
                let gy = y(db, h)
                ctx.stroke(Path { $0.move(to: CGPoint(x: 0, y: gy)); $0.addLine(to: CGPoint(x: w, y: gy)) },
                           with: .color(db == 0 ? Theme.dim.opacity(0.35) : Theme.line.opacity(0.7)), lineWidth: 1)
            }
            for (f, t) in [(100.0, "100"), (1000, "1k"), (10000, "10k")] {
                ctx.draw(Text(t).font(.system(size: 9)).foregroundColor(Theme.dim), at: CGPoint(x: x(f, w) + 3, y: h - 7), anchor: .leading)
            }
            for db in [12.0, -12] {
                ctx.draw(Text(db > 0 ? "+12" : "-12").font(.system(size: 9)).foregroundColor(Theme.dim), at: CGPoint(x: 4, y: y(db, h)), anchor: .leading)
            }
            var line = Path()
            let n = 240
            for k in 0...n {
                let f = 20 * pow(1000, Double(k) / Double(n))
                let pt = CGPoint(x: x(f, w), y: y(EqEightResponse.gainDb(p, f: f, sr: sr), h))
                if k == 0 { line.move(to: pt) } else { line.addLine(to: pt) }
            }
            if p.count > EqEightResponse.scale && EqEightResponse.plays(p, picked) {
                let secs = EqEightResponse.band(p, picked, sr: sr)
                var bandLine = Path()
                for k in 0...n {
                    let f = 20 * pow(1000, Double(k) / Double(n))
                    let pt = CGPoint(x: x(f, w), y: y(EqEightResponse.db(secs, f: f, sr: sr), h))
                    if k == 0 { bandLine.move(to: pt) } else { bandLine.addLine(to: pt) }
                }
                var bandFill = bandLine
                bandFill.addLine(to: CGPoint(x: w, y: h / 2))
                bandFill.addLine(to: CGPoint(x: 0, y: h / 2))
                bandFill.closeSubpath()
                ctx.fill(bandFill, with: .color(Theme.text.opacity(0.06)))
                ctx.stroke(bandLine, with: .color(Theme.text.opacity(0.45)), style: StrokeStyle(lineWidth: 1, dash: [3, 2]))
            }
            var fill = line
            fill.addLine(to: CGPoint(x: w, y: h / 2))
            fill.addLine(to: CGPoint(x: 0, y: h / 2))
            fill.closeSubpath()
            ctx.fill(fill, with: .color(Theme.accent.opacity(0.12)))
            ctx.stroke(line, with: .color(Theme.accent), lineWidth: 1.5)
            for b in 0..<EqEightResponse.bands where p[b * EqEightResponse.perBand] >= 0.5 {
                let c = handle(b, w, h)
                let r: CGFloat = b == picked ? 7 : 5.5
                let dot = Path(ellipseIn: CGRect(x: c.x - r, y: c.y - r, width: 2 * r, height: 2 * r))
                ctx.fill(dot, with: .color(b == picked ? Theme.accent : Theme.slot))
                ctx.stroke(dot, with: .color(b == picked ? Theme.text : Theme.dim), lineWidth: 1)
                ctx.draw(Text("\(b + 1)").font(.system(size: 8, weight: .bold)).foregroundColor(b == picked ? .black : Theme.text), at: c)
            }
        }
        .frame(width: Self.width, height: Self.height)
        .background(RoundedRectangle(cornerRadius: Theme.radius).fill(Theme.well))
        .clipShape(RoundedRectangle(cornerRadius: Theme.radius))
        .contentShape(Rectangle())
        .gesture(DragGesture(minimumDistance: 0).onChanged(dragged).onEnded { _ in drag = nil })
        .help("Drag a band's handle: across for its frequency, up and down for its gain")
    }

    private func dragged(_ v: DragGesture.Value) {
        if drag == nil {
            guard let d = EqEightDrag(device.params, start: v.startLocation, sr: sr) else { return }
            drag = d
            band = d.band
        }
        // A click picks the band and changes nothing.
        guard let d = drag, v.translation != .zero else { return }
        project.setParams(track, device, d.values(device.params, at: v.location, specs: spec.params), key: d.key(device))
    }

    // MARK: controls

    private func bandButton(_ b: Int) -> some View {
        let i = b * EqEightResponse.perBand
        let on = device.params[i] >= 0.5
        let typeName = spec.params[i + 1].format(device.params[i + 1])
        let freqName = spec.params[i + 2].format(device.params[i + 2])
        return Button { band = b } label: {
            Text("\(b + 1)")
                .font(.ui(.small, .semibold))
                .foregroundStyle(b == band ? Color.black : on ? Theme.text : Theme.dim)
                .frame(width: 26, height: 20)
                .background(RoundedRectangle(cornerRadius: Theme.radius).fill(b == band ? Theme.accent : on ? Theme.raised : Theme.well))
        }
        .buttonStyle(.plain)
        .help("Band \(b + 1): \(typeName), \(freqName)" + (on ? "" : " (off)"))
    }

    private func knob(_ i: Int) -> some View {
        let p = spec.params[i], v = device.params[i]
        return Knob(value: p.position(of: v), defaultValue: p.position(of: p.def), label: p.name, text: p.format(v), bipolar: p.min < 0 && p.max > 0) { pos in
            project.setParam(track, device, i, p.value(at: pos))
        }
        .frame(width: 50)
    }

    private func choice(_ i: Int) -> some View {
        let p = spec.params[i], v = device.params[i]
        return VStack(alignment: .leading, spacing: 2) {
            Text(p.name).font(.ui(.micro)).foregroundStyle(Theme.dim).lineLimit(1)
            PopupField(title: p.format(v), items: p.choices.indices.map { (p.choices[$0], Float($0) == v) },
                       width: 104, compact: true) { project.setParam(track, device, i, Float($0)) }
        }
        .frame(width: 104, alignment: .leading)
    }
}

/// A handle being dragged on EQ Eight's curve.
struct EqEightDrag {
    let band: Int
    /// From the pointer to the handle's centre where the drag began: the handle keeps that
    /// offset instead of jumping to the pointer.
    let grab: CGSize

    /// The nearest switched-on band within 14 points of `start`, or nil.
    init?(_ p: [Float], start: CGPoint, sr: Double) {
        let near = (0..<EqEightResponse.bands).filter { p[$0 * EqEightResponse.perBand] >= 0.5 }
            .map { b -> (Int, CGPoint) in (b, EqEightBody.handle(p, b, sr: sr)) }
            .min { hypot($0.1.x - start.x, $0.1.y - start.y) < hypot($1.1.x - start.x, $1.1.y - start.y) }
        guard let near, hypot(near.1.x - start.x, near.1.y - start.y) <= 14 else { return nil }
        band = near.0
        grab = CGSize(width: near.1.x - start.x, height: near.1.y - start.y)
    }

    /// The band's frequency, and its gain if its type has one, with the pointer at `location`.
    func values(_ p: [Float], at location: CGPoint, specs: [ParamSpec]) -> [(Int, Float)] {
        let i = band * EqEightResponse.perBand
        let at = CGPoint(x: location.x + grab.width, y: location.y + grab.height)
        var out = [(i + 2, specs[i + 2].clamp(Float(EqEightBody.freq(at.x, EqEightBody.width))))]
        if EqEightResponse.hasGain(Int(p[i + 1].rounded())) {
            let s = p[EqEightResponse.scale]
            let g = EqEightBody.dbAt(at.y, EqEightBody.height) / Double(abs(s) > 0.01 ? s : 1)
            out.append((i + 3, specs[i + 3].clamp((Float(g) * 10).rounded() / 10)))
        }
        return out
    }

    /// One drag is one undo step: its changes share this key.
    func key(_ d: DeviceModel) -> String { "eq8-handle-\(d.id)-\(band)" }
}
