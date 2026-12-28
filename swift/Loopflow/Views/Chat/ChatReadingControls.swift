import LoopflowDesign
import SwiftUI

struct ChatFindBar: View {
    let model: SessionChatModel
    let label: String

    @Environment(\.isEnabled) private var enabled
    @Environment(\.hardwareKeyboardConnected) private var hardwareKeyboardConnected
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.layoutDirection) private var layoutDirection
    @FocusState private var focused: Bool
    @Environment(\.palette) private var palette
    @AppStorage(ChatFindCorner.defaultsKey) private var corner = ChatFindCorner.topTrailing
    @GestureState private var drag: CGSize? = nil
    @State private var viewport: CGSize = .zero
    @State private var pillSize: CGSize = .zero

    private let inset = Spacing.sm
    private var rightToLeft: Bool { layoutDirection == .rightToLeft }
    private var center: CGPoint { corner.center(in: viewport, pill: pillSize, inset: inset, rightToLeft: rightToLeft) }

    private var query: Binding<String> {
        Binding(get: { model.find?.query ?? "" }, set: {
            #if os(macOS)
            model.editFind($0, using: .shared)
            #else
            model.queryFind($0)
            #endif
        })
    }

    private func draggedCenter(_ translation: CGSize) -> CGPoint {
        let topLeft = ChatFindCorner.topLeading.center(in: viewport, pill: pillSize, inset: inset, rightToLeft: false)
        return CGPoint(x: min(max(center.x + translation.width, topLeft.x), viewport.width - topLeft.x),
                       y: min(max(center.y + translation.height, topLeft.y), viewport.height - topLeft.y))
    }

    var body: some View {
        let moved = draggedCenter(drag ?? .zero)
        HStack(spacing: Spacing.sm) {
            Image(systemName: "line.3.horizontal")
                .foregroundStyle(palette.textSecondary)
                .frame(width: HitTarget.control, height: HitTarget.control)
                .contentShape(Rectangle())
                .accessibilityLabel("Move Find")
                .accessibilityAction(named: Text("Move Find to opposite corner")) {
                    withAnimation(DesignAnimation.standard(reduceMotion)) {
                        corner = ChatFindCorner.nearest(
                            to: CGPoint(x: viewport.width - center.x, y: viewport.height - center.y),
                            in: viewport, rightToLeft: rightToLeft)
                    }
                }
                .gesture(DragGesture(minimumDistance: Spacing.xs, coordinateSpace: .global)
                    .updating($drag) { value, drag, _ in drag = value.translation }
                    .onEnded { value in
                        withAnimation(DesignAnimation.standard(reduceMotion)) {
                            corner = ChatFindCorner.nearest(to: draggedCenter(value.translation),
                                                            in: viewport, rightToLeft: rightToLeft)
                        }
                    })
            TextField("Find in transcript", text: query)
            .textSelectionTint()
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
                .lineLimit(1)
            Button { model.stepFind(-1) } label: {
                Image(systemName: "chevron.up")
            }
            .accessibilityLabel("Previous match")
            .ghostHint("Previous match", shortcut: "⇧↩")
            Button { model.stepFind(1) } label: {
                Image(systemName: "chevron.down")
            }
            .accessibilityLabel("Next match")
            .ghostHint("Next match", shortcut: "↩")
            Button(action: model.closeFind) {
                Image(systemName: "xmark")
            }
            .accessibilityLabel("Close Find")
            .ghostHint("Close Find", shortcut: "Esc")
        }
        .buttonStyle(.plain)
        .font(Typography.text)
        .padding(.horizontal, Spacing.md)
        .padding(.vertical, Spacing.xs)
        .frame(maxWidth: 320)
        .background(palette.surface, in: RoundedRectangle(cornerRadius: CornerRadius.floating))
        .overlay { RoundedRectangle(cornerRadius: CornerRadius.floating).strokeBorder(palette.borderStrong, lineWidth: Mark.hairline) }
        .onGeometryChange(for: CGSize.self, of: \.size) { pillSize = $0 }
        .offset(x: moved.x - center.x, y: moved.y - center.y)
        .padding(inset)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: corner.alignment)
        .onGeometryChange(for: CGSize.self, of: \.size) { viewport = $0 }
        .animation(drag == nil ? DesignAnimation.standard(reduceMotion) : nil, value: drag != nil)
        .task(id: model.findFocus) { if enabled { focused = true } }
        .releaseChatReadingFocus($focused, whenDisabled: !enabled)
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
                .textSelectionTint()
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
        .releaseChatReadingFocus($focused, whenDisabled: !enabled)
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
