import Foundation

/// A Live device as SeqBeat plays it: one of SeqBeat's own effects with its values (by
/// parameter index, already within the effect's ranges), whether it is switched on, and
/// what of Live's device does not carry over.
struct MappedDevice {
    let effect: String
    var values: [Int: Float] = [:]
    var on = true
    var notes: [String] = []
    /// Live's device passes its input unchanged as set (at Dry/Wet 0): nothing to add.
    var neutral = false
}

/// Reads a Live device's parameters. Inside a rack that plays one chain, a parameter that
/// a macro drives takes the macro's value through the mapping's range (the value Live
/// stores for a mapped parameter does not follow the macro). At the ends of the range the
/// value is exact; between them Live does not document the law: a gain Live keeps as a
/// linear factor is taken as moving evenly in dB, a frequency evenly in octaves, any other
/// value evenly in Live's units.
struct LiveParams {
    let device: XMLElement
    /// The enclosing rack's macro values (0 to 127), when there is one.
    var macros: [Double]?

    func num(_ name: String) -> Double? {
        guard let e = device.at(name) else { return nil }
        if let macros, let v = Self.macroValue(e, macros) { return v }
        return e.num("Manual")
    }

    /// A gain Live keeps as a linear factor, in dB.
    func gainDb(_ name: String) -> Double? {
        guard let e = device.at(name) else { return nil }
        if let macros, let (lo, hi, t) = Self.macroPosition(e, macros), lo > 0, hi > 0 {
            return Self.db(lo) + (Self.db(hi) - Self.db(lo)) * t
        }
        return e.num("Manual").map(Self.db)
    }

    /// A frequency in Hz.
    func freqHz(_ name: String) -> Double? {
        guard let e = device.at(name) else { return nil }
        if let macros, let (lo, hi, t) = Self.macroPosition(e, macros), lo > 0, hi > 0 {
            return lo * pow(hi / lo, t)
        }
        return e.num("Manual")
    }

    func bool(_ name: String) -> Bool? {
        guard let e = device.at(name) else { return nil }
        if let macros, let v = Self.macroValue(e, macros) { return v >= 0.5 }
        return e.val("Manual").map { $0 == "true" }
    }

    /// A macro mapping is stored on the parameter as KeyMidi on channel 16, with the macro's
    /// index as the controller and the range in MidiControllerRange.
    static func macroValue(_ e: XMLElement, _ macros: [Double]) -> Double? {
        macroPosition(e, macros).map { $0.lo + ($0.hi - $0.lo) * $0.t }
    }

    /// The mapping's range and where the macro sits in it, 0 to 1.
    static func macroPosition(_ e: XMLElement, _ macros: [Double]) -> (lo: Double, hi: Double, t: Double)? {
        guard e.val("KeyMidi/Channel") == "16", let n = e.num("KeyMidi/NoteOrController").map(Int.init), macros.indices.contains(n),
              let lo = e.num("MidiControllerRange/Min"), let hi = e.num("MidiControllerRange/Max") else { return nil }
        return (lo, hi, min(max(macros[n] / 127, 0), 1))
    }

    /// Whether a macro drives this device's parameter `e` from between its ends.
    static func betweenEnds(_ e: XMLElement, _ macros: [Double]) -> Bool {
        guard let t = macroPosition(e, macros)?.t else { return false }
        return t > 0 && t < 1
    }

    /// Whether any parameter in `e`, at any depth, is driven from between its ends.
    static func anyBetweenEnds(_ e: XMLElement, _ macros: [Double]) -> Bool {
        (e.children ?? []).contains { c in
            guard let c = c as? XMLElement else { return false }
            return betweenEnds(c, macros) || anyBetweenEnds(c, macros)
        }
    }

    static func db(_ lin: Double) -> Double { 20 * log10(max(lin, 1e-12)) }
}

@MainActor
enum LiveDeviceMap {
    /// The Live devices SeqBeat has an effect for.
    static let mapped: Set<String> = ["FilterEQ3", "StereoGain", "Limiter", "Compressor2", "Saturator", "DrumBuss", "Delay", "AutoFilter", "Eq8", "MultibandDynamics", "Reverb", "Overdrive"]

    /// Live devices whose Dry/Wet at 0 makes them pass their input unchanged.
    static let dryWetDevices: Set<String> = ["Compressor2", "Saturator", "DrumBuss", "Delay", "Overdrive"]

    static func db(_ lin: Double) -> Double { LiveParams.db(lin) }

    /// Live's device, as one of SeqBeat's effects; nil for a device SeqBeat has none for.
    /// For a device that becomes more than one effect, the first.
    static func map(_ d: XMLElement, macros: [Double]? = nil) -> MappedDevice? {
        devices(d, macros: macros)?.first
    }

    /// Live's device as SeqBeat's effects, in order: one, or for an EQ Eight in L/R or M/S
    /// mode, one for each side that has a band to play. Nil for a device SeqBeat has none for.
    static func devices(_ d: XMLElement, macros: [Double]? = nil) -> [MappedDevice]? {
        let p = LiveParams(device: d, macros: macros)
        let name = d.name ?? ""
        var ms: [MappedDevice]
        switch name {
        case "FilterEQ3": ms = [eq3(p)]
        case "StereoGain": ms = [utility(p)]
        case "Limiter": ms = [limiter(p)]
        case "Compressor2": ms = [compressor(p)]
        case "Saturator": ms = [saturator(p)]
        case "DrumBuss": ms = [drumBuss(p)]
        case "Delay": ms = [delay(p)]
        case "AutoFilter": ms = [autoFilter(p)]
        case "Eq8": ms = eq8(p)
        case "MultibandDynamics": ms = [multiband(p)]
        case "Reverb": ms = [reverb(p)]
        case "Overdrive": ms = [overdrive(p)]
        default: return nil
        }
        let on = p.bool("On") ?? true
        let neutral = (dryWetDevices.contains(name) && p.num("DryWet") == 0) || (name == "Reverb" && p.num("MixDirect") == 0)
        let assumed = macros.map { LiveParams.anyBetweenEnds(d, $0) } ?? false
        return ms.enumerated().map { i, m in
            var m = m
            m.on = on
            m.neutral = neutral
            if assumed && i == 0 {
                m.notes.append("\(m.effect): a value a macro sets between the ends of its range follows an assumed law (gains evenly in dB, frequencies in octaves)")
            }
            return clamped(m)
        }
    }

    /// Each value within its effect's range, as the effect's knob can show it.
    private static func clamped(_ m: MappedDevice) -> MappedDevice {
        guard let spec = Engine.shared.catalog.first(where: { $0.name == m.effect }) else { return m }
        var m = m
        for (i, v) in m.values {
            guard spec.params.indices.contains(i) else { m.values[i] = nil; continue }
            let s = spec.params[i]
            m.values[i] = min(max(v.isFinite ? v : s.def, s.min), s.max)
        }
        return m
    }

    // MARK: devices

    /// EQ Three: band gains are linear in Live; a band switched off, or at -70 dB or less,
    /// is killed. Live's Slope 0 and 1 are taken as 24 and 48 dB (an assumption from the
    /// order of its buttons).
    static func eq3(_ p: LiveParams) -> MappedDevice {
        var m = MappedDevice(effect: "EQ Three")
        for (i, (gain, on)) in [("GainLo", "LowOn"), ("GainMid", "MidOn"), ("GainHi", "HighOn")].enumerated() {
            let g = p.gainDb(gain) ?? 0
            m.values[i] = (p.bool(on) ?? true) && g > -69.9 ? Float(g) : -60
        }
        if let f = p.freqHz("FreqLo") { m.values[3] = Float(f) }
        if let f = p.freqHz("FreqHi") { m.values[4] = Float(f) }
        m.values[5] = Float((p.num("Slope") ?? 0) >= 0.5 ? 1 : 0)
        return m
    }

    /// Utility: Live 12 keeps the gain linear in Gain; a set in Legacy Mode keeps it in dB
    /// in LegacyGain. Mono is a width of 0.
    static func utility(_ p: LiveParams) -> MappedDevice {
        var m = MappedDevice(effect: "Utility")
        let g = p.bool("LegacyMode") == true ? (p.num("LegacyGain") ?? 0) : (p.gainDb("Gain") ?? 0)
        m.values[0] = Float(g)
        m.values[1] = p.bool("Mute") == true ? 1 : 0
        m.values[2] = Float(p.num("Balance") ?? 0)
        m.values[3] = p.bool("Mono") == true ? 0 : Float(p.num("StereoWidth") ?? 1)
        m.values[4] = p.bool("PhaseInvertL") == true ? 1 : 0
        m.values[5] = p.bool("PhaseInvertR") == true ? 1 : 0
        m.values[6] = p.bool("BassMono") == true ? 1 : 0
        if let f = p.freqHz("BassMonoFrequency") { m.values[7] = Float(f) }
        if let c = p.num("ChannelMode"), c != 1 { m.notes.append("Utility: a single-channel mode is played as stereo") }
        if p.bool("DcFilter") == true { m.notes.append("Utility: the DC filter is not played") }
        return m
    }

    /// Limiter: as the master's (see masterLimiter): Maximize turns the knobs into a
    /// threshold and an output; Lookahead 0, 1, 2 is 1.5, 3, 6 ms and Mode 2 is True Peak
    /// (both from the manual's order). The release is not carried over.
    static func limiter(_ p: LiveParams) -> MappedDevice {
        var m = MappedDevice(effect: "Limiter")
        if p.bool("Maximize") == true {
            m.values[0] = Float(0 - (p.num("MaximizeThreshold") ?? 0))
            m.values[1] = Float(p.num("MaximizeOutput") ?? -0.3)
        } else {
            m.values[0] = Float(p.num("Gain") ?? 0)
            m.values[1] = Float(p.num("Ceiling") ?? -0.3)
        }
        m.values[3] = Float(min(max((p.num("Lookahead") ?? 1).rounded(), 0), 2))
        let mode = Int(p.num("Mode") ?? 0)
        m.values[4] = mode == 2 ? 1 : 0
        m.notes.append("Limiter: Live's release is not carried over (100 ms)")
        if mode == 1 { m.notes.append("Limiter: Soft Clip mode is played as Standard") }
        if let r = p.num("Routing"), r != 0 { m.notes.append("Limiter: M/S routing is played as L/R") }
        return m
    }

    /// Compressor: Live keeps the threshold linear; its Gain is the makeup.
    static func compressor(_ p: LiveParams) -> MappedDevice {
        var m = MappedDevice(effect: "Compressor")
        m.values[0] = Float(p.gainDb("Threshold") ?? 0)
        let ratio = p.num("Ratio") ?? 1
        m.values[1] = Float(ratio)
        m.values[2] = Float(p.num("Attack") ?? 5)
        m.values[3] = Float(p.num("Release") ?? 120)
        m.values[4] = Float(p.num("Gain") ?? 0)
        m.values[5] = Float(p.num("DryWet") ?? 1)
        if ratio > 20 { m.notes.append("Compressor: a ratio over 20:1 is played at 20:1") }
        if p.bool("GainCompensation") == true { m.notes.append("Compressor: Live's automatic makeup is not played") }
        if p.bool("AutoReleaseControlOnOff") == true { m.notes.append("Compressor: Auto Release is played as the stored release") }
        if (p.num("Knee") ?? 0) > 0 { m.notes.append("Compressor: the soft knee is not played") }
        if (p.num("LookAhead") ?? 0) > 0 { m.notes.append("Compressor: lookahead is not played") }
        if (p.num("Model") ?? 0) != 0 { m.notes.append("Compressor: Live's RMS or expander model is played as peak compression") }
        return m
    }

    /// Saturator: the first six of Live's curves, in its manual's order (an assumption).
    static func saturator(_ p: LiveParams) -> MappedDevice {
        var m = MappedDevice(effect: "Saturator")
        m.values[0] = Float(p.num("PreDrive") ?? 0)
        let type = Int(p.num("Type") ?? 0)
        m.values[1] = Float(type < 6 ? type : 0)
        m.values[2] = Float(p.num("PostDrive") ?? 0)
        m.values[3] = Float(p.num("DryWet") ?? 1)
        if type >= 6 { m.notes.append("Saturator: the Waveshaper and Bass Shaper curves are played as Analog Clip") }
        if p.bool("ColorOn") == true, (p.num("ColorDepth") ?? 0) != 0 { m.notes.append("Saturator: Color is not played") }
        return m
    }

    /// Drum Buss: one to one; trim and output are linear in Live.
    static func drumBuss(_ p: LiveParams) -> MappedDevice {
        var m = MappedDevice(effect: "Drum Buss")
        m.values[0] = Float(p.gainDb("InputTrim") ?? 0)
        m.values[1] = p.bool("EnableCompression") == true ? 1 : 0
        m.values[2] = Float(p.num("DriveAmount") ?? 0.2)
        m.values[3] = Float(p.num("CrunchAmount") ?? 0)
        m.values[4] = Float(p.freqHz("DampingFrequency") ?? 20_000)
        m.values[5] = Float(p.num("TransientShaping") ?? 0)
        m.values[6] = Float(p.num("BoomAmount") ?? 0)
        m.values[7] = Float(p.freqHz("BoomFrequency") ?? 60)
        m.values[8] = Float(p.num("BoomDecay") ?? 0.5)
        m.values[9] = Float(p.num("DryWet") ?? 1)
        m.values[10] = Float(p.gainDb("OutputGain") ?? 0)
        if (p.num("DriveType") ?? 0) != 0 { m.notes.append("Drum Buss: Live's Medium and Hard drive types are played as one drive") }
        return m
    }

    /// Delay: the left time; synced, Live's sixteenths choices are taken as 1, 2, 3, 4, 5,
    /// 6, 8, 16 (an assumption from its menu). Live's band-pass filter becomes the tone
    /// low-pass at the band's top edge.
    static func delay(_ p: LiveParams) -> MappedDevice {
        var m = MappedDevice(effect: "Delay")
        let choices: [Float] = [1, 2, 3, 4, 5, 6, 8, 16]
        if p.bool("DelayLine_SyncL") ?? true {
            let i = Int(p.num("DelayLine_SyncedSixteenthL") ?? 2)
            m.values[0] = choices[min(max(i, 0), choices.count - 1)]
        } else {
            // The unit of Live's free delay time is not documented: the default stays.
            m.notes.append("Delay: a free (unsynced) time is not carried over: 3 sixteenths")
        }
        m.values[1] = Float(p.num("Feedback") ?? 0.45)
        m.values[2] = p.bool("DelayLine_PingPong") == true ? 1 : 0
        if p.bool("Filter_On") ?? false {
            let f = p.freqHz("Filter_Frequency") ?? 1000, bw = p.num("Filter_Bandwidth") ?? 2
            m.values[3] = Float(f * pow(2, bw / 2))
            m.notes.append("Delay: Live's band-pass filter is played as a low-pass")
        } else {
            m.values[3] = 20_000
        }
        m.values[4] = Float(p.num("DryWet") ?? 0.3)
        if (p.num("Modulation_AmountTime") ?? 0) > 0 || (p.num("Modulation_AmountFilter") ?? 0) > 0 {
            m.notes.append("Delay: modulation is not played")
        }
        return m
    }

    /// Auto Filter (Live 12): filter types 0 to 3 are taken as low-pass, high-pass,
    /// band-pass and notch; the cutoff (20 to 135) as a MIDI note number; the envelope
    /// amount (ModHub, -127 to 127) and the LFO amount (0 to 30) scaled to SeqBeat's ranges.
    /// All assumptions: Live does not document its stored units.
    static func autoFilter(_ p: LiveParams) -> MappedDevice {
        var m = MappedDevice(effect: "Auto Filter")
        let type = Int(p.num("FilterType") ?? 0)
        m.values[0] = [0: 0, 1: 2, 2: 1, 3: 3][type].map(Float.init) ?? 0
        if type > 3 { m.notes.append("Auto Filter: Live's morph, comb and other filter types are played as low-pass") }
        let n = p.num("Cutoff") ?? 127
        m.values[1] = Float(440 * pow(2, (n - 69) / 12))
        m.values[2] = Float(p.num("Resonance") ?? 0)
        m.values[3] = Float((p.num("ModHub") ?? 0) / 127)
        m.values[4] = Float(p.num("Attack") ?? 5)
        m.values[5] = Float(p.num("Release") ?? 150)
        m.values[6] = Float((p.num("LfoAmount") ?? 0) / 30)
        if (p.num("Drive") ?? 0) > 0 { m.notes.append("Auto Filter: drive is not played") }
        m.notes.append("Auto Filter: Live's stored units are assumed (cutoff as a note number)")
        return m
    }

    /// EQ Eight: Live's eight bands, each with its filter type (0 to 7 read in the
    /// manual's order: low cut 48, low cut 12, low shelf, bell, notch, high shelf, high cut
    /// 12, high cut 48), frequency, gain and Q. In stereo mode (0) the bands' A settings
    /// play on both channels; in L/R (1) and M/S (2) mode A plays on the left or mid signal
    /// and B on the right or side signal, as two of SeqBeat's EQ Eights, one on each (the
    /// mode order is also the manual's, an assumption). A side with no band to play is not
    /// added. Live's Output gain goes on the last one.
    static func eq8(_ p: LiveParams) -> [MappedDevice] {
        let mode = Int(p.device.num("Mode") ?? 0)
        let sets: [(String, Float)] = mode == 1 ? [("ParameterA", 1), ("ParameterB", 2)] : mode == 2 ? [("ParameterA", 3), ("ParameterB", 4)] : [("ParameterA", 0)]
        let scale = p.num("Scale") ?? 1
        var all: [(MappedDevice, Bool)] = []
        for (set, channel) in sets {
            var m = MappedDevice(effect: "EQ Eight")
            var plays = false
            for b in 0..<8 {
                let path = "Bands.\(b)/\(set)/"
                let on = p.bool(path + "IsOn") ?? false
                let type = min(max(Int(p.num(path + "Mode") ?? 3), 0), 7)
                let gain = p.num(path + "Gain") ?? 0
                m.values[b * 5] = on ? 1 : 0
                m.values[b * 5 + 1] = Float(type)
                m.values[b * 5 + 2] = Float(p.freqHz(path + "Freq") ?? 1000)
                m.values[b * 5 + 3] = Float(gain)
                m.values[b * 5 + 4] = Float(p.num(path + "Q") ?? 0.7071)
                // A shelf or bell at 0 dB plays nothing.
                if on && !([2, 3, 5].contains(type) && gain * scale == 0) { plays = true }
            }
            m.values[40] = channel
            m.values[41] = 0
            m.values[42] = Float(scale)
            all.append((m, plays))
        }
        var out = all.filter(\.1).map(\.0)
        if out.isEmpty { out = [all[0].0] }
        out[out.count - 1].values[41] = Float(p.num("GlobalGain") ?? 0)
        if p.bool("AdaptiveQ") == true { out[0].notes.append("EQ Eight: Adaptive Q (a bell narrowing as it boosts) is not played") }
        return out
    }

    /// Multiband Dynamics: band by band, Live's settings with the same names. Live's stored
    /// ratios are read as the slope of the output against the input (1 / ratio: 1 is 1:1,
    /// 0 is infinity, which plays as 100:1), an assumption: Live does not document them.
    /// Thresholds, gains and times are in dB and ms as Live shows them.
    static func multiband(_ p: LiveParams) -> MappedDevice {
        var m = MappedDevice(effect: "Multiband Dynamics")
        let ratio = { (slope: Double?) -> Float in
            guard let s = slope else { return 1 }
            return s <= 0.01 ? 100 : Float(1 / s)
        }
        for (b, band) in ["Low", "Mid", "High"].enumerated() {
            let i = b * 9
            m.values[i] = p.bool("Active\(band)") == false ? 0 : 1
            m.values[i + 1] = Float(p.num("InputGain\(band)") ?? 0)
            m.values[i + 2] = Float(p.num("AboveThreshold\(band)") ?? -10)
            m.values[i + 3] = ratio(p.num("AboveRatio\(band)"))
            m.values[i + 4] = Float(p.num("BelowThreshold\(band)") ?? -40)
            m.values[i + 5] = ratio(p.num("BelowRatio\(band)"))
            m.values[i + 6] = Float(p.num("Attack\(band)") ?? 10)
            m.values[i + 7] = Float(p.num("Release\(band)") ?? 100)
            m.values[i + 8] = Float(p.num("Gain\(band)") ?? 0)
        }
        m.values[27] = Float(p.freqHz("SplitLowMid") ?? 120)
        m.values[28] = Float(p.freqHz("SplitMidHigh") ?? 2500)
        m.values[29] = Float(p.num("GlobalAmount") ?? 1)
        m.values[30] = Float(p.num("GlobalTime") ?? 1)
        m.values[31] = p.bool("EnvelopeIsPeak") == true ? 1 : 0
        m.values[32] = p.bool("SoftKnee") == false ? 0 : 1
        m.values[33] = Float(p.num("OutputGain") ?? 0)
        m.notes.append("Multiband Dynamics: Live's stored ratios are assumed to be 1 / ratio; its crossovers, RMS time and knee are SeqBeat's own")
        if p.bool("SideChain/OnOff") == true { m.notes.append("Multiband Dynamics: the sidechain is not played") }
        return m
    }

    /// The pass time that sets the decay of SeqBeat's Reverb: each pass through its combs
    /// loses 20 log10(0.7 + 0.28 x Size) dB. Measured in the engine tests (33.0 ms; the
    /// combs' mean is 31.5 ms, but the longest carry the tail).
    static let reverbPassS = 0.0330

    /// Reverb: Live's Decay Time sets the Size that gives that RT60 (0.6 to 11 s), its
    /// Dry/Wet (stored as MixDirect, read so from its name) the Mix; predelay and stereo
    /// width as stored. Live's early reflections, diffusion filters, chorus and freeze are
    /// not played; the damping stays at its default.
    static func reverb(_ p: LiveParams) -> MappedDevice {
        var m = MappedDevice(effect: "Reverb")
        let rt = max((p.num("DecayTime") ?? 1200) / 1000, 0.05)
        let g = pow(10, -3 * reverbPassS / rt)
        m.values[0] = Float((g - 0.7) / 0.28)
        m.values[2] = Float((p.num("StereoSeparation") ?? 100) / 100)
        m.values[3] = Float(p.num("PreDelay") ?? 15)
        m.values[4] = Float(p.num("MixDirect") ?? 0.25)
        if rt < 0.6 || rt > 11 { m.notes.append("Reverb: a decay time outside 0.6 to 11 s plays at the nearest end") }
        m.notes.append("Reverb: Live's early reflections, diffusion filters and chorus are not played")
        if p.bool("FreezeOn") == true { m.notes.append("Reverb: Freeze is not played") }
        return m
    }

    /// Overdrive: Dry/Wet (0 to 100 in Live) is the Mix; Drive and Tone (0 to 100 in Live,
    /// units not documented) are taken as even over SeqBeat's Drive (0 to 36 dB) and, in
    /// octaves, its Tone (500 Hz to 20 kHz), an assumption. Live's band-pass before the
    /// drive and its Dynamics are not played.
    static func overdrive(_ p: LiveParams) -> MappedDevice {
        var m = MappedDevice(effect: "Drive")
        m.values[0] = Float(36 * (p.num("Drive") ?? 50) / 100)
        m.values[1] = Float(500 * pow(40, (p.num("Tone") ?? 50) / 100))
        m.values[2] = Float((p.num("DryWet") ?? 100) / 100)
        m.values[3] = 0
        m.notes.append("Overdrive: played by Drive, its Drive and Tone assumed even over Drive's ranges; Live's band-pass and Dynamics are not played")
        return m
    }

    // MARK: racks

    /// What a rack plays: with exactly one chain at full level for the rack's chain
    /// selector (or the only chain), that chain's devices, with the rack's macros, and the
    /// chain's volume in dB (nil when a macro sets it where Live's fader curve is not
    /// known); nil otherwise. A chain is at full level inside its selector zone, past its fades.
    static func rackChain(_ r: XMLElement) -> (name: String, devices: [XMLElement], macros: [Double], volumeDb: Double?)? {
        let macros = (0..<16).map { r.num("MacroControls.\($0)/Manual") ?? 0 }
        let branches = r.child("Branches")?.children?.compactMap { $0 as? XMLElement } ?? []
        let sel: Double = r.at("ChainSelector").flatMap { LiveParams.macroValue($0, macros) } ?? r.num("ChainSelector/Manual") ?? 0
        var full: [XMLElement] = []
        var partial = 0
        for b in branches where b.val("MixerDevice/Speaker/Manual") != "false" {
            let w = weight(b, sel)
            if w >= 1 { full.append(b) } else if w > 0 { partial += 1 }
        }
        guard full.count == 1, partial == 0, let chain = full.first else { return nil }
        let devices = chain.at("DeviceChain/AudioToAudioDeviceChain/Devices")?.children?.compactMap { $0 as? XMLElement } ?? []
        let name = chain.val("Name/EffectiveName") ?? ""
        guard let v = chain.at("MixerDevice/Volume") else { return (name, devices, macros, 0) }
        guard LiveParams.macroPosition(v, macros) != nil else { return (name, devices, macros, db(v.num("Manual") ?? 1)) }
        return (name, devices, macros, faderDb(v, macros))
    }

    /// A chain volume a macro sets. Live's fader curve is not documented: only its ends
    /// and its 0 dB point (0.85 of the fader, as in Live's Object Model, and where the
    /// set's racks have their Rack Volume macro) are known, and only for a mapping over
    /// the whole fader; anywhere else nil.
    static func faderDb(_ v: XMLElement, _ macros: [Double]) -> Double? {
        guard let (lo, hi, t) = LiveParams.macroPosition(v, macros) else { return nil }
        if t == 0 { return db(lo) }
        if t == 1 { return db(hi) }
        let whole = abs(db(min(lo, hi)) + 70) < 0.01 && abs(db(max(lo, hi)) - 6) < 0.01
        guard whole else { return nil }
        let pos = lo < hi ? t : 1 - t
        return abs(pos - 0.85) < 0.001 ? 0 : nil
    }

    /// A chain's level at selector value `s`: 0 outside its zone, rising over the fade-in
    /// from Min to CrossfadeMin, falling over the fade-out from CrossfadeMax to Max.
    static func weight(_ b: XMLElement, _ s: Double) -> Double {
        let lo = b.num("BranchSelectorRange/Min") ?? 0, hi = b.num("BranchSelectorRange/Max") ?? 127
        let fi = b.num("BranchSelectorRange/CrossfadeMin") ?? lo, fo = b.num("BranchSelectorRange/CrossfadeMax") ?? hi
        guard s >= lo, s <= hi else { return 0 }
        if s < fi, fi > lo { return (s - lo) / (fi - lo) }
        if s > fo, hi > fo { return (hi - s) / (hi - fo) }
        return 1
    }
}
