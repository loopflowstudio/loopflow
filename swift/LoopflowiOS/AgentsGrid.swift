import LoopflowDesign
import Loopflow
import LoopflowMobile
import SwiftUI

/// Keep tile pairs as separate List rows so only visible tiles read the transcript cache.
struct AgentsGrid: View {
    let cards: [AgentCard]
    let active: String?
    let chats: SessionChats
    let link: PendingChanges.Link
    let open: (MobileTask) -> Void
    @Environment(\.palette) private var palette
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        let columns = typeSize.isAccessibilitySize ? 1 : 2
        Section {
            MobileListHeading(title: "Agents")
            ForEach(Array(stride(from: 0, to: cards.count, by: columns)), id: \.self) { start in
                let pair = cards[start..<min(start + columns, cards.count)]
                HStack(alignment: .top, spacing: Spacing.sm) {
                    ForEach(pair) { card in
                        AgentTile(card: card, active: card.id.rawValue == active, chats: chats, link: link) {
                            open(MobileTask(card.row))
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
}

private struct AgentTile: View {
    let card: AgentCard
    let active: Bool
    let chats: SessionChats
    let link: PendingChanges.Link
    let open: () -> Void
    @State private var cached = AgentCard.Snippet.none
    @Environment(\.palette) private var palette

    private var secondary: Color { palette.textSecondary }

    var body: some View {
        let session = card.row.primarySession
        let live = link == .connected ? session.map { chats.liveSnippet(for: $0) } ?? .none : .none
        let status = card.row.status
        return Button(action: open) {
            VStack(alignment: .leading, spacing: Spacing.sm) {
                HStack(spacing: Spacing.xs) {
                    StatusDot(status?.tone.map { .filled($0) } ?? (card.row.state == .working ? .hollow : .muted))
                    Text(status?.word ?? "Status unavailable")
                        .font(Typography.meta)
                        .foregroundStyle(status?.tone?.ink(in: palette) ?? secondary)
                        .accessibilityHint(status?.detail ?? "")
                }
                Text(card.row.title)
                    .font(Typography.textStrong)
                    .foregroundStyle(palette.text)
                    .fixedSize(horizontal: false, vertical: true)
                if let machine = card.machine {
                    Label(machine, systemImage: "desktopcomputer")
                        .font(Typography.meta)
                        .foregroundStyle(secondary)
                }
                snippet(live != .none ? live : cached, status: status?.word)
            }
            .padding(Spacing.md)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(active ? palette.stage : palette.surface)
            .clipShape(RoundedRectangle(cornerRadius: CornerRadius.container))
            .overlay(RoundedRectangle(cornerRadius: CornerRadius.container)
                .strokeBorder(active ? palette.stageEdge : .clear, lineWidth: 1))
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

    @ViewBuilder private func snippet(_ snippet: AgentCard.Snippet, status: String?) -> some View {
        switch snippet {
        case .none:
            if let step = card.row.context, step != status { preview(step) }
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
