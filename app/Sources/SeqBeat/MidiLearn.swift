import CoreMIDI
import Foundation
import SwiftUI

/// Where a MIDI mapping points inside the project. Uses stable chain coordinates so
/// mappings survive saving and reopening a project file.
enum MidiTarget: Codable, Hashable {
    case volume(bus: Int)
    case pan(bus: Int)
    case send(trackBus: Int, returnBus: Int)
    case mute(bus: Int)
    case solo(bus: Int)
    case scene(index: Int)
    /// chain: 0 = MIDI fx, 1 = instrument, 2 = audio fx
    case deviceParam(bus: Int, chain: Int, deviceIndex: Int, paramIndex: Int)
    case crossfader
    case reloadA
    case play
    case stop
    case stopAll
    case tapTempo
    case nudgeDown
    case nudgeUp
}

struct MidiMapping: Codable, Hashable, Identifiable {
    var id: MidiTarget { target }
    var channel: UInt8   // 0...15
    var isNote: Bool
    var number: UInt8    // 0...127 (CC or Note number)
    var target: MidiTarget

    var shortLabel: String {
        isNote ? "N\(number)" : "CC\(number)"
    }
}

/// CoreMIDI listener and MIDI Map Mode controller. Runs all routing on the main actor
/// and writes to the engine solely through Project's lock-free command helpers.
@MainActor
@Observable
final class MidiMapper {
    static let shared = MidiMapper()

    var mapMode = false {
        didSet {
            if !mapMode { armedTarget = nil }
        }
    }
    var armedTarget: MidiTarget?
    var lastMessage = ""
    var inputCount = 0

    @ObservationIgnored weak var project: Project?
    @ObservationIgnored private var client: MIDIClientRef = 0
    @ObservationIgnored private var inputPort: MIDIPortRef = 0
    @ObservationIgnored private var outputPort: MIDIPortRef = 0
    @ObservationIgnored private var started = false
    @ObservationIgnored private var lastFeedbackTime: [MidiTarget: TimeInterval] = [:]
    @ObservationIgnored private var lastInputEchoGuard: TimeInterval = 0

    private init() {}

    func start(_ project: Project) {
        self.project = project
        guard !started else { return }
        started = true

        var c: MIDIClientRef = 0
        let status = MIDIClientCreateWithBlock("SeqBeat MIDI" as CFString, &c) { [weak self] _ in
            Task { @MainActor in self?.connectSources() }
        }
        guard status == noErr else { return }
        client = c

        var port: MIDIPortRef = 0
        let portStatus = MIDIInputPortCreateWithProtocol(client, "SeqBeat Input" as CFString, ._1_0, &port) { [weak self] eventList, _ in
            let list = eventList.pointee
            var packet = list.packet
            var events: [(ch: UInt8, isNote: Bool, num: UInt8, val: UInt8)] = []
            for _ in 0..<list.numPackets {
                let words = withUnsafeBytes(of: packet.words) { Array($0.bindMemory(to: UInt32.self)) }
                let count = min(Int(packet.wordCount), words.count)
                for i in 0..<count {
                    let w = words[i]
                    let msgType = (w >> 28) & 0x0F
                    // MIDI 1.0 Channel Voice message (UMP message type 0x2)
                    if msgType == 0x2 {
                        let statusByte = UInt8((w >> 16) & 0xFF)
                        let kind = statusByte & 0xF0
                        let ch = statusByte & 0x0F
                        let d1 = UInt8((w >> 8) & 0x7F)
                        let d2 = UInt8(w & 0x7F)
                        if kind == 0xB0 {
                            events.append((ch, false, d1, d2))
                        } else if kind == 0x90 && d2 > 0 {
                            events.append((ch, true, d1, d2))
                        }
                    }
                }
                packet = MIDIEventPacketNext(&packet).pointee
            }
            guard !events.isEmpty else { return }
            Task { @MainActor in
                guard let self else { return }
                for e in events {
                    self.handle(channel: e.ch, isNote: e.isNote, number: e.num, value: e.val)
                }
            }
        }
        guard portStatus == noErr else { return }
        inputPort = port
        var outPort: MIDIPortRef = 0
        if MIDIOutputPortCreate(client, "SeqBeat Output" as CFString, &outPort) == noErr {
            outputPort = outPort
        }
        connectSources()
    }

    /// Sends LED feedback (Note On / CC) to connected CoreMIDI destinations with
    /// throttling and echo-loop suppression.
    func sendFeedback(_ m: MidiMapping, value: UInt8) {
        guard outputPort != 0 else { return }
        let now = ProcessInfo.processInfo.systemUptime
        if let prev = lastFeedbackTime[m.target], now - prev < 0.015 { return }
        lastFeedbackTime[m.target] = now
        lastInputEchoGuard = now
        let status: UInt8 = (m.isNote ? 0x90 : 0xB0) | (m.channel & 0x0F)
        let bytes: [UInt8] = [status, m.number & 0x7F, value & 0x7F]
        var list = MIDIPacketList()
        let packet = MIDIPacketListInit(&list)
        _ = bytes.withUnsafeBufferPointer { buf in
            MIDIPacketListAdd(&list, MemoryLayout<MIDIPacketList>.size, packet, 0, buf.count, buf.baseAddress!)
        }
        let destCount = MIDIGetNumberOfDestinations()
        for i in 0..<destCount {
            let dest = MIDIGetDestination(i)
            if dest != 0 {
                MIDISend(outputPort, dest, &list)
            }
        }
    }

    private func connectSources() {
        guard inputPort != 0 else { return }
        let count = MIDIGetNumberOfSources()
        inputCount = count
        for i in 0..<count {
            let src = MIDIGetSource(i)
            if src != 0 {
                MIDIPortConnectSource(inputPort, src, nil)
            }
        }
    }

    func toggleMapMode() {
        mapMode.toggle()
    }

    func arm(_ target: MidiTarget) {
        if armedTarget == target {
            armedTarget = nil
        } else {
            armedTarget = target
        }
    }

    func binding(for target: MidiTarget) -> MidiMapping? {
        project?.midiMappings.first { $0.target == target }
    }

    func clear(_ target: MidiTarget) {
        guard let p = project else { return }
        let old = p.midiMappings
        guard old.contains(where: { $0.target == target }) else { return }
        p.midiMappings.removeAll { $0.target == target }
        p.record("Clear MIDI Mapping") { proj in proj.restoreMidiMappings(old) }
    }

    func handle(channel: UInt8, isNote: Bool, number: UInt8, value: UInt8) {
        lastMessage = "\(isNote ? "Note" : "CC") \(number) ch\(channel + 1) = \(value)"
        guard let p = project else { return }

        if mapMode, let target = armedTarget {
            let old = p.midiMappings
            p.midiMappings.removeAll { $0.target == target || ($0.channel == channel && $0.isNote == isNote && $0.number == number) }
            p.midiMappings.append(MidiMapping(channel: channel, isNote: isNote, number: number, target: target))
            p.record("MIDI Learn") { proj in proj.restoreMidiMappings(old) }
            armedTarget = nil
            return
        }

        let norm = Float(value) / 127.0
        for m in p.midiMappings where m.channel == channel && m.isNote == isNote && m.number == number {
            apply(m.target, norm: norm, isNote: isNote, on: p)
        }
    }

    private func apply(_ target: MidiTarget, norm: Float, isNote: Bool, on p: Project) {
        switch target {
        case .volume(let bus):
            guard let t = track(for: bus, in: p) else { return }
            let g: Float = norm <= 0.005 ? 0 : (norm <= 0.75
                ? dbToGain(-60 + (norm / 0.75) * 60)
                : dbToGain(((norm - 0.75) / 0.25) * 6))
            p.setVolume(t, abs(gainToDb(max(g, 1e-6))) < 0.05 ? 1.0 : g)
        case .pan(let bus):
            guard let t = track(for: bus, in: p) else { return }
            p.setPan(t, norm * 2 - 1)
        case .send(let tb, let rb):
            guard let t = track(for: tb, in: p), let r = track(for: rb, in: p) else { return }
            let g: Float = norm <= 0.005 ? 0 : dbToGain(-60 + norm * 60)
            p.setSend(t, r, g)
        case .mute(let bus):
            guard let t = track(for: bus, in: p) else { return }
            if isNote || norm >= 0.5 {
                p.toggleMute(t)
                if let m = p.midiMappings.first(where: { $0.target == target }) {
                    sendFeedback(m, value: t.mute ? 0 : 127)
                }
            }
        case .solo(let bus):
            guard let t = track(for: bus, in: p) else { return }
            if isNote || norm >= 0.5 {
                p.toggleSolo(t)
                if let m = p.midiMappings.first(where: { $0.target == target }) {
                    sendFeedback(m, value: t.solo ? 127 : 0)
                }
            }
        case .scene(let idx):
            guard idx >= 0 && idx < p.sceneCount else { return }
            if isNote || norm >= 0.5 {
                if let bpm = MasterColumn.parseSceneBpm(p.sceneName(idx)) { p.setBpm(bpm) }
                Engine.shared.launchScene(idx)
                for m in p.midiMappings {
                    if case .scene(let other) = m.target {
                        sendFeedback(m, value: other == idx ? 127 : 0)
                    }
                }
            }
        case .deviceParam(let bus, let chain, let idx, let paramIdx):
            guard let t = track(for: bus, in: p) else { return }
            let dev: DeviceModel?
            switch chain {
            case 0: dev = t.midiFx.indices.contains(idx) ? t.midiFx[idx] : nil
            case 1: dev = t.instrument
            default: dev = t.fx.indices.contains(idx) ? t.fx[idx] : nil
            }
            guard let d = dev, let spec = d.spec, spec.params.indices.contains(paramIdx) else { return }
            p.setParam(t, d, paramIdx, spec.params[paramIdx].value(at: Double(norm)))
        case .crossfader:
            p.setCrossfade(Double(norm))
        case .reloadA:
            if isNote || norm >= 0.5 { p.reloadSnapshotA() }
        case .play:
            if isNote || norm >= 0.5 { Engine.shared.play() }
        case .stop:
            if isNote || norm >= 0.5 { Engine.shared.stop() }
        case .stopAll:
            if isNote || norm >= 0.5 { Engine.shared.stopAll() }
        case .tapTempo:
            if isNote || norm >= 0.5 {
                NotificationCenter.default.post(name: .seqbeatTapTempo, object: nil)
            }
        case .nudgeDown:
            Engine.shared.setNudge(norm >= 0.5 ? -0.03 : 0)
        case .nudgeUp:
            Engine.shared.setNudge(norm >= 0.5 ? 0.03 : 0)
        }
    }

    private func track(for bus: Int, in p: Project) -> TrackModel? {
        if bus == masterBus { return p.master }
        if let t = p.tracks.first(where: { $0.bus == bus }) { return t }
        return p.returns.first(where: { $0.bus == bus })
    }
}

/// Overlay shown on mappable controls while MIDI Map Mode is enabled.
struct MidiMapOverlay: ViewModifier {
    let target: MidiTarget
    private var mapper: MidiMapper { MidiMapper.shared }

    func body(content: Content) -> some View {
        if mapper.mapMode {
            let armed = mapper.armedTarget == target
            let mapped = mapper.binding(for: target)
            content
                .overlay {
                    RoundedRectangle(cornerRadius: 3)
                        .stroke(armed ? Theme.accent : Theme.solo.opacity(mapped != nil ? 0.95 : 0.6), lineWidth: armed ? 2 : 1)
                        .background(RoundedRectangle(cornerRadius: 3).fill((armed ? Theme.accent : Theme.solo).opacity(armed ? 0.2 : 0.08)))
                }
                .overlay(alignment: .topTrailing) {
                    if armed || mapped != nil {
                        Text(armed ? "MAP" : (mapped?.shortLabel ?? ""))
                            .font(.system(size: 7, weight: .bold))
                            .foregroundStyle(.black)
                            .padding(.horizontal, 2)
                            .padding(.vertical, 0.5)
                            .background(RoundedRectangle(cornerRadius: 2).fill(armed ? Theme.accent : Theme.solo))
                            .offset(x: 1, y: -1)
                    }
                }
                .contentShape(Rectangle())
                .highPriorityGesture(TapGesture().onEnded { mapper.arm(target) })
                .contextMenu {
                    if mapped != nil {
                        Button("Clear MIDI Mapping") { mapper.clear(target) }
                    }
                }
        } else {
            content
        }
    }
}

extension View {
    func midiMappable(_ target: MidiTarget) -> some View {
        modifier(MidiMapOverlay(target: target))
    }
}

extension Notification.Name {
    static let seqbeatTapTempo = Notification.Name("seqbeat.tapTempo")
}
