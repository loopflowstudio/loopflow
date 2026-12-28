#if os(macOS)
import AppKit
import SwiftUI

/// SwiftUI's autocorrectionDisabled leaves AppKit's smart substitutions enabled.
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
                    guard let editor = editor(in: sibling) else { continue }
                    editor.isAutomaticQuoteSubstitutionEnabled = false
                    editor.isAutomaticDashSubstitutionEnabled = false
                    editor.isAutomaticTextReplacementEnabled = false
                    return
                }
                branch = parent
            }
        }

        private func editor(in view: NSView) -> NSTextView? {
            if let text = view as? NSTextView, text.isEditable, !text.isFieldEditor {
                let viewport = text.enclosingScrollView ?? text
                let center = NSPoint(x: bounds.midX, y: bounds.midY)
                return viewport.bounds.contains(viewport.convert(center, from: self)) ? text : nil
            }
            for child in view.subviews {
                if let match = editor(in: child) { return match }
            }
            return nil
        }
    }
}
#endif
