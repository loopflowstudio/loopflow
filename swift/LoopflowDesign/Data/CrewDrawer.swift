import SwiftUI

public struct CrewDrawer<Member, ID: Hashable>: View {
    let members: [Member]
    let id: KeyPath<Member, ID>
    let facts: [MetaLine.Fact]
    @Binding var expanded: Bool
    let row: (Member) -> CrewRow
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density

    public init(_ members: [Member], id: KeyPath<Member, ID>, facts: [MetaLine.Fact],
                expanded: Binding<Bool>, row: @escaping (Member) -> CrewRow) {
        self.members = members
        self.id = id
        self.facts = facts
        self._expanded = expanded
        self.row = row
    }

    public var body: some View {
        if !members.isEmpty {
            VStack(spacing: 0) {
                palette.border.frame(height: Mark.hairline)
                RowChrome(selected: false, select: { expanded.toggle() }) {
                    HStack(spacing: Spacing.sm) {
                        Image(systemName: expanded ? "chevron.down" : "chevron.right")
                            .font(Typography.meta)
                            .foregroundStyle(palette.textSecondary)
                            .frame(width: Spacing.md)
                            .accessibilityHidden(true)
                        Text("Crew").font(Typography.textStrong).foregroundStyle(palette.text)
                            .fixedSize()
                        MetaLine(facts)
                    }
                } actions: { _ in EmptyView() }
                .padding(.horizontal, Spacing.paneInset)
                .accessibilityLabel("Crew")
                .accessibilityValue(([expanded ? "Expanded" : "Collapsed"] + facts.map(\.text)).joined(separator: ", "))
                if expanded {
                    ScrollView {
                        LazyVStack(spacing: 0) {
                            ForEach(members, id: id, content: row)
                        }
                    }
                    .padding(.horizontal, Spacing.paneInset)
                    .scrollBounceBehavior(.basedOnSize)
                    .frame(height: CGFloat(min(5, members.count)) * density.rowHeight)
                }
            }
        }
    }
}

public struct CrewRow: View {
    let title: String
    let mark: StatusDot.Mark
    let sentence: String
    let machine: String?
    let select: () -> Void
    @Environment(\.palette) private var palette

    public init(_ title: String, mark: StatusDot.Mark, sentence: String, machine: String? = nil,
                select: @escaping () -> Void) {
        self.title = title
        self.mark = mark
        self.sentence = sentence
        self.machine = machine
        self.select = select
    }

    public var body: some View {
        RowChrome(selected: false, select: select) {
            HStack(spacing: Spacing.sm) {
                StatusDot(mark).frame(width: Spacing.md)
                Text(verbatim: title).font(Typography.text).foregroundStyle(palette.text)
                Spacer(minLength: 0)
                MetaText(sentence)
                if let machine { MetaText(machine).layoutPriority(1) }
            }
            .lineLimit(1)
            .help(MetaLine.plainText([title, sentence, machine]))
        } actions: { _ in EmptyView() }
        .accessibilityLabel(title)
        .accessibilityValue(MetaLine.plainText([sentence, machine]))
    }
}
