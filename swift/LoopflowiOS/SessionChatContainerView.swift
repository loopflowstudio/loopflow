import LoopflowDesign
import Loopflow
import LoopflowMobile
import SwiftUI

/// Chat uses the paired Machine's control connection. The raw terminal is
/// created by the workspace only after the phone confirms a grid takeover.
struct SessionChatContainerView: View {
    let feed: WorkFeed
    let stream: SessionTranscriptStream
    let session: TranscriptSession?
    let machine: String?
    let pullRequest: String?
    private var link: PendingChanges.Link { feed.pendingChanges.link }
    let links: MobileLinks
    var pages: ChatPages?
    let checkout: WorkspaceAddress?
    var visible: Bool
    @State private var receiptHeight: CGFloat?

    @Environment(\.interfaceDensity) private var density
    @Environment(\.palette) private var palette

    var body: some View {
        VStack(spacing: 0) {
            if let warning = stream.draftWarning {
                HStack {
                    message(warning, ink: palette.warning)
                    Button("Retry", action: stream.retryStorage).buttonStyle(LoopflowButtonStyle())
                }
                .ground(.surfaceMuted)
            }
            if stream.sessionMissing {
                StateView("Session not found", sentence: "The Work’s Machine couldn’t find this conversation.") {
                    if link == .connected {
                        Button("Retry", action: stream.retry).buttonStyle(LoopflowButtonStyle())
                    }
                }
                receiptHeader
            } else {
                if let notice = stream.notice {
                    message(notice, ink: palette.textSecondary)
                        .ground(.surfaceMuted)
                }
                SessionChatView(model: stream.model, actions: actions, session: session, link: link,
                                showsComposer: stream.showsComposer, composerHeader: receiptHeader)
            }
        }
    }

    private var receiptHeader: AnyView? {
        guard let work = stream.work, feed.ready.hasRecovery(for: work) else { return nil }
        return AnyView(ScrollView {
            VStack(alignment: .leading, spacing: Spacing.sm) {
                CheckpointReceipts(feed: feed, visible: visible, work: work)
            }
            .padding(.horizontal, Spacing.paneInset)
            .readingColumn(density)
            .padding(.vertical, Spacing.sm)
            .onGeometryChange(for: CGFloat.self, of: { $0.size.height }) { receiptHeight = $0 }
        }
        .scrollBounceBehavior(.basedOnSize)
        .frame(height: receiptHeight.map { min($0, Spacing.xxxl * 6) }))
    }

    private var liveCheckpoint: SessionChatActions.MobileCheckpoint? {
        let ready = feed.ready
        guard let work = stream.work, let target = ready.readyTarget(for: work), ready.canReply(to: target) else { return nil }
        return (target.checkpoint, { value in
            guard stream.isLive else { return }
            await ready.answer(value, at: target)
        })
    }

    private var actions: SessionChatActions {
        SessionChatActions(steer: stream.steer, loadEarlier: {
            Task { await stream.loadEarlier() }
        }, loadMore: { key in
            Task { await stream.loadMore(key) }
        }, retry: stream.retry, openPullRequest: { links.openPullRequest($0, beside: pullRequest) },
            openLink: links.open, pages: pages,
            readTurnDiffs: stream.loadTurnDiffs, readPatch: checkout.map { address in
                { before, after in try await feed.client.query.workspaceDiff(address, base: before, head: after) }
            }, attachImage: stream.saveImage, modelSwitcher: machine.map { machine in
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
    }
}

/// Resolve against the Work's current changed files only when a link is tapped.
struct SessionFileReferenceView: View {
    let client: RemoteMobileClient
    let work: MobileWork
    let sheet: MobileSheetStack
    let reference: CheckoutFileReference
    let checkout: WorkspaceAddress?
    @State private var failure: FailureText?

    var body: some View {
        Group {
            if let failure {
                StateView("Couldn’t open the file reference", failure: failure) {
                    Button("Try again") { Task { await load() } }.buttonStyle(LoopflowButtonStyle(.accent))
                }
            } else {
                ProgressView()
            }
        }
        .task { await load() }
    }

    private func load() async {
        failure = nil
        do {
            let address = try await client.workspaceAddress(for: work.id, checkout: checkout)
            let changes = try await client.query.workspaceChanges(address)
            guard !Task.isCancelled else { return }
            func changed(_ path: String) -> Bool { changes.files.contains { $0.path == path } }
            let path = try await reference.resolvedPath {
                if changed($0) { return false }
                return try await client.query.workspaceFile(address, path: $0, maxBytes: 0).state == .missing
            }
            guard !Task.isCancelled else { return }
            let showDiff = changed(path)
            sheet.replace(.fileReference(reference),
                          with: showDiff ? .diff(path: path, line: reference.line) : .file(path: path, line: reference.line))
        } catch {
            if !Task.isCancelled { failure = machineConnectionMessage(error) }
        }
    }
}
