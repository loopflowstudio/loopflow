#if os(macOS)
import AppKit
import SwiftUI

/// SwiftUI applies autocorrectionDisabled on focus, but leaves AppKit text
/// replacement alone. Its TextFields share a field editor across windows,
/// accessible through the cell even before the field gains focus.
struct VerbatimTyping: NSViewRepresentable {
    func makeNSView(context: Context) -> Probe { Probe() }

    func updateNSView(_ view: Probe, context: Context) {}

    final class Probe: NSView {
        override func layout() {
            super.layout()
            guard !bounds.isEmpty else { return }

            // SwiftUI can flatten adjacent editors into one container. Match the
            // viewport over this background, starting with the nearest siblings.
            var branch: NSView = self
            while let parent = branch.superview {
                for sibling in parent.subviews where sibling !== branch {
                    guard let editor = typingView(in: sibling) else { continue }
                    editor.isAutomaticQuoteSubstitutionEnabled = false
                    editor.isAutomaticDashSubstitutionEnabled = false
                    editor.isAutomaticTextReplacementEnabled = false
                    return
                }
                branch = parent
            }
        }

        private func typingView(in view: NSView) -> NSTextView? {
            let center = NSPoint(x: bounds.midX, y: bounds.midY)
            if let text = view as? NSTextView, text.isEditable, !text.isFieldEditor {
                let viewport = text.enclosingScrollView ?? text
                return viewport.bounds.contains(viewport.convert(center, from: self)) ? text : nil
            }
            if let field = view as? NSTextField, field.isEditable {
                guard field.bounds.contains(field.convert(center, from: self)) else { return nil }
                return field.cell?.fieldEditor(for: field) as? NSTextView
            }
            for child in view.subviews {
                if let match = typingView(in: child) { return match }
            }
            return nil
        }
    }
}
#endif
