import LoopflowDesign
import Loopflow
import LoopflowMobile
import SwiftUI

struct MobileReadyView: View {
    let client: RemoteMobileClient
    let ready: MobileReadyFeed
    let feed: TaskFeed
    let retry: () -> Void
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
                                        .listRowBackground(palette.background)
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
                                    .listRowBackground(palette.background)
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
            .background(palette.background)
            .overlay {
                if !ready.loaded && ready.failure == nil {
                    ProgressView()
                } else if let failure = ready.failure, ready.reports.isEmpty {
                    StateView("Couldn’t load Ready", sentence: failure) {
                        Button("Retry", action: retry).buttonStyle(LoopflowButtonStyle())
                    }
                } else if ready.loaded && ready.failure == nil
                            && ready.reports.values.allSatisfy({ $0.stateReach.isLive && $0.state?.works.isEmpty == true }) {
                    StateView("Nothing ready")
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
            .navigationTitle("Ready")
            .navigationBarTitleDisplayMode(.inline)
        }
        .sheet(item: $selected) { entry in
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
            ForEach(checkpoints, id: \.stopId) { checkpoint in
                Section {
                    ReadyCheckpointView(checkpoint: checkpoint, entry: entry, ready: ready, client: client, feed: feed)
                } header: {
                    Text(checkpoint.question)
                        .font(Typography.meta)
                        .foregroundStyle(palette.accentInk)
                        .textCase(nil)
                }
                .listRowBackground(palette.background)
            }
            ForEach(landing, id: \.id) { landing in
                Text(landing.sentence).listRowBackground(palette.background)
            }
            if !entry.work.sessions.isEmpty {
                Section("Sessions") {
                    ForEach(entry.work.sessions, id: \.id) { session in
                        NavigationLink(session.title) {
                            ReadySessionView(entry: entry, session: session, feed: feed)
                        }
                    }
                }
                .listRowBackground(palette.background)
            }
        }
        .scrollContentBackground(.hidden)
        .background(palette.background)
        .navigationTitle(entry.title)
        .navigationBarTitleDisplayMode(.inline)
    }
}

private struct ReadyCheckpointView: View {
    let ready: MobileReadyFeed
    let client: RemoteMobileClient
    let feed: TaskFeed
    @State private var reply: MobileCheckpointReply
    @Environment(\.palette) private var palette

    init(checkpoint: Checkpoint, entry: MobileReadyView.Entry, ready: MobileReadyFeed,
         client: RemoteMobileClient, feed: TaskFeed) {
        self.ready = ready
        self.client = client
        self.feed = feed
        _reply = State(initialValue: MobileCheckpointReply(target: ReadyCheckpointTarget(
            machine: entry.machine, work: entry.work.workId, checkpoint: checkpoint)))
    }

    var body: some View {
        if reply.receipt != nil {
            MobileCheckpointReceiptView(reply: reply, connected: feed.pendingChanges.link == .connected,
                                        notices: feed.notices, read: client.checkpointOutcome)
                .accessibilityIdentifier("ready-checkpoint-receipt")
        } else {
            let options = reply.target.checkpoint.options
            ForEach(options, id: \.value) { option in
                Button(option.label) { submit(option.value) }
                    .buttonStyle(LoopflowButtonStyle(options.count == 1 ? .accent : .neutral))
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
                    feed.notices.post(Notice("Open the Task in Working to view checkout files."))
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
