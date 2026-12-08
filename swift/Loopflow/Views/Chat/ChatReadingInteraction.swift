import SwiftUI

#if os(iOS)
extension View {
    func chatReadingShortcuts(model: SessionChatModel) -> some View {
        background { ChatReadingShortcuts(model: model) }
    }

    func chatTranscriptInteraction(onSelectionPress: @escaping () -> Void) -> some View {
        scrollDismissesKeyboard(.interactively)
            .onTranscriptSelectionPress(onSelectionPress)
    }

    func releaseChatReadingFocus(_ focus: FocusState<Bool>.Binding, whenDisabled disabled: Bool) -> some View {
        onChange(of: disabled) { _, disabled in if disabled { focus.wrappedValue = false } }
    }
}

extension SessionChatModel {
    var platformReadingCommands: [SessionChatCommand] { readingShortcuts.map(\.command) }

    fileprivate var readingShortcuts: [(command: SessionChatCommand, shortcut: KeyboardShortcut)] {
        [
            (.init(id: "find", title: "Find in transcript", keys: "⌘F", perform: { self.openFind() }), .init("f")),
            (.init(id: "activity", title: "Cycle activity", keys: "⌘⇧D", perform: UserDefaults.standard.cycleChatActivity),
             .init("d", modifiers: [.command, .shift])),
            (.init(id: "stash", title: "Stash or restore draft", keys: "⌘S", perform: toggleStash), .init("s")),
        ]
    }
}

private struct ChatReadingShortcuts: View {
    let model: SessionChatModel
    @Environment(\.isEnabled) private var enabled
    @Environment(\.hardwareKeyboardConnected) private var hardwareKeyboardConnected

    var body: some View {
        if enabled && hardwareKeyboardConnected {
            Group {
                ForEach(model.readingShortcuts, id: \.command.id) { action in
                    Button(action.command.title, action: action.command.perform).keyboardShortcut(action.shortcut)
                }
                Button("Chat commands", action: model.openCommandList).keyboardShortcut("k")
            }
            .opacity(0)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        }
    }
}
#else
extension View {
    func chatReadingShortcuts(model: SessionChatModel) -> some View { self }
    func chatTranscriptInteraction(onSelectionPress: @escaping () -> Void) -> some View { self }
    func releaseChatReadingFocus(_ focus: FocusState<Bool>.Binding, whenDisabled disabled: Bool) -> some View { self }
}

extension SessionChatModel {
    var platformReadingCommands: [SessionChatCommand] { [] }
}
#endif
