import Loopflow
import LoopflowDesign
import SwiftUI

extension WorkExecution {
    var resumeTitle: String? {
        switch primaryRun?.state {
        case .failed: "Run again"
        case .interrupted: "Continue"
        default: nil
        }
    }
}

struct RepositoryWaiting: View {
    let store: RepositoriesStore
    let repository: WorkId
    let showWorkWindow: () -> Void
    @State private var showAll = false

    private var work: WorkStore { store.work }

    var body: some View {
        let (waiting, stopped) = work.projection.attention(in: repository, expanded: store.expandedReply)
        let total = waiting.count + stopped.count
        let limit = showAll ? total : 4
        StudioSection("Waiting for you") {
            if total == 0 { MetaText("Nothing waiting") }
            ForEach(waiting.prefix(limit)) { item in
                waitingRow(item)
            }
            ForEach(stopped.prefix(max(0, limit - waiting.count)), id: \.value.workId) { report in
                let id = report.value.workId
                HStack(spacing: Spacing.xs) {
                    title(id) {
                        work.window().navigate(to: .init(place: .work(id)))
                        showWorkWindow()
                    }
                    if let action = report.value.resumeTitle {
                        Button(action) { Task { await store.resume(report) } }
                            .buttonStyle(LoopflowButtonStyle())
                            .disabled(store.continuing.contains(id))
                    }
                }
                MetaText(report.value.sentence)
            }
            if total > limit {
                Button("Show \(total - limit) more") { showAll = true }
                    .buttonStyle(LoopflowButtonStyle(.quiet))
                    .padding(.leading, -Spacing.sm)
            }
        }
    }

    private func waitingRow(_ item: WaitingItem) -> some View {
        let expanded = item.id == store.expandedReply.map(WaitingItem.ID.stop)
        return VStack(alignment: .leading, spacing: Spacing.xs) {
            HStack(spacing: Spacing.xs) {
                title(item.work) {
                    if case .stop(let stop) = item { work.window().focusCheckpoint(stop) }
                    else { work.window().openWaiting(item) }
                    showWorkWindow()
                }
                if case .stop(let stop) = item {
                    Button(expanded ? "Close" : "Reply") {
                        store.expandedReply = expanded ? nil : stop.id
                    }
                    .buttonStyle(LoopflowButtonStyle())
                }
            }
            if expanded, case .stop(let stop) = item {
                WorkCheckpointDock(store: work, notices: store.notices, stop: stop, focusRequest: nil) {
                    work.window().focusCheckpoint(stop)
                    showWorkWindow()
                }
            } else {
                MetaText(item.sentence)
            }
        }
    }

    private func title(_ id: WorkId, open: @escaping () -> Void) -> some View {
        let title = work.projection.title(for: .work(id))
        return Button(action: open) {
            Text(verbatim: title)
                .font(Typography.textStrong)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .buttonStyle(LoopflowButtonStyle(.quiet))
        .padding(.leading, -Spacing.sm)
        .help(title)
    }
}
