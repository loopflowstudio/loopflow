#if os(macOS)
import AppKit
import SwiftUI
import UniformTypeIdentifiers

extension SessionChatModel {
    public static func isComposerResponder(_ responder: NSResponder?) -> Bool {
        responder is ChatComposerInputMac.Editor
    }
}

struct ChatComposerControls: View {
    @Bindable var model: SessionChatModel
    let actions: SessionChatActions
    let canSend: Bool
    let modelSwitcher: HarnessModelSwitcherView?
    @Environment(\.palette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.appearsActive) private var appearsActive
    @AppStorage(UserDefaults.chatBusySendModeKey) private var busySendMode: SteerDeliveryMode = .immediate
    @State private var selection = ChatComposerInputMac.Selection(nil)
    @State private var dismissedTrigger: ChatCompletionTrigger?
    @State private var completion: (request: CompletionRequest, result: ChatCompletions)?
    @State private var selectedCandidate = 0

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            if let trigger, let editor = selection.editor { completionList(for: trigger, editor: editor) }
            ChatComposerCard(model: model, title: submitLabel, enabled: canSubmit,
                             focused: selection.isFocused, insert: insert, submit: { submit() },
                             canRunShell: actions.runShell != nil,
                             delivery: model.isBusy && model.shellCommand == nil && !model.isRunningShell
                                ? $busySendMode : nil,
                             symbol: model.isRunningShell ? "stop.fill" : "arrow.up",
                             modelSwitcher: modelSwitcher,
                             stashCommand: actions.commands().first { $0.id == "chat-stash" }) {
                editor
            } feedback: {
                feedback
            }
            .onDrop(of: [.fileURL, .image], isTargeted: nil, perform: dropImages)
        }
        .onChange(of: model.confirmedSubmissionID) { _, _ in
            if appearsActive { MacHaptics.submissionConfirmed.play(reduceMotion: reduceMotion) }
        }
    }

    @ViewBuilder
    private var feedback: some View {
        if model.isRunningShell {
            Text("Running command…")
        } else if let imageError = model.imageError {
            Text(verbatim: imageError).foregroundStyle(palette.failure)
        } else if model.shellCommand != nil {
            if actions.runShell == nil {
                Text(verbatim: actions.shellUnavailable)
            } else if let error = model.shellError {
                Text(verbatim: error).foregroundStyle(palette.failure)
            }
        }
    }

    private func insert(_ sigil: String) {
        if let editor = selection.editor, editor.isEditable, !editor.hasMarkedText(), editor.string == model.draft {
            editor.window?.makeFirstResponder(editor)
            editor.breakUndoCoalescing()
            editor.insertText(sigil, replacementRange: editor.selectedRange())
        } else {
            model.draft += sigil
            model.focusComposer()
        }
    }

    private var editor: some View {
        ChatComposerInputMac(text: $model.draft, focusRequest: model.composeFocus, selectionChanged: updateSelection,
                             handleKey: handleKey, attachPaste: { model.composerDraft.attachPaste($0) },
                             attachImages: { images in
                                 model.attachImages(using: actions.attachImage) {
                                     images.map { image in { image } }
                                 }
                             })
            .overlay(alignment: .topLeading) {
                if model.draft.isEmpty {
                    Text(model.isBusy ? "Steer …" : "Message …")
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
        return canSend && model.canSubmit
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

    private func dropImages(_ providers: [NSItemProvider]) -> Bool {
        guard !providers.isEmpty else { return false }
        model.attachImages(using: actions.attachImage) {
            // Request each provider while the drop is active, then consume
            // the results in the original order.
            providers.compactMap { provider in
                guard let type = provider.registeredContentTypes.first(where: { $0 == .fileURL })
                    ?? provider.registeredContentTypes.first(where: { $0.conforms(to: .image) }) else { return nil }
                let (stream, result) = AsyncThrowingStream.makeStream(of: ChatImagePayload.self)
                _ = provider.loadDataRepresentation(for: type) { data, error in
                    do {
                        if let error { throw error }
                        guard let data else { throw ChatImageAttachment.Failure.invalidImage }
                        if type == .fileURL {
                            guard let url = URL(dataRepresentation: data, relativeTo: nil), url.isFileURL else {
                                throw ChatImageAttachment.Failure.invalidImage
                            }
                            result.yield(.file(url))
                        } else {
                            result.yield(.data(data, name: "image"))
                        }
                        result.finish()
                    } catch {
                        result.finish(throwing: error)
                    }
                }
                return {
                    var iterator = stream.makeAsyncIterator()
                    guard let payload = try await iterator.next() else { throw ChatImageAttachment.Failure.invalidImage }
                    return payload
                }
            }
        }
        return true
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
        if selection.isFocused, !next.isFocused { model.continuityController?.composerBlurred() }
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
        let isFocused: Bool

        @MainActor init(_ editor: Editor?) {
            self.editor = editor
            isFocused = editor != nil && editor?.window?.firstResponder === editor
            if let editor, isFocused, editor.selectedRange().length == 0, !editor.hasMarkedText() {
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
    let attachImages: ([ChatImagePayload]) -> Void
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
        editor.isRichText = true
        editor.importsGraphics = false
        editor.registerForDraggedTypes(Editor.imageTypes + [.fileURL])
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
        context.coordinator.focusChanged(editor)
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let editor = scroll.documentView as? Editor else { return }
        let coordinator = context.coordinator
        coordinator.input = self
        editor.isEditable = enabled
        editor.isSelectable = enabled
        let ink = NSColor(palette.text)
        let muted = NSColor(palette.textSecondary)
        let appearanceChanged = editor.ink != ink || editor.mutedInk != muted
        editor.ink = ink
        editor.mutedInk = muted
        editor.insertionPointColor = ink

        if !editor.hasMarkedText(), !editor.string.utf16.elementsEqual(text.utf16) {
            coordinator.updating = true
            editor.string = text
            editor.setSelectedRange(NSRange(location: text.utf16.count, length: 0))
            coordinator.updating = false
            editor.restyle(force: true)
            coordinator.focusChanged(editor)
        } else if appearanceChanged {
            editor.restyle(force: true)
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
              let layout = editor.layoutManager, let container = editor.textContainer else {
            return nil
        }
        let inset = editor.textContainerInset
        container.containerSize.width = max(1, width - 2 * inset.width)
        layout.ensureLayout(for: container)
        let line = layout.defaultLineHeight(for: editor.baseFont)
        let bottom = max(layout.usedRect(for: container).maxY, layout.extraLineFragmentRect.maxY)
        let height = ceil(min(bottom, line * 5) + 2 * inset.height)
        return CGSize(width: width, height: max(InterfaceDensity.composerWritingHeight, height))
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
            editor.restyle()
            reportSelection(editor)
        }

        func textViewDidChangeSelection(_ notification: Notification) {
            guard !updating, let editor = notification.object as? Editor else { return }
            editor.restyle()
            reportSelection(editor)
        }

        func focusChanged(_ editor: Editor) {
            // A host can move focus during its own SwiftUI update.
            Task { @MainActor [weak self, weak editor] in
                guard let self, let editor else { return }
                editor.restyle()
                reportSelection(editor)
            }
        }

        private func reportSelection(_ editor: Editor) {
            input.selectionChanged(Selection(editor))
        }
    }

    final class Editor: NSTextView {
        private var coordinator: Coordinator? { delegate as? Coordinator }
        let baseFont = NSFont(name: Typography.sansFace, size: Typography.textSize)
            ?? .systemFont(ofSize: Typography.textSize)
        private let strongFont = NSFont(name: Typography.sansStrongFace, size: Typography.textSize)
            ?? .systemFont(ofSize: Typography.textSize, weight: .semibold)
        private let codeFont = NSFont(name: Typography.monoFace, size: Typography.textSize)
            ?? .monospacedSystemFont(ofSize: Typography.textSize, weight: .regular)
        var ink = NSColor.labelColor
        var mutedInk = NSColor.secondaryLabelColor

        private var stylingPlain = false

        func restyle(force: Bool = false) {
            guard !hasMarkedText(), let textStorage else { return }
            let plain = textStorage.length > ChatComposerMarkdown.stylingLimit
            if plain && stylingPlain && !force { return }
            stylingPlain = plain
            let base: [NSAttributedString.Key: Any] = [.font: baseFont, .foregroundColor: ink]
            let selection = window?.firstResponder === self ? selectedRange() : nil
            let spans = plain ? [] : ChatComposerMarkdown.styleSpans(in: string, selection: selection)
            let undo = undoManager
            undo?.disableUndoRegistration()
            defer { undo?.enableUndoRegistration() }
            textStorage.beginEditing()
            textStorage.addAttributes(base, range: NSRange(location: 0, length: textStorage.length))
            for span in spans {
                let (key, value): (NSAttributedString.Key, Any) = switch span.style {
                case .marker, .quote: (.foregroundColor, mutedInk)
                case .strong: (.font, strongFont)
                case .emphasis: (.font, NSFontManager.shared.convert(baseFont, toHaveTrait: .italicFontMask))
                case .code: (.font, codeFont)
                }
                textStorage.addAttribute(key, value: value, range: span.range)
            }
            textStorage.endEditing()
            typingAttributes = base
        }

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
                continueNewline()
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

        func continueNewline() {
            let edit = ChatComposerMarkdown.continueNewline(in: string, selection: selectedRange())
            insertText(edit.replacement, replacementRange: edit.range)
            setSelectedRange(NSRange(location: edit.caret, length: 0))
            scrollRangeToVisible(selectedRange())
        }

        static let imageTypes: [NSPasteboard.PasteboardType] = [
            .png, .init(UTType.jpeg.identifier), .init(UTType.heic.identifier),
            .init(UTType.heif.identifier), .tiff
        ]

        override var readablePasteboardTypes: [NSPasteboard.PasteboardType] {
            [.string, .rtf, .fileURL] + Self.imageTypes
        }

        override func paste(_ sender: Any?) {
            paste(from: .general, raw: false)
        }

        override func readSelection(from pasteboard: NSPasteboard, type: NSPasteboard.PasteboardType) -> Bool {
            guard type == .rtf else { return super.readSelection(from: pasteboard, type: type) }
            return paste(from: pasteboard, raw: false)
        }

        @discardableResult
        func paste(from pasteboard: NSPasteboard, raw: Bool) -> Bool {
            guard isEditable else { return false }
            if !raw, receiveImages(from: pasteboard) { return true }
            let plain = pasteboard.string(forType: .string)
                ?? pasteboard.data(forType: .rtf).flatMap { NSAttributedString(rtf: $0, documentAttributes: nil)?.string }
            guard let string = plain else { return false }
            if raw || coordinator?.input.attachPaste(string) != true {
                insertText(string, replacementRange: selectedRange())
            }
            return true
        }

        override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation {
            if isEditable, sender.draggingPasteboard.pasteboardItems?.contains(where: Self.offersImage) == true {
                return .copy
            }
            return super.draggingEntered(sender)
        }

        override func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation {
            if isEditable, sender.draggingPasteboard.pasteboardItems?.contains(where: Self.offersImage) == true {
                return .copy
            }
            return super.draggingUpdated(sender)
        }

        override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
            if isEditable, receiveImages(from: sender.draggingPasteboard) { return true }
            return super.performDragOperation(sender)
        }

        private static func imageFile(_ item: NSPasteboardItem) -> URL? {
            guard let value = item.string(forType: .fileURL), let url = URL(string: value), url.isFileURL,
                  UTType(filenameExtension: url.pathExtension)?.conforms(to: .image) == true else { return nil }
            return url
        }

        private static func offersImage(_ item: NSPasteboardItem) -> Bool {
            item.availableType(from: imageTypes) != nil || imageFile(item) != nil
        }

        private func receiveImages(from pasteboard: NSPasteboard) -> Bool {
            guard let attach = coordinator?.input.attachImages else { return false }
            let images: [ChatImagePayload] = (pasteboard.pasteboardItems ?? []).compactMap { item in
                if let url = Self.imageFile(item) { return .file(url) }
                guard let type = item.availableType(from: Self.imageTypes), let data = item.data(forType: type) else { return nil }
                return .data(data, name: "image")
            }
            guard !images.isEmpty else { return false }
            attach(images)
            return true
        }
    }
}
#endif
