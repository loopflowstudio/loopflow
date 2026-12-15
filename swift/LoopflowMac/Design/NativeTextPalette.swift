import LoopflowDesign
import AppKit
import Loopflow

struct OutlinerTablePalette: Equatable {
    private let definition: PaletteDefinition
    let text: NSColor
    let textSecondary: NSColor
    let textTertiary: NSColor
    let hoverFill: NSColor
    let border: NSColor
    let keyboardFocus: NSColor
    let textFont: NSFont
    let metaFont: NSFont
    let iconConfiguration: NSImage.SymbolConfiguration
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
        border = NSColor(palette.border)
        keyboardFocus = NSColor(palette.keyboardFocus)
        textFont = (Typography.textCTFont as NSFont?) ?? .systemFont(ofSize: Typography.textSize)
        metaFont = (Typography.metaCTFont as NSFont?) ?? .systemFont(ofSize: Typography.metaSize)
        let config = NSImage.SymbolConfiguration(pointSize: Typography.textSize, weight: .regular)
        iconConfiguration = config
        pinImage = Self.makeSymbol("pin", description: "Attend", configuration: config)
        unpinImage = Self.makeSymbol("pin.slash", description: "Unattend", configuration: config)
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
