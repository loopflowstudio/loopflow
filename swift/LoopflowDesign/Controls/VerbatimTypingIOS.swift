#if os(iOS)
import SwiftUI
import UIKit

/// Keep punctuation literal while leaving autocorrection to the editor's role.
struct VerbatimTyping: UIViewRepresentable {
    func makeUIView(context: Context) -> Probe { Probe() }

    func updateUIView(_ view: Probe, context: Context) { view.apply() }

    final class Probe: UIView {
        override func layoutSubviews() {
            super.layoutSubviews()
            apply()
        }

        func apply() {
            guard !bounds.isEmpty else { return }
            var branch: UIView = self
            while let parent = branch.superview {
                for sibling in parent.subviews where sibling !== branch {
                    guard let editor = editor(in: sibling) else { continue }
                    guard editor.smartQuotesType != .no || editor.smartDashesType != .no else { return }
                    editor.smartQuotesType = .no
                    editor.smartDashesType = .no
                    if editor.isFirstResponder { editor.reloadInputViews() }
                    return
                }
                branch = parent
            }
        }

        private func editor(in view: UIView) -> UITextView? {
            if let text = view as? UITextView, text.isEditable {
                let center = CGPoint(x: bounds.midX, y: bounds.midY)
                return text.bounds.contains(text.convert(center, from: self)) ? text : nil
            }
            for child in view.subviews {
                if let match = editor(in: child) { return match }
            }
            return nil
        }
    }
}
#endif
