import CSeqbeat
import Foundation
import Observation

@Observable
final class BusStatus {
    var playingSlot = -1
    var queuedSlot = -1
    var clipTick = -1
    var followsArr = true
    /// Meter levels 0...1 with a falling decay, in linear gain.
    var meterL: Float = 0
    var meterR: Float = 0
    /// Peak-hold levels 0...1 with a slower hold and decay (~1.5 s).
    var peakL: Float = 0
    var peakR: Float = 0
    @ObservationIgnored var peakAgeL: Int = 0
    @ObservationIgnored var peakAgeR: Int = 0
    /// Latched when the track's output went over 0 dBFS; cleared by clicking the LED.
    var clipped = false
}

/// Polls the engine at display rate and publishes what the UI shows live.
@MainActor
@Observable
final class Status {
    var playing = false
    /// The song position being heard: the engine's position less the output latency while playing.
    var songTicks: Double = 0
    /// How late the output is in all, in frames: delay compensation, master chain and limiter.
    var latencyFrames = 0
    /// A delay compensation was cut to its maximum: some tracks are not aligned.
    var pdcClamped = false
    var cpu: Float = 0
    var cpuPeak: Float = 0
    var sampleRate = 0
    var frames = 0
    var requestedFrames = 0
    var overruns: UInt64 = 0
    var nonfinite: UInt64 = 0
    var droppedEvents: UInt64 = 0
    /// True when the system default output device changed after launch.
    var outputDeviceChanged = false
    /// Non-nil when the hardware nominal sample rate differs from the running engine's rate.
    var pendingSampleRate: Int?
    /// Frames of streamed audio the disk did not deliver in time (played as silence).
    var streamMisses: UInt64 = 0
    /// Streamed file reads that failed and were replaced with silence.
    var diskFailures: UInt64 = 0
    /// Offsets used to dismiss latched transport alerts without mutating engine counters.
    @ObservationIgnored private var overrunsBase: UInt64 = 0
    @ObservationIgnored private var streamMissesBase: UInt64 = 0
    @ObservationIgnored private var diskFailuresBase: UInt64 = 0
    @ObservationIgnored private var rawOverruns: UInt64 = 0
    @ObservationIgnored private var rawStreamMisses: UInt64 = 0
    @ObservationIgnored private var rawDiskFailures: UInt64 = 0

    func resetHealthAlerts() {
        overrunsBase = rawOverruns
        streamMissesBase = rawStreamMisses
        diskFailuresBase = rawDiskFailures
        overruns = 0
        streamMisses = 0
        diskFailures = 0
    }
    /// Gain reduction of the master limiter in dB (positive), with a falling decay.
    var limiterGR: Float = 0
    /// Samples the limiter's last-resort cut acted on: should stay 0.
    var limiterSafety: UInt64 = 0
    let buses: [BusStatus] = (0..<Int(SB_NUM_BUSES)).map { _ in BusStatus() }

    @ObservationIgnored private var timer: Timer?
    @ObservationIgnored private var peakHold: Float = 0
    @ObservationIgnored private var peakAge = 0

    func start() {
        guard timer == nil else { return }
        AudioDeviceMonitor.shared.start()
        let t = Timer(timeInterval: 1.0 / 60.0, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.poll() }
        }
        RunLoop.main.add(t, forMode: .common)
        timer = t
    }

    private func poll() {
        let engine = Engine.shared
        guard let s = engine.state() else { return }
        if playing != (s.playing != 0) { playing = s.playing != 0 }
        if songTicks != s.heard_pos { songTicks = s.heard_pos }
        if latencyFrames != Int(s.output_latency_frames) { latencyFrames = Int(s.output_latency_frames) }
        if pdcClamped != (s.pdc_clamped != 0) { pdcClamped = s.pdc_clamped != 0 }
        cpu = s.cpu_load
        // Hold the peak for about a second so it is readable.
        peakAge += 1
        if s.cpu_peak > peakHold || peakAge > 60 {
            peakHold = s.cpu_peak
            peakAge = 0
        }
        cpuPeak = peakHold
        if sampleRate != Int(s.sample_rate) { sampleRate = Int(s.sample_rate) }
        let dev = AudioDeviceMonitor.shared.state
        if outputDeviceChanged != dev.deviceChanged { outputDeviceChanged = dev.deviceChanged }
        let pending = dev.currentRate > 0 && Int(dev.currentRate.rounded()) != Int(s.sample_rate)
            ? Int(dev.currentRate.rounded()) : nil
        if pendingSampleRate != pending { pendingSampleRate = pending }
        if frames != Int(s.buffer_frames) { frames = Int(s.buffer_frames) }
        if requestedFrames != Int(s.requested_frames) { requestedFrames = Int(s.requested_frames) }
        rawOverruns = s.overruns
        let ov = s.overruns >= overrunsBase ? s.overruns - overrunsBase : s.overruns
        if overruns != ov { overruns = ov }
        if nonfinite != s.nonfinite { nonfinite = s.nonfinite }
        if droppedEvents != s.dropped_events { droppedEvents = s.dropped_events }
        rawStreamMisses = s.stream_misses
        let sm = s.stream_misses >= streamMissesBase ? s.stream_misses - streamMissesBase : s.stream_misses
        if streamMisses != sm { streamMisses = sm }
        let df = DiskReader.shared.counters.failures
        rawDiskFailures = df
        let shownDf = df >= diskFailuresBase ? df - diskFailuresBase : df
        if diskFailures != shownDf { diskFailures = shownDf }
        if limiterSafety != s.limiter_safety { limiterSafety = s.limiter_safety }
        let gr = Self.decayGR(limiterGR, s.limiter_meter)
        if gr != limiterGR { limiterGR = gr }
        for (i, b) in buses.enumerated() {
            guard let t = engine.trackState(i) else { continue }
            if b.playingSlot != Int(t.playing_slot) { b.playingSlot = Int(t.playing_slot) }
            if b.queuedSlot != Int(t.queued_slot) { b.queuedSlot = Int(t.queued_slot) }
            let tick = Int(t.clip_tick) < 0 ? -1 : Int(t.clip_tick) / STEP * STEP
            if b.clipTick != tick { b.clipTick = tick }
            if b.followsArr != (t.follows_arr != 0) { b.followsArr = t.follows_arr != 0 }
            let l = Self.decay(b.meterL, t.peak_l)
            let r = Self.decay(b.meterR, t.peak_r)
            if l != b.meterL { b.meterL = l }
            if r != b.meterR { b.meterR = r }
            if t.peak_l >= b.peakL {
                b.peakL = t.peak_l
                b.peakAgeL = 0
            } else {
                b.peakAgeL += 1
                if b.peakAgeL > 90 {
                    let p = b.peakL * 0.90
                    b.peakL = p < 0.001 ? 0 : p
                }
            }
            if t.peak_r >= b.peakR {
                b.peakR = t.peak_r
                b.peakAgeR = 0
            } else {
                b.peakAgeR += 1
                if b.peakAgeR > 90 {
                    let p = b.peakR * 0.90
                    b.peakR = p < 0.001 ? 0 : p
                }
            }
            if !b.clipped && max(t.peak_l, t.peak_r) > 1 { b.clipped = true }
        }
    }

    /// Falling meter: jumps up to a new peak, falls 14% per frame, snaps to zero below -60 dB.
    /// It always moves until it reaches zero; a silent meter stops causing redraws.
    nonisolated static func decay(_ shown: Float, _ peak: Float) -> Float {
        let v = max(peak, shown * 0.86)
        return v < 0.001 ? 0 : v
    }

    /// Gain-reduction meter: jumps to a deeper reduction, recovers 0.4 dB per frame
    /// (24 dB/s), snaps to zero under 0.05 dB. `minGain` is the lowest limiter gain since
    /// the last read.
    nonisolated static func decayGR(_ shown: Float, _ minGain: Float) -> Float {
        let now = minGain > 0 && minGain < 1 ? -20 * log10(minGain) : 0
        let v = max(now, shown - 0.4)
        return v < 0.05 ? 0 : v
    }

    /// "bar.beat.sixteenth", 1-based.
    var positionText: String {
        let t = Int(songTicks.rounded(.down))
        let bar = t / BAR + 1
        let beat = (t % BAR) / PPQ + 1
        let six = (t % PPQ) / STEP + 1
        return "\(bar).\(beat).\(six)"
    }
}
