#if os(macOS)
import AppKit
import SwiftUI

extension UserDefaults {
    public static let chatBusySendModeKey = "chatBusySendMode"
}

extension SessionChatModel {
    public static func isComposerResponder(_ responder: NSResponder?) -> Bool {
        responder is ChatComposerInputMac.Editor
    }
}

struct ChatComposerControls: View {
    @Bindable var model: SessionChatModel
    let actions: SessionChatActions
    @Environment(\.palette) private var palette
    @AppStorage(UserDefaults.chatBusySendModeKey) private var busySendMode: SteerDeliveryMode = .immediate
    @State private var selection = ChatComposerInputMac.Selection(nil)
    @State private var dismissedTrigger: ChatCompletionTrigger?
    @State private var completion: (request: CompletionRequest, result: ChatCompletions)?
    @State private var selectedCandidate = 0

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            if let trigger, let editor = selection.editor { completionList(for: trigger, editor: editor) }
            ChatComposerCard(restoreStash: model.restoreStash, title: submitLabel, enabled: canSubmit,
                             focused: selection.editor != nil, submit: { submit() },
                             symbol: model.isRunningShell ? "stop.fill" : "arrow.up") {
                editor
            } feedback: {
                feedback
            }
        }
    }

    @ViewBuilder
    private var feedback: some View {
        if model.isRunningShell {
            Text("Running command…")
        } else if model.shellCommand != nil {
            if actions.runShell == nil {
                Text(verbatim: actions.shellUnavailable)
            } else if let error = model.shellError {
                Text(verbatim: error).foregroundStyle(palette.failure)
            }
        } else if model.isBusy {
            Menu {
                Picker("Default busy send mode", selection: $busySendMode) {
                    ForEach(SteerDeliveryMode.allCases, id: \.self) { mode in
                        Text(verbatim: mode.label).tag(mode)
                    }
                }
            } label: {
                Text(verbatim: "↩ \(busySendMode.label) · ⌥↩ \(busySendMode.alternate.label)")
                    .foregroundStyle(palette.textSecondary)
            }
            .menuStyle(.borderlessButton)
            .menuIndicator(.hidden)
            .fixedSize()
            .help("Change the default busy send mode")
            .accessibilityLabel("Default busy send mode")
            .accessibilityValue(busySendMode.label)
        }
    }

    private var placeholder: String {
        // Remote file and Work completions can exist without a local checkout.
        guard actions.runShell != nil else { return "Steer session" }
        if actions.completions == nil { return "Steer session · ! shell" }
        return "Steer session · @ files, # work, $ skills, ! shell"
    }

    private var editor: some View {
        ChatComposerInputMac(text: $model.draft, focusRequest: model.composeFocus, selectionChanged: updateSelection,
                             handleKey: handleKey, attachPaste: { model.composerDraft.attachPaste($0) })
            .overlay(alignment: .topLeading) {
                if model.draft.isEmpty {
                    Text(placeholder)
                        .font(Typography.text)
                        .foregroundStyle(palette.textSecondary)
                        .lineLimit(1)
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
        return model.submitLabel(busyMode: busySendMode)
    }

    private var canSubmit: Bool {
        if model.isRunningShell { return true }
        if let command = model.shellCommand { return !command.isEmpty && actions.runShell != nil }
        return model.canSubmit
    }

    private func submit(alternate: Bool = false) {
        guard canSubmit else { return }
        if model.isRunningShell {
            model.cancelShell()
            return
        }
        if model.shellCommand != nil, let run = actions.runShell {
            model.runShell(using: run)
            return
        }
        let delivery = alternate ? busySendMode.alternate : busySendMode
        Task { await model.submit(delivery: delivery, using: actions.steer) }
    }

    private var trigger: ChatCompletionTrigger? {
        guard let caret = selection.caret, actions.completions != nil, model.shellCommand == nil,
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

    private func updateSelection(_ next: ChatComposerInputMac.Selection) {
        if selection.editor != nil, next.editor == nil { model.continuityController?.composerBlurred() }
        selection = next
        if let dismissedTrigger, let caret = next.caret,
           ChatCompletionTrigger(in: model.draft, caret: caret) != dismissedTrigger {
            self.dismissedTrigger = nil
        }
    }

    private var currentResult: ChatCompletions? {
        guard let completion, completion.request == request else { return nil }
        return completion.result
    }

    private func completionList(for trigger: ChatCompletionTrigger, editor: ChatComposerInputMac.Editor) -> some View {
        let result = currentResult
        let choices = result?.candidates ?? []
        return VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(choices.enumerated()), id: \.offset) { index, choice in
                Button { accept(choice, for: trigger, in: editor) } label: {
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
            if let note = result?.note ?? (result == nil ? "Finding matches…" : nil) {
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

    private func accept(_ choice: ChatCompletionCandidate, for trigger: ChatCompletionTrigger, in editor: ChatComposerInputMac.Editor) {
        let text = editor.string
        guard editor.isEditable, text == model.draft, !editor.hasMarkedText(),
              editor.selectedRange().length == 0,
              ChatCompletionTrigger(in: text, caret: editor.selectedRange().location) == trigger else { return }
        editor.window?.makeFirstResponder(editor)
        let atEnd = NSMaxRange(trigger.range) == text.utf16.count
        editor.breakUndoCoalescing()
        editor.insertText(choice.token + (atEnd ? " " : ""), replacementRange: trigger.range)
        dismissedTrigger = ChatCompletionTrigger(in: editor.string, caret: editor.selectedRange().location)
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
        if key == .alternateEnter {
            guard model.isBusy, model.shellCommand == nil, !model.isRunningShell else { return false }
            submit(alternate: true)
            return true
        }
        if let trigger, let choices = currentResult?.candidates, !choices.isEmpty {
            switch key {
            case .up: selectedCandidate = (selectedCandidate + choices.count - 1) % choices.count
            case .down: selectedCandidate = (selectedCandidate + 1) % choices.count
            case .tab, .enter: accept(choices[selectedCandidate], for: trigger, in: editor)
            case .escape, .alternateEnter: break
            }
            return true
        }
        if key == .enter { submit(); return true }
        if key == .up { return model.recallLastPrompt() }
        return false
    }
}

struct ChatComposerInputMac: NSViewRepresentable {
    enum Key { case enter, alternateEnter, tab, up, down, escape }

    struct Selection {
        weak var editor: Editor?
        let caret: Int?

        @MainActor init(_ editor: Editor?) {
            self.editor = editor
            if let editor, editor.selectedRange().length == 0, !editor.hasMarkedText() {
                caret = editor.selectedRange().location
            } else {
                caret = nil
            }
        }
    }

    @Binding var text: String
    let focusRequest: UUID
    let selectionChanged: (Selection) -> Void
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
        editor.drawsBackground = false
        editor.isRichText = false
        editor.isAutomaticQuoteSubstitutionEnabled = false
        editor.isAutomaticDashSubstitutionEnabled = false
        editor.isAutomaticTextReplacementEnabled = false
        editor.isAutomaticSpellingCorrectionEnabled = false
        editor.allowsUndo = true
        editor.textContainerInset = .zero
        editor.textContainer?.lineFragmentPadding = 0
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
        let font = NSFont(name: Typography.sansFace, size: Typography.textSize)
            ?? .systemFont(ofSize: Typography.textSize)
        if editor.font != font { editor.font = font }
        let ink = NSColor(palette.text)
        if editor.textColor != ink { editor.textColor = ink }
        editor.insertionPointColor = ink

        if editor.string != text {
            coordinator.updating = true
            editor.string = text
            editor.setSelectedRange(NSRange(location: text.utf16.count, length: 0))
            coordinator.updating = false
            coordinator.focusChanged(editor)
        }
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
        let height = min(max(bottom, line), line * 5)
        return CGSize(width: width, height: ceil(height + 2 * inset.height))
    }

    @MainActor
    final class Coordinator: NSObject, NSTextViewDelegate {
        var input: ChatComposerInputMac
        var lastFocusRequest: UUID
        var updating = false

        init(_ input: ChatComposerInputMac) {
            self.input = input
            lastFocusRequest = input.focusRequest
        }

        func textDidChange(_ notification: Notification) {
            guard !updating, let editor = notification.object as? Editor else { return }
            input.text = editor.string
            reportSelection(editor)
        }

        func textViewDidChangeSelection(_ notification: Notification) {
            guard !updating, let editor = notification.object as? Editor else { return }
            reportSelection(editor)
        }

        func focusChanged(_ editor: Editor) {
            // A host can move focus during its own SwiftUI update.
            Task { @MainActor [weak self, weak editor] in
                guard let self, let editor else { return }
                reportSelection(editor)
            }
        }

        private func reportSelection(_ editor: Editor) {
            input.selectionChanged(Selection(editor.window?.firstResponder === editor ? editor : nil))
        }
    }

    final class Editor: NSTextView {
        private var coordinator: Coordinator? { delegate as? Coordinator }

        override func becomeFirstResponder() -> Bool {
            let accepted = super.becomeFirstResponder()
            if accepted { coordinator?.focusChanged(self) }
            return accepted
        }

        override func resignFirstResponder() -> Bool {
            let accepted = super.resignFirstResponder()
            if accepted { coordinator?.focusChanged(self) }
            return accepted
        }

        override func keyDown(with event: NSEvent) {
            guard isEditable, !hasMarkedText() else { super.keyDown(with: event); return }
            let modifiers = event.modifierFlags.intersection([.command, .control, .option, .shift])
            if modifiers == .shift && (event.keyCode == 36 || event.keyCode == 76) {
                insertNewline(nil)
                return
            }
            if modifiers == .option && (event.keyCode == 36 || event.keyCode == 76),
               coordinator?.input.handleKey(.alternateEnter, self) == true {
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
                if let key, coordinator?.input.handleKey(key, self) == true { return }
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
            if raw || coordinator?.input.attachPaste(string) != true {
                insertText(string, replacementRange: selectedRange())
            }
            return true
        }
    }
}
#endif
