#if os(iOS)
import SwiftUI

struct ChatComposerControls: View {
    @Bindable var model: SessionChatModel
    let actions: SessionChatActions
    let canSend: Bool
    @Environment(\.palette) private var palette
    @Environment(\.hardwareKeyboardConnected) private var hardwareKeyboardConnected
    @FocusState private var focused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            TextField("Message", text: $model.draft, axis: .vertical)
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
                .padding(Spacing.sm)
                .chatComposerField(focused: focused, palette: palette)
            ChatComposerSubmitBar(title: model.submitLabel, enabled: canSend && model.canSubmit, submit: submit,
                                  shortcut: hardwareKeyboardConnected && focused ? .init(.return, modifiers: .command) : nil) {
                EmptyView()
            }
        }
        .onChange(of: model.composeFocus) { _, _ in focused = true }
        .onChange(of: focused) { _, focused in
            if !focused { model.continuityController?.composerBlurred() }
        }
    }

    private func submit() { Task { await model.submit(using: actions.steer) } }
}

extension View {
    func chatSelectionCitation(source: ChatItemKey, model: SessionChatModel) -> some View { self }
}
#endif
