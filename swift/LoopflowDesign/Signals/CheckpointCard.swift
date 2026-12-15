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
            CheckpointOptionsAndReceiptLayout(hasReceipt: answer.receipt != nil) {
                options(answer)
                if let receipt = answer.receipt {
                    receiptRow(receipt, action: answer.action)
                }
            }
            #else
            VStack(alignment: .leading, spacing: Spacing.xs) { options(answer) }
            if let receipt = answer.receipt {
                receiptRow(receipt, action: answer.action)
            }
            #endif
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

    private func receiptRow(_ receipt: String, action: (title: String, enabled: Bool, run: () -> Void)?) -> some View {
        HStack(spacing: Spacing.sm) {
            Text(verbatim: receipt).font(Typography.meta).foregroundStyle(palette.textSecondary)
            if let action {
                Button(action.title, action: action.run)
                    .buttonStyle(LoopflowButtonStyle(.quiet))
                    .disabled(!action.enabled)
            }
        }
    }

    private func option(at index: Int, in answer: Answer) -> some View {
        Button(answer.options[index]) { answer.select(index) }
            .buttonStyle(LoopflowButtonStyle(.neutral))
            .disabled(!answer.allowsAnswer)
    }
}

#if os(macOS)
private struct CheckpointOptionsAndReceiptLayout: Layout {
    let hasReceipt: Bool

    struct Cache {
        var optionSizes: [CGSize]
        var optionsWidth: CGFloat
        var optionsHeight: CGFloat
        var receiptNaturalSize: CGSize?
    }

    func makeCache(subviews: Subviews) -> Cache {
        let receiptPresent = hasReceipt && !subviews.isEmpty
        let optionCount = receiptPresent ? subviews.count - 1 : subviews.count
        let optionSizes = (0..<optionCount).map { subviews[$0].sizeThatFits(.unspecified) }
        let optionsWidth = optionSizes.reduce(0) { $0 + $1.width }
            + Spacing.xs * CGFloat(max(optionCount - 1, 0))
        let optionsHeight = optionSizes.reduce(0) { max($0, $1.height) }
        return Cache(
            optionSizes: optionSizes,
            optionsWidth: optionsWidth,
            optionsHeight: optionsHeight,
            receiptNaturalSize: receiptPresent ? subviews[optionCount].sizeThatFits(.unspecified) : nil
        )
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout Cache) -> CGSize {
        guard !subviews.isEmpty else { return .zero }
        let availableWidth = proposal.width ?? .infinity
        let wrappedProposal = ProposedViewSize(width: proposal.width, height: nil)

        if !cache.optionSizes.isEmpty, cache.optionsWidth <= availableWidth {
            guard let receiptNatural = cache.receiptNaturalSize else {
                return CGSize(width: cache.optionsWidth, height: cache.optionsHeight)
            }
            let inlineWidth = cache.optionsWidth + Spacing.sm + receiptNatural.width
            if inlineWidth <= availableWidth {
                return CGSize(width: inlineWidth, height: max(cache.optionsHeight, receiptNatural.height))
            }
            let receiptWrapped = subviews[cache.optionSizes.count].sizeThatFits(wrappedProposal)
            return CGSize(
                width: max(cache.optionsWidth, receiptWrapped.width),
                height: cache.optionsHeight + Spacing.xs + receiptWrapped.height
            )
        }

        var width: CGFloat = 0
        var height: CGFloat = 0
        for index in subviews.indices {
            let size = subviews[index].sizeThatFits(wrappedProposal)
            width = max(width, size.width)
            if index > 0 { height += Spacing.xs }
            height += size.height
        }
        return CGSize(width: width, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout Cache) {
        guard !subviews.isEmpty else { return }
        // Absorb floating-point rounding between sizeThatFits and placeSubviews so inline rows do not wrap.
        let availableWidth = bounds.width + 1e-4
        let wrappedProposal = ProposedViewSize(width: bounds.width, height: nil)

        if !cache.optionSizes.isEmpty, cache.optionsWidth <= availableWidth {
            let inlineReceipt = cache.receiptNaturalSize.flatMap {
                cache.optionsWidth + Spacing.sm + $0.width <= availableWidth ? $0 : nil
            }
            let rowHeight = max(cache.optionsHeight, inlineReceipt?.height ?? 0)
            let midY = bounds.minY + rowHeight / 2
            var x = bounds.minX
            for (index, size) in cache.optionSizes.enumerated() {
                subviews[index].place(at: CGPoint(x: x, y: midY), anchor: .leading, proposal: ProposedViewSize(size))
                x += size.width + Spacing.xs
            }
            if let inlineReceipt {
                subviews[cache.optionSizes.count].place(
                    at: CGPoint(x: bounds.minX + cache.optionsWidth + Spacing.sm, y: midY),
                    anchor: .leading,
                    proposal: ProposedViewSize(inlineReceipt)
                )
            } else if cache.receiptNaturalSize != nil {
                let receiptView = subviews[cache.optionSizes.count]
                let size = receiptView.sizeThatFits(wrappedProposal)
                receiptView.place(
                    at: CGPoint(x: bounds.minX, y: bounds.minY + cache.optionsHeight + Spacing.xs),
                    anchor: .topLeading,
                    proposal: ProposedViewSize(width: bounds.width, height: size.height)
                )
            }
            return
        }

        var y = bounds.minY
        for index in subviews.indices {
            let size = subviews[index].sizeThatFits(wrappedProposal)
            subviews[index].place(
                at: CGPoint(x: bounds.minX, y: y),
                anchor: .topLeading,
                proposal: ProposedViewSize(width: bounds.width, height: size.height)
            )
            y += size.height + Spacing.xs
        }
    }
}
#endif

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
