import LoopflowDesign
import Loopflow
import LoopflowMobile
import SwiftUI

struct MobileReadyView: View {
    let client: RemoteMobileClient
    let ready: MobileReadyFeed
    let feed: TaskFeed
    let retry: () -> Void
    let open: (MobileTask) -> Void
    @State private var opening: MobileTask?
    @State private var selected: Entry?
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
                                    let entry = Entry(machine: machine, title: ready.titles[work.workId] ?? work.workId.rawValue, work: work)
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
                if !ready.loaded && ready.failure == nil {
                    ProgressView()
                } else if let failure = ready.failure, ready.reports.isEmpty {
                    StateView("Couldn’t load Waiting", sentence: failure) {
                        Button("Retry", action: retry).buttonStyle(LoopflowButtonStyle())
                    }
                } else if ready.loaded && ready.failure == nil
                            && ready.reports.values.allSatisfy({ $0.stateReach.isLive && $0.state?.works.isEmpty == true }) {
                    StateView("Nothing waiting")
                }
            }
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if let failure = ready.failure, !ready.reports.isEmpty {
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

    private func detail(_ entry: Entry) -> some View {
        let landing = entry.work.workspaces.compactMap(\.landing).filter { $0.state == .blocked }
        let checkpoints = entry.work.checkpoints.filter { $0.addressee == .person && $0.answer == nil }
        return List {
            Button("Open Work") {
                let row = feed.row(entry.work.workId.rawValue) ?? MobileTaskRow(
                    id: entry.work.workId, title: entry.title, placements: [.init(machine: entry.machine, execution: entry.work)])
                opening = MobileTask(row)
                selected = nil
            }
            .buttonStyle(LoopflowButtonStyle())
            .listRowBackground(palette.stage)
            ForEach(checkpoints, id: \.stopId) { checkpoint in
                Section {
                    let target = WaitingStop(machine: entry.machine, work: entry.work.workId, checkpoint: checkpoint)
                    ReadyCheckpointView(target: target, ready: ready, client: client, feed: feed).id(target.id)
                } header: {
                    Text(checkpoint.question)
                        .font(Typography.meta)
                        .foregroundStyle(palette.text)
                        .textCase(nil)
                }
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
                        }
                    }
                }
                .listRowBackground(palette.stage)
            }
        }
        .scrollContentBackground(.hidden)
        .background(palette.stage)
        .navigationTitle(entry.title)
        .navigationBarTitleDisplayMode(.inline)
    }
}

struct ReadyCheckpointView: View {
    let ready: MobileReadyFeed
    let client: RemoteMobileClient
    let feed: TaskFeed
    @State private var reply: CheckpointReply
    @Environment(\.palette) private var palette

    init(target: WaitingStop, ready: MobileReadyFeed,
         client: RemoteMobileClient, feed: TaskFeed) {
        self.ready = ready
        self.client = client
        self.feed = feed
        _reply = State(initialValue: CheckpointReply(target: target))
    }

    var body: some View {
        if reply.state != .ready {
            MobileCheckpointReceiptView(reply: reply, connected: feed.pendingChanges.link == .connected,
                                        notices: feed.notices, read: client.checkpointOutcome)
                .accessibilityIdentifier("ready-checkpoint-receipt")
        } else {
            let options = reply.target.checkpoint.options
            ForEach(options, id: \.value) { option in
                CheckpointOptionButton(option.label) { submit(option.value) }
                    .disabled(!canReply)
            }
            if !canReply {
                let live = feed.pendingChanges.link == .connected
                    && ready.reports[reply.target.machine]?.stateReach.isLive == true
                Text(live ? "This checkpoint is no longer waiting." : "Waiting for a live Machine report.")
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
            }
        }
    }

    private var canReply: Bool {
        feed.pendingChanges.link == .connected
            && ready.canReply(to: reply.target)
    }

    private func submit(_ value: String) {
        Task {
            guard canReply else { return }
            await reply.submit(value, notices: feed.notices, reply: client.reply)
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
                SessionChatContainerView(notices: feed.notices, stream: stream, session: nil, machine: nil,
                                         checkout: nil, directory: { nil }, pullRequest: nil,
                                         link: feed.pendingChanges.link, openFile: { _ in
                    feed.notices.post(Notice("Choose Open Work to view files."))
                })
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
