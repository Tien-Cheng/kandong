// Draws the DMG window's background (640 × 500 points), with the first-launch steps under the icons:
//   swift scripts/dmg/make-background.swift
// Writes scripts/dmg/background.png and background@2x.png; run it after editing and commit both.
import AppKit

// Nothing below y = 425: Finder covers it with the path and status bars if the user shows them.
let size = NSSize(width: 640, height: 500)
let ink = NSColor(srgbRed: 0.10, green: 0.12, blue: 0.17, alpha: 1)
let muted = NSColor(srgbRed: 0.35, green: 0.38, blue: 0.44, alpha: 1)
let blue = NSColor(srgbRed: 0.13, green: 0.38, blue: 0.78, alpha: 1)

func draw(_ text: String, _ size: CGFloat, _ weight: NSFont.Weight = .regular, _ color: NSColor = ink, in rect: NSRect) {
    // **bold** marks the words to look for on screen.
    let result = NSMutableAttributedString()
    for (index, part) in text.components(separatedBy: "**").enumerated() {
        let font = NSFont.systemFont(ofSize: size, weight: index % 2 == 1 ? .bold : weight)
        result.append(NSAttributedString(string: part, attributes: [.font: font, .foregroundColor: color]))
    }
    result.draw(with: rect, options: [.usesLineFragmentOrigin])
}

func render(scale: CGFloat, to path: String) throws {
    let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(size.width * scale), pixelsHigh: Int(size.height * scale),
                                  bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                                  colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    bitmap.size = size
    let context = NSGraphicsContext(bitmapImageRep: bitmap)!
    // Top-left origin, like Finder's icon positions.
    context.cgContext.translateBy(x: 0, y: size.height)
    context.cgContext.scaleBy(x: 1, y: -1)
    NSGraphicsContext.current = NSGraphicsContext(cgContext: context.cgContext, flipped: true)

    NSColor(srgbRed: 0.95, green: 0.96, blue: 0.98, alpha: 1).setFill()
    NSRect(origin: .zero, size: size).fill()

    // Drag this way.
    let arrow = NSBezierPath()
    arrow.move(to: NSPoint(x: 278, y: 120)); arrow.line(to: NSPoint(x: 360, y: 120))
    arrow.move(to: NSPoint(x: 346, y: 106)); arrow.line(to: NSPoint(x: 361, y: 120)); arrow.line(to: NSPoint(x: 346, y: 134))
    arrow.lineWidth = 5; arrow.lineCapStyle = .round; arrow.lineJoinStyle = .round
    blue.setStroke(); arrow.stroke()

    NSColor.white.setFill()
    NSBezierPath(roundedRect: NSRect(x: 28, y: 214, width: 584, height: 206), xRadius: 14, yRadius: 14).fill()
    draw("macOS will block Kandong the first time", 18, .bold, in: NSRect(x: 52, y: 230, width: 540, height: 26))
    draw("That's expected: it isn't notarized by Apple. You only do this once.", 13, .regular, muted, in: NSRect(x: 52, y: 256, width: 540, height: 20))

    draw("See each step in pictures: **kandong.tiencheng.dev/install**", 13, .regular, muted, in: NSRect(x: 52, y: 274, width: 540, height: 20))

    let steps = [
        "Open Kandong from Applications. When macOS says “Not Opened”, click **Done** (not Move to Trash or Bin).",
        "Open **System Settings → Privacy & Security** and scroll down to Security.",
        "Next to Kandong, click **Open Anyway**, then **Open Anyway** again.",
    ]
    var y: CGFloat = 304
    for (index, step) in steps.enumerated() {
        blue.setFill()
        NSBezierPath(ovalIn: NSRect(x: 52, y: y, width: 24, height: 24)).fill()
        let number = NSAttributedString(string: "\(index + 1)", attributes: [.font: NSFont.systemFont(ofSize: 13, weight: .bold), .foregroundColor: NSColor.white])
        number.draw(at: NSPoint(x: 64 - number.size().width / 2, y: y + 12 - number.size().height / 2))
        let height: CGFloat = index == 0 ? 40 : 20
        draw(step, 14, in: NSRect(x: 88, y: y + 3, width: 500, height: height))
        y += height + 10
    }
    try bitmap.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: path))
}

let folder = URL(fileURLWithPath: #filePath).deletingLastPathComponent().path
try render(scale: 1, to: folder + "/background.png")
try render(scale: 2, to: folder + "/background@2x.png")
