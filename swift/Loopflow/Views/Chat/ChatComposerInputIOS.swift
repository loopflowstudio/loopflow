#if os(iOS)
import SwiftUI
import UIKit

struct ChatComposerControls: View {
    @Bindable var model: SessionChatModel
    let actions: SessionChatActions
    let canSend: Bool
    let modelSwitcher: HarnessModelSwitcherView?
    @Environment(\.isEnabled) private var enabled
    @Environment(\.palette) private var palette
    @Environment(\.hardwareKeyboardConnected) private var hardwareKeyboardConnected
    @AppStorage(UserDefaults.chatBusySendModeKey) private var busySendMode: SteerDeliveryMode = .immediate
    @FocusState private var focused: Bool
    @State private var selection: TextSelection?

    var body: some View {
        ChatComposerCard(model: model, title: model.submitLabel(busyMode: busySendMode),
                         enabled: canSend && model.canSubmit, focused: focused, insert: insert, submit: submit,
                         delivery: model.isBusy ? $busySendMode : nil,
                         shortcut: hardwareKeyboardConnected && focused ? .init(.return, modifiers: .command) : nil,
                         modelSwitcher: modelSwitcher) {
            TextField("Message", text: $model.draft, selection: $selection,
                      prompt: Text(model.isBusy ? "Steer …" : "Message …").foregroundStyle(palette.textSecondary),
                      axis: .vertical)
                .accessibilityLabel("Message")
                .textFieldStyle(.plain)
                .font(Typography.text)
                .lineLimit(2...5)
                .focused($focused)
                .onKeyPress(.upArrow) {
                    hardwareKeyboardConnected && model.recallLastPrompt() ? .handled : .ignored
                }
                .onKeyPress(.escape) {
                    guard hardwareKeyboardConnected else { return .ignored }
                    return model.handleEscape(leaveComposer: {
                        guard focused else { return false }
                        focused = false
                        return true
                    }) ? .handled : .ignored
                }
        } feedback: { EmptyView() }
        .onChange(of: model.composeFocus) { _, _ in if enabled { focused = true } }
        .onChange(of: enabled) { _, enabled in if !enabled { focused = false } }
        .onChange(of: focused) { _, focused in
            if !focused { model.continuityController?.composerBlurred() }
        }
    }

    private func insert(_ sigil: String) {
        var draft = model.draft
        if let selection, case .selection(let range) = selection.indices {
            let offset = draft.distance(from: draft.startIndex, to: range.lowerBound)
            draft.replaceSubrange(range, with: sigil)
            model.draft = draft
            self.selection = TextSelection(insertionPoint: draft.index(draft.startIndex, offsetBy: offset + sigil.count))
        } else {
            model.draft += sigil
        }
        focused = true
    }

    private func submit() {
        guard canSend else { return }
        Task { await model.submit(delivery: busySendMode, using: actions.steer) }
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
