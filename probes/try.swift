import SwiftUI
struct Field: View {
    var body: some View {
        let field = TextField("One", text: .constant(""))
            #if os(macOS)
            .autocorrectionDisabled()
            #else
            .tint(.black)
            #endif
            .background { EmptyView() }
        field
    }
}
import SwiftUI

#if os(macOS)
private typealias NativeView = NSView
private typealias NativeInput = NSTextView

public extension NSTextView {
    /// Preserve typed punctuation and words without changing spell-check underlines.
    func keepTypedText() {
        isAutomaticQuoteSubstitutionEnabled = false
        isAutomaticDashSubstitutionEnabled = false
        isAutomaticTextReplacementEnabled = false
        isAutomaticSpellingCorrectionEnabled = false
    }
}

struct VerbatimTyping: NSViewRepresentable {
    func makeNSView(context: Context) -> Probe { Probe() }
    func updateNSView(_ view: Probe, context: Context) {}

    final class Probe: NSView {
        override func layout() {
            super.layout()
            editor?.keepTypedText()
        }
    }
}
#else
private typealias NativeView = UIView

@MainActor private protocol NativeInput: UIView {
    var smartQuotesType: UITextSmartQuotesType { get set }
    var smartDashesType: UITextSmartDashesType { get set }
    var smartInsertDeleteType: UITextSmartInsertDeleteType { get set }
}

extension UITextField: NativeInput {}
extension UITextView: NativeInput {}

private extension NativeInput {
    func applyVerbatimTyping() {
        guard smartQuotesType != .no || smartDashesType != .no || smartInsertDeleteType != .no else { return }
        smartQuotesType = .no
        smartDashesType = .no
        smartInsertDeleteType = .no
        if isFirstResponder { reloadInputViews() }
    }
}

public extension UITextView {
    /// Preserve punctuation and spacing. Each field chooses its own autocorrection.
    func keepTypedText() { applyVerbatimTyping() }
}

struct VerbatimTyping: UIViewRepresentable {
    func makeUIView(context: Context) -> Probe { Probe() }
    func updateUIView(_ view: Probe, context: Context) { view.editor?.applyVerbatimTyping() }

    final class Probe: UIView {
        override func layoutSubviews() {
            super.layoutSubviews()
            editor?.applyVerbatimTyping()
        }
    }
}
#endif

private extension VerbatimTyping.Probe {
    // SwiftUI can flatten adjacent editors into one container. Match the
    // viewport over this background, starting with the nearest siblings.
    var editor: NativeInput? {
        guard !bounds.isEmpty else { return nil }
        var branch: NativeView = self
        while let parent = branch.superview {
            for sibling in parent.subviews where sibling !== branch {
                if let match = editor(in: sibling) { return match }
            }
            branch = parent
        }
        return nil
    }

    func editor(in view: NativeView) -> NativeInput? {
        #if os(macOS)
        if let text = view as? NSTextView, text.isEditable, !text.isFieldEditor {
            return coversCenter(text.enclosingScrollView ?? text) ? text : nil
        }
        // SwiftUI text fields share one editor across windows. The cell
        // exposes it at layout, before SwiftUI sets autocorrection on focus.
        if let field = view as? NSTextField, field.isEditable {
            guard coversCenter(field) else { return nil }
            return field.cell?.fieldEditor(for: field) as? NSTextView
        }
        #else
        if let text = view as? UITextView, text.isEditable {
            return coversCenter(text) ? text : nil
        }
        if let field = view as? UITextField {
            return coversCenter(field) ? field : nil
        }
        #endif
        for child in view.subviews {
            if let match = editor(in: child) { return match }
        }
        return nil
    }

    func coversCenter(_ view: NativeView) -> Bool {
        let center = CGPoint(x: bounds.midX, y: bounds.midY)
        return view.bounds.contains(view.convert(center, from: self))
    }
}
