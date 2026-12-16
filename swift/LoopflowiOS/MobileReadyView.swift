import LoopflowDesign
import Loopflow
import LoopflowMobile
import SwiftUI

struct MobileReadyView: View {
    let feed: TaskFeed
    let visible: Bool
    private var ready: MobileReadyFeed { feed.ready }
    private var hasRecovery: Bool { ready.warning != nil || !ready.receipts.isEmpty }
    let retry: () -> Void
    let open: (MobileTask) -> Void
    @State private var opening: MobileTask?
    @State private var selected: Entry?
    @State private var previewingSession = false
    @Environment(\.palette) private var palette

    struct Entry: Identifiable {
        let machine: String
        let title: String
        let work: WorkExecution

        var id: WorkId { work.workId }
    }

    var body: some View {
        NavigationStack {
            List {
                CheckpointReceipts(feed: feed, visible: visible && selected == nil)
                    .listRowBackground(palette.stage)
                ForEach(ready.reports.keys.sorted(), id: \.self) { machine in
                    if let report = ready.reports[machine] {
                        let works = report.state?.works ?? []
                        if !works.isEmpty || !report.stateReach.isLive {
                            Section {
                                if !report.stateReach.isLive {
                                    Text(report.stateReach.freshness(observedAt: report.state?.observedAt))
                                        .font(Typography.meta)
                                        .foregroundStyle(palette.textSecondary)
                                        .listRowBackground(palette.stage)
                                }
                                ForEach(works, id: \.workId) { work in
                                    let entry = Entry(machine: machine, title: ready.titles[work.workId] ?? feed.row(work.workId.rawValue)?.title ?? "Work", work: work)
                                    Button { selected = entry } label: {
                                        VStack(alignment: .leading, spacing: Spacing.xs) {
                                            Text(entry.title).foregroundStyle(palette.text)
                                            Text(work.sentence)
                                                .font(Typography.meta)
                                                .foregroundStyle(palette.textSecondary)
                                        }
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                    }
                                    .listRowBackground(palette.stage)
                                }
                            } header: {
                                Text(report.label)
                                    .font(Typography.meta)
                                    .foregroundStyle(palette.textSecondary)
                                    .textCase(nil)
                            }
                        }
                    }
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(palette.stage)
            .overlay {
                if !hasRecovery && !ready.loaded && ready.failure == nil {
                    ProgressView()
                } else if !hasRecovery, let failure = ready.failure, ready.reports.isEmpty {
                    StateView("Couldn’t load Waiting", sentence: failure) {
                        Button("Retry", action: retry).buttonStyle(LoopflowButtonStyle())
                    }
                } else if !hasRecovery && ready.loaded && ready.failure == nil
                            && ready.reports.values.allSatisfy({ $0.stateReach.isLive && $0.state?.works.isEmpty == true }) {
                    StateView("Nothing waiting")
                }
            }
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if let failure = ready.failure, !ready.reports.isEmpty || hasRecovery {
                    HStack {
                        Text(verbatim: failure)
                            .font(Typography.meta)
                            .foregroundStyle(palette.textSecondary)
                        Spacer()
                        Button("Retry", action: retry).buttonStyle(LoopflowButtonStyle())
                    }
                    .padding(Spacing.md)
                    .background(palette.surfaceMuted)
                }
            }
            .refreshable { retry() }
            .toolbar(.hidden, for: .navigationBar)
        }
        .onChange(of: visible, initial: true) { _, shown in
            if shown { ready.checkPending() }
        }
        .sheet(item: $selected, onDismiss: {
            if let opening { open(opening) }
            opening = nil
        }) { entry in
            NavigationStack {
                detail(entry)
                    .toolbar {
                        ToolbarItem(placement: .confirmationAction) {
                            Button("Close") { selected = nil }
                        }
                    }
            }
            .overlay { NoticeView(center: feed.notices) }
        }
    }

    func detail(_ entry: Entry) -> some View {
        let work = ready.reports[entry.machine]?.state?.works.first { $0.workId == entry.id }
        let landing = work?.workspaces.compactMap(\.landing).filter { $0.state == .blocked } ?? []
        let checkpoints = work?.waitingStops(on: entry.machine) ?? []
        return List {
            Button("Open Work") {
                let row = feed.row(entry.work.workId.rawValue) ?? MobileTaskRow(
                    id: entry.work.workId, title: entry.title, placements: [.init(machine: entry.machine, execution: entry.work)])
                opening = MobileTask(row)
                selected = nil
            }
            .buttonStyle(LoopflowButtonStyle())
            .listRowBackground(palette.stage)
            CheckpointReceipts(feed: feed, visible: visible && !previewingSession, work: entry.id, machine: entry.machine)
                .listRowBackground(palette.stage)
            ForEach(checkpoints) { target in
                ReadyCheckpointView(target: target, ready: ready)
                    .listRowBackground(palette.stage)
            }
            ForEach(landing, id: \.id) { landing in
                Text(landing.sentence).listRowBackground(palette.stage)
            }
            if !entry.work.sessions.isEmpty {
                Section("Conversations") {
                    ForEach(entry.work.sessions, id: \.id) { session in
                        NavigationLink(session.title) {
                            ReadySessionView(entry: entry, session: session, feed: feed)
                                .onAppear { previewingSession = true }
                                .onDisappear { previewingSession = false }
                        }
                    }
                }
                .listRowBackground(palette.stage)
            }
        }
        .scrollContentBackground(.hidden)
        .background(palette.stage)
        .onAppear { ready.checkPending() }
        .navigationTitle(entry.title)
        .navigationBarTitleDisplayMode(.inline)
    }
}

struct ReadyCheckpointView: View {
    let target: WaitingStop
    let ready: MobileReadyFeed
    @Environment(\.palette) private var palette

    var body: some View {
        let enabled = ready.canReply(to: target)
        let hasReceipt = ready.receipt(for: target) != nil
        if enabled || !hasReceipt {
            VStack(alignment: .leading, spacing: Spacing.sm) {
                if !hasReceipt {
                    Text(verbatim: target.checkpoint.question).font(Typography.textStrong)
                }
                ForEach(target.checkpoint.options, id: \.value) { option in
                    CheckpointOptionButton(option.label) {
                        Task { await ready.answer(option.value, at: target) }
                    }
                    .disabled(!enabled)
                }
                if !enabled && ready.warning == nil {
                    Text("Waiting for a live Machine report.")
                        .font(Typography.meta)
                        .foregroundStyle(palette.textSecondary)
                }
            }
        }
    }
}

/// Always inside a List or ScrollView. Mounted rows can be outside its viewport.
struct CheckpointReceipts: View {
    let feed: TaskFeed
    let visible: Bool
    var work: WorkId?
    var machine: String?
    private var ready: MobileReadyFeed { feed.ready }
    @Environment(\.palette) private var palette

    var body: some View {
        if let warning = ready.warning {
            HStack {
                Text(verbatim: warning).font(Typography.meta).foregroundStyle(palette.warning)
                Button("Retry", action: ready.retryStorage).buttonStyle(LoopflowButtonStyle())
            }
        }
        ForEach(ready.receipts, id: \.target.id) { reply in
            if (work == nil || work == reply.target.work) && (machine == nil || machine == reply.target.machine) {
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    if work == nil, let title = ready.titles[reply.target.work] ?? feed.row(reply.target.work.rawValue)?.title {
                        Text(verbatim: title)
                            .font(Typography.meta).foregroundStyle(palette.textSecondary)
                    }
                    MobileCheckpointReceiptView(feed: feed, reply: reply, visible: visible)
                        .id(reply.isPending)
                }
            }
        }
    }
}

struct MobileCheckpointReceiptView: View {
    let feed: TaskFeed
    let reply: CheckpointReply
    let visible: Bool
    @Environment(\.palette) private var palette
    @Environment(\.scenePhase) private var scenePhase
    @State private var inViewport = false

    private func attribution(_ answer: CheckpointAnswer) -> String {
        let party = switch answer.answeredBy {
        case .person: "you"
        case .session(let id): feed.sessionTitle(id).map { "Session \($0)" } ?? "a Session"
        }
        return "by \(party) from \(feed.machineName(answer.answeredFrom))"
    }

    var body: some View {
        let ready = feed.ready
        if let sentence = reply.sentence(attribution: attribution) {
            VStack(alignment: .leading, spacing: Spacing.xs) {
                Text(verbatim: reply.target.checkpoint.question).font(Typography.textStrong)
                if !reply.isPending, let label = ready.attemptedLabel(for: reply) {
                    Text("You chose \(label)")
                }
                Text(verbatim: sentence)
                    .foregroundStyle(palette.textSecondary)
                    .onScrollVisibilityChange(threshold: 0.8) { inViewport = $0 }
                    .onChange(of: visible && scenePhase == .active && inViewport && !reply.isPending,
                              initial: true) { _, seen in
                        if seen { ready.presented(reply) }
                    }
                if reply.needsReadback {
                    Button("Check status") { ready.checkStatus(reply) }
                        .buttonStyle(LoopflowButtonStyle(.neutral))
                        .disabled(feed.pendingChanges.link != .connected || reply.isChecking)
                } else if !reply.isPending {
                    Button("Dismiss") { ready.dismiss(reply) }
                        .buttonStyle(LoopflowButtonStyle(.quiet))
                }
            }
            .font(Typography.meta)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityIdentifier("ready-checkpoint-receipt")
        }
    }
}

private struct ReadySessionView: View {
    let entry: MobileReadyView.Entry
    let session: SessionStatus
    let feed: TaskFeed
    @State private var stream: SessionTranscriptStream?
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        Group {
            if let stream {
                SessionChatContainerView(feed: feed, stream: stream, session: nil, machine: nil,
                                         checkout: nil, directory: { nil }, pullRequest: nil,
                                         openFile: { _ in
                    feed.notices.post(Notice("Choose Open Work to view files."))
                }, visible: true)
            } else {
                ProgressView()
            }
        }
        .navigationTitle(session.title)
        .navigationBarTitleDisplayMode(.inline)
        .task(id: scenePhase == .active) {
            if scenePhase == .active {
                let preview = stream ?? feed.sessionChats.preview(for: session.id, on: entry.machine)
                stream = preview
                preview.resume()
            } else {
                stream?.suspend()
            }
        }
        .onDisappear { stream?.suspend() }
    }
}
