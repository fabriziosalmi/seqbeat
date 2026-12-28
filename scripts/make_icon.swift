// Draws the app icon (a 4x4 step grid) at every size an .icns needs.
// Usage: swift scripts/make_icon.swift <out.iconset>
import AppKit

let out = URL(fileURLWithPath: CommandLine.arguments[1])
try? FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)

func draw(_ px: Int) -> Data? {
    let s = CGFloat(px)
    guard let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8,
                                     samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
                                     bytesPerRow: 0, bitsPerPixel: 0) else { return nil }
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    let inset = s * 0.09
    let body = NSRect(x: inset, y: inset, width: s - 2 * inset, height: s - 2 * inset)
    NSColor(red: 0.13, green: 0.135, blue: 0.145, alpha: 1).setFill()
    NSBezierPath(roundedRect: body, xRadius: s * 0.18, yRadius: s * 0.18).fill()
    let on: Set<Int> = [0, 3, 5, 6, 8, 11, 12, 13, 15]
    let pad = body.width * 0.14, gap = body.width * 0.05
    let cell = (body.width - 2 * pad - 3 * gap) / 4
    for i in 0..<16 {
        let r = NSRect(x: body.minX + pad + CGFloat(i % 4) * (cell + gap),
                       y: body.maxY - pad - cell - CGFloat(i / 4) * (cell + gap), width: cell, height: cell)
        (on.contains(i) ? NSColor(red: 0.98, green: 0.66, blue: 0.20, alpha: 1) : NSColor(white: 0.30, alpha: 1)).setFill()
        NSBezierPath(roundedRect: r, xRadius: cell * 0.18, yRadius: cell * 0.18).fill()
    }
    NSGraphicsContext.restoreGraphicsState()
    return rep.representation(using: .png, properties: [:])
}

for base in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let name = scale == 1 ? "icon_\(base)x\(base).png" : "icon_\(base)x\(base)@2x.png"
        try draw(base * scale)?.write(to: out.appendingPathComponent(name))
    }
}
