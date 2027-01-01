import AVFoundation
import CSeqbeat
import Foundation

/// Where an audio clip plays in its file, in clip ticks (the engine's `Region`): a launch
/// starts at `start` and plays to the clip length, then goes back to `loopStart`, or
/// ends and stops the track when `oneShot`. With `warp` empty the file plays at its own
/// speed from clip tick 0; otherwise the file follows the markers, re-pitched, and the
/// first and last segments extend past the ends. With `beats` the clip is cut into
/// slices that each play at the file's own speed (see `slices`). With `stretch` (Live's
/// Complex mode) the file is time-stretched to the markers instead of re-pitched.
struct ClipRegion: Equatable, Codable {
    var start = 0
    var loopStart = 0
    var oneShot = false
    var warp: [WarpPoint] = []
    var beats: Beats?
    /// Complex mode (format 5); nil is off.
    var stretch: Bool?

    var stretched: Bool { stretch == true && beats == nil && warp.count >= 2 }

    /// The file's attacks for the stretch, in seconds: each moved earlier by how late
    /// the finder can place one, so no frame before the attack takes it in. Nil when the
    /// clip is not stretched.
    func stretchAttacks(onsets: [Double]?) -> [Double]? {
        guard stretched else { return nil }
        let late = sb_onset_late_seconds()
        return (onsets ?? []).map { max(0, $0 - late) }
    }

    /// File frames a stream head must hold before the launch point for this clip.
    var headReach: Int { Int(stretched ? max(sb_interp_reach(), sb_stretch_reach()) : sb_interp_reach()) }

    struct WarpPoint: Equatable, Codable {
        var tick: Double
        var sec: Double
    }

    /// Beats mode, as Live's Beats warp mode.
    struct Beats: Equatable, Codable {
        /// Where slices start: 0 every bar, 1 every half note, 2 quarter, 3 eighth, 4
        /// sixteenth, 5 thirty-second, 6 at the file's attacks (Live's Preserve).
        var preserve: Int
        /// What a slice does when the clip is slower than its file and the slice's
        /// audio ends first: 0 stops, 1 loops forward, 2 loops back and forth.
        var loop: Int
        /// Clip tick of the clip's beat 0, where the grid starts.
        var origin: Double

        static let transients = 6
        /// Grid steps, in beats, of `preserve` 0 to 5.
        static let grid: [Double] = [4, 2, 1, 0.5, 0.25, 0.125]
    }

    /// Seconds into the file at clip tick `x`, as the engine computes it.
    func seconds(at x: Double, bpm: Double) -> Double {
        guard warp.count >= 2 else { return x / Double(PPQ) * 60 / max(bpm, 1) }
        let i = min(max(warp.firstIndex { $0.tick > x } ?? warp.count, 1), warp.count - 1)
        let (a, b) = (warp[i - 1], warp[i])
        return a.sec + (x - a.tick) * (b.sec - a.sec) / (b.tick - a.tick)
    }

    /// True when the file plays at its own speed everywhere at `bpm` (every warp segment
    /// within `tolerance` of it): there is nothing to slice or re-pitch.
    func atTempo(bpm: Double, tolerance: Double = 0.0005) -> Bool {
        // Typed steps: Swift 6.1 cannot type-check this as one expression in reasonable time.
        let ticksPerSecond: Double = bpm / 60 * Double(PPQ)
        return zip(warp, warp.dropFirst()).allSatisfy { (a: WarpPoint, b: WarpPoint) -> Bool in
            guard b.tick > a.tick else { return false }
            let speed: Double = (b.sec - a.sec) / (b.tick - a.tick) * ticksPerSecond
            return abs(speed - 1) < tolerance
        }
    }

    /// Clip tick where the file is at `sec` seconds: the inverse of `seconds(at:bpm:)`.
    func tick(atSecond sec: Double, bpm: Double) -> Double {
        guard warp.count >= 2 else { return sec / 60 * max(bpm, 1) * Double(PPQ) }
        let i = min(max(warp.firstIndex { $0.sec > sec } ?? warp.count, 1), warp.count - 1)
        let (a, b) = (warp[i - 1], warp[i])
        return a.tick + (sec - a.sec) * (b.tick - a.tick) / (b.sec - a.sec)
    }

    /// The beats-mode slices of a clip `lenTicks` long, as (clip tick, file second)
    /// pairs, or nil when the clip is not in beats mode or its attacks are not known yet.
    /// An attack's slice starts the engine's crossfade (at `engineRate`) and the attack
    /// finder's latest placement before it, in the file and, at `bpm`, in the clip, so
    /// the crossfade is over when the attack comes.
    func slices(lenTicks: Int, bpm: Double, engineRate: Double, onsets: [Double]?) -> [WarpPoint]? {
        guard let b = beats, warp.count >= 2, warp.allSatisfy({ $0.tick.isFinite && $0.sec.isFinite }) else { return nil }
        let end = Double(lenTicks)
        if b.preserve >= 0, b.preserve < Beats.transients {
            let step = Beats.grid[b.preserve] * Double(PPQ)
            var k = (-b.origin / step).rounded(.down)
            var out: [WarpPoint] = []
            while b.origin + k * step < end, out.count < 1 << 16 {
                let t = b.origin + k * step
                let sec = seconds(at: t, bpm: bpm)
                if sec >= 0 { out.append(.init(tick: t, sec: sec)) }
                k += 1
            }
            return out
        }
        guard let onsets else { return nil }
        let pre = sb_slice_fade_frames() / max(engineRate, 1) + sb_onset_late_seconds()
        let preTicks = pre * bpm / 60 * Double(PPQ)
        var out = [WarpPoint(tick: 0, sec: max(0, seconds(at: 0, bpm: bpm)))]
        let (s0, s1) = (seconds(at: 0, bpm: bpm), seconds(at: end, bpm: bpm))
        for o in onsets where o - pre >= 0 && o > s0 && o < s1 && out.count < 1 << 16 {
            let t = tick(atSecond: o, bpm: bpm) - preTicks
            if t > out[out.count - 1].tick { out.append(.init(tick: t, sec: o - pre)) }
        }
        return out
    }

    /// File frames a streamed clip needs in its head: from the earlier of the launch and
    /// loop points to `head` frames past the later one, and the `reach` frames before it
    /// that the engine's band-limited read uses. When the two points are more than
    /// `maxSpan` frames apart only the launch point is covered (`loopCovered` false).
    func headRange(lenTicks: Int, bpm: Double, rate: Double, head: Int, fileFrames: Int,
                   maxSpan: Int, reach: Int = Int(sb_interp_reach())) -> (range: Range<Int>, loopCovered: Bool) {
        let frame = { (x: Int) in Int((seconds(at: Double(x), bpm: bpm) * rate).rounded(.down)) }
        let s = frame(start)
        let clamp = { (r: Range<Int>) in max(0, min(r.lowerBound - reach, fileFrames - 1))..<max(1, min(r.upperBound, fileFrames)) }
        if oneShot || loopStart == start { return (clamp(s..<(s + head)), true) }
        let l = frame(loopStart)
        let (a, b) = (min(s, l), max(s, l))
        if b - a > maxSpan { return (clamp(s..<(s + head)), false) }
        return (clamp(a..<(b + head)), true)
    }

    /// Calls `body` with the engine's view of the region and `slices`.
    func withC<R>(slices: [WarpPoint]? = nil, attacks: [Double]? = nil, _ body: (UnsafePointer<SBRegion>) -> R) -> R {
        let flat = warp.flatMap { [$0.tick, $0.sec] }
        let cuts = (slices ?? []).flatMap { [$0.tick, $0.sec] }
        let hits = attacks ?? []
        return flat.withUnsafeBufferPointer { buf in
            cuts.withUnsafeBufferPointer { sl in
                hits.withUnsafeBufferPointer { at in
                    var r = SBRegion(start: UInt32(clamping: start), loop_start: UInt32(clamping: loopStart), one_shot: oneShot,
                                     warp: buf.baseAddress, warp_count: UInt32(warp.count),
                                     slices: sl.baseAddress, slice_count: UInt32(cuts.count / 2),
                                     slice_loop: UInt8(clamping: min(max(beats?.loop ?? 0, 0), 2)),
                                     stretch: attacks != nil, attacks: at.baseAddress, attack_count: UInt32(hits.count))
                    return body(&r)
                }
            }
        }
    }
}

@MainActor
extension SampleRef {
    /// Frames of the head every streamed file gets at the start, at `bpm`: one and a
    /// quarter bars, and at least one second.
    nonisolated static func headFrames(bpm: Double, rate: Double) -> Int {
        Int((max(1.25 * 4 * 60 / max(bpm, 1), 1.0) * rate).rounded(.up))
    }

    /// The stream source of a clip whose region plays `range` first: the file's own when
    /// its head covers the range, otherwise one with a head over `range`, made once and
    /// shared by every clip that asks for the same range.
    func streamSource(covering range: Range<Int>) -> OpaquePointer? {
        guard case let .streamed(base) = handle else { return nil }
        if range.lowerBound >= 0, range.upperBound <= headLength { return base }
        if let s = extraSources[range] { return s }
        guard let s = SampleLoader.headSource(url, range: range) else { return nil }
        extraSources[range] = s
        return s
    }
}
