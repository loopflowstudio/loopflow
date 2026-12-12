import SwiftUI

/// Two register ticks at the ends of a Desk seam, centered across it.
struct DeskSeamTicks: View {
    let vertical: Bool
    @Environment(\.palette) private var palette

    var body: some View {
        let stack = vertical ? AnyLayout(VStackLayout(spacing: 0)) : AnyLayout(HStackLayout(spacing: 0))
        stack {
            tick
            Spacer(minLength: 0)
            tick
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }

    private var tick: some View {
        Rectangle()
            .fill(palette.registerTick)
            .frame(width: vertical ? Mark.tick.width : Mark.tick.height,
                   height: vertical ? Mark.tick.height : Mark.tick.width)
            .padding(vertical ? .vertical : .horizontal, Spacing.xxs)
    }
}
