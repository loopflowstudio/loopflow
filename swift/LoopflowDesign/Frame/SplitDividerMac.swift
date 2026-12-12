#if os(macOS)
import AppKit
import SwiftUI

public struct SplitDivider: View {
    let ratio: Double
    let sizing: SplitSizing
    let update: (Double) -> Void
    @State private var dragStart: Double?
    @State private var hovering = false
    @State private var snap: Double?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    public init(ratio: Double, sizing: SplitSizing, update: @escaping (Double) -> Void) {
        self.ratio = ratio
        self.sizing = sizing
        self.update = update
    }

    public var body: some View {
        Color.clear
            .frame(width: sizing.divider)
            .contentShape(Rectangle())
            .onHover { inside in
                guard hovering != inside else { return }
                hovering = inside
                if inside { NSCursor.resizeLeftRight.push() }
                else { NSCursor.pop() }
            }
            .onDisappear { if hovering { NSCursor.pop(); hovering = false } }
            .gesture(
                DragGesture(minimumDistance: 0, coordinateSpace: .global)
                    .onChanged { value in
                        let start = dragStart ?? ratio
                        if dragStart == nil {
                            dragStart = ratio
                            snap = sizing.snapTarget(for: ratio)
                        }
                        let delta = value.translation.width
                        guard sizing.extent > 0 else { return }
                        let bounded = sizing.constrain(start + Double(delta / sizing.extent))
                        let nextSnap = sizing.snapTarget(for: bounded)
                        if nextSnap != snap, nextSnap != nil { MacHaptics.seamSnap.play(reduceMotion: reduceMotion) }
                        snap = nextSnap
                        update(nextSnap ?? bounded)
                    }
                    .onEnded { _ in dragStart = nil }
            )
            .accessibilityLabel("Resize panes horizontally")
            .accessibilityValue("\(Int(ratio * 100)) percent")
            .accessibilityAdjustableAction { direction in
                update(sizing.constrain(ratio + (direction == .increment ? 0.02 : -0.02)))
            }
    }
}

/// Two side-by-side panes with a draggable divider. The ratio is the leading pane's share.
public struct RatioSplit<First: View, Second: View>: View {
    let ratio: Double
    let update: (Double) -> Void
    let first: First
    let second: Second

    public init(ratio: Double, update: @escaping (Double) -> Void,
                @ViewBuilder first: () -> First, @ViewBuilder second: () -> Second) {
        self.ratio = ratio
        self.update = update
        self.first = first()
        self.second = second()
    }

    public var body: some View {
        GeometryReader { geometry in
            let width = geometry.size.width
            let sizing = SplitSizing(extent: width)
            let shown = sizing.constrain(ratio)
            let leading = sizing.leadingWidth(at: shown)
            HStack(spacing: 0) {
                first.frame(width: leading).clipped()
                SplitDivider(ratio: shown, sizing: sizing, update: update)
                second.frame(width: max(0, width - leading - sizing.divider)).clipped()
            }
        }
    }
}
#endif
