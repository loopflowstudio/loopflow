import LoopflowDesign
import AppKit
import Loopflow

struct OutlinerTablePalette: Equatable {
    private let definition: PaletteDefinition
    let text: NSColor
    let textSecondary: NSColor
    let textTertiary: NSColor
    let selectionFill: NSColor
    let source: LoopflowPalette
    let textFont: NSFont
    let metaFont: NSFont
    let countFont: NSFont
    let textHeight: CGFloat
    let metaHeight: CGFloat
    let bell: NSImage?
    let expanded: NSImage?
    let collapsed: NSImage?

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
        source = palette
        selectionFill = NSColor(palette.selectionFill)
        let textFont = (Typography.textCTFont as NSFont?) ?? .systemFont(ofSize: Typography.textSize)
        let metaFont = (Typography.metaCTFont as NSFont?) ?? .systemFont(ofSize: Typography.metaSize)
        self.textFont = textFont
        self.metaFont = metaFont
        let manager = NSLayoutManager()
        textHeight = ceil(manager.defaultLineHeight(for: textFont))
        metaHeight = ceil(manager.defaultLineHeight(for: metaFont))
        let descriptor = textFont.fontDescriptor.addingAttributes([
            .featureSettings: [[NSFontDescriptor.FeatureKey.typeIdentifier: kNumberSpacingType,
                                NSFontDescriptor.FeatureKey.selectorIdentifier: kMonospacedNumbersSelector]]
        ])
        countFont = NSFont(descriptor: descriptor, size: textFont.pointSize) ?? textFont
        let config = NSImage.SymbolConfiguration(pointSize: Typography.metaSize, weight: .regular)
        bell = Self.makeSymbol("bell.fill", description: "Attended", configuration: config)
        expanded = Self.makeSymbol("chevron.down", description: "Collapse", configuration: config)
        collapsed = Self.makeSymbol("chevron.right", description: "Expand", configuration: config)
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
