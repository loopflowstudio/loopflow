import SwiftUI

public extension MetaLine.Fact {
    static func agentStatus(waiting: Int, working: Int, stopped: Int, failed: Int) -> [Self] {
        var facts: [Self] = []
        if waiting > 0 { facts.append(.init("\(waiting) waiting", tone: .warning)) }
        if failed > 0 { facts.append(.init("\(failed) failed", tone: .failure)) }
        if working > 0 { facts.append(.init("\(working) working")) }
        if stopped > failed { facts.append(.init("\(stopped - failed) stopped")) }
        return facts
    }
}

public struct AgentsHeading: View {
    let facts: [MetaLine.Fact]
    let expanded: Bool
    @Environment(\.palette) private var palette

    public init(facts: [MetaLine.Fact], expanded: Bool) {
        self.facts = facts
        self.expanded = expanded
    }

    public var body: some View {
        HStack(spacing: Spacing.sm) {
            Image(systemName: expanded ? "chevron.down" : "chevron.right")
                .font(Typography.meta)
                .foregroundStyle(palette.textSecondary)
                .frame(width: Spacing.md)
                .accessibilityHidden(true)
            Text("Agents").font(Typography.textStrong).foregroundStyle(palette.text)
                .fixedSize()
            MetaLine(facts)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Agents")
        .accessibilityValue(([expanded ? "Expanded" : "Collapsed"] + facts.map(\.text)).joined(separator: ", "))
    }
}

public struct AgentsDrawer<Member, ID: Hashable>: View {
    let members: [Member]
    let id: KeyPath<Member, ID>
    let facts: [MetaLine.Fact]
    @Binding var expanded: Bool
    let row: (Member) -> AgentRow
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density

    public init(_ members: [Member], id: KeyPath<Member, ID>, facts: [MetaLine.Fact],
                expanded: Binding<Bool>, row: @escaping (Member) -> AgentRow) {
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
                RowChrome(select: { expanded.toggle() }) {
                    AgentsHeading(facts: facts, expanded: expanded)
                }
                .padding(.horizontal, Spacing.paneInset)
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

public struct AgentRow: View {
    let title: String
    let mark: StatusDot.Mark
    let sentence: String
    let harness: String?
    let machine: String?
    let select: () -> Void
    @Environment(\.palette) private var palette

    public init(_ title: String, mark: StatusDot.Mark, sentence: String,
                harness: String? = nil, machine: String? = nil, select: @escaping () -> Void) {
        self.title = title
        self.mark = mark
        self.sentence = sentence
        self.harness = harness
        self.machine = machine
        self.select = select
    }

    public var body: some View {
        RowChrome(select: select) {
            let details = MetaLine.plainText([sentence, harness, machine])
            ViewThatFits(in: .horizontal) {
                if let harness { line(harness: harness) }
                line(harness: nil)
            }
            .lineLimit(1)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(title)
            .accessibilityValue(details)
            .help(MetaLine.plainText([title, details]))
        }
    }

    private func line(harness: String?) -> some View {
        HStack(spacing: Spacing.sm) {
            StatusDot(mark).frame(width: Spacing.md)
            Text(verbatim: title).font(Typography.text).foregroundStyle(palette.text)
            Spacer(minLength: 0)
            MetaText(sentence)
            if harness != nil || machine != nil {
                MetaLine([harness, machine].compactMap { $0 }.map { .init($0) })
                    .layoutPriority(1)
            }
        }
    }
}
