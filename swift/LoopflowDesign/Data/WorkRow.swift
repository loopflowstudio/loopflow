import SwiftUI

public struct WorkRow<MarkView: View, Facts: View, Actions: View>: View {
    let title: String
    let titleHelp: String
    let depth: Int
    let parent: Bool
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

    public init(_ title: String, titleHelp: String? = nil, depth: Int, parent: Bool = false, expanded: Bool?,
                selected: Bool, emphasized: Bool = false, containsSelection: Bool = false,
                keyboardCursor: Bool = false, select: @escaping () -> Void, disclose: @escaping () -> Void,
                @ViewBuilder mark: () -> MarkView, @ViewBuilder facts: () -> Facts,
                @ViewBuilder actions: @escaping (HoverFlag) -> Actions) {
        self.title = title
        self.titleHelp = titleHelp ?? title
        self.depth = depth
        self.parent = parent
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
        let indent = CGFloat(min(depth, 5)) * Spacing.md
        RowChrome(selected: selected, highlighted: emphasized || containsSelection,
                  keyboardCursor: keyboardCursor, select: select) {
            disclosure.padding(.leading, indent)
            mark.frame(width: Spacing.sm)
        } label: {
            HStack(spacing: Spacing.xs) {
                Text(verbatim: title)
                    .font(parent ? Typography.textStrong : Typography.text)
                    .foregroundStyle(palette.text)
                    .lineLimit(1)
                    .layoutPriority(1)
                facts.frame(maxWidth: .infinity, alignment: .trailing)
            }
            .help(titleHelp)
        } actions: { hover in
            actions(hover)
        }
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
