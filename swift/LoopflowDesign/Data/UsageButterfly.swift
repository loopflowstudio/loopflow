import SwiftUI

/// Two quantities share a baseline. One scale applies across the entire series.
public struct UsageButterfly: View {
    public struct Bar: Equatable, Sendable {
        public let above: Double?
        public let below: Double?

        public init(above: Double?, below: Double?) {
            self.above = above
            self.below = below
        }
    }

    public struct Tick: Sendable {
        let index: Int
        let label: String

        public init(_ index: Int, _ label: String) {
            self.index = index
            self.label = label
        }
    }

    private let bars: [Bar]
    private let ticks: [Tick]
    private let compact: Bool
    private let label: String
    private let onHover: ((Int?) -> Void)?
    @Environment(\.palette) private var palette
    @State private var hovered: Int?

    public init(bars: [Bar], ticks: [Tick] = [], compact: Bool = false,
                label: String, onHover: ((Int?) -> Void)? = nil) {
        self.bars = bars
        self.ticks = ticks
        self.compact = compact
        self.label = label
        self.onHover = onHover
    }

    private nonisolated static func peak(_ bars: [Bar]) -> Double {
        bars.reduce(0) { max($0, ($1.above ?? 0) + ($1.below ?? 0)) }
    }

    /// Reserve 64% of the plot for the peak total and 34% for the lower wing.
    public nonisolated static func magnification(bars: [Bar]) -> Double {
        let peak = peak(bars)
        guard peak > 0, let lower = bars.compactMap(\.below).max(), lower > 0 else { return 1 }
        return [10.0, 5, 2, 1].first { lower / peak * $0 * 64 <= 34 } ?? 0.5
    }

    public var body: some View {
        VStack(spacing: Spacing.xs) {
            GeometryReader { proxy in
                let plot = Canvas { context, size in
                    draw(in: &context, size: size)
                }
                if let onHover {
                    plot.contentShape(Rectangle())
                        .onContinuousHover { phase in
                            var index: Int?
                            if case .active(let point) = phase, proxy.size.width > 0, !bars.isEmpty {
                                index = min(bars.count - 1, max(0, Int(point.x / proxy.size.width * CGFloat(bars.count))))
                            }
                            if hovered != index {
                                hovered = index
                                onHover(index)
                            }
                        }
                } else {
                    plot
                }
            }
            .frame(height: compact ? 40 : 176)
            if !ticks.isEmpty {
                GeometryReader { proxy in
                    ForEach(ticks, id: \.index) { tick in
                        let step = proxy.size.width / CGFloat(max(1, bars.count))
                        let center = (CGFloat(tick.index) + 0.5) * step
                        let width = min(80, proxy.size.width)
                        Text(verbatim: tick.label)
                            .font(Typography.meta.monospacedDigit())
                            .foregroundStyle(palette.textSecondary)
                            .lineLimit(1)
                            .frame(width: width, alignment: center < width / 2 ? .leading :
                                    center > proxy.size.width - width / 2 ? .trailing : .center)
                            .offset(x: min(proxy.size.width - width, max(0, center - width / 2)))
                    }
                }
                .frame(height: Spacing.lg)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: label))
    }

    private func draw(in context: inout GraphicsContext, size: CGSize) {
        let baseline = (size.height * 0.66).rounded(.down)
        let peak = Self.peak(bars)
        let scale = peak > 0 ? (size.height - Mark.hairline) * 0.64 / peak : 0
        let factor = Self.magnification(bars: bars)
        let step = size.width / CGFloat(max(1, bars.count))
        let gap = min(step * 0.2, compact ? Spacing.xxs : Spacing.xs)
        for (index, bar) in bars.enumerated() {
            let x = CGFloat(index) * step
            if index == hovered {
                context.fill(Path(CGRect(x: x, y: 0, width: step, height: size.height)), with: .color(palette.text.opacity(0.14)))
            }
            if let above = bar.above, above > 0 {
                let height = max(Mark.hairline, above * scale)
                context.fill(Path(CGRect(x: x + gap / 2, y: baseline - height, width: step - gap, height: height)),
                             with: .color(palette.textSecondary))
            }
            if let below = bar.below, below > 0 {
                let height = min(size.height - baseline - Mark.hairline, max(Mark.hairline, below * scale * factor))
                context.fill(Path(CGRect(x: x + gap / 2, y: baseline + Mark.hairline, width: step - gap, height: height)),
                             with: .color(palette.text))
            }
        }
        context.fill(Path(CGRect(x: 0, y: baseline, width: size.width, height: Mark.hairline)),
                     with: .color(palette.borderStrong))
    }
}

public struct UsageBrush: View {
    private let bars: [UsageButterfly.Bar]
    private let shaded: ClosedRange<Double>
    private let label: String
    @Environment(\.palette) private var palette

    public init(bars: [UsageButterfly.Bar], shaded: ClosedRange<Double>, label: String) {
        self.bars = bars
        self.shaded = shaded
        self.label = label
    }

    public var body: some View {
        UsageButterfly(bars: bars, compact: true, label: label)
            .background {
                GeometryReader { proxy in
                    let start = max(0, shaded.lowerBound)
                    let end = min(1, shaded.upperBound)
                    palette.text.opacity(0.12)
                        .frame(width: proxy.size.width * max(0, end - start))
                        .offset(x: proxy.size.width * start)
                }
            }
    }
}
