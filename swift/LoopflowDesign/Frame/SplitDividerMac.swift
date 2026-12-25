#if os(macOS)
import AppKit
import SwiftUI

public struct SplitDivider: View {
    let axis: Axis
    let ratio: Double
    let sizing: SplitSizing
    let update: (Double) -> Void
    @State private var dragStart: Double?
    @State private var hovering = false
    @State private var snap: Double?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    public init(axis: Axis = .horizontal, ratio: Double, sizing: SplitSizing, update: @escaping (Double) -> Void) {
        self.axis = axis
        self.ratio = ratio
        self.sizing = sizing
        self.update = update
    }

    public var body: some View {
        Color.clear
            .frame(width: axis == .horizontal ? sizing.divider : nil, height: axis == .vertical ? sizing.divider : nil)
            .contentShape(Rectangle())
            .onHover { inside in
                guard hovering != inside else { return }
                hovering = inside
                if inside { (axis == .horizontal ? NSCursor.resizeLeftRight : NSCursor.resizeUpDown).push() }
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
                        let delta = axis == .horizontal ? value.translation.width : value.translation.height
                        guard sizing.extent > 0 else { return }
                        let bounded = sizing.constrain(start + Double(delta / sizing.extent))
                        let nextSnap = sizing.snapTarget(for: bounded)
                        if nextSnap != snap, nextSnap != nil { MacHaptics.seamSnap.play(reduceMotion: reduceMotion) }
                        snap = nextSnap
                        update(nextSnap ?? bounded)
                    }
                    .onEnded { _ in dragStart = nil }
            )
            .accessibilityLabel(axis == .horizontal ? "Resize panes horizontally" : "Resize panes vertically")
            .accessibilityValue("\(Int(ratio * 100)) percent")
            .accessibilityAdjustableAction { direction in
                update(sizing.constrain(ratio + (direction == .increment ? 0.02 : -0.02)))
            }
    }
}
#endif
