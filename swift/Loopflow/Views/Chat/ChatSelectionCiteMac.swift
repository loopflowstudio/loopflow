#if os(macOS)
import AppKit
import SwiftUI

extension View {
    func chatSelectionCitation(
        source: ChatItemKey, selection: Binding<ChatCitationSelection?>, cite: @escaping (String, ChatItemKey) -> Void
    ) -> some View {
        modifier(ChatSelectionCiteMac(source: source, selection: selection, cite: cite))
    }
}

private struct ChatSelectionCiteMac: ViewModifier {
    let source: ChatItemKey
    @Binding var selection: ChatCitationSelection?
    let cite: (String, ChatItemKey) -> Void
    @Environment(\.palette) private var palette
    @Environment(\.isEnabled) private var enabled

    func body(content: Content) -> some View {
        content
            .background {
                if enabled { SelectionReader(changed: selectionChanged).allowsHitTesting(false) }
            }
            .overlay(alignment: .topTrailing) {
                if let selection, selection.source == source {
                    Button {
                        cite(selection.text, source)
                        self.selection = nil
                    } label: {
                        Text("Cite in composer")
                            .font(Typography.textStrong)
                            .foregroundStyle(palette.actionInk)
                            .padding(.horizontal, Spacing.md)
                            .frame(minHeight: HitTarget.control)
                            .background(palette.surface, in: Capsule())
                            .overlay { Capsule().strokeBorder(palette.borderStrong) }
                            .contentShape(Capsule())
                    }
                    .buttonStyle(.plain)
                }
            }
            .onChange(of: enabled) { _, enabled in
                if !enabled { selectionChanged(nil) }
            }
            .onDisappear { selectionChanged(nil) }
    }

    private func selectionChanged(_ text: String?) {
        if let text {
            selection = ChatCitationSelection(source: source, text: text)
        } else if selection?.source == source {
            selection = nil
        }
    }

    private struct SelectionReader: NSViewRepresentable {
        let changed: (String?) -> Void

        func makeNSView(context: Context) -> Scope { Scope() }
        func updateNSView(_ view: Scope, context: Context) { view.changed = changed }
    }

    /// SwiftUI selectable Text uses a public AppKit field editor. The field
    /// can be in a sibling hosting subtree, so scope by its bounds in the
    /// actual window rather than its private SwiftUI type or view hierarchy.
    final class Scope: NSView {
        var changed: ((String?) -> Void)?
        private weak var selectedField: NSTextField?

        init() {
            super.init(frame: .zero)
            let center = NotificationCenter.default
            center.addObserver(self, selector: #selector(selectionDidChange(_:)),
                               name: NSTextView.didChangeSelectionNotification, object: nil)
            center.addObserver(self, selector: #selector(editingDidEnd(_:)),
                               name: NSControl.textDidEndEditingNotification, object: nil)
        }

        required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

        @objc private func selectionDidChange(_ note: Notification) {
            guard let editor = note.object as? NSTextView, editor.isFieldEditor,
                  let field = editor.delegate as? NSTextField, field.isSelectable, !field.isEditable,
                  let window, field.window === window else { return }
            let rect = convert(field.bounds, from: field)
            guard bounds.contains(CGPoint(x: rect.midX, y: rect.midY)) else { return }
            let text = editor.accessibilitySelectedText()
            if let text, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                selectedField = field
                changed?(text)
            } else if field === selectedField {
                selectedField = nil
                changed?(nil)
            }
        }

        @objc private func editingDidEnd(_ note: Notification) {
            guard let field = note.object as? NSTextField, field === selectedField else { return }
            selectedField = nil
            changed?(nil)
        }
    }
}
#endif
