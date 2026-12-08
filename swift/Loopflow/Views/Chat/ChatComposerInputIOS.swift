#if os(iOS)
import SwiftUI
import UIKit
import UniformTypeIdentifiers

struct ChatComposerControls: View {
    @Bindable var model: SessionChatModel
    let actions: SessionChatActions
    let canSend: Bool
    let modelSwitcher: HarnessModelSwitcherView?
    @Environment(\.palette) private var palette
    @AppStorage(UserDefaults.chatBusySendModeKey) private var busySendMode: SteerDeliveryMode = .immediate
    @State private var focused = false
    @State private var editor: ChatComposerInputIOS.Editor?

    var body: some View {
        ChatComposerCard(model: model, title: model.submitLabel(busyMode: busySendMode),
                         enabled: canSend && model.canSubmit, focused: focused, insert: insert, submit: submit,
                         delivery: model.isBusy ? $busySendMode : nil, modelSwitcher: modelSwitcher) {
            ChatComposerInputIOS(
                text: $model.draft, focusRequest: model.composeFocus, canRecall: model.composerDraft.isEmpty,
                focusChanged: { editor, focused in
                    self.editor = editor
                    if self.focused && !focused { model.continuityController?.composerBlurred() }
                    self.focused = focused
                },
                send: submit, recall: model.recallLastPrompt,
                escape: { editor in model.handleEscape(leaveComposer: { editor.resignFirstResponder() }) },
                attachImages: { model.attachImages($0, using: actions.attachImage) }
            )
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
        } feedback: {
            if model.isAttachingImage {
                Text("Attaching image…")
            } else if let error = model.imageError {
                Text(verbatim: error).foregroundStyle(palette.failure)
            }
        }
    }

    private func insert(_ sigil: String) {
        if let editor, editor.isEditable, editor.markedTextRange == nil, editor.text == model.draft {
            editor.becomeFirstResponder()
            editor.insertText(sigil)
        } else {
            model.draft += sigil
            model.focusComposer()
        }
    }

    private func submit() {
        guard canSend && model.canSubmit else { return }
        Task { await model.submit(delivery: busySendMode, using: actions.steer) }
    }
}

struct ChatComposerInputIOS: UIViewRepresentable {
    @Binding var text: String
    let focusRequest: UUID
    let canRecall: Bool
    let focusChanged: (Editor, Bool) -> Void
    let send: () -> Void
    let recall: () -> Bool
    let escape: (Editor) -> Bool
    let attachImages: ([ChatImagePayload.Load]) -> Void
    @Environment(\.palette) private var palette
    @Environment(\.isEnabled) private var enabled
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeUIView(context: Context) -> Editor {
        let view = Editor()
        view.delegate = context.coordinator
        view.textDropDelegate = context.coordinator
        view.backgroundColor = .clear
        view.textContainerInset = .zero
        view.textContainer.lineFragmentPadding = 0
        view.smartQuotesType = .no
        view.smartDashesType = .no
        view.smartInsertDeleteType = .no
        view.pasteConfiguration = UIPasteConfiguration(acceptableTypeIdentifiers: [
            UTType.plainText.identifier, UTType.image.identifier, UTType.fileURL.identifier,
        ])
        view.accessibilityLabel = "Message"
        context.coordinator.reportFocus(view)
        return view
    }

    func updateUIView(_ view: Editor, context: Context) {
        let coordinator = context.coordinator
        let typeChanged = coordinator.input.dynamicTypeSize != dynamicTypeSize
        coordinator.input = self
        view.isEditable = enabled
        view.isSelectable = enabled
        if !enabled && view.isFirstResponder { view.resignFirstResponder() }

        let ink = UIColor(palette.text)
        let muted = UIColor(palette.textSecondary)
        let appearanceChanged = view.ink != ink || view.mutedInk != muted || typeChanged
        view.ink = ink
        view.mutedInk = muted
        if view.markedTextRange == nil, !view.text.utf16.elementsEqual(text.utf16) {
            view.text = text
            view.selectedRange = NSRange(location: text.utf16.count, length: 0)
            view.restyle(force: true)
        } else if appearanceChanged {
            view.restyle(force: true)
        }
        if coordinator.lastFocusRequest != focusRequest {
            coordinator.lastFocusRequest = focusRequest
            Task { @MainActor [weak view] in
                guard let view, view.isEditable else { return }
                view.becomeFirstResponder()
            }
        }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView view: Editor, context: Context) -> CGSize? {
        guard let width = proposal.width, width > 0 else { return nil }
        let line = view.baseFont.lineHeight
        let fitted = view.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height
        let height = ceil(min(line * 5, max(line * 2, fitted)))
        return CGSize(width: width, height: height)
    }

    final class Coordinator: NSObject, UITextViewDelegate, UITextDropDelegate {
        var input: ChatComposerInputIOS
        var lastFocusRequest: UUID

        init(_ input: ChatComposerInputIOS) {
            self.input = input
            lastFocusRequest = input.focusRequest
        }

        func textViewDidChange(_ textView: UITextView) {
            guard let view = textView as? Editor else { return }
            input.text = view.text
            view.restyle()
            view.invalidateIntrinsicContentSize()
        }

        func textViewDidChangeSelection(_ textView: UITextView) {
            (textView as? Editor)?.restyle()
        }

        func textViewDidBeginEditing(_ textView: UITextView) {
            if let view = textView as? Editor { reportFocus(view) }
        }

        func textViewDidEndEditing(_ textView: UITextView) {
            if let view = textView as? Editor { reportFocus(view) }
        }

        func reportFocus(_ view: Editor) {
            Task { @MainActor [weak self, weak view] in
                guard let self, let view else { return }
                view.restyle()
                input.focusChanged(view, view.isFirstResponder)
            }
        }

        func textDroppableView(_ textDroppableView: UIView & UITextDroppable,
                               proposalForDrop drop: any UITextDropRequest) -> UITextDropProposal {
            if drop.dropSession.items.contains(where: { Self.canAttach($0.itemProvider) }) {
                let proposal = UITextDropProposal(operation: .copy)
                proposal.dropPerformer = .delegate
                proposal.dropProgressMode = .custom
                return proposal
            }
            guard drop.dropSession.hasItemsConforming(toTypeIdentifiers: [UTType.plainText.identifier]) else {
                return UITextDropProposal(operation: .cancel)
            }
            return drop.suggestedProposal
        }

        func textDroppableView(_ textDroppableView: UIView & UITextDroppable,
                               willPerformDrop drop: any UITextDropRequest) {
            attachImages(drop.dropSession.items.map(\.itemProvider))
        }

        func attachImages(_ providers: [NSItemProvider]) {
            let loads = providers.compactMap(Self.imageLoad)
            if !loads.isEmpty { input.attachImages(loads) }
        }

        private static func canAttach(_ provider: NSItemProvider) -> Bool {
            ChatImagePayload.representation(in: provider) != nil || provider.canLoadObject(ofClass: UIImage.self)
        }

        private static func imageLoad(_ provider: NSItemProvider) -> ChatImagePayload.Load? {
            let type = ChatImagePayload.representation(in: provider)
            let canLoadObject = provider.canLoadObject(ofClass: UIImage.self)
            if let type, type != .image || !canLoadObject {
                return ChatImagePayload.loadRepresentation(type, from: provider)
            }
            guard canLoadObject else { return nil }
            let suggestedName = provider.suggestedName
            let images = AsyncThrowingStream<UIImage, any Error> { continuation in
                _ = provider.loadObject(ofClass: UIImage.self) { (object: (any NSItemProviderReading)?, error: (any Error)?) in
                    if let image = object as? UIImage {
                        continuation.yield(image)
                        continuation.finish()
                    } else {
                        continuation.finish(throwing: error ?? ChatImagePayload.Failure.invalidImage)
                    }
                }
            }
            return {
                var iterator = images.makeAsyncIterator()
                guard let image = try await iterator.next() else { throw ChatImagePayload.Failure.invalidImage }
                let data = try await Self.pngData(from: image)
                return .data(data, suggestedName: suggestedName)
            }
        }

        @concurrent
        private static func pngData(from image: UIImage) async throws -> Data {
            let pixels = image.size.width * image.scale * image.size.height * image.scale
            guard pixels > 0 else { throw ChatImagePayload.Failure.invalidImage }
            guard pixels <= CGFloat(ChatImagePayload.pixelLimit) else { throw ChatImagePayload.Failure.tooManyPixels }
            if image.imageOrientation == .up {
                guard let data = image.pngData() else { throw ChatImagePayload.Failure.invalidImage }
                return data
            }
            let format = UIGraphicsImageRendererFormat()
            format.scale = image.scale
            return UIGraphicsImageRenderer(size: image.size, format: format).pngData { _ in
                image.draw(in: CGRect(origin: .zero, size: image.size))
            }
        }
    }

    final class Editor: UITextView {
        private var input: ChatComposerInputIOS? { (delegate as? Coordinator)?.input }
        var ink = UIColor.label
        var mutedInk = UIColor.secondaryLabel
        var baseFont: UIFont { scaledFont(Typography.sansFace, fallback: .systemFont(ofSize: Typography.iPhoneTextSize)) }

        private func scaledFont(_ face: String, fallback: UIFont) -> UIFont {
            UIFontMetrics(forTextStyle: .body).scaledFont(for: UIFont(name: face, size: Typography.iPhoneTextSize) ?? fallback,
                                                         compatibleWith: traitCollection)
        }

        private var stylingPlain = false

        func restyle(force: Bool = false) {
            guard markedTextRange == nil else { return }
            let plain = textStorage.length > ChatComposerMarkdown.stylingLimit
            if plain && stylingPlain && !force { return }
            stylingPlain = plain
            let font = baseFont
            let base: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: ink]
            let spans = plain ? [] : ChatComposerMarkdown.styleSpans(in: text, selection: isFirstResponder ? selectedRange : nil)
            let undo = undoManager
            undo?.disableUndoRegistration()
            defer { undo?.enableUndoRegistration() }
            textStorage.beginEditing()
            textStorage.addAttributes(base, range: NSRange(location: 0, length: textStorage.length))
            for span in spans {
                let (key, value): (NSAttributedString.Key, Any) = switch span.style {
                case .marker, .quote: (.foregroundColor, mutedInk)
                case .strong: (.font, scaledFont(Typography.sansStrongFace,
                    fallback: .systemFont(ofSize: Typography.iPhoneTextSize, weight: .semibold)))
                case .emphasis: (.font, font.fontDescriptor.withSymbolicTraits(.traitItalic)
                    .map { UIFont(descriptor: $0, size: font.pointSize) } ?? .italicSystemFont(ofSize: font.pointSize))
                case .code: (.font, scaledFont(Typography.monoFace,
                    fallback: .monospacedSystemFont(ofSize: Typography.iPhoneTextSize, weight: .regular)))
                }
                textStorage.addAttribute(key, value: value, range: span.range)
            }
            textStorage.endEditing()
            typingAttributes = base
        }

        override func insertText(_ text: String) {
            guard text == "\n", markedTextRange == nil else { super.insertText(text); return }
            let edit = ChatComposerMarkdown.continueNewline(in: self.text, selection: selectedRange)
            selectedRange = edit.range
            if edit.replacement.isEmpty { super.deleteBackward() }
            else { super.insertText(edit.replacement) }
            selectedRange = NSRange(location: edit.caret, length: 0)
            scrollRangeToVisible(selectedRange)
        }

        override var keyCommands: [UIKeyCommand]? {
            var commands = super.keyCommands ?? []
            if isEditable {
                commands.append(command("\r", modifiers: .command, action: #selector(sendPrompt)))
                commands.append(command(UIKeyCommand.inputEscape, action: #selector(dismissComposer)))
                if text.isEmpty, input?.canRecall == true {
                    commands.append(command(UIKeyCommand.inputUpArrow, action: #selector(recallPrompt)))
                }
            }
            return commands
        }

        private func command(_ key: String, modifiers: UIKeyModifierFlags = [], action: Selector) -> UIKeyCommand {
            let command = UIKeyCommand(input: key, modifierFlags: modifiers, action: action)
            command.wantsPriorityOverSystemBehavior = true
            return command
        }

        @objc private func sendPrompt() {
            if markedTextRange == nil { input?.send() }
        }

        @objc private func recallPrompt() {
            if markedTextRange == nil { _ = input?.recall() }
        }

        @objc private func dismissComposer() {
            if markedTextRange == nil { _ = input?.escape(self) }
        }

        override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
            if action == #selector(paste(_:)) {
                let clipboard = UIPasteboard.general
                return isEditable && (Self.hasImageProvider(clipboard) || clipboard.hasStrings)
            }
            return super.canPerformAction(action, withSender: sender)
        }

        override func paste(_ sender: Any?) {
            guard isEditable else { return }
            let clipboard = UIPasteboard.general
            if Self.hasImageProvider(clipboard) {
                (delegate as? Coordinator)?.attachImages(clipboard.itemProviders)
            } else if let value = clipboard.string {
                super.insertText(value)
            }
        }

        private static func hasImageProvider(_ clipboard: UIPasteboard) -> Bool {
            clipboard.hasImages || clipboard.contains(pasteboardTypes: [UTType.fileURL.identifier])
        }
    }
}

/// Check native read-only ranges before accepting a gesture that moves Chat.
@MainActor
public enum ChatTranscriptSelection {
    public static func isActive(in view: UIView?) -> Bool {
        guard let view, !view.isHidden, view.alpha > 0 else { return false }
        if view.gestureRecognizers?.contains(where: {
            $0 is TranscriptLongPress && ($0.state == .began || $0.state == .changed)
        }) == true { return true }
        if let text = view as? UITextView, selected(text) { return true }
        for case let display as UITextSelectionDisplayInteraction in view.interactions where display.isActivated {
            if let input = display.textInput, selected(input) { return true }
        }
        return view.subviews.contains { isActive(in: $0) }
    }

    private static func selected(_ input: any UITextInput) -> Bool {
        if input is UITextField || (input as? UITextView)?.isEditable == true { return false }
        return input.selectedTextRange?.isEmpty == false
    }
}

/// Pause before UIKit presents its selection or copy menu. UIKit retains its
/// own gesture and range, and ending the press does not resume auto-follow.
private final class TranscriptLongPress: UILongPressGestureRecognizer {}

private struct TranscriptSelectionPress: UIGestureRecognizerRepresentable {
    let began: () -> Void

    func makeCoordinator(converter: CoordinateSpaceConverter) -> Coordinator { Coordinator() }

    func makeUIGestureRecognizer(context: Context) -> TranscriptLongPress {
        let press = TranscriptLongPress()
        press.cancelsTouchesInView = false
        press.delegate = context.coordinator
        return press
    }

    func handleUIGestureRecognizerAction(_ press: TranscriptLongPress, context: Context) {
        if press.state == .began { began() }
    }

    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        func gestureRecognizer(_ gesture: UIGestureRecognizer,
                               shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool { true }
    }
}

extension View {
    func onTranscriptSelectionPress(_ began: @escaping () -> Void) -> some View {
        gesture(TranscriptSelectionPress(began: began))
    }

    func chatSelectionCitation(source: ChatItemKey, model: SessionChatModel) -> some View { self }
}
#endif
