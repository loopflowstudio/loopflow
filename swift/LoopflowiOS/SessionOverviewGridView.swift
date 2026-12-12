import LoopflowDesign
import Loopflow
import LoopflowMobile
import SwiftUI

/// A second layout of the current Task reading. Only visible cards ask the
/// transcript cache for a snippet and only the shown streams can supply live text.
struct SessionOverviewGridView: View {
    let cards: [SessionOverviewCard]
    let active: String?
    let filterTitle: String
    let emptyTitle: String
    let chats: SessionChats
    let link: PendingChanges.Link
    let open: (MobileTask) -> Void
    let close: () -> Void
    @Environment(\.palette) private var palette
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: Spacing.sm) {
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    Text("Session Overview").font(Typography.textStrong)
                        .accessibilityAddTraits(.isHeader)
                    Text(filterTitle).font(Typography.meta).foregroundStyle(palette.textSecondary)
                }
                Spacer(minLength: 0)
                Button("Close", systemImage: "xmark", action: close)
                    .labelStyle(.iconOnly)
                    .frame(minWidth: HitTarget.touch, minHeight: HitTarget.touch)
            }
            .padding(.horizontal, Spacing.lg)
            .padding(.vertical, Spacing.xs)
            Rectangle().fill(palette.stageEdge).frame(height: 1)
            if cards.isEmpty {
                StateView(emptyTitle, sentence: "Only Tasks with a conversation appear here.") {
                    Button("Back to deck", action: close).buttonStyle(LoopflowButtonStyle())
                }
            } else {
                ScrollView {
                    let columns: [GridItem] = typeSize.isAccessibilitySize
                        ? [GridItem(.flexible())] : [GridItem(.adaptive(minimum: 160), spacing: Spacing.sm, alignment: .top)]
                    LazyVGrid(columns: columns, spacing: Spacing.sm) {
                        ForEach(cards) { card in
                            SessionOverviewTile(card: card, active: card.row.id.rawValue == active, chats: chats, link: link) {
                                open(MobileTask(card.row))
                            }
                            .id(card.sessionID)
                        }
                    }
                    .padding(Spacing.lg)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.desk)
        .tint(palette.accentInk)
        .accessibilityAction(.escape, close)
    }
}

private struct SessionOverviewTile: View {
    let card: SessionOverviewCard
    let active: Bool
    let chats: SessionChats
    let link: PendingChanges.Link
    let open: () -> Void
    @State private var cached = SessionOverviewCard.Snippet.none
    @Environment(\.palette) private var palette

    private var secondary: Color { palette.textSecondary }
    private var stateBar: Color { card.row.status?.tone?.ink(in: palette) ?? palette.textTertiary }

    var body: some View {
        let live = link == .connected ? chats.liveSnippet(for: card.sessionID) : .none
        let status = card.row.status
        let hasLiveSnippet = live != .none
        return Button(action: open) {
            VStack(alignment: .leading, spacing: Spacing.sm) {
                Label(status?.word ?? "Status unavailable", systemImage: glyph(status?.tone))
                    .font(Typography.meta)
                    .foregroundStyle(status?.tone?.ink(in: palette) ?? secondary)
                    .accessibilityHint(status?.detail ?? "")
                Text(card.row.title)
                    .font(Typography.textStrong)
                    .foregroundStyle(palette.text)
                    .fixedSize(horizontal: false, vertical: true)
                if let machine = card.machine {
                    Label(machine, systemImage: "desktopcomputer")
                        .font(Typography.meta)
                        .foregroundStyle(secondary)
                }
                snippet(hasLiveSnippet ? live : cached, status: status?.word)
            }
            .padding(Spacing.md)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(active ? palette.stage : palette.surface)
            .overlay(alignment: .top) { Rectangle().fill(stateBar).frame(height: 2) }
            .clipShape(RoundedRectangle(cornerRadius: CornerRadius.container))
            .overlay(RoundedRectangle(cornerRadius: CornerRadius.container)
                .strokeBorder(active ? palette.stageEdge : .clear, lineWidth: 1))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(active ? .isSelected : [])
        .task(id: hasLiveSnippet) {
            if !hasLiveSnippet {
                let snippet = await chats.cachedSnippet(for: card.sessionID)
                if !Task.isCancelled { cached = snippet }
            }
        }
    }

    @ViewBuilder private func snippet(_ snippet: SessionOverviewCard.Snippet, status: String?) -> some View {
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

    private func glyph(_ tone: WorkTone?) -> String {
        switch tone {
        case .running: "play.circle"
        case .done: "checkmark.circle"
        case .available: "pause.circle"
        case .warning: "exclamationmark.circle"
        case .failure: "xmark.circle"
        case .stopped, .neutral, nil: "circle"
        }
    }
}
