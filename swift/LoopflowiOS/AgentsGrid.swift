import LoopflowDesign
import Loopflow
import LoopflowMobile
import SwiftUI

/// Keep tile pairs as separate List rows so only visible tiles read the transcript cache.
struct AgentsGrid: View {
    let agents: [MobileTaskRow]
    let feed: TaskFeed
    @Binding var expanded: Bool
    let active: String?
    let open: (MobileTask) -> Void
    @Environment(\.palette) private var palette
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        Section {
            Button { expanded.toggle() } label: {
                AgentsHeading(facts: agents.agentStatusFacts, expanded: expanded)
            }
            .id(AgentGridRow.heading)
            .alignmentGuide(.listRowSeparatorLeading) { $0[.leading] }
            .listRowBackground(palette.stage)
            .listRowSeparator(expanded ? .hidden : .visible)

            if expanded { tileRows }
        }
    }

    static func columns(_ size: DynamicTypeSize) -> Int {
        size.isAccessibilitySize ? 1 : 2
    }

    private var tileRows: some View {
        let columns = Self.columns(typeSize)
        return ForEach(Array(stride(from: 0, to: agents.count, by: columns)), id: \.agentGridRow) { start in
            let pair = agents[start...].prefix(columns)
            HStack(alignment: .top, spacing: Spacing.sm) {
                ForEach(pair) { row in
                    let machine = row.agentMachineLabel(pairedMachine: feed.client.savedMachine.machineID,
                                                        labels: feed.machineLabels)
                    AgentTile(row: row, machine: machine, active: row.id.rawValue == active, chats: feed.sessionChats) {
                        open(MobileTask(row))
                    }
                }
                if pair.count < columns { Color.clear.frame(maxWidth: .infinity) }
            }
            .listRowInsets(EdgeInsets(top: Spacing.xs, leading: Spacing.lg, bottom: Spacing.xs, trailing: Spacing.lg))
            .listRowBackground(palette.stage)
            .listRowSeparator(.hidden)
        }
    }
}

private extension Int {
    var agentGridRow: AgentGridRow { .tiles(self) }
}

private struct AgentTile: View {
    let row: MobileTaskRow
    let machine: String?
    let active: Bool
    let chats: SessionChats
    let open: () -> Void
    @State private var cached = AgentSnippet.none
    @Environment(\.palette) private var palette

    private var secondary: Color { palette.textSecondary }

    var body: some View {
        let session = row.primarySession
        let live = session.map { chats.liveSnippet(for: $0) } ?? .none
        let status = row.status
        return Button(action: open) {
            VStack(alignment: .leading, spacing: Spacing.sm) {
                HStack(spacing: Spacing.xs) {
                    StatusDot(status?.tone.map { .filled($0) } ?? (row.state == .working ? .hollow : .muted))
                    Text(status?.word ?? "Status unavailable")
                        .font(Typography.meta)
                        .foregroundStyle(status?.tone?.ink(in: palette) ?? secondary)
                        .accessibilityHint(status?.detail ?? "")
                }
                Text(row.title)
                    .font(Typography.textStrong)
                    .foregroundStyle(palette.text)
                    .fixedSize(horizontal: false, vertical: true)
                if let machine {
                    Label(machine, systemImage: "desktopcomputer")
                        .font(Typography.meta)
                        .foregroundStyle(secondary)
                }
                snippet(live != .none ? live : cached, status: status?.word)
            }
            .padding(Spacing.md)
            .frame(maxWidth: .infinity, alignment: .leading)
            .modifier(BorderedSurface(selected: active))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(active ? .isSelected : [])
        .task(id: live == .none ? session : nil) {
            cached = .none
            guard live == .none, let session else { return }
            let snippet = await chats.cachedSnippet(for: session)
            if !Task.isCancelled { cached = snippet }
        }
    }

    @ViewBuilder private func snippet(_ snippet: AgentSnippet, status: String?) -> some View {
        switch snippet {
        case .none:
            if let step = row.context, step != status { preview(step) }
        case .live(let text):
            preview(text)
        case .cached(let text, let asOf):
            preview(text)
            Text("Saved \(Calendar.current.isDateInToday(asOf) ? asOf.formatted(date: .omitted, time: .shortened) : asOf.formatted(date: .abbreviated, time: .omitted))")
                .font(Typography.meta)
                .foregroundStyle(secondary)
        }
    }

    private func preview(_ text: String) -> some View {
        Text(verbatim: text).font(Typography.meta).foregroundStyle(secondary).lineLimit(3)
    }
}
