#if os(macOS)
import AppKit
import SwiftUI

struct ChatComposerControls: View {
    @Bindable var model: SessionChatModel
    let actions: SessionChatActions
    @Environment(\.palette) private var palette
    @State private var inputFocused = false
    @State private var caret: Int?
    @State private var dismissedTrigger: ChatCompletionTrigger?
    @State private var completion: (CompletionRequest, ChatCompletions)?
    @State private var selectedCandidate = 0
    @State private var completionEdit: ChatComposerInputMac.CompletionEdit?

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            if let trigger { completionList(for: trigger) }
            editor.chatComposerField(focused: inputFocused, palette: palette)
            ChatComposerSubmitBar(title: submitLabel, enabled: canSubmit, submit: submit) {
                if !model.isRunningShell, model.shellCommand != nil {
                    if actions.runShell == nil {
                        Text(verbatim: actions.shellUnavailable)
                            .font(Typography.meta).foregroundStyle(palette.textSecondary)
                    } else if let error = model.shellError {
                        Text(verbatim: error).font(Typography.meta).foregroundStyle(palette.failure)
                    }
                }
            }
        }
    }

    private var editor: some View {
        ChatComposerInputMac(text: $model.draft, focusRequest: model.composeFocus, completionEdit: completionEdit,
                             caretChanged: { updateCaret($0) }, focusChanged: { inputFocused = $0 },
                             handleKey: handleKey, attachPaste: { model.composerDraft.attachPaste($0, raw: false) })
            .overlay(alignment: .topLeading) {
                if model.draft.isEmpty {
                    Text("Message")
                        .font(Typography.text)
                        .foregroundStyle(palette.textSecondary)
                        .padding(Spacing.sm)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }
            }
            .task(id: request) {
                guard let request, let complete = actions.completions else { return }
                let result = await complete(request.trigger)
                guard !Task.isCancelled, self.request == request else { return }
                selectedCandidate = 0
                completion = (request, result)
            }
    }

    private var submitLabel: String {
        if model.isRunningShell { return "Cancel" }
        if model.shellCommand != nil { return "Run" }
        return model.submitLabel
    }

    private var canSubmit: Bool {
        if model.isRunningShell { return true }
        if let command = model.shellCommand { return !command.isEmpty && actions.runShell != nil }
        return model.canSubmit
    }

    private func submit() {
        guard canSubmit else { return }
        if model.isRunningShell {
            model.cancelShell()
            return
        }
        if model.shellCommand != nil, let run = actions.runShell {
            model.runShell(using: run)
            return
        }
        Task { await model.submit(using: actions.steer) }
    }

    private var trigger: ChatCompletionTrigger? {
        guard let caret, actions.completions != nil, model.shellCommand == nil,
              let trigger = ChatCompletionTrigger(in: model.draft, caret: caret),
              trigger != dismissedTrigger else { return nil }
        return trigger
    }

    private struct CompletionRequest: Equatable {
        let trigger: ChatCompletionTrigger
        let checkout: WorkspaceIdentity?
    }

    private var request: CompletionRequest? {
        trigger.map { CompletionRequest(trigger: $0, checkout: actions.completionCheckout) }
    }

    private func updateCaret(_ next: Int?) {
        caret = next
        if let dismissedTrigger, let next,
           ChatCompletionTrigger(in: model.draft, caret: next) != dismissedTrigger {
            self.dismissedTrigger = nil
        }
    }

    private var candidates: ArraySlice<ChatCompletionCandidate> {
        guard let completion, completion.0 == request else { return [] }
        return completion.1.candidates.prefix(8)
    }

    private func completionList(for trigger: ChatCompletionTrigger) -> some View {
        let choices = candidates
        let loaded = completion != nil && completion?.0 == request
        return VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(choices.enumerated()), id: \.offset) { index, choice in
                Button { accept(choice, for: trigger) } label: {
                    HStack(spacing: Spacing.sm) {
                        Text(verbatim: choice.token).font(Typography.mono)
                        if let detail = choice.detail {
                            Text(verbatim: detail).font(Typography.meta).foregroundStyle(palette.textSecondary)
                        }
                        Spacer(minLength: 0)
                    }
                    .lineLimit(1)
                    .padding(.horizontal, Spacing.sm)
                    .frame(minHeight: HitTarget.control)
                    .background(index == selectedCandidate ? palette.surfaceMuted : palette.surface,
                                in: RoundedRectangle(cornerRadius: CornerRadius.row))
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(index == selectedCandidate ? .isSelected : [])
            }
            if let note = loaded ? (completion?.1.note ?? (choices.isEmpty ? "No matches" : nil)) : "Finding matches…" {
                Text(verbatim: note)
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
                    .padding(Spacing.sm)
            }
        }
        .padding(Spacing.xs)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.surface, in: RoundedRectangle(cornerRadius: CornerRadius.control))
        .overlay { RoundedRectangle(cornerRadius: CornerRadius.control).strokeBorder(palette.border) }
    }

    private func accept(_ choice: ChatCompletionCandidate, for trigger: ChatCompletionTrigger) {
        guard let selection = model.composerDraft.accept(choice, for: trigger) else { return }
        completionEdit = .init(tokenRange: trigger.range, selection: selection, text: model.draft)
        caret = selection.location
        dismissedTrigger = ChatCompletionTrigger(in: model.draft, caret: selection.location)
        if !inputFocused { model.focusComposer() }
    }

    private func handleKey(_ key: ChatComposerInputMac.Key, editor: ChatComposerInputMac.Editor) -> Bool {
        if key == .escape {
            return model.handleEscape(dismissCompletion: {
                guard let trigger else { return false }
                dismissedTrigger = trigger
                return true
            }, leaveComposer: {
                editor.window?.makeFirstResponder(nil) ?? false
            })
        }
        if let trigger {
            let choices = candidates
            if !choices.isEmpty {
                switch key {
                case .up: selectedCandidate = (selectedCandidate + choices.count - 1) % choices.count
                case .down: selectedCandidate = (selectedCandidate + 1) % choices.count
                case .tab, .enter: accept(choices[min(selectedCandidate, choices.count - 1)], for: trigger)
                case .escape: break
                }
                return true
            }
        }
        if key == .enter { submit(); return true }
        if key == .up { return model.recallLastPrompt() }
        return false
    }
}

struct ChatComposerInputMac: NSViewRepresentable {
    enum Key { case enter, tab, up, down, escape }

    struct CompletionEdit {
        let id = UUID()
        let tokenRange: NSRange
        let selection: NSRange
        let text: String
    }

    @Binding var text: String
    let focusRequest: UUID
    let completionEdit: CompletionEdit?
    let caretChanged: (Int?) -> Void
    let focusChanged: (Bool) -> Void
    let handleKey: (Key, Editor) -> Bool
    let attachPaste: (String) -> Bool
    @Environment(\.palette) private var palette
    @Environment(\.isEnabled) private var enabled

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView()
        scroll.drawsBackground = false
        scroll.scrollerStyle = .overlay
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        let editor = Editor()
        editor.delegate = context.coordinator
        context.coordinator.editor = editor
        editor.drawsBackground = false
        editor.isRichText = false
        editor.isAutomaticQuoteSubstitutionEnabled = false
        editor.isAutomaticDashSubstitutionEnabled = false
        editor.isAutomaticTextReplacementEnabled = false
        editor.isAutomaticSpellingCorrectionEnabled = false
        editor.allowsUndo = true
        editor.textContainerInset = NSSize(width: Spacing.xs, height: Spacing.sm)
        editor.textContainer?.widthTracksTextView = true
        editor.isVerticallyResizable = true
        editor.autoresizingMask = [.width]
        editor.setAccessibilityLabel("Message")
        scroll.documentView = editor
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let editor = scroll.documentView as? Editor else { return }
        let coordinator = context.coordinator
        coordinator.input = self
        editor.isEditable = enabled
        editor.isSelectable = enabled
        editor.handleKey = handleKey
        editor.attachPaste = attachPaste
        editor.focusChanged = { [weak coordinator] in coordinator?.focusChanged() }
        let font = NSFont(name: Typography.sansFace, size: Typography.textSize)
            ?? .systemFont(ofSize: Typography.textSize)
        if editor.font != font { editor.font = font }
        let ink = NSColor(palette.text)
        if editor.textColor != ink { editor.textColor = ink }
        editor.insertionPointColor = ink

        coordinator.updating = true
        let needsTextUpdate = editor.string != text
        if let edit = completionEdit, coordinator.lastEdit != edit.id, edit.text == text {
            coordinator.lastEdit = edit.id
            if editor.string != text, NSMaxRange(edit.tokenRange) <= editor.string.utf16.count {
                let inserted = NSRange(location: edit.tokenRange.location,
                                       length: edit.selection.location - edit.tokenRange.location)
                editor.insertText((text as NSString).substring(with: inserted), replacementRange: edit.tokenRange)
            }
            if editor.string == text { editor.setSelectedRange(edit.selection) }
        }
        if editor.string != text {
            editor.string = text
            editor.setSelectedRange(NSRange(location: text.utf16.count, length: 0))
        }
        coordinator.updating = false
        if needsTextUpdate { coordinator.focusChanged() }
        if coordinator.lastFocusRequest != focusRequest {
            coordinator.lastFocusRequest = focusRequest
            Task { @MainActor [weak editor] in
                guard let editor, editor.isEditable else { return }
                editor.window?.makeFirstResponder(editor)
            }
        }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView scroll: NSScrollView, context: Context) -> CGSize? {
        guard let width = proposal.width, width > 0, let editor = scroll.documentView as? Editor,
              let layout = editor.layoutManager, let container = editor.textContainer, let font = editor.font else {
            return nil
        }
        let inset = editor.textContainerInset
        container.containerSize.width = max(1, width - 2 * inset.width)
        layout.ensureLayout(for: container)
        let line = layout.defaultLineHeight(for: font)
        let bottom = max(layout.usedRect(for: container).maxY, layout.extraLineFragmentRect.maxY)
        let height = min(max(bottom, line * 2), line * 5)
        return CGSize(width: width, height: ceil(height + 2 * inset.height))
    }

    @MainActor
    final class Coordinator: NSObject, NSTextViewDelegate {
        var input: ChatComposerInputMac
        var lastFocusRequest: UUID
        var lastEdit: UUID?
        var updating = false

        init(_ input: ChatComposerInputMac) {
            self.input = input
            lastFocusRequest = input.focusRequest
        }

        func textDidChange(_ notification: Notification) {
            guard !updating, let editor = notification.object as? Editor else { return }
            input.text = editor.string
            caretChanged(editor)
        }

        func textViewDidChangeSelection(_ notification: Notification) {
            guard !updating, let editor = notification.object as? Editor else { return }
            caretChanged(editor)
        }

        func focusChanged() {
            guard let editor = editor else { return }
            // A host can move focus during its own SwiftUI update.
            Task { @MainActor [weak self, weak editor] in
                guard let self, let editor else { return }
                input.focusChanged(editor.window?.firstResponder === editor)
                caretChanged(editor)
            }
        }

        weak var editor: Editor?

        private func caretChanged(_ editor: Editor) {
            let selection = editor.selectedRange()
            let active = editor.window?.firstResponder === editor && selection.length == 0 && !editor.hasMarkedText()
            input.caretChanged(active ? selection.location : nil)
        }
    }

    final class Editor: NSTextView {
        var handleKey: ((Key, Editor) -> Bool)?
        var attachPaste: ((String) -> Bool)?
        var focusChanged: (() -> Void)?

        override func becomeFirstResponder() -> Bool {
            let accepted = super.becomeFirstResponder()
            if accepted { focusChanged?() }
            return accepted
        }

        override func resignFirstResponder() -> Bool {
            let accepted = super.resignFirstResponder()
            if accepted { focusChanged?() }
            return accepted
        }

        override func keyDown(with event: NSEvent) {
            guard isEditable, !hasMarkedText() else { super.keyDown(with: event); return }
            let modifiers = event.modifierFlags.intersection([.command, .control, .option, .shift])
            if modifiers == .shift && (event.keyCode == 36 || event.keyCode == 76) {
                insertNewline(nil)
                return
            }
            if modifiers.isEmpty {
                let key: Key? = switch event.keyCode {
                case 36, 76: .enter
                case 48: .tab
                case 53: .escape
                case 125: .down
                case 126: .up
                default: nil
                }
                if let key, handleKey?(key, self) == true { return }
            }
            super.keyDown(with: event)
        }

        override func performKeyEquivalent(with event: NSEvent) -> Bool {
            let modifiers = event.modifierFlags.intersection([.command, .control, .option, .shift])
            if isEditable, window?.firstResponder === self, modifiers == [.command, .shift],
               event.charactersIgnoringModifiers?.lowercased() == "v",
               paste(from: .general, raw: true) {
                return true
            }
            return super.performKeyEquivalent(with: event)
        }

        override func paste(_ sender: Any?) {
            if !paste(from: .general, raw: false) { super.paste(sender) }
        }

        @discardableResult
        func paste(from pasteboard: NSPasteboard, raw: Bool) -> Bool {
            guard isEditable, let string = pasteboard.string(forType: .string) else { return false }
            if raw || attachPaste?(string) != true {
                insertText(string, replacementRange: selectedRange())
            }
            return true
        }
    }
}
#endif
