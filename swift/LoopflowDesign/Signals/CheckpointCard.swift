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
            CheckpointOptionsAndReceiptLayout(optionSpacing: Spacing.xs, receiptSpacing: Spacing.sm) {
                options(answer)
                if let receipt = answer.receipt {
                    receiptRow(receipt, action: answer.action)
                        .layoutValue(key: CheckpointReceiptRoleKey.self, value: true)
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
private struct CheckpointReceiptRoleKey: LayoutValueKey {
    static let defaultValue = false
}

private struct CheckpointOptionsAndReceiptLayout: Layout {
    let optionSpacing: CGFloat
    let receiptSpacing: CGFloat

    struct Cache {
        var optionCount: Int
        var hasReceipt: Bool
        var optionSizes: [CGSize]
        var optionsWidth: CGFloat
        var optionsHeight: CGFloat
        var receiptNaturalSize: CGSize?
    }

    func makeCache(subviews: Subviews) -> Cache {
        let hasReceipt = subviews.last?[CheckpointReceiptRoleKey.self] == true
        let optionCount = hasReceipt ? subviews.count - 1 : subviews.count
        var optionSizes: [CGSize] = []
        optionSizes.reserveCapacity(optionCount)
        var optionsWidth: CGFloat = 0
        var optionsHeight: CGFloat = 0
        for index in 0..<optionCount {
            let size = subviews[index].sizeThatFits(.unspecified)
            optionSizes.append(size)
            optionsWidth += size.width
            optionsHeight = max(optionsHeight, size.height)
        }
        if optionCount > 1 {
            optionsWidth += optionSpacing * CGFloat(optionCount - 1)
        }
        let receiptNaturalSize = hasReceipt ? subviews[optionCount].sizeThatFits(.unspecified) : nil
        return Cache(
            optionCount: optionCount,
            hasReceipt: hasReceipt,
            optionSizes: optionSizes,
            optionsWidth: optionsWidth,
            optionsHeight: optionsHeight,
            receiptNaturalSize: receiptNaturalSize
        )
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout Cache) -> CGSize {
        guard !subviews.isEmpty else { return .zero }
        let availableWidth = proposal.width ?? .infinity
        let wrappedProposal = ProposedViewSize(width: proposal.width, height: nil)

        if cache.optionCount == 0 {
            guard cache.hasReceipt else { return .zero }
            return subviews[0].sizeThatFits(wrappedProposal)
        }

        if cache.optionsWidth <= availableWidth {
            guard cache.hasReceipt, let receiptNatural = cache.receiptNaturalSize else {
                return CGSize(width: cache.optionsWidth, height: cache.optionsHeight)
            }
            let inlineWidth = cache.optionsWidth + receiptSpacing + receiptNatural.width
            if inlineWidth <= availableWidth {
                return CGSize(width: inlineWidth, height: max(cache.optionsHeight, receiptNatural.height))
            }
            let receiptWrapped = subviews[cache.optionCount].sizeThatFits(wrappedProposal)
            return CGSize(
                width: max(cache.optionsWidth, receiptWrapped.width),
                height: cache.optionsHeight + optionSpacing + receiptWrapped.height
            )
        }

        var width: CGFloat = 0
        var height: CGFloat = 0
        for index in 0..<subviews.count {
            let size = subviews[index].sizeThatFits(wrappedProposal)
            width = max(width, size.width)
            if index > 0 { height += optionSpacing }
            height += size.height
        }
        return CGSize(width: width, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout Cache) {
        guard !subviews.isEmpty else { return }
        let availableWidth = bounds.width + 1e-4
        let wrappedProposal = ProposedViewSize(width: bounds.width, height: nil)

        if cache.optionCount == 0 {
            if cache.hasReceipt {
                let size = subviews[0].sizeThatFits(wrappedProposal)
                subviews[0].place(
                    at: CGPoint(x: bounds.minX, y: bounds.minY),
                    anchor: .topLeading,
                    proposal: ProposedViewSize(width: bounds.width, height: size.height)
                )
            }
            return
        }

        if cache.optionsWidth <= availableWidth {
            if cache.hasReceipt, let receiptNatural = cache.receiptNaturalSize,
               cache.optionsWidth + receiptSpacing + receiptNatural.width <= availableWidth {
                let rowHeight = max(cache.optionsHeight, receiptNatural.height)
                let midY = bounds.minY + rowHeight / 2
                var x = bounds.minX
                for index in 0..<cache.optionCount {
                    let size = cache.optionSizes[index]
                    subviews[index].place(
                        at: CGPoint(x: x, y: midY),
                        anchor: .leading,
                        proposal: ProposedViewSize(size)
                    )
                    x += size.width + optionSpacing
                }
                let receiptX = bounds.minX + cache.optionsWidth + receiptSpacing
                subviews[cache.optionCount].place(
                    at: CGPoint(x: receiptX, y: midY),
                    anchor: .leading,
                    proposal: ProposedViewSize(receiptNatural)
                )
                return
            }

            let midY = bounds.minY + cache.optionsHeight / 2
            var x = bounds.minX
            for index in 0..<cache.optionCount {
                let size = cache.optionSizes[index]
                subviews[index].place(
                    at: CGPoint(x: x, y: midY),
                    anchor: .leading,
                    proposal: ProposedViewSize(size)
                )
                x += size.width + optionSpacing
            }
            if cache.hasReceipt {
                let receiptSize = subviews[cache.optionCount].sizeThatFits(wrappedProposal)
                subviews[cache.optionCount].place(
                    at: CGPoint(x: bounds.minX, y: bounds.minY + cache.optionsHeight + optionSpacing),
                    anchor: .topLeading,
                    proposal: ProposedViewSize(width: bounds.width, height: receiptSize.height)
                )
            }
            return
        }

        var y = bounds.minY
        for index in 0..<subviews.count {
            let size = subviews[index].sizeThatFits(wrappedProposal)
            subviews[index].place(
                at: CGPoint(x: bounds.minX, y: y),
                anchor: .topLeading,
                proposal: ProposedViewSize(width: bounds.width, height: size.height)
            )
            y += size.height + optionSpacing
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
