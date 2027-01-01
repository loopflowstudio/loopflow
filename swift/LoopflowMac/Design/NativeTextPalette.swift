import LoopflowDesign
import AppKit
import Loopflow

@MainActor
struct OutlinerTablePalette {
    private let text: NSColor
    private let textSecondary: NSColor
    private let textTertiary: NSColor
    private let warning: NSColor
    let selectionFill: NSColor
    let source: LoopflowPalette
    private let textFont: NSFont
    private let metaFont: NSFont
    private let countFont: NSFont
    let textHeight: CGFloat
    let metaHeight: CGFloat
    private let bell: NSImage?
    private let expanded: NSImage?
    private let collapsed: NSImage?

    private static var lastCached: OutlinerTablePalette?

    static func cached(_ palette: LoopflowPalette) -> OutlinerTablePalette {
        if let last = lastCached, last.source.definition == palette.definition {
            return last
        }
        let built = OutlinerTablePalette(palette)
        lastCached = built
        return built
    }

    init(_ palette: LoopflowPalette) {
        text = NSColor(palette.text)
        textSecondary = NSColor(palette.textSecondary)
        textTertiary = NSColor(palette.textTertiary)
        warning = NSColor(palette.warning)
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

    func applyTitle(_ title: String, disambiguator: String?, to field: NSTextField) {
        guard let disambiguator else {
            field.stringValue = title
            field.font = textFont
            field.textColor = text
            return
        }
        let label = NSMutableAttributedString(string: title, attributes: [.font: textFont, .foregroundColor: text])
        label.append(NSAttributedString(string: "   \(disambiguator)", attributes: [
            .font: metaFont, .foregroundColor: textSecondary
        ]))
        field.attributedStringValue = label
    }

    func applyDetail(_ detail: String, completion: QueuedCompletion?, to field: NSTextField) {
        guard let completion, completion.tone == .warning,
              let suffix = detail.range(of: completion.word, options: [.anchored, .backwards]) else {
            field.stringValue = detail
            field.font = metaFont
            field.textColor = textSecondary
            return
        }
        let label = NSMutableAttributedString(string: detail, attributes: [.font: metaFont, .foregroundColor: textSecondary])
        label.addAttribute(.foregroundColor, value: warning, range: NSRange(suffix, in: detail))
        field.attributedStringValue = label
    }

    func applyDisclosure(to button: NSButton, isExpanded: Bool) {
        button.image = isExpanded ? expanded : collapsed
        button.contentTintColor = textSecondary
    }

    func applyAttendance(to image: NSImageView) {
        image.image = bell
        image.contentTintColor = textTertiary
    }

    func applyCount(to button: NSButton) {
        button.font = countFont
        button.contentTintColor = textSecondary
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
}

extension NSTextView {
    func applyInputPalette(_ palette: LoopflowPalette) {
        textColor = NSColor(palette.text)
        insertionPointColor = NSColor(palette.keyboardFocus)
        backgroundColor = palette.definition.surface.nsColor
    }
}

/// SwiftUI resets field editor colors on focus. Apply the current theme when
/// AppKit reports the selection, before it draws the highlight.
@MainActor
final class TextSelectionPainter: NSObject {
    private let palette: () -> LoopflowPalette

    init(palette: @escaping () -> LoopflowPalette) {
        self.palette = palette
        super.init()
        NotificationCenter.default.addObserver(self, selector: #selector(selectionChanged(_:)),
                                               name: NSTextView.didChangeSelectionNotification, object: nil)
    }

    @objc private func selectionChanged(_ notification: Notification) {
        guard let editor = notification.object as? NSTextView else { return }
        let colors = palette().definition
        let fill = colors.textSelectionPaint.nsColor
        let ink = colors.textSelectionInk.nsColor
        var attributes = editor.selectedTextAttributes
        guard attributes[.backgroundColor] as? NSColor != fill ||
              attributes[.foregroundColor] as? NSColor != ink else { return }
        attributes[.backgroundColor] = fill
        attributes[.foregroundColor] = ink
        editor.selectedTextAttributes = attributes
    }
}
