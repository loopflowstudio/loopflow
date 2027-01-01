import SwiftUI

public extension View {
    func metadataStyle(_ palette: LoopflowPalette) -> some View {
        font(Typography.meta).foregroundStyle(palette.textSecondary)
    }
}

/// Wrapping metadata for receipts where every fact must stay visible.
public struct MetaText: View {
    private let text: String
    private let tone: WorkTone?
    @Environment(\.palette) private var palette

    public init(_ facts: String?..., tone: WorkTone? = nil) {
        self.text = facts.compactMap { $0 }.joined(separator: " · ")
        self.tone = tone
    }

    public var body: some View {
        Text(verbatim: text)
            .font(Typography.meta)
            .foregroundStyle(tone?.ink(in: palette) ?? palette.textSecondary)
    }
}

public struct MetaLine: View {
    /// A single string for native table cells and help text.
    public nonisolated static func plainText(_ facts: [String?]) -> String {
        facts.lazy.compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
    }

    public struct Fact {
        let text: String
        let mono: Bool
        let tone: WorkTone?
        let priority: Int

        public init(_ text: String, mono: Bool = false, tone: WorkTone? = nil, priority: Int = 0) {
            self.text = text
            self.mono = mono
            self.tone = tone
            self.priority = priority
        }
    }

    private let facts: [Fact]
    private let layout: FactsLayout
    @Environment(\.palette) private var palette

    public init(_ facts: [Fact], truncatesLastFact: Bool = true) {
        let facts = facts.filter { !$0.text.isEmpty }
        self.facts = facts
        let order = facts.indices.sorted { facts[$0].priority > facts[$1].priority }
        self.layout = FactsLayout(priorityOrder: order, truncatesLastFact: truncatesLastFact)
    }

    public var body: some View {
        layout {
            ForEach(facts.indices, id: \.self) { index in
                let fact = facts[index]
                Text(verbatim: fact.text)
                    .font(fact.mono ? Typography.metaMono : Typography.meta)
                    .foregroundStyle(fact.tone?.ink(in: palette) ?? palette.textSecondary)
                    .lineLimit(1)
                    .frameAnchor(.warningMark, enabled: fact.tone == .warning)
                    .frameAnchor(.failureMark, enabled: fact.tone == .failure)
                Text("·")
                    .font(Typography.meta)
                    .foregroundStyle(palette.textTertiary)
                    .padding(.horizontal, Spacing.xs)
                    .fixedSize()
            }
        }
        .clipped()
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(facts.map(\.text).joined(separator: ", "))
    }

    private struct FactsLayout: Layout {
        let priorityOrder: [Int]
        let truncatesLastFact: Bool

        func makeCache(subviews: Subviews) -> [CGSize] {
            subviews.map { $0.sizeThatFits(.unspecified) }
        }

        func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout [CGSize]) -> CGSize {
            let parts = visible(in: proposal.width ?? .infinity, sizes: cache)
            let height = parts.indices.map { cache[$0].height }.max() ?? 0
            return CGSize(width: parts.width, height: height)
        }

        func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout [CGSize]) {
            let parts = visible(in: bounds.width, sizes: cache)
            var x = bounds.minX
            for index in parts.indices {
                let width = min(cache[index].width, max(0, bounds.maxX - x))
                subviews[index].place(at: CGPoint(x: x, y: bounds.midY), anchor: .leading,
                                      proposal: ProposedViewSize(width: width, height: nil))
                x += width
            }
            // Layout subviews kept out of the reading order sit outside this clipped line.
            let hidden = CGPoint(x: bounds.maxX, y: bounds.maxY)
            let placed = Set(parts.indices)
            for index in subviews.indices where !placed.contains(index) {
                subviews[index].place(at: hidden, anchor: .topLeading, proposal: .zero)
            }
        }

        private func visible(in limit: CGFloat, sizes: [CGSize]) -> (indices: [Int], width: CGFloat) {
            var facts: Set<Int> = []
            var width: CGFloat = 0
            let separator = sizes.last?.width ?? 0
            for fact in priorityOrder {
                let next = width + sizes[2 * fact].width + (facts.isEmpty ? 0 : separator)
                if next > limit && (!truncatesLastFact || !facts.isEmpty) { break }
                facts.insert(fact)
                width = min(next, limit)
                if next > limit { break }
            }
            var indices: [Int] = []
            for fact in priorityOrder.indices where facts.contains(fact) {
                if !indices.isEmpty { indices.append(2 * fact - 1) }
                indices.append(2 * fact)
            }
            return (indices, width)
        }
    }
}
