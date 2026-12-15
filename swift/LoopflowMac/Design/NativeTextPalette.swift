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
        iconConfiguration = NSImage.SymbolConfiguration(pointSize: Typography.textSize, weight: .regular)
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
