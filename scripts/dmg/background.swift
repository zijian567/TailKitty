// The background contains only the branding and directions. Finder draws both icons and their names.
import AppKit

let args = CommandLine.arguments
let logo = NSImage(contentsOfFile: args[1])!
let output = URL(fileURLWithPath: args[2], isDirectory: true)
let size = NSSize(width: 762, height: 436)
let ink = NSColor(srgbRed: 0.135, green: 0.108, blue: 0.085, alpha: 1)
let honey = NSColor(srgbRed: 0.96, green: 0.59, blue: 0.08, alpha: 1)

func label(_ text: String, x: CGFloat, y: CGFloat, pt: CGFloat,
           weight: NSFont.Weight, color: NSColor = ink, rounded: Bool = false) {
    let system = NSFont.systemFont(ofSize: pt, weight: weight)
    let font = rounded ? NSFont(descriptor: system.fontDescriptor.withDesign(.rounded)!, size: pt)! : system
    let string = NSAttributedString(string: text, attributes: [.font: font, .foregroundColor: color])
    let s = string.size()
    string.draw(at: NSPoint(x: (x - s.width/2).rounded(), y: (size.height - y - s.height/2).rounded()))
}

// Coordinates from the top-left of the Finder content area.
func point(_ x: CGFloat, _ y: CGFloat) -> NSPoint { NSPoint(x: x, y: size.height - y) }

func paw(x: CGFloat, y: CGFloat, radius: CGFloat, angle: CGFloat, color: NSColor) {
    NSGraphicsContext.saveGraphicsState()
    var t = AffineTransform()
    t.translate(x: x, y: size.height - y)
    t.rotate(byDegrees: angle)
    t.scale(radius / 10)
    (t as NSAffineTransform).concat()
    color.setFill()
    for (u, v) in [(-7.0, 2.3), (-2.7, 6.4), (2.7, 6.4), (7.0, 2.3)] {
        NSBezierPath(ovalIn: NSRect(x: u-2.1, y: v-2.9, width: 4.2, height: 5.8)).fill()
    }
    let pad = NSBezierPath()
    pad.move(to: .init(x: -6, y: -4))
    pad.curve(to: .init(x: 6, y: -4), controlPoint1: .init(x: -2, y: 2.6), controlPoint2: .init(x: 2, y: 2.6))
    pad.curve(to: .init(x: 0, y: -8), controlPoint1: .init(x: 10, y: -11), controlPoint2: .init(x: 3, y: -8))
    pad.curve(to: .init(x: -6, y: -4), controlPoint1: .init(x: -3, y: -8), controlPoint2: .init(x: -10, y: -11))
    pad.fill()
    NSGraphicsContext.restoreGraphicsState()
}

func drawBackground() {
    NSColor(srgbRed: 1, green: 0.985, blue: 0.951, alpha: 1).setFill()
    NSRect(origin: .zero, size: size).fill()

    let sun = NSBezierPath()
    sun.move(to: point(0, 0))
    sun.line(to: point(size.width, 0))
    sun.line(to: point(size.width, 76))
    sun.curve(to: point(0, 76), controlPoint1: point(567, 122), controlPoint2: point(195, 122))
    sun.close()
    NSGradient(starting: NSColor(srgbRed: 1, green: 0.881, blue: 0.518, alpha: 1),
               ending: NSColor(srgbRed: 1, green: 0.782, blue: 0.237, alpha: 1))!.draw(in: sun, angle: 90)
    let stamp = NSColor.white.withAlphaComponent(0.32)
    paw(x: 69, y: 55, radius: 17, angle: -35, color: stamp)
    paw(x: 130, y: 25, radius: 15, angle: -57, color: stamp)
    paw(x: 632, y: 25, radius: 15, angle: 57, color: stamp)
    paw(x: 693, y: 55, radius: 17, angle: 35, color: stamp)
    logo.draw(in: NSRect(x: 256, y: size.height - 90, width: 75, height: 75))
    label("TailKitty", x: 425, y: 51, pt: 42, weight: .heavy, rounded: true)

    paw(x: 319, y: 194, radius: 9.5, angle: -76, color: honey.withAlphaComponent(0.50))
    paw(x: 351, y: 183, radius: 10, angle: -88, color: honey.withAlphaComponent(0.75))
    paw(x: 383, y: 194, radius: 10.5, angle: -78, color: honey)
    let arrow = NSBezierPath()
    arrow.lineWidth = 5
    arrow.lineCapStyle = .round
    arrow.lineJoinStyle = .round
    arrow.move(to: point(412, 190))
    arrow.line(to: point(446, 190))
    arrow.move(to: point(433, 177))
    arrow.line(to: point(446, 190))
    arrow.line(to: point(433, 203))
    ink.setStroke()
    arrow.stroke()

    label("Drag TailKitty to Applications to install", x: size.width/2, y: 324, pt: 18,
          weight: .semibold, rounded: true)
}

// dmgbuild combines the two representations into a Retina-aware TIFF.
for scale in [1, 2] {
    let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(size.width)*scale,
        pixelsHigh: Int(size.height)*scale, bitsPerSample: 8, samplesPerPixel: 4,
        hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    bitmap.size = size
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: bitmap)!
    NSGraphicsContext.current?.imageInterpolation = .high
    drawBackground()
    NSGraphicsContext.restoreGraphicsState()
    let data = bitmap.representation(using: .tiff, properties: [:])!
    try data.write(to: output.appendingPathComponent(scale == 1 ? "install.tiff" : "install@2x.tiff"))
}
