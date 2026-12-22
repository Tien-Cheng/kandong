import AppKit

/// The menu bar icon, with a dot when there's something new in the menu.
enum StatusIcon {
    static func image(hasDot: Bool) -> NSImage {
        let symbol = NSImage(systemSymbolName: "character.book.closed.zh", accessibilityDescription: "Kandong")
            ?? NSImage(systemSymbolName: "character.bubble", accessibilityDescription: "Kandong")
            ?? NSImage()
        guard hasDot else {
            symbol.isTemplate = true
            return symbol
        }
        // Room on the right for the dot, which is cut out of the symbol so it reads at any size.
        let dot: CGFloat = 5
        let image = NSImage(size: NSSize(width: symbol.size.width + 3, height: symbol.size.height), flipped: false) { bounds in
            symbol.draw(in: NSRect(origin: .zero, size: symbol.size))
            let place = NSRect(x: bounds.maxX - dot, y: bounds.maxY - dot, width: dot, height: dot)
            NSGraphicsContext.current?.compositingOperation = .clear
            NSBezierPath(ovalIn: place.insetBy(dx: -1.5, dy: -1.5)).fill()
            NSGraphicsContext.current?.compositingOperation = .sourceOver
            NSColor.black.setFill()
            NSBezierPath(ovalIn: place).fill()
            return true
        }
        image.isTemplate = true
        image.accessibilityDescription = "Kandong. It quit unexpectedly; open the menu to report it"
        return image
    }
}
