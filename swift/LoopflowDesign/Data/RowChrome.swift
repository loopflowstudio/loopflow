import SwiftUI

/// The primary button and the independent controls on either side share one hover and focus target.
/// Taps anywhere in the fill outside controls select the row, including gaps and status marks.
/// The row owns the 4 pt corner gutters. Labels add only the insets needed to align columns.
/// Put accessibility labels, values, hints and help for the primary button on its label.
/// Modifiers on the whole row also reach the leading and trailing controls.
public struct RowChrome<Leading: View, Label: View, Actions: View>: View {
    let raised: Bool
    let selected: Bool
    let highlighted: Bool
    let keyboardCursor: Bool
    let select: () -> Void
    let leading: Leading
    let label: Label
    let actions: (HoverFlag) -> Actions
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @State private var hover = HoverFlag()

    public init(raised: Bool = false, selected: Bool = false, highlighted: Bool = false, keyboardCursor: Bool = false,
                select: @escaping () -> Void, @ViewBuilder leading: () -> Leading = { EmptyView() },
                @ViewBuilder label: () -> Label,
                @ViewBuilder actions: @escaping (HoverFlag) -> Actions = { _ in EmptyView() }) {
        self.raised = raised
        self.selected = selected
        self.highlighted = highlighted
        self.keyboardCursor = keyboardCursor
        self.select = select
        self.leading = leading()
        self.label = label()
        self.actions = actions
    }

    public var body: some View {
        let radius = raised ? CornerRadius.container : CornerRadius.row
        let shape = RoundedRectangle(cornerRadius: radius)
        HStack(spacing: Spacing.xs) {
            leading
            Button(action: select) {
                label
                    .frame(maxWidth: .infinity, minHeight: density.rowHeight, alignment: .leading)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityAddTraits(selected ? .isSelected : [])
            actions(hover)
        }
        .padding(.horizontal, Spacing.xs)
        .background {
            if selected || highlighted { palette.selectionFill }
            else { HoverRevealed(flag: hover) { palette.hoverFill } }
        }
        .background(raised ? palette.stageUnfocused : .clear)
        .clipShape(shape)
        .contentShape(shape)
        .onTapGesture(perform: select)
        .hoverSource(hover)
        .keyboardFocusRing(keyboardCursor, cornerRadius: radius)
    }
}
