#if os(iOS)
import SwiftUI

struct ChatComposerControls: View {
    @Bindable var model: SessionChatModel
    let actions: SessionChatActions
    let dismissCitation: () -> Bool
    @Environment(\.palette) private var palette
    @FocusState private var focused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            TextField("Message", text: $model.draft, axis: .vertical)
                .textFieldStyle(.plain)
                .font(Typography.text)
                .lineLimit(2...5)
                .focused($focused)
                .onKeyPress(.upArrow) { model.recallLastPrompt() ? .handled : .ignored }
                .onKeyPress(.escape) {
                    model.handleEscape(dismissCitation: dismissCitation, leaveComposer: {
                        guard focused else { return false }
                        focused = false
                        return true
                    }) ? .handled : .ignored
                }
                .padding(Spacing.sm)
                .chatComposerField(focused: focused, palette: palette)
            ChatComposerSubmitBar(title: model.submitLabel, enabled: model.canSubmit, submit: {
                Task { await model.submit(using: actions.steer) }
            }) { EmptyView() }
        }
        .onChange(of: model.composeFocus) { _, _ in focused = true }
    }
}

extension View {
    func chatSelectionCitation(
        source: ChatItemKey, selection: Binding<ChatCitationSelection?>, cite: @escaping (String, ChatItemKey) -> Void
    ) -> some View { self }
}
#endif
