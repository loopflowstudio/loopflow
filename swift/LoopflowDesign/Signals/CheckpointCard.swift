import SwiftUI

public struct CheckpointCard: View {
    private let title: String
    private let question: String
    private let detail: String

    private enum Mode {
        case pointer(open: () -> Void)
        case interactive(Answer)
    }

    public struct Answer {
        public let options: [String]
        public let receipt: String?
        public let allowsAnswer: Bool
        public let shortcuts: Bool
        public let focusRequest: Int?
        public let select: (Int) -> Void
        public let steer: () -> Void
        public let action: (title: String, enabled: Bool, run: () -> Void)?

        public init(options: [String], receipt: String? = nil, allowsAnswer: Bool = true,
                    shortcuts: Bool = false, focusRequest: Int? = nil,
                    select: @escaping (Int) -> Void, steer: @escaping () -> Void,
                    action: (title: String, enabled: Bool, run: () -> Void)? = nil) {
            self.options = options
            self.receipt = receipt
            self.allowsAnswer = allowsAnswer
            self.shortcuts = shortcuts
            self.focusRequest = focusRequest
            self.select = select
            self.steer = steer
            self.action = action
        }
    }

    private let mode: Mode
    @FocusState private var focused: Bool
    @Environment(\.palette) private var palette

    public init(title: String, question: String, detail: String, open: @escaping () -> Void) {
        self.title = title
        self.question = question
        self.detail = detail
        mode = .pointer(open: open)
    }

    public init(question: String, detail: String, answer: Answer) {
        title = ""
        self.question = question
        self.detail = detail
        mode = .interactive(answer)
    }

    public var body: some View {
        switch mode {
        case .pointer(let open): pointer(open: open)
        case .interactive(let answer): interactive(answer)
        }
    }

    private func pointer(open: @escaping () -> Void) -> some View {
        Button(action: open) {
            HStack(spacing: Spacing.sm) {
                StatusDot(.filled(.warning)).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: Spacing.xxs) {
                    if !title.isEmpty { Text(verbatim: title).font(Typography.textStrong) }
                    Text(verbatim: question).font(Typography.text)
                    if !title.isEmpty { Text(verbatim: detail).font(Typography.meta).foregroundStyle(palette.textSecondary) }
                }
                #if os(iOS)
                .lineLimit(nil)
                #else
                .lineLimit(1)
                #endif
                Spacer(minLength: Spacing.xs)
                Image(systemName: "arrow.up.right").accessibilityHidden(true)
            }
        }
        .buttonStyle(LoopflowButtonStyle(.quiet))
        .help([title, question, detail].filter { !$0.isEmpty }.joined(separator: " · "))
    }

    private func interactive(_ answer: Answer) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
                Text(verbatim: question).font(Typography.textStrong)
                Spacer(minLength: 0)
                Button("Steer instead", action: answer.steer).buttonStyle(LoopflowButtonStyle(.quiet))
            }
            if !detail.isEmpty {
                Text(verbatim: detail).font(Typography.meta).foregroundStyle(palette.textSecondary)
            }
            #if os(macOS)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: Spacing.xs) { options(answer) }.fixedSize(horizontal: true, vertical: false)
                VStack(alignment: .leading, spacing: Spacing.xs) { options(answer) }
            }
            #else
            VStack(alignment: .leading, spacing: Spacing.xs) { options(answer) }
            #endif
            if let receipt = answer.receipt {
                HStack(spacing: Spacing.sm) {
                    Text(verbatim: receipt).font(Typography.meta).foregroundStyle(palette.textSecondary)
                    if let action = answer.action {
                        Button(action.title, action: action.run)
                            .buttonStyle(LoopflowButtonStyle(.quiet))
                            .disabled(!action.enabled)
                    }
                }
            }
        }
        .padding(.horizontal, Spacing.paneInset)
        .padding(.vertical, Spacing.sm)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.stage)
        .overlay(alignment: .top) {
            Rectangle().fill(palette.border).frame(height: Mark.hairline)
        }
        #if os(macOS)
        .background {
            Color.clear
                .focusable()
                .focusEffectDisabled()
                .focused($focused)
        }
        .onChange(of: answer.focusRequest, initial: true) { _, request in
            if request != nil { focused = true }
        }
        .onKeyPress { press in
            guard answer.allowsAnswer, press.modifiers.isEmpty, let number = Int(press.characters),
                  (1...9).contains(number), answer.options.indices.contains(number - 1) else { return .ignored }
            answer.select(number - 1)
            return .handled
        }
        #endif
        .accessibilityIdentifier("chat-checkpoint")
    }

    private func options(_ answer: Answer) -> some View {
        ForEach(answer.options.indices, id: \.self) { index in
            #if os(macOS)
            if index < 9 {
                KeycapButton(String(index + 1), answer.options[index]) { answer.select(index) }
                    .disabled(!answer.allowsAnswer)
            } else {
                option(at: index, in: answer)
            }
            #else
            let button = CheckpointOptionButton(answer.options[index]) { answer.select(index) }
                .disabled(!answer.allowsAnswer)
            if answer.shortcuts, index < 9, let digit = String(index + 1).first {
                button.keyboardShortcut(KeyEquivalent(digit), modifiers: [])
            } else {
                button
            }
            #endif
        }
    }

    private func option(at index: Int, in answer: Answer) -> some View {
        Button(answer.options[index]) { answer.select(index) }
            .buttonStyle(LoopflowButtonStyle(.neutral))
            .disabled(!answer.allowsAnswer)
    }
}

public struct CheckpointOptionButton: View {
    private let label: String
    private let select: () -> Void

    public init(_ label: String, select: @escaping () -> Void) {
        self.label = label
        self.select = select
    }

    public var body: some View {
        Button(action: select) {
            Text(verbatim: label)
                .lineLimit(nil)
                .multilineTextAlignment(.leading)
                .frame(maxWidth: .infinity, minHeight: HitTarget.touch, alignment: .leading)
        }
        .buttonStyle(LoopflowButtonStyle(.neutral))
    }
}
