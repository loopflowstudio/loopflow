#if os(iOS)
import SwiftUI

struct ChatComposerControls: View {
    @Bindable var model: SessionChatModel
    let actions: SessionChatActions
    @FocusState private var focused: Bool

    var body: some View {
        ChatComposerField(title: model.submitLabel(), enabled: model.canSubmit, focused: focused, submit: {
            Task { await model.submit(using: actions.steer) }
        }) {
            TextField("Message", text: $model.draft, prompt: Text("Steer session"), axis: .vertical)
                .accessibilityLabel("Message")
                .textFieldStyle(.plain)
                .font(Typography.text)
                .lineLimit(1...5)
                .focused($focused)
                .onKeyPress(.upArrow) { model.recallLastPrompt() ? .handled : .ignored }
                .onKeyPress(.escape) {
                    model.handleEscape(leaveComposer: {
                        guard focused else { return false }
                        focused = false
                        return true
                    }) ? .handled : .ignored
                }
                .padding(Spacing.sm)
        }
        .onChange(of: model.composeFocus) { _, _ in focused = true }
        .onChange(of: focused) { _, focused in
            if !focused { model.continuityController?.composerBlurred() }
        }
    }
}

extension View {
    func chatSelectionCitation(source: ChatItemKey, model: SessionChatModel) -> some View { self }
}
#endif
