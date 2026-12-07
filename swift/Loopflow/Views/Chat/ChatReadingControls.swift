import SwiftUI

struct ChatFindBar: View {
    let model: SessionChatModel
    let label: String

    @Environment(\.isEnabled) private var enabled
    @Environment(\.hardwareKeyboardConnected) private var hardwareKeyboardConnected
    @FocusState private var focused: Bool
    @Environment(\.palette) private var palette

    private var query: Binding<String> {
        Binding(get: { model.find?.query ?? "" }, set: { model.queryFind($0) })
    }

    var body: some View {
        HStack(spacing: Spacing.sm) {
            TextField("Find in transcript", text: query)
            .textFieldStyle(.plain)
            .focused($focused)
            .onKeyPress(keys: [.return]) { key in
                guard hardwareKeyboardConnected else { return .ignored }
                model.stepFind(key.modifiers.contains(.shift) ? -1 : 1)
                return .handled
            }
            .onSubmit { model.stepFind(1) }
            .onKeyPress(.escape) {
                hardwareKeyboardConnected && model.dismissReadingLayer() ? .handled : .ignored
            }
            Text(verbatim: label)
                .font(Typography.meta)
                .foregroundStyle(palette.textSecondary)
                .monospacedDigit()
                .fixedSize()
            Button { model.stepFind(-1) } label: {
                Image(systemName: "chevron.up")
            }
            .accessibilityLabel("Previous match")
            Button { model.stepFind(1) } label: {
                Image(systemName: "chevron.down")
            }
            .accessibilityLabel("Next match")
            Button(action: model.closeFind) {
                Image(systemName: "xmark")
            }
            .accessibilityLabel("Close Find")
        }
        .buttonStyle(.plain)
        .font(Typography.text)
        .padding(.horizontal, Spacing.md)
        .padding(.vertical, Spacing.xs)
        .background(palette.surface)
        .task(id: model.findFocus) { if enabled { focused = true } }
        #if os(iOS)
        .onChange(of: enabled) { _, enabled in if !enabled { focused = false } }
        #endif
    }
}

struct ChatCommandList: View {
    let commands: [SessionChatCommand]
    let close: () -> Void

    @Environment(\.isEnabled) private var enabled
    @State private var query = ""
    @State private var index = 0
    @FocusState private var focused: Bool
    @Environment(\.palette) private var palette
    @Environment(\.hardwareKeyboardConnected) private var hardwareKeyboardConnected

    private var filtered: [SessionChatCommand] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !needle.isEmpty else { return commands }
        return commands.filter { $0.title.localizedCaseInsensitiveContains(needle) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            TextField("Find a Chat command", text: $query)
                .textFieldStyle(.plain)
                .focused($focused)
                .onChange(of: query) { _, _ in index = 0 }
                .onSubmit {
                    let matches = filtered
                    if matches.indices.contains(index) { run(matches[index]) }
                }
                .onKeyPress(.upArrow) { keyCommand { move(-1) } }
                .onKeyPress(.downArrow) { keyCommand { move(1) } }
                .onKeyPress(.escape) { keyCommand(close) }
                .padding(Spacing.sm)
            Divider()
            if filtered.isEmpty {
                Text("No commands match")
                    .foregroundStyle(palette.textSecondary)
                    .padding(Spacing.sm)
            } else {
                ScrollViewReader { scroll in
                    ScrollView {
                        VStack(alignment: .leading, spacing: Spacing.xxs) {
                            ForEach(Array(filtered.enumerated()), id: \.element.id) { offset, command in
                                Button { run(command) } label: {
                                    HStack(spacing: Spacing.md) {
                                        Text(verbatim: command.title)
                                        Spacer()
                                        if hardwareKeyboardConnected {
                                            Text(verbatim: command.keys).foregroundStyle(palette.textSecondary)
                                        }
                                    }
                                    .padding(.horizontal, Spacing.sm)
                                    .frame(minHeight: HitTarget.control)
                                    .background(offset == index ? palette.surfaceMuted : .clear,
                                                in: RoundedRectangle(cornerRadius: CornerRadius.row))
                                    .contentShape(Rectangle())
                                }
                                .id(offset)
                                .buttonStyle(.plain)
                                .accessibilityAddTraits(offset == index ? .isSelected : [])
                            }
                        }
                    }
                    .onChange(of: index) { _, index in scroll.scrollTo(index) }
                }
            }
        }
        .font(Typography.text)
        .padding(Spacing.sm)
        .frame(maxWidth: 360, maxHeight: 320)
        .background(palette.surface, in: RoundedRectangle(cornerRadius: CornerRadius.floating))
        .overlay { RoundedRectangle(cornerRadius: CornerRadius.floating).strokeBorder(palette.borderStrong) }
        .accessibilityAddTraits(.isModal)
        .task { if enabled { focused = true } }
        #if os(iOS)
        .onChange(of: enabled) { _, enabled in if !enabled { focused = false } }
        #endif
    }

    private func keyCommand(_ action: () -> Void) -> KeyPress.Result {
        guard hardwareKeyboardConnected else { return .ignored }
        action()
        return .handled
    }

    private func run(_ command: SessionChatCommand) {
        close()
        command.perform()
    }

    private func move(_ direction: Int) {
        let count = filtered.count
        if count > 0 { index = (index + direction + count) % count }
    }
}
