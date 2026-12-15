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
    let maxTextCharWidth: CGFloat
    let maxMetaCharWidth: CGFloat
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
        maxTextCharWidth = max(1, ("M" as NSString).size(withAttributes: [.font: textFont]).width)
        maxMetaCharWidth = max(1, ("M" as NSString).size(withAttributes: [.font: metaFont]).width)
        let config = NSImage.SymbolConfiguration(pointSize: Typography.textSize, weight: .regular)
        pinImage = Self.makeSymbol("pin", description: "Attend", configuration: config)
        unpinImage = Self.makeSymbol("pin.slash", description: "Unattend", configuration: config)
    }

    func fitsSingleLine(_ text: String, isMeta: Bool = false, width: CGFloat) -> Bool {
        let charWidth = isMeta ? maxMetaCharWidth : maxTextCharWidth
        return width > 0 && !text.contains("\n") && CGFloat(text.utf8.count) * charWidth <= width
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
