import AppKit
import MetalKit
import Observation
import QuartzCore
import SwiftUI

/// Zoom, scroll and drag feedback of the arrangement, shared by the Metal canvas, the
/// text overlay and the track headers.
@MainActor
@Observable
final class ArrViewState {
    static let laneH: CGFloat = 64
    static let rulerH: CGFloat = 26

    /// Points per tick. 40 points per beat to start.
    var pxPerTick: Double = 40.0 / Double(PPQ)
    /// Tick at the left edge.
    var scrollX: Double = 0
    /// Points scrolled down in the lanes.
    var scrollY: Double = 0
    var follow = true
    /// Lane the dragged clip hovers, relative to its own lane.
    var dragLaneOffset = 0
    var draggingClip: UUID?
    /// Last frame: instances drawn and CPU time to build and encode them.
    @ObservationIgnored var lastInstances = 0
    @ObservationIgnored var lastFrameMs = 0.0
    @ObservationIgnored var frames = 0

    @ObservationIgnored static weak var sharedForTest: ArrViewState?
    init() { Self.sharedForTest = self }

    func x(_ tick: Double) -> Double { (tick - scrollX) * pxPerTick }
    func tick(_ x: Double) -> Double { scrollX + x / pxPerTick }
    func laneY(_ i: Int) -> Double { Double(Self.rulerH) + Double(i) * Double(Self.laneH) - scrollY }

    /// Grid spacing in ticks: the finest musical unit at least 14 points wide.
    var grid: Int {
        for g in [STEP, PPQ, BAR, 2 * BAR, 4 * BAR, 8 * BAR, 16 * BAR] where Double(g) * pxPerTick >= 14 { return g }
        return 32 * BAR
    }

    func zoom(by factor: Double, around px: Double) {
        let anchor = tick(px)
        pxPerTick = min(max(pxPerTick * factor, 0.4 / Double(PPQ)), 600.0 / Double(PPQ))
        scrollX = max(0, anchor - px / pxPerTick)
    }
}

private struct RectInstance {
    var rect: SIMD4<Float>
    var color: SIMD4<Float>
}

private let shaderSource = """
#include <metal_stdlib>
using namespace metal;
struct Inst { float4 rect; float4 color; };
struct VOut { float4 pos [[position]]; float4 color; };
vertex VOut rect_vertex(uint vid [[vertex_id]], uint iid [[instance_id]],
                        const device Inst *inst [[buffer(0)]], constant float2 &view [[buffer(1)]]) {
    Inst r = inst[iid];
    float2 corner = float2(float(vid & 1), float(vid >> 1));
    float2 p = r.rect.xy + corner * r.rect.zw;
    VOut o;
    o.pos = float4(p.x / view.x * 2.0 - 1.0, 1.0 - p.y / view.y * 2.0, 0.0, 1.0);
    o.color = r.color;
    return o;
}
fragment float4 rect_fragment(VOut in [[stage_in]]) { return in.color; }
"""

/// The arrangement timeline, drawn with Metal as instanced rectangles. It redraws only
/// when something it read while drawing changes (Observation), or the view resizes.
@MainActor
final class ArrangementCanvas: MTKView, MTKViewDelegate {
    private let project: Project
    private let state: ArrViewState
    private let status: Status
    private var queue: MTLCommandQueue?
    private var pipeline: MTLRenderPipelineState?
    private var instances: [RectInstance] = []
    private var colorCache: [Color: SIMD4<Float>] = [:]

    private enum HitEdge { case none, left, right }

    private enum Drag {
        case ruler(start: Int, moved: Bool)
        case move(ArrClipModel, TrackModel, grab: Double, lane: Int, was: (start: Int, len: Int))
        case resize(ArrClipModel, TrackModel, was: (start: Int, len: Int))
        case trimLeft(ArrClipModel, TrackModel, was: (start: Int, len: Int), origRegionStart: Int)
    }
    private var drag: Drag?

    init(project: Project, state: ArrViewState, status: Status) {
        self.project = project
        self.state = state
        self.status = status
        let dev = MTLCreateSystemDefaultDevice()
        super.init(frame: .zero, device: dev)
        colorPixelFormat = .bgra8Unorm
        colorspace = CGColorSpace(name: CGColorSpace.sRGB)
        let rgb = ThemeStore.shared.palette.clearRGB
        clearColor = MTLClearColor(red: rgb.r, green: rgb.g, blue: rgb.b, alpha: 1)
        isPaused = true
        enableSetNeedsDisplay = true
        framebufferOnly = true
        delegate = self
        registerForDraggedTypes([.fileURL])
        Self.current = self
        guard let dev else {
            project.lastError = "No Metal device: the arrangement cannot be drawn"
            return
        }
        queue = dev.makeCommandQueue()
        do {
            let lib = try dev.makeLibrary(source: shaderSource, options: nil)
            let d = MTLRenderPipelineDescriptor()
            d.vertexFunction = lib.makeFunction(name: "rect_vertex")
            d.fragmentFunction = lib.makeFunction(name: "rect_fragment")
            let ca = d.colorAttachments[0]!
            ca.pixelFormat = colorPixelFormat
            ca.isBlendingEnabled = true
            ca.sourceRGBBlendFactor = .sourceAlpha
            ca.destinationRGBBlendFactor = .oneMinusSourceAlpha
            ca.sourceAlphaBlendFactor = .one
            ca.destinationAlphaBlendFactor = .oneMinusSourceAlpha
            pipeline = try dev.makeRenderPipelineState(descriptor: d)
        } catch {
            project.lastError = "Arrangement shader: \(error.localizedDescription)"
        }
    }

    @available(*, unavailable)
    required init(coder: NSCoder) { fatalError("not used") }

    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }

    // MARK: drawing

    nonisolated func mtkView(_ view: MTKView, drawableSizeWillChange size: CGSize) {
        MainActor.assumeIsolated { needsDisplay = true }
    }

    nonisolated func draw(in view: MTKView) {
        MainActor.assumeIsolated { render() }
    }

    private func render() {
        let t0 = CACurrentMediaTime()
        withObservationTracking {
            build()
        } onChange: { [weak self] in
            DispatchQueue.main.async { self?.needsDisplay = true }
        }
        guard let pipeline, let queue, let pass = currentRenderPassDescriptor, let drawable = currentDrawable,
              let cmd = queue.makeCommandBuffer(), let enc = cmd.makeRenderCommandEncoder(descriptor: pass) else { return }
        if !instances.isEmpty, let buf = device?.makeBuffer(bytes: instances, length: instances.count * MemoryLayout<RectInstance>.stride,
                                                              options: .storageModeShared) {
            var size = SIMD2<Float>(Float(bounds.width), Float(bounds.height))
            enc.setRenderPipelineState(pipeline)
            enc.setVertexBuffer(buf, offset: 0, index: 0)
            enc.setVertexBytes(&size, length: MemoryLayout<SIMD2<Float>>.size, index: 1)
            enc.drawPrimitives(type: .triangleStrip, vertexStart: 0, vertexCount: 4, instanceCount: instances.count)
        }
        enc.endEncoding()
        cmd.present(drawable)
        cmd.commit()
        state.lastInstances = instances.count
        state.lastFrameMs = (CACurrentMediaTime() - t0) * 1000
        state.frames += 1
    }

    private func rgba(_ c: Color, _ alpha: Float = 1) -> SIMD4<Float> {
        var v: SIMD4<Float>
        if let cached = colorCache[c] {
            v = cached
        } else {
            let n = NSColor(c).usingColorSpace(.sRGB) ?? .gray
            v = SIMD4(Float(n.redComponent), Float(n.greenComponent), Float(n.blueComponent), Float(n.alphaComponent))
            colorCache[c] = v
        }
        v.w *= alpha
        return v
    }

    private func gray(_ w: Float, _ a: Float = 1) -> SIMD4<Float> { SIMD4(w, w, w, a) }

    private func rect(_ x: Double, _ y: Double, _ w: Double, _ h: Double, _ c: SIMD4<Float>) {
        guard w > 0, h > 0 else { return }
        instances.append(RectInstance(rect: SIMD4(Float(x), Float(y), Float(w), Float(h)), color: c))
    }

    /// Reads the model and builds every rectangle of the frame.
    private func build() {
        instances.removeAll(keepingCapacity: true)
        let W = Double(bounds.width), H = Double(bounds.height)
        let rulerH = Double(ArrViewState.rulerH), laneH = Double(ArrViewState.laneH)
        let t0 = state.tick(0), t1 = state.tick(W)
        let grid = state.grid
        let tracks = project.tracks

        // Lanes
        for (i, t) in tracks.enumerated() {
            let y = state.laneY(i)
            guard y + laneH > rulerH, y < H else { continue }
            let sel = project.selectedTrackID == t.id
            rect(0, y, W, laneH - 1, gray(sel ? 0.19 : (i % 2 == 0 ? 0.155 : 0.145)))
        }
        // Grid
        let lanesBottom = min(H, state.laneY(tracks.count))
        var g = (Int(t0) / grid) * grid
        while Double(g) <= t1 {
            let x = state.x(Double(g))
            let bar = g % BAR == 0
            rect(x, rulerH, bar ? 1 : 0.5, max(0, lanesBottom - rulerH), gray(0, bar ? 0.55 : 0.3))
            g += grid
        }
        // Loop region over the lanes
        if project.loopOn {
            let x0 = state.x(Double(project.loopStart)), x1 = state.x(Double(project.loopEnd))
            rect(x0, rulerH, x1 - x0, max(0, lanesBottom - rulerH), gray(1, 0.035))
        }
        // Clips
        for (i, t) in tracks.enumerated() {
            for a in t.arrangement {
                var lane = i
                if a.id == state.draggingClip { lane = min(max(0, i + state.dragLaneOffset), tracks.count - 1) }
                let y = state.laneY(lane)
                guard y + laneH > rulerH, y < H, Double(a.end) > t0, Double(a.start) < t1 else { continue }
                drawClip(a, y: y + 2, h: laneH - 5, W: W)
            }
        }
        // Ruler
        rect(0, 0, W, rulerH, gray(0.19))
        rect(0, rulerH - 1, W, 1, gray(0, 0.6))
        let rg = max(grid, PPQ)
        g = (Int(t0) / rg) * rg
        while Double(g) <= t1 {
            let bar = g % BAR == 0
            rect(state.x(Double(g)), bar ? 4 : rulerH - 7, 1, bar ? rulerH - 5 : 6, gray(0.6, bar ? 0.9 : 0.5))
            g += rg
        }
        let lx0 = state.x(Double(project.loopStart)), lx1 = state.x(Double(project.loopEnd))
        rect(lx0, rulerH - 7, lx1 - lx0, 6, project.loopOn ? rgba(Theme.accent, 0.9) : gray(0.5, 0.5))
        // Playhead
        let song = status.songTicks
        let px = state.x(song)
        if px >= -2, px <= W + 2 {
            rect(px - 0.75, 0, 1.5, H, gray(1, status.playing ? 0.95 : 0.6))
        }
        if state.follow, status.playing, px > W - 30 || px < 0 {
            let target = max(0, song - 30 / state.pxPerTick)
            DispatchQueue.main.async { [state] in state.scrollX = target }
        }
    }

    private func drawClip(_ a: ArrClipModel, y: Double, h: Double, W: Double) {
        let c = a.clip
        let x0 = state.x(Double(a.start)), x1 = state.x(Double(a.end))
        let vx0 = max(x0, 0), vx1 = min(x1, W)
        let selected = project.selectedArrClip?.id == a.id
        let headH = 14.0
        rect(vx0, y, vx1 - vx0, h, rgba(c.color, 0.28))
        rect(vx0, y, vx1 - vx0, headH, rgba(c.color, selected ? 1 : 0.85))
        let clipLen = max(STEP, c.lenTicks)
        // Loop boundaries of the clip content
        var k = a.start + clipLen
        while k < a.end {
            let x = state.x(Double(k))
            if x > vx0, x < vx1 { rect(x, y + headH, 1, h - headH, rgba(c.color, 0.5)) }
            k += clipLen
        }
        let cy = y + headH + 2, ch = h - headH - 4
        if c.isAudio {
            drawWave(a, x0: vx0, x1: vx1, y: cy, h: ch)
        } else if !c.notes.isEmpty {
            let lo = Int(c.notes.map(\.pitch).min()!), hi = max(lo + 11, Int(c.notes.map(\.pitch).max()!))
            let rowH = ch / Double(hi - lo + 1)
            let first = max(0, (Int(state.tick(vx0)) - a.start) / clipLen)
            var rep = first
            while a.start + rep * clipLen < a.end {
                let base = a.start + rep * clipLen
                if state.x(Double(base)) > vx1 { break }
                for n in c.notes {
                    let s = base + n.start
                    guard s < a.end else { continue }
                    let e = min(s + n.len, a.end)
                    let nx = state.x(Double(s)), nw = max(1.5, state.x(Double(e)) - nx - 0.5)
                    guard nx + nw > vx0, nx < vx1 else { continue }
                    let ny = cy + Double(hi - Int(n.pitch)) * rowH
                    rect(nx, ny, nw, max(1.5, rowH - 0.5), rgba(c.color, 0.5 + 0.5 * Float(n.vel) / 127))
                }
                rep += 1
            }
        }
        if selected {
            let w = vx1 - vx0
            rect(vx0, y, w, 1, gray(1))
            rect(vx0, y + h - 1, w, 1, gray(1))
            if x0 >= 0 { rect(x0, y, 1, h, gray(1)) }
            if x1 <= W { rect(x1 - 1, y, 1, h, gray(1)) }
        }
    }

    /// One column per point: the min/max of the sample frames under it.
    private func drawWave(_ a: ArrClipModel, x0: Double, x1: Double, y: Double, h: Double) {
        let c = a.clip
        guard let s = c.sample, !s.mins.isEmpty else { return }
        let clipLen = Double(max(STEP, c.lenTicks))
        // Sample frames per tick of clip time.
        let fpt = c.fit ? Double(s.frames) / clipLen : 60.0 / project.bpm / Double(PPQ) * s.sampleRate
        let mid = y + h / 2, amp = h / 2 * Double(c.gain)
        let color = rgba(c.color, 0.95)
        var x = x0.rounded(.down)
        while x < x1 {
            let ta = state.tick(x) - Double(a.start), tb = state.tick(x + 1) - Double(a.start)
            let la = ta.truncatingRemainder(dividingBy: clipLen), lb = la + (tb - ta)
            let fa = Int(la * fpt), fb = Int(lb * fpt)
            let b0 = fa / SampleRef.peakBlock, b1 = max(b0 + 1, fb / SampleRef.peakBlock)
            if b0 < s.mins.count {
                var lo: Float = 0, hi: Float = 0
                for b in b0..<min(b1, s.mins.count) {
                    lo = min(lo, s.mins[b])
                    hi = max(hi, s.maxs[b])
                }
                let top = mid - Double(hi) * amp, bot = mid - Double(lo) * amp
                rect(x, max(y, top), 1, max(1, min(y + h, bot) - max(y, top)), color)
            }
            x += 1
        }
    }

    /// The frame rendered offscreen and read back, for the self test (window snapshots do
    /// not capture Metal layers).
    func snapshot(scale: CGFloat = 2) -> CGImage? {
        guard let device, let pipeline, let queue, bounds.width > 0, bounds.height > 0 else { return nil }
        build()
        let w = Int(bounds.width * scale), h = Int(bounds.height * scale)
        let td = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .bgra8Unorm, width: w, height: h, mipmapped: false)
        td.usage = [.renderTarget]
        td.storageMode = device.hasUnifiedMemory ? .shared : .managed
        guard let tex = device.makeTexture(descriptor: td), let cmd = queue.makeCommandBuffer() else { return nil }
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = tex
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].storeAction = .store
        pass.colorAttachments[0].clearColor = clearColor
        guard let enc = cmd.makeRenderCommandEncoder(descriptor: pass) else { return nil }
        if !instances.isEmpty, let buf = device.makeBuffer(bytes: instances, length: instances.count * MemoryLayout<RectInstance>.stride) {
            var size = SIMD2<Float>(Float(bounds.width), Float(bounds.height))
            enc.setRenderPipelineState(pipeline)
            enc.setVertexBuffer(buf, offset: 0, index: 0)
            enc.setVertexBytes(&size, length: MemoryLayout<SIMD2<Float>>.size, index: 1)
            enc.drawPrimitives(type: .triangleStrip, vertexStart: 0, vertexCount: 4, instanceCount: instances.count)
        }
        enc.endEncoding()
        if tex.storageMode == .managed, let blit = cmd.makeBlitCommandEncoder() {
            blit.synchronize(resource: tex)
            blit.endEncoding()
        }
        cmd.commit()
        cmd.waitUntilCompleted()
        var bytes = [UInt8](repeating: 0, count: w * h * 4)
        tex.getBytes(&bytes, bytesPerRow: w * 4, from: MTLRegionMake2D(0, 0, w, h), mipmapLevel: 0)
        guard let ctx = CGContext(data: &bytes, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4,
                                  space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                  bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)
        else { return nil }
        return ctx.makeImage()
    }

    static weak var current: ArrangementCanvas?

    /// Point in window coordinates for a canvas-local point (self test).
    func windowPoint(_ p: CGPoint) -> CGPoint { convert(p, to: nil) }

    // MARK: hit testing

    private func lane(at y: Double) -> Int? {
        let i = Int(((y - Double(ArrViewState.rulerH) + state.scrollY) / Double(ArrViewState.laneH)).rounded(.down))
        return project.tracks.indices.contains(i) ? i : nil
    }

    private func snap(_ tick: Double, round: Bool = false) -> Int {
        let g = Double(NSEvent.modifierFlags.contains(.command) ? STEP : state.grid)
        let v = round ? (tick / g).rounded() * g : (tick / g).rounded(.down) * g
        return max(0, Int(v))
    }

    private func hit(_ t: TrackModel, x: Double) -> (ArrClipModel, edge: HitEdge)? {
        let tick = state.tick(x)
        guard let a = t.arrangement.last(where: { Double($0.start) <= tick && tick < Double($0.end) }) else { return nil }
        if state.x(Double(a.end)) - x < 6 { return (a, .right) }
        if x - state.x(Double(a.start)) < 6 { return (a, .left) }
        return (a, .none)
    }

    // MARK: mouse and keyboard

    override func mouseDown(with e: NSEvent) {
        window?.makeFirstResponder(self)
        let p = convert(e.locationInWindow, from: nil)
        if p.y < ArrViewState.rulerH {
            drag = .ruler(start: snap(state.tick(p.x)), moved: false)
            return
        }
        guard let li = lane(at: p.y) else {
            if e.clickCount == 2, let t = project.addTrack(kind: .midi) { project.selectArr(t, nil) }
            return
        }
        let t = project.tracks[li]
        if let (a, edge) = hit(t, x: p.x) {
            project.selectArr(t, a)
            switch edge {
            case .right:
                drag = .resize(a, t, was: (a.start, a.len))
            case .left:
                drag = .trimLeft(a, t, was: (a.start, a.len), origRegionStart: a.clip.region?.start ?? 0)
            case .none:
                var target = a
                if e.modifierFlags.contains(.option), let copy = project.addArrClip(t, start: a.start, clip: a.clip, len: a.len) {
                    target = copy
                    project.selectArr(t, copy)
                }
                drag = .move(target, t, grab: state.tick(p.x) - Double(target.start), lane: li, was: (target.start, target.len))
                state.draggingClip = target.id
                state.dragLaneOffset = 0
            }
            return
        }
        project.selectArr(t, nil)
        let at = snap(state.tick(p.x))
        if e.clickCount == 2 {
            if t.isAudio {
                if let url = chooseAudioFile(), let c = project.audioClip(url, color: t.color),
                   let a = project.addArrClip(t, start: at, clip: c) {
                    project.selectArr(t, a)
                }
            } else if let a = project.addArrClip(t, start: at, clip: ClipModel(name: "Clip", color: t.color)) {
                project.selectArr(t, a)
            }
        } else {
            Engine.shared.locate(at)
        }
    }

    override func mouseDragged(with e: NSEvent) {
        let p = convert(e.locationInWindow, from: nil)
        switch drag {
        case let .ruler(start, _):
            let now = snap(state.tick(p.x), round: true)
            if now != start {
                project.setLoop(on: true, start: min(start, now), end: max(start, now))
                drag = .ruler(start: start, moved: true)
            }
        case let .move(a, _, grab, li, _):
            a.start = snap(state.tick(p.x) - grab, round: true)
            if let l = lane(at: p.y) { state.dragLaneOffset = l - li }
        case let .resize(a, _, _):
            a.len = max(STEP, snap(state.tick(p.x), round: true) - a.start)
        case let .trimLeft(a, _, was, origRegionStart):
            let newStart = min(max(0, snap(state.tick(p.x), round: true)), was.start + was.len - STEP)
            let delta = newStart - was.start
            a.start = newStart
            a.len = was.len - delta
            if a.clip.isAudio {
                var r = a.clip.region ?? ClipRegion()
                r.start = max(0, origRegionStart + delta)
                a.clip.region = r
            }
        case nil:
            break
        }
    }

    override func mouseUp(with e: NSEvent) {
        switch drag {
        case let .ruler(start, moved):
            if !moved { Engine.shared.locate(start) }
        case let .move(a, t, _, li, was):
            let dst = project.tracks.indices.contains(li + state.dragLaneOffset) ? project.tracks[li + state.dragLaneOffset] : t
            state.draggingClip = nil
            state.dragLaneOffset = 0
            project.moveArrClip(a, from: t, to: dst, start: a.start, was: was)
        case let .resize(a, t, was):
            project.setArrClipFrame(t, a, start: a.start, len: a.len, was: was)
        case let .trimLeft(a, t, was, _):
            if a.clip.isAudio { project.push(t, a.slot) }
            project.setArrClipFrame(t, a, start: a.start, len: a.len, was: was)
        case nil:
            break
        }
        drag = nil
    }

    override func mouseMoved(with e: NSEvent) {
        let p = convert(e.locationInWindow, from: nil)
        if p.y > ArrViewState.rulerH, let li = lane(at: p.y), let (_, edge) = hit(project.tracks[li], x: p.x), edge != .none {
            NSCursor.resizeLeftRight.set()
        } else {
            NSCursor.arrow.set()
        }
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        trackingAreas.forEach(removeTrackingArea)
        addTrackingArea(NSTrackingArea(rect: bounds, options: [.mouseMoved, .activeInKeyWindow, .inVisibleRect], owner: self))
    }

    override func scrollWheel(with e: NSEvent) {
        let p = convert(e.locationInWindow, from: nil)
        let k = e.hasPreciseScrollingDeltas ? 1.0 : 12.0
        if e.modifierFlags.contains(.command) || e.modifierFlags.contains(.option) {
            state.zoom(by: exp(Double(e.scrollingDeltaY) * k * 0.01), around: p.x)
            return
        }
        state.scrollX = max(0, state.scrollX - Double(e.scrollingDeltaX) * k / state.pxPerTick)
        let content = Double(project.tracks.count) * Double(ArrViewState.laneH)
        let visible = Double(bounds.height - ArrViewState.rulerH)
        state.scrollY = min(max(0, state.scrollY - Double(e.scrollingDeltaY) * k), max(0, content - visible + 40))
        if e.scrollingDeltaX != 0 { state.follow = false }
    }

    override func magnify(with e: NSEvent) {
        state.zoom(by: 1 + Double(e.magnification), around: convert(e.locationInWindow, from: nil).x)
    }

    override func keyDown(with e: NSEvent) {
        guard let a = project.selectedArrClip, let t = project.selectedTrack else { return super.keyDown(with: e) }
        if project.stageLock { return super.keyDown(with: e) }
        switch e.keyCode {
        case 51, 117: // delete, forward delete
            project.deleteArrClip(t, a)
        case 2 where e.modifierFlags.contains(.command): // cmd-D
            project.duplicateArrClip(t, a)
        default:
            super.keyDown(with: e)
        }
    }

    // MARK: file drops

    override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation { .copy }
    override func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation { .copy }

    override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
        let urls = (sender.draggingPasteboard.readObjects(forClasses: [NSURL.self],
                                                           options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? [])
            .filter(SampleLoader.isAudio)
        guard !urls.isEmpty else { return false }
        let p = convert(sender.draggingLocation, from: nil)
        var target: TrackModel?
        if let li = lane(at: p.y), project.tracks[li].isAudio { target = project.tracks[li] }
        if target == nil { target = project.addTrack(kind: .audio) }
        guard let t = target else { return false }
        var at = snap(state.tick(p.x))
        for url in urls {
            guard let c = project.audioClip(url, color: t.color), let a = project.addArrClip(t, start: at, clip: c) else { continue }
            project.selectArr(t, a)
            at = a.end
        }
        return true
    }
}

struct ArrangementMetal: NSViewRepresentable {
    let project: Project
    let state: ArrViewState
    let status: Status

    func makeNSView(context: Context) -> ArrangementCanvas {
        ArrangementCanvas(project: project, state: state, status: status)
    }

    func updateNSView(_ v: ArrangementCanvas, context: Context) {
        v.needsDisplay = true
    }
}
