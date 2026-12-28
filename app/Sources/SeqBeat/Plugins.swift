import AppKit
import AudioToolbox
import AVFoundation
import CoreAudioKit
import ObjectiveC

struct PluginInfo: Identifiable, Hashable {
    let id: String
    let name: String
    let manufacturer: String
    let desc: AudioComponentDescription
    var isInstrument: Bool { desc.componentType == kAudioUnitType_MusicDevice || desc.componentType == kAudioUnitType_Generator }

    static func == (a: PluginInfo, b: PluginInfo) -> Bool { a.id == b.id }
    func hash(into h: inout Hasher) { h.combine(id) }
}

enum PluginCatalog {
    /// Audio Units installed on this Mac: instruments and effects.
    static func scan() -> (instruments: [PluginInfo], effects: [PluginInfo]) {
        let mgr = AVAudioUnitComponentManager.shared()
        func list(_ type: OSType) -> [PluginInfo] {
            let d = AudioComponentDescription(componentType: type, componentSubType: 0, componentManufacturer: 0,
                                              componentFlags: 0, componentFlagsMask: 0)
            return mgr.components(matching: d).map { c in
                let a = c.audioComponentDescription
                return PluginInfo(id: "\(a.componentType)-\(a.componentSubType)-\(a.componentManufacturer)",
                                  name: c.name, manufacturer: c.manufacturerName, desc: a)
            }
        }
        let inst = list(kAudioUnitType_MusicDevice).sorted { ($0.manufacturer, $0.name) < ($1.manufacturer, $1.name) }
        let fx = (list(kAudioUnitType_Effect) + list(kAudioUnitType_MusicEffect))
            .sorted { ($0.manufacturer, $0.name) < ($1.manufacturer, $1.name) }
        return (inst, fx)
    }
}

/// Floating windows that show each plugin's own editor.
@MainActor
final class PluginWindows: NSObject, NSWindowDelegate {
    static let shared = PluginWindows()
    private var windows: [UUID: NSWindow] = [:]

    func open(_ d: DeviceModel, title: String) {
        if let w = windows[d.id] {
            w.makeKeyAndOrderFront(nil)
            return
        }
        guard let unit = d.unit, let view = Self.makeView(unit) else { return }
        let w = NSWindow(contentRect: NSRect(origin: .zero, size: view.frame.size),
                         styleMask: [.titled, .closable, .miniaturizable], backing: .buffered, defer: false)
        w.title = title
        w.contentView = view
        w.isReleasedWhenClosed = false
        w.level = .floating
        w.delegate = self
        w.center()
        w.makeKeyAndOrderFront(nil)
        windows[d.id] = w
    }

    func close(_ d: DeviceModel) {
        if let w = windows.removeValue(forKey: d.id) {
            w.delegate = nil
            w.contentView = nil
            w.close()
        }
    }

    func close(devicesOf t: TrackModel) {
        if let i = t.instrument { close(i) }
        t.fx.forEach { close($0) }
    }

    nonisolated func windowWillClose(_ n: Notification) {
        MainActor.assumeIsolated {
            guard let w = n.object as? NSWindow, let id = windows.first(where: { $0.value === w })?.key else { return }
            windows[id] = nil
            w.contentView = nil
        }
    }

    /// The plugin's Cocoa view (AUv2 `kAudioUnitProperty_CocoaUI`), else a generic parameter view.
    static func makeView(_ unit: AudioUnit) -> NSView? {
        var size: UInt32 = 0
        var writable: DarwinBoolean = false
        if AudioUnitGetPropertyInfo(unit, kAudioUnitProperty_CocoaUI, kAudioUnitScope_Global, 0, &size, &writable) == noErr,
           size >= UInt32(MemoryLayout<AudioUnitCocoaViewInfo>.size) {
            let raw = UnsafeMutableRawPointer.allocate(byteCount: Int(size), alignment: 16)
            defer { raw.deallocate() }
            if AudioUnitGetProperty(unit, kAudioUnitProperty_CocoaUI, kAudioUnitScope_Global, 0, raw, &size) == noErr {
                let info = raw.load(as: AudioUnitCocoaViewInfo.self)
                let url = info.mCocoaAUViewBundleLocation.takeRetainedValue() as URL
                let className = info.mCocoaAUViewClass.takeRetainedValue() as String
                if let bundle = Bundle(url: url), bundle.load(),
                   let cls = bundle.classNamed(className) as? NSObject.Type,
                   let view = cocoaView(factory: cls.init(), unit: unit) {
                    return view
                }
            }
        }
        let generic = AUGenericView(audioUnit: unit)
        generic.showsExpertParameters = true
        generic.frame.size = NSSize(width: max(generic.frame.width, 420), height: max(generic.frame.height, 200))
        return generic
    }

    /// Calls `-[<AUCocoaUIBase> uiViewForAudioUnit:withSize:]`. The protocol is not exposed to
    /// Swift, so the method is looked up and called through the Objective-C runtime.
    private static func cocoaView(factory: NSObject, unit: AudioUnit) -> NSView? {
        typealias Fn = @convention(c) (AnyObject, Selector, AudioUnit, NSSize) -> Unmanaged<NSView>?
        let sel = NSSelectorFromString("uiViewForAudioUnit:withSize:")
        guard let m = class_getInstanceMethod(type(of: factory), sel) else { return nil }
        let fn = unsafeBitCast(method_getImplementation(m), to: Fn.self)
        return fn(factory, sel, unit, NSSize(width: 800, height: 600))?.takeUnretainedValue()
    }
}
