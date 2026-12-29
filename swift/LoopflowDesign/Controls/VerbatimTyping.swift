import SwiftUI

#if os(macOS)
private typealias NativeView = NSView
private typealias NativeTextView = NSTextView

struct VerbatimTyping: NSViewRepresentable {
    func makeNSView(context: Context) -> Probe { Probe() }
    func updateNSView(_ view: Probe, context: Context) {}

    final class Probe: NSView {
        override func layout() {
            super.layout()
            guard let editor else { return }
            editor.isAutomaticQuoteSubstitutionEnabled = false
            editor.isAutomaticDashSubstitutionEnabled = false
            editor.isAutomaticTextReplacementEnabled = false
        }
    }
}
#else
private typealias NativeView = UIView
private typealias NativeTextView = UITextView

struct VerbatimTyping: UIViewRepresentable {
    func makeUIView(context: Context) -> Probe { Probe() }
    func updateUIView(_ view: Probe, context: Context) { view.apply() }

    final class Probe: UIView {
        override func layoutSubviews() {
            super.layoutSubviews()
            apply()
        }

        func apply() {
            guard let editor, editor.smartQuotesType != .no || editor.smartDashesType != .no else { return }
            editor.smartQuotesType = .no
            editor.smartDashesType = .no
            if editor.isFirstResponder { editor.reloadInputViews() }
        }
    }
}
#endif

private extension VerbatimTyping.Probe {
    // SwiftUI can flatten adjacent editors into one container. Match the
    // viewport over this background, starting with the nearest siblings.
    var editor: NativeTextView? {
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

    func editor(in view: NativeView) -> NativeTextView? {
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
