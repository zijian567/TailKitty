// Render the brand mark on a macOS icon grid and draw the monochrome menu-bar template.
// Called by gen-icons.py. All artwork stays local and the source PNG remains untouched.
import AppKit

let source = URL(fileURLWithPath: CommandLine.arguments[1])
let output = URL(fileURLWithPath: CommandLine.arguments[2], isDirectory: true)
guard let logo = NSImage(contentsOf: source)?.cgImage(forProposedRect: nil, context: nil, hints: nil),
      logo.width == logo.height, logo.width >= 1024 else {
    fatalError("Expected a square logo of at least 1024 pixels")
}

let rgb = CGColorSpace(name: CGColorSpace.sRGB)!
func render(_ name: String, _ size: Int, _ draw: (CGContext) -> Void) throws {
    let context = CGContext(data: nil, width: size, height: size, bitsPerComponent: 8,
                            bytesPerRow: 0, space: rgb,
                            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    context.interpolationQuality = .high
    draw(context)
    let bitmap = NSBitmapImageRep(cgImage: context.makeImage()!)
    let data = bitmap.representation(using: .png, properties: [:])!
    try data.write(to: output.appendingPathComponent(name))
}

// A continuous corner instead of the sharp change of curvature of a circular arc.
func tilePath(_ bounds: CGRect) -> CGPath {
    let path = CGMutablePath()
    path.move(to: CGPoint(x: 0.5, y: 0))
    for i in 0..<4 {
        let turn = CGAffineTransform(translationX: 0.5, y: 0.5)
            .rotated(by: .pi * CGFloat(i) / 2).translatedBy(x: -0.5, y: -0.5)
        path.addLine(to: CGPoint(x: 0.638, y: 0), transform: turn)
        path.addCurve(to: CGPoint(x: 0.942, y: 0.058), control1: CGPoint(x: 0.81, y: 0),
                      control2: CGPoint(x: 0.886, y: 0.002), transform: turn)
        path.addCurve(to: CGPoint(x: 1, y: 0.362), control1: CGPoint(x: 0.998, y: 0.114),
                      control2: CGPoint(x: 1, y: 0.19), transform: turn)
        path.addLine(to: CGPoint(x: 1, y: 0.5), transform: turn)
    }
    path.closeSubpath()
    var fit = CGAffineTransform(translationX: bounds.minX, y: bounds.minY)
        .scaledBy(x: bounds.width, y: bounds.height)
    return path.copy(using: &fit)!
}

func appIcon(_ ctx: CGContext, inset: CGFloat) {
    let tile = CGRect(x: 0, y: 0, width: 1024, height: 1024).insetBy(dx: inset, dy: inset)
    let outline = tilePath(tile)
    ctx.saveGState()
    ctx.setShadow(offset: CGSize(width: 0, height: -10), blur: 18,
                  color: CGColor(gray: 0, alpha: 0.24))
    ctx.addPath(outline)
    ctx.setFillColor(CGColor(red: 1, green: 0.75, blue: 0.21, alpha: 1))
    ctx.fillPath()
    ctx.restoreGState()

    ctx.addPath(outline)
    ctx.clip()
    let gold = CGGradient(colorSpace: rgb, colorComponents: [
        1, 0.89, 0.51, 1,   1, 0.816, 0.301, 1,   1, 0.704, 0.163, 1,
    ], locations: [0, 0.48, 1], count: 3)!
    ctx.drawLinearGradient(gold, start: CGPoint(x: tile.midX, y: tile.maxY),
                           end: CGPoint(x: tile.midX, y: tile.minY), options: [])
    ctx.addPath(outline)
    ctx.setStrokeColor(CGColor(gray: 1, alpha: 0.42))
    ctx.setLineWidth(5)
    ctx.strokePath()

    let margin = tile.width * 0.08
    let frame = tile.insetBy(dx: margin, dy: margin).offsetBy(dx: 5, dy: -6)
    ctx.setShadow(offset: CGSize(width: 0, height: -8), blur: 12,
                  color: CGColor(red: 0.42, green: 0.19, blue: 0, alpha: 0.23))
    ctx.draw(logo, in: frame)
}

try render("icon.png", 1024) { appIcon($0, inset: 100) }
// Windows has no Finder grid. Fill a little more of each small system icon.
try render("windows.png", 1024) { appIcon($0, inset: 32) }

try render("tray.png", 44) { ctx in
    // 22 pt at 2×. Cut the eyes and pointer out so AppKit can tint the whole mark.
    ctx.translateBy(x: 0, y: 44)
    ctx.scaleBy(x: 2, y: -2)
    let cat = CGMutablePath()
    cat.move(to: CGPoint(x: 3.2, y: 8.2))
    cat.addCurve(to: CGPoint(x: 3.4, y: 2.8), control1: CGPoint(x: 2.9, y: 6.4), control2: CGPoint(x: 2.9, y: 3.8))
    cat.addQuadCurve(to: CGPoint(x: 8.1, y: 5), control: CGPoint(x: 3.9, y: 1.6))
    cat.addQuadCurve(to: CGPoint(x: 13.9, y: 5), control: CGPoint(x: 11, y: 4.3))
    cat.addQuadCurve(to: CGPoint(x: 18.6, y: 2.8), control: CGPoint(x: 18.1, y: 1.6))
    cat.addCurve(to: CGPoint(x: 18.8, y: 8.2), control1: CGPoint(x: 19.1, y: 3.8), control2: CGPoint(x: 19.1, y: 6.4))
    cat.addCurve(to: CGPoint(x: 11, y: 19), control1: CGPoint(x: 22.2, y: 15), control2: CGPoint(x: 17.5, y: 19))
    cat.addCurve(to: CGPoint(x: 3.2, y: 8.2), control1: CGPoint(x: 4.5, y: 19), control2: CGPoint(x: -0.2, y: 15))
    ctx.addPath(cat)
    ctx.setFillColor(CGColor(gray: 0, alpha: 1))
    ctx.fillPath()
    ctx.setBlendMode(.clear)
    for x: CGFloat in [7.75, 14.25] {
        ctx.fillEllipse(in: CGRect(x: x - 1.38, y: 8, width: 2.76, height: 3.36))
    }
    ctx.addLines(between: [CGPoint(x: 7.7, y: 11.85), CGPoint(x: 14.8, y: 15.1),
                           CGPoint(x: 12.0, y: 15.7), CGPoint(x: 14.7, y: 20.4),
                           CGPoint(x: 12.7, y: 21), CGPoint(x: 10.25, y: 16.65),
                           CGPoint(x: 8.95, y: 19.7)])
    ctx.closePath()
    ctx.fillPath()
}
