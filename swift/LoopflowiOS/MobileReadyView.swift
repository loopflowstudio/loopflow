import LoopflowDesign
import Loopflow
import LoopflowMobile
import SwiftUI

struct MobileReadyView: View {
    let feed: WorkFeed
    let visible: Bool
    private var ready: MobileReadyFeed { feed.ready }
    private var hasRecovery: Bool { ready.warning != nil || !ready.receipts.isEmpty }
    let retry: () -> Void
    let open: (MobileWork) -> Void
    let openDeepLink: (URL) -> Void
    @State private var opening: MobileWork?
    @State private var selected: Entry?
    @Environment(\.palette) private var palette

    struct Entry: Identifiable {
        let machine: String
        let title: String
        let work: WorkExecution

        var id: WorkId { work.workId }
    }

    var body: some View {
        let reports = ready.reports
        NavigationStack {
            List {
                CheckpointReceipts(feed: feed, visible: visible && selected == nil)
                    .listRowGround()
                ForEach(reports.keys.sorted(), id: \.self) { machine in
                    if let report = reports[machine] {
                        let works = report.state?.works ?? []
                        let staleness = report.staleness
                        if !works.isEmpty || staleness != nil {
                            Section {
                                MobileListHeading(title: feed.machineName(machine), detail: staleness)
                                ForEach(works, id: \.workId) { work in
                                    let entry = Entry(machine: machine, title: feed.workTitle(work.workId) ?? "Work", work: work)
                                    Button { selected = entry } label: {
                                        VStack(alignment: .leading, spacing: Spacing.xs) {
                                            Text(entry.title).foregroundStyle(palette.text)
                                            Text(work.sentence)
                                                .font(Typography.meta)
                                                .foregroundStyle(palette.textSecondary)
                                        }
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                    }
                                    .listRowGround()
                                }
                            }
                        }
                    }
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .ground(.stage)
            .overlay {
                if !hasRecovery && !ready.loaded && ready.failure == nil {
                    ProgressView()
                } else if !hasRecovery, let failure = ready.failure, reports.isEmpty {
                    StateView("Couldn’t load Waiting", failure: failure) {
                        Button("Retry", action: retry).buttonStyle(LoopflowButtonStyle())
                    }
                } else if !hasRecovery && ready.loaded && ready.failure == nil
                            && reports.values.allSatisfy({ $0.stateReach.isLive && $0.state?.works.isEmpty == true }) {
                    StateView("Nothing waiting")
                }
            }
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if let failure = ready.failure, !reports.isEmpty || hasRecovery {
                    HStack {
                        MetaText(failure.line)
                        Spacer()
                        Button("Retry", action: retry).buttonStyle(LoopflowButtonStyle())
                    }
                    .padding(Spacing.md)
                    .ground(.surfaceMuted)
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
        }, content: detailSheet)
    }

    func detailSheet(_ entry: Entry) -> some View {
        NavigationStack {
            detail(entry)
                .toolbar {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Close") { selected = nil }
                    }
                }
        }
        .overlay(alignment: .bottom) { NoticeView(center: feed.notices) }
    }

    func detail(_ entry: Entry) -> some View {
        MobileReadyDetail(entry: entry, feed: feed, visible: visible) { work in
            opening = work
            selected = nil
        } openDeepLink: { url in
            selected = nil
            openDeepLink(url)
        }
    }
}

private struct MobileReadyDetail: View {
    let entry: MobileReadyView.Entry
    let feed: WorkFeed
    let visible: Bool
    let open: (MobileWork) -> Void
    let openDeepLink: (URL) -> Void
    private var ready: MobileReadyFeed { feed.ready }
    @State private var previewingSession = false

    var body: some View {
        let work = ready.reports[entry.machine]?.state?.works.first { $0.workId == entry.id }
        let landing = work?.workspaces.compactMap(\.landing).filter { $0.state == .blocked } ?? []
        let checkpoints = work?.waitingStops(on: entry.machine) ?? []
        return List {
            Button("Open Work") {
                let row = feed.row(entry.id) ?? MobileWorkRow(
                    id: entry.id, title: entry.title, placements: [.init(machine: entry.machine, execution: entry.work)])
                open(MobileWork(row))
            }
            .buttonStyle(LoopflowButtonStyle())
            .listRowGround()
            CheckpointReceipts(feed: feed, visible: visible && !previewingSession, work: entry.id, machine: entry.machine)
                .listRowGround()
            Group {
                ForEach(checkpoints) { target in
                    ReadyCheckpointView(target: target, ready: ready)
                }
                if let callout = feed.checkoutCallout(for: entry.id) {
                    callout
                }
            }
            .listRowGround()
            ForEach(landing, id: \.id) { landing in
                Text(landing.sentence).listRowGround()
            }
            if !entry.work.sessions.isEmpty {
                Section("Conversations") {
                    ForEach(entry.work.sessions, id: \.id) { session in
                        NavigationLink(session.title) {
                            ReadySessionView(entry: entry, session: session, feed: feed, openWork: openDeepLink)
                                .onAppear { previewingSession = true }
                                .onDisappear { previewingSession = false }
                        }
                    }
                }
                .listRowGround()
            }
        }
        .scrollContentBackground(.hidden)
        .ground(.stage)
        .onAppear { ready.checkPending() }
        .navigationTitle(entry.title)
        .navigationBarTitleDisplayMode(.inline)
    }
}

struct ReadyCheckpointView: View {
    let target: WaitingStop
    let ready: MobileReadyFeed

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
                    MetaText("Waiting for a live Machine report.")
                }
            }
        }
    }
}

/// Always inside a List or ScrollView. Mounted rows can be outside its viewport.
struct CheckpointReceipts: View {
    let feed: WorkFeed
    let visible: Bool
    var work: WorkId?
    var machine: String?
    private var ready: MobileReadyFeed { feed.ready }

    var body: some View {
        if let warning = ready.warning {
            HStack {
                MetaText(warning, tone: .warning)
                Button("Retry", action: ready.retryStorage).buttonStyle(LoopflowButtonStyle())
            }
        }
        ForEach(ready.receipts, id: \.target.id) { reply in
            if (work == nil || work == reply.target.work) && (machine == nil || machine == reply.target.machine) {
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    if work == nil, let title = feed.workTitle(reply.target.work) {
                        MetaText(title)
                    }
                    MobileCheckpointReceiptView(feed: feed, reply: reply, visible: visible)
                        .id(reply.isPending)
                }
            }
        }
    }
}

struct MobileCheckpointReceiptView: View {
    let feed: WorkFeed
    let reply: CheckpointReply
    let visible: Bool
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
                MetaText(sentence)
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
    let feed: WorkFeed
    let openWork: (URL) -> Void
    @Environment(\.openURL) private var openURL
    @State private var stream: SessionTranscriptStream?
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        Group {
            if let stream {
                let links = MobileLinks(notices: feed.notices,
                    files: .unavailable("Choose Open Work to view files."), openWork: openWork,
                    leave: { [openURL] in openURL($0) })
                let placement = MobileWorkRow.Placement(machine: entry.machine, execution: entry.work)
                SessionChatContainerView(feed: feed, stream: stream, session: nil, machine: nil,
                                         pullRequest: nil, links: links,
                                         checkout: placement.turnCheckout(for: session, listed: nil), visible: true)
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
