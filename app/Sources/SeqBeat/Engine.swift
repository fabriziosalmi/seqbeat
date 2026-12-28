import AudioToolbox
import CoreAudio
import CSeqbeat
import Foundation

struct ParamSpec {
    let name: String
    let group: String
    let min: Float
    let max: Float
    let def: Float
    let unit: UInt32
    let log: Bool
    let choices: [String]

    func clamp(_ v: Float) -> Float { Swift.min(Swift.max(v, min), max) }

    var isDiscrete: Bool { [6, 8, 9, 10, 11, 12].contains(unit) }

    func format(_ v: Float) -> String {
        switch unit {
        case 1: return "\(Int((v * 100).rounded())) %"
        // A gain knob that reaches -70 dB kills at its bottom (EQ Three).
        case 2: return v <= min && min <= -70 ? "-inf dB" : String(format: "%.1f dB", v)
        case 3: return v >= 10000 ? String(format: "%.1f kHz", v / 1000) : v >= 1000 ? String(format: "%.2f kHz", v / 1000) : "\(Int(v.rounded())) Hz"
        case 4: return v < 10 ? String(format: "%.1f ms", v) : "\(Int(v.rounded())) ms"
        case 5: return v < 1 ? "\(Int((v * 1000).rounded())) ms" : String(format: "%.2f s", v)
        case 6: return "\(Int(v.rounded())) st"
        case 7: return String(format: "%.1f:1", v)
        case 8:
            let i = Int(v.rounded())
            return choices.indices.contains(i) ? choices[i] : "\(i)"
        case 9: return "\(Int(v.rounded())) bit"
        case 10: return "x\(Int(v.rounded()))"
        case 11:
            let i = Int(v.rounded())
            return i > 0 ? "+\(i) st" : "\(i) st"
        case 12: return "\(Int(v.rounded()))"
        case 13: return "\(Int(v.rounded()))°"
        default: return String(format: "%.2f", v)
        }
    }

    /// Knob position 0...1 to value and back, honoring log scaling.
    func value(at t: Double) -> Float {
        let t = Float(Swift.min(Swift.max(t, 0), 1))
        var v = log && min > 0 ? min * powf(max / min, t) : min + (max - min) * t
        if isDiscrete { v = v.rounded() }
        return v
    }

    func position(of v: Float) -> Double {
        if log && min > 0 { return Double(logf(v / min) / logf(max / min)) }
        return Double((v - min) / (max - min))
    }
}

struct DeviceSpec: Identifiable {
    let id: UInt32
    let name: String
    let isInstrument: Bool
    /// A MIDI effect: it goes before a MIDI track's instrument.
    let isMidi: Bool
    let params: [ParamSpec]
    let lanes: [(name: String, pitch: UInt8)]
}

/// Main-thread bridge to the Rust engine.
@MainActor
final class Engine {
    static let shared = Engine()

    private(set) var ptr: OpaquePointer?
    private(set) var startError: String?
    let catalog: [DeviceSpec]

    private init() {
        // A layout mismatch between seqbeat.h and ffi.rs would corrupt memory: stop early.
        precondition(MemoryLayout<SBState>.size == sb_state_size(), "SBState layout differs from the engine")
        precondition(MemoryLayout<SBTrackState>.size == sb_track_state_size(), "SBTrackState layout differs")
        precondition(MemoryLayout<SBDeviceInfo>.size == sb_device_info_size(), "SBDeviceInfo layout differs")
        precondition(MemoryLayout<SBParamInfo>.size == sb_param_info_size(), "SBParamInfo layout differs")
        precondition(MemoryLayout<SBNote>.size == 12, "SBNote layout differs")
        precondition(MemoryLayout<SBStreamRequest>.size == sb_stream_request_size(), "SBStreamRequest layout differs")

        var specs: [DeviceSpec] = []
        for kind in 0..<sb_device_kind_count() {
            var info = SBDeviceInfo()
            guard sb_device_kind_info(kind, &info) else { continue }
            var params: [ParamSpec] = []
            for i in 0..<info.param_count {
                var p = SBParamInfo()
                guard sb_param_info(kind, i, &p) else { continue }
                let choices = (0..<p.choice_count).compactMap { c -> String? in
                    sb_param_choice(kind, i, c).map { String(cString: $0) }
                }
                params.append(ParamSpec(name: String(cString: p.name), group: String(cString: p.group), min: p.min,
                                        max: p.max, def: p.def, unit: p.unit, log: p.log != 0, choices: choices))
            }
            let lanes = (0..<info.lane_count).compactMap { l -> (String, UInt8)? in
                guard let n = sb_lane_name(kind, l) else { return nil }
                return (String(cString: n), UInt8(sb_lane_pitch(kind, l)))
            }
            specs.append(DeviceSpec(id: kind, name: String(cString: info.name), isInstrument: info.is_instrument != 0, isMidi: info.is_midi != 0,
                                    params: params, lanes: lanes))
        }
        catalog = specs

        var err = [CChar](repeating: 0, count: 512)
        ptr = sb_engine_new(128, &err, err.count)
        if ptr == nil { startError = String(cString: err) }
        if let st = sb_streamer(ptr) { DiskReader.shared.start(st) }
    }

    func spec(_ kind: UInt32) -> DeviceSpec? { catalog.first { $0.id == kind } }

    /// Tears down the current CoreAudio stream and opens a new engine at the active
    /// output device's sample rate. Callers must clear live samples and Audio Units
    /// before calling this, then reload the project snapshot afterwards.
    @discardableResult
    func restart() -> Bool {
        stop()
        DiskReader.shared.stopAndWait()
        if let old = ptr {
            sb_engine_free(old)
            ptr = nil
        }
        var err = [CChar](repeating: 0, count: 512)
        ptr = sb_engine_new(128, &err, err.count)
        if ptr == nil {
            startError = String(cString: err)
            return false
        }
        startError = nil
        if let st = sb_streamer(ptr) { DiskReader.shared.start(st) }
        AudioDeviceMonitor.shared.acknowledgeChange()
        return true
    }

    func state() -> SBState? {
        var s = SBState()
        return sb_engine_get_state(ptr, &s) ? s : nil
    }

    func trackState(_ bus: Int) -> SBTrackState? {
        var s = SBTrackState()
        return sb_engine_get_track_state(ptr, UInt32(bus), &s) ? s : nil
    }

    // Transport and session
    func play() { sb_play(ptr) }
    func stop() { sb_stop(ptr) }
    func setBpm(_ v: Double) { sb_set_bpm(ptr, Float(v)) }
    func setQuantization(ticks: Int) { sb_set_quantization(ptr, UInt32(max(0, ticks))) }
    func setNudge(_ factor: Float) { sb_set_nudge(ptr, factor) }
    func panic() { sb_panic(ptr) }
    func setFreeze(on: Bool, bars: Float = 2) { sb_set_freeze(ptr, on, bars) }
    func setFollowAction(bus: Int, slot: Int, action: UInt32, afterTicks: Int) {
        sb_set_follow_action(ptr, UInt32(bus), UInt32(slot), action, UInt32(max(0, afterTicks)))
    }
    func setLimiter(_ l: LimiterSettings) { sb_set_limiter(ptr, l.lookaheadMs, l.releaseMs, l.ceilingDb, l.gainDb, l.truePeak) }
    func locate(_ tick: Int) { sb_locate(ptr, UInt32(max(0, tick))) }
    func launch(_ bus: Int, _ slot: Int) { sb_launch(ptr, UInt32(bus), UInt32(slot)) }
    func stopTrack(_ bus: Int) { sb_stop_track(ptr, UInt32(bus)) }
    func launchScene(_ s: Int) { sb_launch_scene(ptr, UInt32(s)) }
    func stopAll() { sb_stop_all(ptr) }
    func backToArrangement() { sb_back_to_arrangement(ptr) }

    // Clips
    func setClip(_ bus: Int, _ slot: Int, lenTicks: Int, notes: [SBNote]) {
        notes.withUnsafeBufferPointer { b in
            _ = sb_clip_set(ptr, UInt32(bus), UInt32(slot), UInt32(lenTicks), b.baseAddress, UInt32(b.count))
        }
    }

    /// Sends an audio clip. `source`, for a streamed sample, replaces its own stream
    /// source (one with a head where the clip starts).
    func setAudioClip(_ bus: Int, _ slot: Int, lenTicks: Int, sample: SampleRef, gain: Float, fit: Bool,
                      region: ClipRegion? = nil, slices: [ClipRegion.WarpPoint]? = nil, attacks: [Double]? = nil,
                      source: OpaquePointer? = nil) {
        let send = { (r: UnsafePointer<SBRegion>?) in
            switch sample.handle {
            case .resident(let h): _ = sb_clip_set_audio(self.ptr, UInt32(bus), UInt32(slot), UInt32(lenTicks), h, gain, fit, r)
            case .streamed(let h): _ = sb_clip_set_stream(self.ptr, UInt32(bus), UInt32(slot), UInt32(lenTicks), source ?? h, gain, fit, r)
            }
        }
        if let region { region.withC(slices: slices, attacks: attacks) { send($0) } } else { send(nil) }
    }

    /// Bytes of the stream windows, fixed at engine start.
    var streamerWindowBytes: UInt64 {
        guard let st = sb_streamer(ptr) else { return 0 }
        defer { sb_streamer_free(st) }
        return sb_streamer_window_bytes(st)
    }

    func deleteClip(_ bus: Int, _ slot: Int) { sb_clip_delete(ptr, UInt32(bus), UInt32(slot)) }
    func arrClear(_ bus: Int) { sb_arr_clear(ptr, UInt32(bus)) }
    func arrAdd(_ bus: Int, start: Int, len: Int, slot: Int) {
        sb_arr_add(ptr, UInt32(bus), UInt32(max(0, start)), UInt32(max(1, len)), UInt32(slot))
    }
    func setLoop(_ on: Bool, start: Int, end: Int) { sb_set_loop(ptr, on, UInt32(max(0, start)), UInt32(max(0, end))) }
    func resetAll() { sb_reset_all(ptr) }
    var sampleRate: Double { state().map { Double($0.sample_rate) } ?? 48000 }
    func setMidiChannel(_ bus: Int, _ ch: Int) { sb_set_midi_channel(ptr, UInt32(bus), UInt32(ch)) }

    // Mixer
    func setVolume(_ bus: Int, _ v: Float) { sb_set_volume(ptr, UInt32(bus), v) }
    func setPan(_ bus: Int, _ v: Float) { sb_set_pan(ptr, UInt32(bus), v) }
    func setMute(_ bus: Int, _ v: Bool) { sb_set_mute(ptr, UInt32(bus), v) }
    func setSolo(_ bus: Int, _ v: Bool) { sb_set_solo(ptr, UInt32(bus), v) }
    func setSend(_ bus: Int, ret: Int, _ v: Float) { sb_set_send(ptr, UInt32(bus), UInt32(ret), v) }
    func setReturnPreFader(_ ret: Int, pre: Bool) { sb_set_return_pre_fader(ptr, UInt32(ret), pre) }
    func setCueOut(_ on: Bool) { sb_set_cue_out(ptr, on) }
    func resetTrack(_ bus: Int) { sb_reset_track(ptr, UInt32(bus)) }

    // Devices
    func setBuiltinInstrument(_ bus: Int, kind: Int32) { sb_set_instrument(ptr, UInt32(bus), kind) }
    func insertBuiltinFx(_ bus: Int, at index: Int, kind: UInt32) { sb_insert_fx(ptr, UInt32(bus), UInt32(index), kind) }
    func removeFx(_ bus: Int, _ index: Int) { sb_remove_fx(ptr, UInt32(bus), UInt32(index)) }
    func moveFx(_ bus: Int, from: Int, to: Int) { sb_move_fx(ptr, UInt32(bus), UInt32(from), UInt32(to)) }
    func insertMidiFx(_ bus: Int, at index: Int, kind: UInt32) -> Bool { sb_insert_midi_fx(ptr, UInt32(bus), UInt32(index), kind) }
    func removeMidiFx(_ bus: Int, _ index: Int) { sb_remove_midi_fx(ptr, UInt32(bus), UInt32(index)) }
    func moveMidiFx(_ bus: Int, from: Int, to: Int) { sb_move_midi_fx(ptr, UInt32(bus), UInt32(from), UInt32(to)) }
    func setDeviceOn(_ bus: Int, slot: Int, _ on: Bool) { sb_set_device_on(ptr, UInt32(bus), Int32(slot), on) }
    func setParam(_ bus: Int, slot: Int, _ i: Int, _ v: Float) { sb_set_param(ptr, UInt32(bus), Int32(slot), UInt32(i), v) }

    /// Loads an Audio Unit. Returns the instance for the plugin view, or an error message.
    func loadPlugin(_ bus: Int, fxIndex: Int?, desc: AudioComponentDescription) -> Result<AudioUnit, PluginError> {
        var unit: UnsafeMutableRawPointer?
        var err = [CChar](repeating: 0, count: 512)
        let ok: Bool
        if let fxIndex {
            ok = sb_insert_plugin(ptr, UInt32(bus), UInt32(fxIndex), desc.componentType, desc.componentSubType,
                                  desc.componentManufacturer, &unit, &err, err.count)
        } else {
            ok = sb_set_instrument_plugin(ptr, UInt32(bus), desc.componentType, desc.componentSubType,
                                          desc.componentManufacturer, &unit, &err, err.count)
        }
        guard ok, let unit else { return .failure(PluginError(message: String(cString: err))) }
        return .success(unit.assumingMemoryBound(to: AudioUnit.Pointee.self))
    }
}

struct PluginError: Error {
    let message: String
}

/// Watches CoreAudio for default output device or nominal sample rate changes so the UI
/// can alert the user immediately instead of silently drifting or failing.
final class AudioDeviceMonitor: @unchecked Sendable {
    static let shared = AudioDeviceMonitor()

    private let lock = NSLock()
    private var started = false
    private var initialDevice: AudioDeviceID = kAudioObjectUnknown
    private var watchedDevice: AudioDeviceID = kAudioObjectUnknown
    private var _deviceChanged = false
    private var _currentRate: Double = 0

    private var defaultDeviceBlock: AudioObjectPropertyListenerBlock?
    private var rateBlock: AudioObjectPropertyListenerBlock?

    private init() {}

    func start() {
        lock.lock()
        guard !started else {
            lock.unlock()
            return
        }
        started = true
        initialDevice = Self.defaultOutputDevice()
        _currentRate = Self.nominalSampleRate(initialDevice)
        lock.unlock()

        let defAddr = AudioObjectPropertyAddress(
            mSelector: kAudioHardwarePropertyDefaultOutputDevice,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        let defBlock: AudioObjectPropertyListenerBlock = { [weak self] _, _ in
            self?.handleDefaultDeviceChange()
        }
        defaultDeviceBlock = defBlock
        var mutableDefAddr = defAddr
        AudioObjectAddPropertyListenerBlock(AudioObjectID(kAudioObjectSystemObject), &mutableDefAddr, DispatchQueue.main, defBlock)
        attachRateListener(to: initialDevice)
    }

    var state: (deviceChanged: Bool, currentRate: Double) {
        lock.lock()
        defer { lock.unlock() }
        return (_deviceChanged, _currentRate)
    }

    func acknowledgeChange() {
        let dev = Self.defaultOutputDevice()
        let rate = Self.nominalSampleRate(dev)
        lock.lock()
        initialDevice = dev
        _deviceChanged = false
        if rate > 0 { _currentRate = rate }
        lock.unlock()
        attachRateListener(to: dev)
    }

    private func handleDefaultDeviceChange() {
        let dev = Self.defaultOutputDevice()
        let rate = Self.nominalSampleRate(dev)
        lock.lock()
        _deviceChanged = (dev != initialDevice && dev != kAudioObjectUnknown)
        if rate > 0 { _currentRate = rate }
        lock.unlock()
        attachRateListener(to: dev)
    }

    private func attachRateListener(to device: AudioDeviceID) {
        let rateAddr = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyNominalSampleRate,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        lock.lock()
        let old = watchedDevice
        let oldBlock = rateBlock
        if old == device && oldBlock != nil {
            lock.unlock()
            return
        }
        watchedDevice = device
        lock.unlock()

        var mutableRateAddr = rateAddr
        if old != kAudioObjectUnknown, let oldBlock {
            AudioObjectRemovePropertyListenerBlock(old, &mutableRateAddr, DispatchQueue.main, oldBlock)
        }
        guard device != kAudioObjectUnknown else { return }
        let block: AudioObjectPropertyListenerBlock = { [weak self] _, _ in
            guard let self else { return }
            let rate = Self.nominalSampleRate(device)
            if rate > 0 {
                self.lock.lock()
                self._currentRate = rate
                self.lock.unlock()
            }
        }
        lock.lock()
        rateBlock = block
        lock.unlock()
        AudioObjectAddPropertyListenerBlock(device, &mutableRateAddr, DispatchQueue.main, block)
    }

    private static func defaultOutputDevice() -> AudioDeviceID {
        var dev = AudioDeviceID(kAudioObjectUnknown)
        var size = UInt32(MemoryLayout<AudioDeviceID>.size)
        var addr = AudioObjectPropertyAddress(
            mSelector: kAudioHardwarePropertyDefaultOutputDevice,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        let status = AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size, &dev)
        return status == noErr ? dev : kAudioObjectUnknown
    }

    private static func nominalSampleRate(_ device: AudioDeviceID) -> Double {
        guard device != kAudioObjectUnknown else { return 0 }
        var rate: Float64 = 0
        var size = UInt32(MemoryLayout<Float64>.size)
        var addr = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyNominalSampleRate,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        let status = AudioObjectGetPropertyData(device, &addr, 0, nil, &size, &rate)
        return status == noErr ? rate : 0
    }
}
