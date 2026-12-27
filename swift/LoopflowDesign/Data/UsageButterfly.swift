import SwiftUI

/// Two quantities share a baseline. One scale applies across the entire series.
public struct UsageButterfly: View {
    public enum Size: CGFloat {
        case full = 176
        case card = 40
        case spark = 16
    }

    public struct Bar: Equatable, Sendable {
        public let above: Double
        public let below: Double

        public init(above: Double, below: Double) {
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

    public let magnification: Double
    let peak: Double
    private let bars: [Bar?]
    private let ticks: [Tick]
    private let size: Size
    private let label: String
    private let onHover: ((Int?) -> Void)?
    @Environment(\.palette) private var palette
    @State private var hovered: Int?

    public init(bars: [Bar?], ticks: [Tick] = [], size: Size = .full,
                label: String, onHover: ((Int?) -> Void)? = nil) {
        self.bars = bars
        self.ticks = size == .spark ? [] : ticks
        self.size = size
        self.label = label
        self.onHover = size == .spark ? nil : onHover

        // Reserve 64% of the plot for the peak total and 34% for the lower wing.
        var total = 0.0
        var lower = 0.0
        for case let bar? in bars {
            total = max(total, bar.above + bar.below)
            lower = max(lower, bar.below)
        }
        peak = total
        magnification = lower > 0 && total > 0
            ? [10.0, 5, 2, 1].first { lower / total * $0 * 64 <= 34 } ?? 0.5
            : 1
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
            .frame(height: size.rawValue)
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
        let scale = peak > 0 ? (size.height - Mark.hairline) * 0.64 / peak : 0
        let step = size.width / CGFloat(max(1, bars.count))
        let gap = min(step * 0.2, self.size == .full ? Spacing.xs : Spacing.xxs)
        for (index, bar) in bars.enumerated() {
            let x = CGFloat(index) * step
            if index == hovered {
                context.fill(Path(CGRect(x: x, y: 0, width: step, height: size.height)), with: .color(palette.text.opacity(0.14)))
            }
            guard let bar else { continue }
            if bar.above > 0 {
                let height = max(Mark.hairline, bar.above * scale)
                context.fill(Path(CGRect(x: x + gap / 2, y: baseline - height, width: step - gap, height: height)),
                             with: .color(palette.textSecondary))
            }
            if bar.below > 0 {
                let height = min(size.height - baseline - Mark.hairline, max(Mark.hairline, bar.below * scale * magnification))
                context.fill(Path(CGRect(x: x + gap / 2, y: baseline + Mark.hairline, width: step - gap, height: height)),
                             with: .color(palette.text))
            }
        }
        context.fill(Path(CGRect(x: 0, y: baseline, width: size.width, height: Mark.hairline)),
                     with: .color(palette.borderStrong))
    }
}

public struct UsageBrush: View {
    private let bars: [UsageButterfly.Bar?]
    private let shaded: ClosedRange<Double>
    private let label: String
    @Environment(\.palette) private var palette

    public init(bars: [UsageButterfly.Bar?], shaded: ClosedRange<Double>, label: String) {
        self.bars = bars
        self.shaded = shaded
        self.label = label
    }

    public var body: some View {
        UsageButterfly(bars: bars, size: .card, label: label)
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
