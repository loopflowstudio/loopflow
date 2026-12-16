import LoopflowDesign
import Loopflow
import LoopflowMobile
import SwiftUI

/// Chat uses the paired Machine's control connection. The raw terminal is
/// created by the workspace only after the phone confirms a grid takeover.
struct SessionChatContainerView: View {
    let notices: NoticeCenter
    let stream: SessionTranscriptStream
    let session: TranscriptSession?
    let machine: String?
    let checkout: String?
    let directory: () -> String?
    let pullRequest: URL?
    let link: PendingChanges.Link
    let openFile: (String) -> Void
    var openDeepLink: ((URL) -> Void)?
    var reviewComments: ReviewComments?
    var readPage: ((String, UInt64) async throws -> TaskFileSnapshot)?
    var openPage: ((String) -> Void)?
    var readPatch: ((String, String) async throws -> TaskDiffSnapshot)?
    var checkpoints: (feed: TaskFeed, work: WorkId, visible: Bool)?
    @State private var receiptHeight: CGFloat?

    @Environment(\.interfaceDensity) private var density
    @Environment(\.palette) private var palette
    @Environment(\.openURL) private var openURL

    var body: some View {
        VStack(spacing: 0) {
            if let warning = stream.draftWarning {
                HStack {
                    message(warning, ink: palette.warning)
                    Button("Retry", action: stream.retryStorage).buttonStyle(LoopflowButtonStyle())
                }
                .background(palette.surfaceMuted)
            }
            if stream.sessionMissing {
                StateView("Session not found", sentence: "The Work’s Machine couldn’t find this conversation.") {
                    if link == .connected {
                        Button("Retry", action: stream.retry).buttonStyle(LoopflowButtonStyle())
                    }
                }
                receiptHeader
            } else {
                if let notice = stream.notice { message(notice, ink: palette.textSecondary) }
                SessionChatView(model: stream.model, actions: actions, session: session, link: link,
                                showsComposer: stream.showsComposer, composerHeader: receiptHeader)
            }
        }
        .onChange(of: stream.model.draft) { _, _ in stream.persistDraft() }
    }

    private var receiptHeader: AnyView? {
        guard let checkpoints else { return nil }
        let ready = checkpoints.feed.ready
        guard ready.warning != nil || ready.receipts.contains(where: { $0.target.work == checkpoints.work }) else { return nil }
        return AnyView(ScrollView {
            VStack(alignment: .leading, spacing: Spacing.sm) {
                CheckpointReceipts(feed: checkpoints.feed, visible: checkpoints.visible, work: checkpoints.work)
            }
            .padding(.horizontal, Spacing.paneInset)
            .readingColumn(density)
            .padding(.vertical, Spacing.sm)
            .onGeometryChange(for: CGFloat.self, of: { $0.size.height }) { receiptHeight = $0 }
        }
        .scrollBounceBehavior(.basedOnSize)
        .frame(height: receiptHeight.map { min($0, Spacing.xxxl * 6) }))
    }

    private var liveCheckpoint: (target: WaitingStop, answer: @MainActor (String) async -> Void)? {
        guard let checkpoints else { return nil }
        let ready = checkpoints.feed.ready
        guard let target = ready.readyTarget(for: checkpoints.work), ready.canReply(to: target) else { return nil }
        return (target, { value in
            guard stream.isLive else { return }
            await ready.answer(value, at: target)
        })
    }

    private var actions: SessionChatActions {
        SessionChatActions(steer: { [weak stream] body, requestID, delivery in
            guard let stream else { throw SessionChatModel.SteerRejected("The Session closed.") }
            return try await stream.steer(body: body, requestID: requestID, delivery: delivery)
        }, loadEarlier: {
            Task { await stream.loadEarlier() }
        }, loadMore: { key in
            Task { await stream.loadMore(key) }
        }, retry: stream.retry, openReference: openReference, openDeepLink: openDeepLink,
            reviewComments: reviewComments, readPage: readPage, openPage: openPage,
            readTurnDiffs: stream.loadTurnDiffs, readPatch: readPatch, attachImage: stream.saveImage, modelSwitcher: machine.map { machine in
            (machine, { refresh in try await stream.loadHarnessCatalog(machine: machine, refresh: refresh) }, stream.switchAgent)
        }, mobileCheckpoint: liveCheckpoint,
            forkTurn: { try await stream.forkTurn(afterOID: $0) })
    }

    private func message(_ text: String, ink: Color) -> some View {
        Text(verbatim: text)
            .font(Typography.meta)
            .foregroundStyle(ink)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, Spacing.md)
            .padding(.vertical, Spacing.xs)
            .background(palette.surfaceMuted)
    }

    private func openReference(_ reference: MarkdownReference) {
        switch reference {
        case .file(let path, _):
            guard let relative = Self.relativePath(path, checkout: checkout) else {
                notices.post(Notice("This file reference is outside the Workspace.", key: "session-reference"))
                return
            }
            openFile(relative)
        case .pullRequest(let number):
            guard let url = Self.pullRequestURL(number, from: pullRequest) else {
                notices.post(Notice("GitHub repository unknown for PR #\(number).", key: "session-reference"))
                return
            }
            openURL(url)
        case .task:
            break // Task links are not generated by the phone transcript.
        }
    }

    static func relativePath(_ path: String, checkout: String?) -> String? {
        let relative: Substring
        if path.hasPrefix("/") {
            guard let checkout, !checkout.isEmpty else { return nil }
            let prefix = checkout.hasSuffix("/") ? checkout : checkout + "/"
            guard path.hasPrefix(prefix) else { return nil }
            relative = path.dropFirst(prefix.count)
        } else {
            guard !path.hasPrefix("~/") else { return nil }
            relative = path[...]
        }
        let components = relative.split(separator: "/").filter { $0 != "." }
        guard !components.isEmpty, !components.contains("..") else { return nil }
        return components.joined(separator: "/")
    }

    static func pullRequestURL(_ number: UInt64, from knownPR: URL?) -> URL? {
        guard let knownPR, knownPR.host?.lowercased() == "github.com" else { return nil }
        let parts = knownPR.pathComponents
        guard parts.count == 5, parts[3] == "pull", UInt64(parts[4]) != nil else { return nil }
        return URL(string: "https://github.com")?.appending(component: parts[1])
            .appending(component: parts[2]).appending(path: "pull/\(number)")
    }
}

/// Resolve against the Task's current changed files only when a link is tapped.
struct SessionFileReferenceView: View {
    let client: RemoteMobileClient
    let task: MobileTask
    let sheet: MobileSheetStack
    let path: String
    @State private var failure: String?

    var body: some View {
        Group {
            if let failure {
                StateView("Couldn’t open the file reference", sentence: failure) {
                    Button("Try again") { Task { await load() } }.buttonStyle(LoopflowButtonStyle(.accent))
                }
            } else {
                ProgressView()
            }
        }
        .task(id: path) { await load() }
    }

    private func load() async {
        failure = nil
        do {
            let changes = try await client.query.workChanges(work: WorkId(task.id))
            if !Task.isCancelled { sheet.resolveFileReference(path, changed: changes.files.contains { $0.path == path }) }
        } catch {
            if !Task.isCancelled { failure = machineConnectionMessage(error) }
        }
    }
}
