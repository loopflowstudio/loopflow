import SwiftUI

public struct TreeRow<MarkView: View, Facts: View, Actions: View>: View {
    let title: String
    let titleHelp: String
    let subtitle: String?
    let depth: Int
    let expanded: Bool?
    let selected: Bool
    let emphasized: Bool
    let containsSelection: Bool
    let keyboardCursor: Bool
    let select: () -> Void
    let disclose: () -> Void
    let mark: MarkView
    let facts: Facts
    let actions: (HoverFlag) -> Actions
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @State private var hover = HoverFlag()

    public init(_ title: String, titleHelp: String? = nil, subtitle: String? = nil, depth: Int, expanded: Bool?,
                selected: Bool, emphasized: Bool = false, containsSelection: Bool = false,
                keyboardCursor: Bool = false, select: @escaping () -> Void, disclose: @escaping () -> Void,
                @ViewBuilder mark: () -> MarkView, @ViewBuilder facts: () -> Facts,
                @ViewBuilder actions: @escaping (HoverFlag) -> Actions) {
        self.title = title
        self.titleHelp = titleHelp ?? title
        self.subtitle = subtitle
        self.depth = depth
        self.expanded = expanded
        self.selected = selected
        self.emphasized = emphasized
        self.containsSelection = containsSelection
        self.keyboardCursor = keyboardCursor
        self.select = select
        self.disclose = disclose
        self.mark = mark()
        self.facts = facts()
        self.actions = actions
    }

    public var body: some View {
        let inset = Spacing.xs + CGFloat(min(depth, 5)) * Spacing.md
        let shape = RoundedRectangle(cornerRadius: CornerRadius.row)
        HStack(spacing: Spacing.xs) {
            disclosure
            mark.frame(width: Spacing.sm)
            Button(action: select) {
                HStack(spacing: Spacing.xs) {
                    VStack(alignment: .leading, spacing: Spacing.xxs) {
                        Text(verbatim: title)
                            .font(Typography.text)
                            .foregroundStyle(expanded != nil && !selected ? palette.textSecondary : palette.text)
                        if let subtitle {
                            Text(verbatim: subtitle).font(Typography.meta).foregroundStyle(palette.textSecondary)
                        }
                    }
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    facts
                }
                .padding(.vertical, subtitle == nil ? 0 : Spacing.xs)
                .frame(minHeight: density.rowHeight)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityAddTraits(selected ? .isSelected : [])
            .help(titleHelp)
            actions(hover)
        }
        .padding(.leading, inset)
        .padding(.trailing, Spacing.xs)
        .background {
            if selected || emphasized || containsSelection { palette.selectionFill }
            else { HoverRevealed(flag: hover) { palette.hoverFill } }
        }
        .clipShape(shape)
        .contentShape(shape)
        .hoverSource(hover)
        .keyboardFocusRing(keyboardCursor, cornerRadius: CornerRadius.row)
    }

    @ViewBuilder private var disclosure: some View {
        if let expanded {
            Button(action: disclose) {
                Image(systemName: expanded ? "chevron.down" : "chevron.right")
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
                    .frame(width: Spacing.lg, height: HitTarget.minimum)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("\(expanded ? "Collapse" : "Expand") \(title)")
            .accessibilityHint(containsSelection ? "Contains the current Work" : "")
        } else {
            Color.clear.frame(width: Spacing.lg, height: 0)
        }
    }
}
