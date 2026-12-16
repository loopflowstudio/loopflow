import LoopflowDesign
import AppKit
import Loopflow

struct OutlinerTablePalette: Equatable {
    private let definition: PaletteDefinition
    let text: NSColor
    let textSecondary: NSColor
    let textTertiary: NSColor
    let hoverFill: NSColor
    let keyboardFocus: NSColor
    let textFont: NSFont
    let metaFont: NSFont
    let textLineHeight: CGFloat
    let metaLineHeight: CGFloat
    private let textASCIIWidths: [CGFloat]
    private let metaASCIIWidths: [CGFloat]
    let pinImage: NSImage?
    let unpinImage: NSImage?

    @MainActor private static var lastCached: OutlinerTablePalette?

    @MainActor
    static func cached(_ palette: LoopflowPalette) -> OutlinerTablePalette {
        if let last = lastCached, last.definition == palette.definition {
            return last
        }
        let built = OutlinerTablePalette(palette)
        lastCached = built
        return built
    }

    init(_ palette: LoopflowPalette) {
        definition = palette.definition
        text = NSColor(palette.text)
        textSecondary = NSColor(palette.textSecondary)
        textTertiary = NSColor(palette.textTertiary)
        hoverFill = NSColor(palette.hoverFill)
        keyboardFocus = NSColor(palette.keyboardFocus)
        let textFont = (Typography.textCTFont as NSFont?) ?? .systemFont(ofSize: Typography.textSize)
        let metaFont = (Typography.metaCTFont as NSFont?) ?? .systemFont(ofSize: Typography.metaSize)
        self.textFont = textFont
        self.metaFont = metaFont
        let manager = NSLayoutManager()
        textLineHeight = ceil(manager.defaultLineHeight(for: textFont))
        metaLineHeight = ceil(manager.defaultLineHeight(for: metaFont))
        textASCIIWidths = Self.printableASCIIWidths(for: textFont)
        metaASCIIWidths = Self.printableASCIIWidths(for: metaFont)
        let config = NSImage.SymbolConfiguration(pointSize: Typography.textSize, weight: .regular)
        pinImage = Self.makeSymbol("pin", description: "Attend", configuration: config)
        unpinImage = Self.makeSymbol("pin.slash", description: "Unattend", configuration: config)
    }

    func fitsSingleLine(_ text: String, isMeta: Bool = false, width: CGFloat) -> Bool {
        guard width > 0 else { return false }
        let widths = isMeta ? metaASCIIWidths : textASCIIWidths
        // Reserve a small margin against rare positive kerning or subpixel rounding.
        let limit = width * 0.98
        var total: CGFloat = 0
        for byte in text.utf8 {
            guard byte >= 0x20 && byte <= 0x7E else { return false }
            total += widths[Int(byte &- 0x20)]
            if total > limit { return false }
        }
        return true
    }

    private static func printableASCIIWidths(for font: NSFont) -> [CGFloat] {
        let attributes: [NSAttributedString.Key: Any] = [.font: font]
        var widths: [CGFloat] = []
        widths.reserveCapacity(95)
        for scalar in UInt8(0x20)...UInt8(0x7E) {
            widths.append((String(UnicodeScalar(scalar)) as NSString).size(withAttributes: attributes).width)
        }
        return widths
    }

    func measureTextHeight(_ text: String, isMeta: Bool = false, width: CGFloat, maxLines: Int? = nil) -> CGFloat {
        let lineHeight = isMeta ? metaLineHeight : textLineHeight
        guard !text.isEmpty, width > 0 else { return lineHeight }
        if fitsSingleLine(text, isMeta: isMeta, width: width) {
            return lineHeight
        }
        let font = isMeta ? metaFont : textFont
        let rect = (text as NSString).boundingRect(
            with: NSSize(width: width, height: .greatestFiniteMagnitude),
            options: [.usesLineFragmentOrigin, .usesFontLeading],
            attributes: [.font: font]
        )
        let natural = max(lineHeight, ceil(rect.height))
        return maxLines.map { min(natural, lineHeight * CGFloat($0)) } ?? natural
    }

    private static func makeSymbol(
        _ name: String,
        description: String,
        configuration: NSImage.SymbolConfiguration
    ) -> NSImage? {
        let image = NSImage(systemSymbolName: name, accessibilityDescription: description)?
            .withSymbolConfiguration(configuration)
        image?.isTemplate = true
        return image
    }

    static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.definition == rhs.definition
    }
}

extension NSTextView {
    func applyPalette(_ palette: LoopflowPalette) {
        backgroundColor = NSColor(palette.background)
        textColor = NSColor(palette.text)
        insertionPointColor = NSColor(palette.keyboardFocus)
        selectedTextAttributes = [
            .backgroundColor: NSColor(palette.workSelectedFill),
            .foregroundColor: NSColor(palette.workSelectedText),
        ]
        linkTextAttributes = [.foregroundColor: NSColor(palette.linkInk)]
    }
}
