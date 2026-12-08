import AppKit
import Loopflow
import SwiftUI

private typealias Address = AtlasTreeProjection.SessionAddress

private extension Address {
    var paneId: String { "\(machine)/\(id)" }
    var terminal: TerminalIdentity { .session(id, machineId: machine) }
}

/// A Page mount is transient. The window owns the Session surfaces and pane layouts.
@MainActor @Observable
final class AtlasTerminalDeckStore {
    let surfaces = GhosttySurfacePool()
    let query: RegistryQuery
    let transcripts: SessionTranscriptRegistry
    private var terminalModes: Set<Address> = []
    private var workspaces: [AtlasSelection: SessionsWorkspace] = [:]
    private var sessionAddresses: Set<Address> = []
    private var statusSurfaces: [Address: ProgramStatusSurface] = [:]
    private var attachments: [Address: AtlasTerminalAttachment] = [:]
    @ObservationIgnored private var comments: [WorkId: ReviewComments] = [:]

    init(query: RegistryQuery = RegistryQueryLocal.shared, transcripts: SessionTranscriptRegistry = .shared) {
        self.query = query
        self.transcripts = transcripts
    }

    func transcriptKey(for address: AtlasTreeProjection.SessionAddress, in projection: AtlasTreeProjection) -> SessionTranscriptKey {
        let work = projection.work(for: address)
        let owner = work.flatMap { projection.work($0)?.owner?.machineId }
        return SessionTranscriptKey(machineId: owner == address.machine ? nil : address.machine,
                                    sessionId: address.id, task: work?.rawValue)
    }

    func reviewComments(for work: WorkId) -> ReviewComments {
        if let existing = comments[work] { return existing }
        let review = ReviewComments()
        comments[work] = review
        return review
    }

    func presentation(for address: AtlasTreeProjection.SessionAddress, reading: Session?,
                      in projection: AtlasTreeProjection) -> AtlasSessionPresentation? {
        guard let status = projection.sessionStatus(at: address) else { return nil }
        return AtlasSessionPresentation(status: status, reading: reading,
            transcript: transcripts.store(for: transcriptKey(for: address, in: projection)), mode: mode(for: address))
    }

    func mode(for address: AtlasTreeProjection.SessionAddress) -> SessionChatStateStore.Mode {
        terminalModes.contains(address) ? .tui : .chat
    }

    func setMode(_ mode: SessionChatStateStore.Mode, for address: AtlasTreeProjection.SessionAddress, model: SessionChatModel?) {
        guard mode != self.mode(for: address) else { return }
        switch mode {
        case .tui:
            terminalModes.insert(address)
            if let model {
                model.saveChatViewport()
                surfaces.enterTerminal(address.terminal, from: model)
            }
        case .chat:
            terminalModes.remove(address)
            if let model { surfaces.returnToChat(address.terminal, model: model) }
        }
    }

    func existingWorkspace(for selection: AtlasSelection) -> SessionsWorkspace? { workspaces[selection] }

    func workspace(for selection: AtlasSelection, title: String, sessions: [AtlasTreeProjection.SessionAddress]) -> SessionsWorkspace? {
        let panes = sessions.map { PaneState(id: $0.paneId, content: .session(id: $0.id)) }
        guard let first = panes.first else { return nil }
        sessionAddresses.formUnion(sessions)
        let workspace = workspaces[selection] ?? SessionsWorkspace(key: .atlas(selection), title: title,
            location: nil, localMachineId: nil, surfaces: surfaces, layout: .leaf(first))
        workspaces[selection] = workspace
        workspace.multiplexer.reconcileSessionPanes(panes)
        return workspace
    }

    func attachment(for address: AtlasTreeProjection.SessionAddress, from store: AtlasStore) async throws -> AtlasTerminalAttachment? {
        guard mode(for: address) == .tui else { return nil }
        if let attachment = attachments[address] { return attachment }
        let attachment = try await store.attachment(for: address)
        try Task.checkCancellation()
        attachments[address] = attachment
        return attachment
    }

    var programStatuses: [AtlasTreeProjection.SessionAddress: ProgramStatusState] {
        statusSurfaces.compactMapValues { surface in
            guard let state = surface.snapshot.summary?.state, state == .blocked || state == .error else { return nil }
            return state
        }
    }

    func waitingInTerminal(for address: AtlasTreeProjection.SessionAddress) -> String? {
        guard let report = statusSurfaces[address]?.snapshot.summary, report.state == .blocked else { return nil }
        return report.displayText
    }

    func trackProgramStatus(_ surface: ProgramStatusSurface, for address: AtlasTreeProjection.SessionAddress) {
        statusSurfaces[address] = surface
    }

    func retain(_ sessions: Set<AtlasTreeProjection.SessionAddress>) {
        for address in sessionAddresses.subtracting(sessions) {
            attachments.removeValue(forKey: address)
            statusSurfaces.removeValue(forKey: address)
            surfaces.release(address.terminal)
        }
        sessionAddresses.formIntersection(sessions)
        terminalModes.formIntersection(sessions)
    }
}

@MainActor
struct AtlasSessionPresentation {
    let status: AtlasTreeProjection.Report<SessionStatus>
    let reading: Session?
    let transcript: SessionTranscriptStore?
    let mode: SessionChatStateStore.Mode

    private var ended: Bool { reading?.endedAt != nil || transcript?.model.session?.isEnded == true }
    private var interactive: Bool? { reading?.interactive ?? transcript?.model.session?.interactive }
    var canOpenTerminal: Bool {
        // A recorded agent end can coexist with a live, resumable Session.
        status.cachedAt == nil && AtlasTreeProjection.isAttachable(status.value)
            && reading?.status.state != .closed && interactive == true
    }
    var showsTerminal: Bool { mode == .tui && canOpenTerminal }
    var isEndedHeadless: Bool { ended && interactive == false }
    // Chat owns the composer before the async transcript cache read finishes.
    var ownsChatComposer: Bool { !showsTerminal && !isEndedHeadless }
}

struct AtlasPage: View {
    let store: AtlasStore
    let selection: AtlasSelection
    let deck: AtlasTerminalDeckStore
    @Environment(\.palette) private var palette

    @State private var readings: [Address: Session] = [:]
    @State private var errors: [Address: String] = [:]
    @State private var layout: AtlasPageLayout = .both
    @State private var pendingTerminalFocus: Address?
    @State private var wantsPageFocus = false
    @State private var dropHost = UUID()

    private var workspace: SessionsWorkspace? { deck.existingWorkspace(for: selection) }

    var body: some View {
        let candidates = store.projection.chatSessions(for: selection)
        let sessions = candidates.filter { address in
            if case .workspace(_, let id) = selection { return readings[address]?.workspaceId == id }
            return true
        }
        let presentations: [Address: AtlasSessionPresentation] = Dictionary(uniqueKeysWithValues: sessions.compactMap { address in
            deck.presentation(for: address, reading: readings[address], in: store.projection).map { (address, $0) }
        })
        let multiplexer = workspace?.multiplexer
        let focused = sessions.first { $0.paneId == multiplexer?.focusedPaneId } ?? sessions.first
        let editable = sessions.filter { address in
            guard layout != .page, presentations[address]?.ownsChatComposer == true else { return false }
            guard let multiplexer else { return true }
            return multiplexer.layout.pane(for: address.paneId).map(multiplexer.isVisible) == true
        }
        let composer = store.composer(for: selection)
        let chatDropTarget = editable.first { $0 == focused } ?? editable.first
        let dropPane = composer.pendingDrop.flatMap { drop in
            if let session = drop.session { return editable.first { $0 == session } }
            return chatDropTarget
        }
        let checkpoint = store.projection.workID(for: selection).flatMap { store.projection.checkpoint(for: $0) }
        let checkpointPane = checkpoint.flatMap { report in
            editable.first { $0 == focused && $0.machine == report.machine }
                ?? editable.first { $0.machine == report.machine }
                ?? editable.first { $0 == focused }
                ?? editable.first
        }
        let composerFocus = store.restoringVisit.focus == .composer && composer.receipt == nil
            ? checkpointPane ?? editable.first { $0 == focused } ?? editable.first : nil
        VStack(alignment: .leading, spacing: 0) {
            ForEach(candidates.filter { errors[$0] != nil && store.projection.hasLiveSession($0) }, id: \.self) { address in
                Text("Session \(address.id) unavailable · \(errors[address] ?? "")")
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
                    .padding(.horizontal, Spacing.xxl)
            }
            HSplitView {
                if sessions.isEmpty || layout != .terminal {
                    AtlasWorkDetailView(store: store, selection: selection,
                        layout: sessions.isEmpty ? nil : $layout).frame(minWidth: 250)
                }
                if !sessions.isEmpty, layout != .page, let workspace {
                    AtlasTerminalDeckView(store: store, deck: deck, selection: selection, workspace: workspace,
                        presentations: presentations, sessions: sessions, checkpoint: checkpoint?.value,
                        checkpointPane: checkpointPane, dropPane: dropPane, composerFocus: composerFocus, layout: $layout,
                        wantsPageFocus: wantsPageFocus, onTerminalFocus: { wantsPageFocus = false })
                        .frame(minWidth: 280)
                }
            }
            if editable.isEmpty || composer.receipt != nil {
                AtlasInputLineView(store: store, selection: selection,
                    workspaceSession: focused.flatMap { address in
                        store.projection.liveSession(at: address).map { (address, $0.title) }
                    })
            }
        }
        .background {
            ForEach(candidates, id: \.self) { address in
                let live = store.isLive(address.machine)
                Color.clear.task(id: live) {
                    if live { await read(address) }
                }
            }
        }
        .onChange(of: candidates) { _, current in
            let current = Set(current)
            readings = readings.filter { current.contains($0.key) }
            errors = errors.filter { current.contains($0.key) }
        }
        .onChange(of: sessions, initial: true) { _, current in
            _ = deck.workspace(for: selection, title: store.projection.title(for: selection), sessions: current)
            restoreTerminalFocus(using: presentations)
        }
        .onChange(of: pendingTerminalFocus.flatMap { presentations[$0]?.canOpenTerminal }) {
            restoreTerminalFocus(using: presentations)
        }
        .onChange(of: composerFocus, initial: true) { _, address in
            if let address { workspace?.multiplexer.setFocusedPane(address.paneId) }
        }
        .onChange(of: chatDropTarget, initial: true) { _, address in
            composer.offerChatDropTarget(address, host: dropHost)
        }
        .onDisappear { composer.offerChatDropTarget(nil, host: dropHost) }
        .onChange(of: store.navigationGeneration, initial: true) { _, _ in
            guard store.canvas.selection == selection else { return }
            let focus = store.restoringVisit.focus
            wantsPageFocus = focus == .page || focus == .composer
            if focus == .page, layout == .terminal { layout = .both }
            if case .terminal(let address) = focus {
                pendingTerminalFocus = address
                restoreTerminalFocus(using: presentations)
            } else {
                pendingTerminalFocus = nil
            }
        }
    }

    private func restoreTerminalFocus(using presentations: [Address: AtlasSessionPresentation]) {
        guard let address = pendingTerminalFocus, let presentation = presentations[address], let workspace,
              store.restoringVisit.focus == .terminal(address),
              workspace.multiplexer.layout.pane(for: address.paneId) != nil else { return }
        if layout == .page { layout = .both }
        workspace.multiplexer.setFocusedPane(address.paneId)
        let openPrompt = store.isPromptJump && deck.waitingInTerminal(for: address) != nil
        if openPrompt {
            // Focus restoration may run before the first interactive Session reading.
            guard presentation.canOpenTerminal else { return }
            deck.setMode(.tui, for: address, model: presentation.transcript?.model)
        }
        pendingTerminalFocus = nil
        if openPrompt || presentation.showsTerminal {
            workspace.surfaces.focus(address.terminal)
        }
    }

    private func read(_ address: Address) async {
        do {
            for try await session in await store.observeSession(address) {
                try Task.checkCancellation()
                readings[address] = session
                errors.removeValue(forKey: address)
            }
            guard !Task.isCancelled else { return }
            readings.removeValue(forKey: address)
            errors[address] = "Session feed closed."
        } catch {
            guard !Task.isCancelled else { return }
            readings.removeValue(forKey: address)
            errors[address] = error.localizedDescription
        }
    }
}

enum AtlasPageLayout: String, CaseIterable {
    case both = "Page + Session"
    case terminal = "Session"
    case page = "Page"
}

struct AtlasPageLayoutPicker: View {
    @Binding var layout: AtlasPageLayout

    var body: some View {
        Picker("Page layout", selection: $layout) {
            ForEach(AtlasPageLayout.allCases, id: \.self) { Text($0.rawValue).tag($0) }
        }
    }
}

struct AtlasTerminalDeckView: View {
    let store: AtlasStore
    let deck: AtlasTerminalDeckStore
    let selection: AtlasSelection
    let workspace: SessionsWorkspace
    let presentations: [AtlasTreeProjection.SessionAddress: AtlasSessionPresentation]
    let sessions: [AtlasTreeProjection.SessionAddress]
    let checkpoint: Checkpoint?
    let checkpointPane: AtlasTreeProjection.SessionAddress?
    let dropPane: AtlasTreeProjection.SessionAddress?
    let composerFocus: AtlasTreeProjection.SessionAddress?
    @Binding var layout: AtlasPageLayout
    let wantsPageFocus: Bool
    let onTerminalFocus: () -> Void

    var body: some View {
        let byPane = Dictionary(uniqueKeysWithValues: sessions.map { ($0.paneId, $0) })
        VStack(spacing: 0) {
            let collapsed = workspace.multiplexer.collapsedPaneIds
            if !collapsed.isEmpty {
                Menu("Show pane") {
                    ForEach(sessions.filter { collapsed.contains($0.paneId) }, id: \.self) { address in
                        Button(presentations[address]?.status.value.title ?? address.id) { focus(address, terminal: presentations[address]?.showsTerminal == true) }
                    }
                }
                .fixedSize()
                .frame(maxWidth: .infinity, alignment: .trailing)
                .padding(.trailing, Spacing.sm)
            }
            WorkspacePaneLayout(workspace: workspace, isFocused: true,
                show: { workspace.multiplexer.setFocusedPane($0.id) }) { pane, focused in
                    if let address = byPane[pane.id], let presentation = presentations[address] {
                        AtlasSessionPane(store: store, deck: deck, workspace: workspace, address: address,
                            presentation: presentation, checkpoint: address == checkpointPane ? checkpoint : nil,
                            work: store.projection.workID(for: selection),
                            dropComposer: address == dropPane ? store.composer(for: selection) : nil, layout: $layout,
                            focused: focused, terminalFocused: focused && !wantsPageFocus,
                            composerFocus: address == composerFocus ? store.navigationGeneration : nil,
                            focus: { terminal in focus(address, terminal: terminal) })
                    }
                } recovery: {
                    EmptyView()
                }
        }
    }

    private func focus(_ address: Address, terminal: Bool) {
        workspace.multiplexer.setFocusedPane(address.paneId)
        if terminal { workspace.surfaces.focus(address.terminal) }
        store.noteFocus(.terminal(address), on: .page(selection))
        onTerminalFocus()
    }
}

private struct AtlasSessionPane: View {
    let store: AtlasStore
    let deck: AtlasTerminalDeckStore
    let workspace: SessionsWorkspace
    let address: Address
    let presentation: AtlasSessionPresentation
    let checkpoint: Checkpoint?
    let work: WorkId?
    let dropComposer: AtlasComposer?
    @Binding var layout: AtlasPageLayout
    let focused: Bool
    let terminalFocused: Bool
    let composerFocus: Int?
    let focus: (Bool) -> Void
    @Environment(\.theme) private var theme
    @Environment(\.paneWindowVisible) private var windowVisible
    @State private var chatHost = UUID()
    @State private var compactTerminalSwitcher = true
    @State private var attachment: AtlasTerminalAttachment?
    @State private var readingAttachment = true
    @State private var message: String?
    @State private var completions = SessionChatCompletions()
    @State private var reviewPage: AtlasReviewPageSheet.Page?

    var body: some View {
        let key = deck.transcriptKey(for: address, in: store.projection)
        let transcript = presentation.transcript
        let showsTerminal = presentation.showsTerminal
        let remote = address.machine != store.localMachineId
        let visibility: SessionTranscriptStore.Presentation = !windowVisible ? .covered : showsTerminal ? .terminal : .chat
        VStack(spacing: 0) {
            AtlasTerminalStrip(presence: presentation.status.value, viewers: presentation.reading?.viewers,
                machine: remote ? store.machineName(address.machine) : nil, layout: $layout,
                mode: presentation.canOpenTerminal ? (showsTerminal ? .tui : .chat) : nil,
                model: transcript?.model, modeShortcut: focused,
                switchMode: { mode in
                    deck.setMode(mode, for: address, model: transcript?.model)
                    focus(mode == .tui)
                }) { viewer in
                Task {
                    do {
                        try await store.openViewer(viewer, for: address)
                        message = nil
                    } catch { message = error.localizedDescription }
                }
            }
            .onTapGesture { focus(showsTerminal) }
            .contextMenu {
                Button(workspace.multiplexer.zoomedPaneId == nil ? "Zoom pane" : "Zoom out") {
                    workspace.toggleFocus(address.paneId)
                }
                .disabled(!workspace.multiplexer.canClose)
                Button("Hide pane") { workspace.setCollapsed(paneId: address.paneId, collapsed: true) }
                    .disabled(!workspace.multiplexer.canClose)
            }
            Rectangle().fill(theme.palette.border).frame(height: 1)
            if let message {
                Text(message).font(Typography.meta).padding(Spacing.xs)
            }
            if showsTerminal {
                terminal(transcript)
            } else if let transcript {
                chat(transcript)
                    .task(id: dropComposer?.busy == false ? dropComposer?.pendingDrop : nil) {
                        guard dropComposer?.busy == false else { return }
                        await dropComposer?.consumePendingDrop(into: transcript.model, at: address, beside: checkpoint)
                    }
                    .onChange(of: composerFocus, initial: true) { _, request in
                        if request != nil { transcript.model.focusComposer() }
                    }
            } else if remote {
                StateView("Waking Machine…")
            } else {
                ProgressView().accessibilityLabel("Reading transcript")
            }
        }
        .background(focused ? theme.palette.stage : theme.palette.desk)
        .clipShape(.rect(cornerRadius: PaneGeometry.cornerRadius))
        .overlay {
            RoundedRectangle(cornerRadius: PaneGeometry.cornerRadius)
                .strokeBorder(focused ? theme.palette.stageEdge : theme.palette.border, lineWidth: Mark.hairline)
                .allowsHitTesting(false)
        }
        .task(id: key) { await deck.transcripts.open(key, directory: "/", query: deck.query) }
        .background {
            if let transcript {
                Color.clear
                    .onChange(of: visibility, initial: true) {
                        transcript.activate(chatHost, as: visibility, remote: remote)
                    }
                    .onChange(of: remote) {
                        transcript.activate(chatHost, as: visibility, remote: remote)
                    }
                    .onDisappear { transcript.deactivate(chatHost) }
                    .id(key)
            }
        }
        .onReceive(NSWorkspace.shared.notificationCenter.publisher(for: NSWorkspace.willSleepNotification)) { _ in
            transcript?.sleep()
        }
        .onReceive(NSWorkspace.shared.notificationCenter.publisher(for: NSWorkspace.didWakeNotification)) { _ in
            transcript?.wake()
        }
        .sheet(item: $reviewPage) { page in
            AtlasReviewPageSheet(page: page, query: deck.query, comments: deck.reviewComments(for: page.work),
                baseURL: localDirectory.map { URL(fileURLWithPath: $0).appending(path: page.path) },
                openDeepLink: { url in
                    reviewPage = nil
                    openDeepLink(url)
                })
        }
    }

    private var switcher: SessionChatActions.ModelSwitcher {
        let key = deck.transcriptKey(for: address, in: store.projection)
        return (address.machine, { refresh in
            try await deck.query.harnessCatalog(machine: address.machine, refresh: refresh)
        }, { agent, confirmed in
            try await deck.query.switchSession(id: address.id, task: key.task, machine: key.machineId,
                                               agent: agent, confirmRestart: confirmed)
        })
    }

    private func chat(_ transcript: SessionTranscriptStore) -> some View {
        let query = deck.query
        let key = deck.transcriptKey(for: address, in: store.projection)
        let remote = address.machine != store.localMachineId
        // Task-file reads follow the Work's checkout. A companion Session's
        // transcript and turn snapshots still belong to its reporting Machine.
        let filesWork: WorkId? = if key.machineId == nil || (!remote && checkout?.workId == work
            && work.flatMap({ store.projection.work($0)?.owner }) == nil) {
            key.task.map(WorkId.init)
        } else {
            nil
        }
        let directory = localDirectory
        let checkout = self.checkout.map { WorkspaceIdentity(machineId: address.machine, worktree: $0.path) }
        let comments = filesWork.map { deck.reviewComments(for: $0) }
        let prefixes = work.flatMap { store.projection.work($0)?.tracker?.identifier }
            .flatMap { $0.split(separator: "-").first }.map { Set([String($0)]) } ?? []
        let reply: SessionChatActions.CheckpointReply?
        if let work {
            reply = { request, requestID in try await store.reply(request, work: work, requestID: requestID) }
        } else {
            reply = nil
        }
        let attachImage: SessionChatActions.AttachImage = { payload in
            if let directory {
                guard localDirectory == directory else {
                    throw RegistryQueryError("The Session’s local checkout changed.")
                }
                return try await payload.save(in: directory)
            }
            guard transcript.model.awaitingFirstLive == nil else {
                throw RegistryQueryError("Wait for the Machine to wake before attaching images.")
            }
            return try await payload.upload(session: key.sessionId, task: key.task, machine: key.machineId, using: query)
        }
        let runShell: SessionChatActions.RunShell?
        if let directory {
            runShell = { command in
                guard localDirectory == directory else {
                    throw RegistryQueryError("The Session’s local checkout changed.")
                }
                return try await ChatShellRunner.run(command, directory: directory)
            }
        } else {
            runShell = nil
        }
        let fork: SessionChatActions.ForkTurn?
        if remote {
            fork = nil
        } else {
            fork = { afterOID in try await query.forkTurn(session: key.sessionId, afterOID: afterOID) }
        }
        return VStack(spacing: 0) {
            if let failure = transcript.pagingFailure {
                FailureLine("Could not load more transcript.", machine: failure).padding(Spacing.sm)
            }
            SessionChatView(model: transcript.model, actions: SessionChatActions(
                steer: { body, requestID, delivery in
                    let route: String? = if remote, key.task == nil, let repository {
                        try await query.repoPath(id: repository.rawValue)
                    } else {
                        nil
                    }
                    return try await transcript.steer(body: body, requestID: requestID, delivery: delivery,
                                                      directoryOverride: route)
                },
                loadEarlier: { Task { await transcript.loadEarlier() } },
                loadMore: { key in Task { await transcript.loadMore(key) } },
                retry: transcript.retry,
                openTerminal: presentation.canOpenTerminal ? {
                    deck.setMode(.tui, for: address, model: transcript.model)
                    focus(true)
                } : nil,
                openReference: openReference,
                openDeepLink: openDeepLink,
                reviewComments: comments,
                readPage: filesWork.map { work in
                    { path, maxBytes in try await query.taskFile(issue: work.rawValue, path: path, maxBytes: maxBytes) }
                },
                openPage: filesWork.map { work in
                    { path in
                        reviewPage = .init(work: work, path: path, remote: remote, repository: repository)
                    }
                },
                readTurnDiffs: {
                    try await query.sessionTurnDiffs(session: key.sessionId, task: key.task, machine: key.machineId)
                },
                readPatch: filesWork.map { work in
                    { before, after in
                        try await query.taskDiff(issue: work.rawValue, path: nil, base: before, head: after)
                    }
                },
                completions: { trigger in
                    switch trigger.kind {
                    case .file:
                        return await completions.files(matching: trigger.query, task: filesWork?.rawValue,
                                                       checkout: checkout, query: query)
                    case .work:
                        return SessionChatCompletions.atlasWork(matching: trigger.query,
                            works: store.projection.entries(.all).lazy.map(\.work), pullRequest: self.checkout?.pullRequest)
                    case .skill:
                        guard let checkout, directory != nil else {
                            return ChatCompletions([], note: "Skill completion needs a local checkout.")
                        }
                        return await completions.skills(matching: trigger.query, checkout: checkout)
                    }
                },
                completionCheckout: checkout,
                attachImage: attachImage,
                runShell: runShell,
                shellUnavailable: remote
                    ? "Shell commands run locally. This Session is on \(store.machineName(address.machine))."
                    : "Shell commands need this Session’s local checkout.",
                modelSwitcher: switcher,
                checkpointReply: reply,
                forkTurn: fork
            ), waitingInTerminal: deck.waitingInTerminal(for: address), referencePrefixes: prefixes,
                showsComposer: !presentation.isEndedHeadless, checkpoint: checkpoint,
                checkpointShortcuts: focused)
            .environment(\.extendsDiffSelection, { NSEvent.modifierFlags.contains(.shift) })
        }
        .simultaneousGesture(TapGesture().onEnded { focus(false) })
    }

    private var checkout: Workspace? {
        guard let id = presentation.reading?.workspaceId,
              let report = store.projection.workspace(.workspace(machineId: address.machine, id: id)),
              report.value.endedAt == nil else { return nil }
        return report.value
    }

    private var repository: WorkId? {
        checkout?.repository ?? work.flatMap { id in
            if store.projection.work(id)?.isRepository == true { return id }
            return store.projection.ancestors(of: id).first(where: \.isRepository)?.id
        }
    }

    private var localDirectory: String? {
        guard address.machine == store.localMachineId, let path = checkout?.path,
              path.hasPrefix("/") else { return nil }
        var directory = ObjCBool(false)
        guard FileManager.default.fileExists(atPath: path, isDirectory: &directory), directory.boolValue else { return nil }
        return path
    }

    private func openDeepLink(_ url: URL) {
        Task {
            do { try await store.openChatLink(url, using: deck.query) }
            catch is CancellationError { }
            catch { store.notices.post(Notice(error.localizedDescription)) }
        }
    }

    private func openReference(_ reference: MarkdownReference) {
        switch reference {
        case .task(let id):
            var link = URLComponents()
            link.scheme = "loopflow"
            link.host = "work"
            link.path = "/task/\(id)"
            link.queryItems = repository.map { [URLQueryItem(name: "repository", value: $0.rawValue)] }
            if let url = link.url { openDeepLink(url) }
        case .pullRequest(let number):
            if let pr = checkout?.pullRequest, pr.number.map(UInt64.init) == number,
               let url = pr.url.flatMap(URL.init(string:)) {
                NSWorkspace.shared.open(url)
            } else {
                store.notices.post(Notice("No pull request link is available for #\(number)."))
            }
        case .file(let path, _):
            guard address.machine == store.localMachineId else {
                store.notices.post(Notice("This file is on \(store.machineName(address.machine))."))
                return
            }
            do { try AtlasStore.revealChatFile(path, relativeTo: localDirectory) }
            catch { store.notices.post(Notice(error.localizedDescription)) }
        }
    }

    private func terminal(_ transcript: SessionTranscriptStore?) -> some View {
        VStack(spacing: 0) {
            if let attachment {
                GhosttyTerminalView(workingDirectory: attachment.workingDirectory, argv: attachment.argv,
                    terminal: address.terminal, surfacePool: workspace.surfaces, isFocused: terminalFocused,
                    onSurfaceCreated: {
                        Task {
                            if let status = deck.surfaces.programStatus(for: address.terminal) {
                                deck.trackProgramStatus(status, for: address)
                            }
                        }
                    },
                    onSurfaceFailed: { message = $0 }, onFocus: { focus(true) })
                    .padding(PaneGeometry.inset)
            } else if readingAttachment {
                SessionOpeningView(screen: nil)
            } else {
                Spacer(minLength: 0)
            }
            if let transcript, let session = transcript.model.session {
                HStack(spacing: Spacing.sm) {
                    HarnessModelSwitcherView(model: transcript.model, session: session, switcher: switcher,
                                             connected: transcript.model.awaitingFirstLive == nil, compact: compactTerminalSwitcher)
                    HarnessModelSwitchFeedback(model: transcript.model).lineLimit(1)
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, Spacing.sm)
                .frame(height: 28)
                .background(theme.palette.stage)
                .onGeometryChange(for: Bool.self) { $0.size.width < 640 } action: { compactTerminalSwitcher = $0 }
                .accessibilityIdentifier("terminal-model-dock")
            }
        }
        .task {
            guard attachment == nil else { return }
            readingAttachment = true
            defer { if !Task.isCancelled { readingAttachment = false } }
            do {
                let result = try await deck.attachment(for: address, from: store)
                try Task.checkCancellation()
                attachment = result
                message = result == nil ? "Terminal attachment unavailable. Use Open in… to try another viewer." : nil
            } catch {
                if !Task.isCancelled { message = error.localizedDescription }
            }
        }
        .onDisappear { message = nil }
    }
}

private struct AtlasReviewPageSheet: View {
    struct Page: Hashable, Identifiable {
        let work: WorkId
        let path: String
        let remote: Bool
        let repository: WorkId?
        var id: Self { self }
    }

    let page: Page
    let query: RegistryQuery
    let comments: ReviewComments
    let baseURL: URL?
    let openDeepLink: @MainActor (URL) -> Void
    @Environment(\.dismiss) private var dismiss
    @Environment(\.palette) private var palette
    @State private var html: String?
    @State private var failure: String?
    @State private var attempt = 0

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text(verbatim: (page.path as NSString).lastPathComponent).font(Typography.textStrong)
                Spacer()
                Button("Close") { dismiss() }.keyboardShortcut(.cancelAction)
            }
            .padding(Spacing.sm)
            Divider()
            if let html {
                let bridge = html.contains(ReviewPageBridge.stamp)
                    ? TaskHTMLBridge(comments: comments, path: page.path, localDirectoryOverride: {
                        guard page.remote else { return nil }
                        guard let repository = page.repository else {
                            throw RegistryQueryError("This operation needs a local repository checkout.")
                        }
                        return try await query.repoPath(id: repository.rawValue)
                    }) : nil
                TaskHTMLView(html: html, baseURL: baseURL, bridge: bridge, onOpenDeepLink: openDeepLink)
            } else if let failure {
                StateView("Review page unavailable", sentence: failure) {
                    Button("Retry") { attempt += 1 }
                }
            } else {
                ProgressView("Reading review page…").frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .frame(minWidth: 640, idealWidth: 960, minHeight: 460, idealHeight: 700)
        .background(palette.stage)
        .task(id: attempt) {
            failure = nil
            do {
                let snapshot = try await query.taskFile(issue: page.work.rawValue, path: page.path)
                try Task.checkCancellation()
                guard let content = snapshot.content else { throw RegistryQueryError("The page has no readable HTML.") }
                html = content
            } catch {
                if !Task.isCancelled { failure = error.localizedDescription }
            }
        }
    }
}

struct AtlasTerminalStrip: View {
    let presence: SessionStatus
    let viewers: Viewers?
    let machine: String?
    @Binding var layout: AtlasPageLayout
    var mode: SessionChatStateStore.Mode? = nil
    var model: SessionChatModel? = nil
    var modeShortcut = false
    var switchMode: (SessionChatStateStore.Mode) -> Void = { _ in }
    let open: (AtlasTerminalViewer) -> Void
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density

    var body: some View {
        HStack(spacing: Spacing.sm) {
            Text(presence.title).scaledPaneTitle()
                .lineLimit(1)
                .layoutPriority(1)
                .help(presence.title)
            if let machine {
                Text(machine).lineLimit(1).foregroundStyle(palette.textSecondary)
            }
            Spacer(minLength: 0)
            if let mode {
                if mode == .chat, let model { ChatLiveTailToggle(model: model) }
                HStack(spacing: Spacing.xs) {
                    modeTab(.chat, "Chat", current: mode)
                    modeTab(.tui, "Terminal", current: mode)
                }
                .fixedSize()
            }
            Menu {
                AtlasPageLayoutPicker(layout: $layout)
                Divider()
                Menu("Open in…") {
                    ForEach(AtlasTerminalViewer.allCases, id: \.self) { viewer in
                        Button("Open in \(viewer.rawValue)") { open(viewer) }
                    }
                }
                if let viewers {
                    let count = viewers.viewerCount
                    let views = "\(count) \(count == 1 ? "view" : "views")"
                    Divider()
                    Text(viewers.sizeOwner.map { "Sized by \($0) · \(views)" } ?? views)
                }
            } label: {
                Image(systemName: "ellipsis").frame(width: HitTarget.minimum)
            }
            .menuStyle(.borderlessButton)
            .menuIndicator(.hidden)
            .fixedSize()
            .accessibilityLabel("Pane options")
            .accessibilityIdentifier("atlas-terminal-options")
        }
        .font(Typography.meta)
        .frame(height: density.stripHeight)
        .padding(.horizontal, PaneGeometry.inset)
        .contentShape(Rectangle())
    }

    @ViewBuilder
    private func modeTab(_ target: SessionChatStateStore.Mode, _ label: String, current: SessionChatStateStore.Mode) -> some View {
        let button = Button { switchMode(target) } label: {
            Text(label).padding(.horizontal, Spacing.xs).padding(.vertical, Spacing.xxs)
                .tabSelection(current == target, palette: palette)
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(current == target ? .isSelected : [])
        if modeShortcut && current != target {
            button.keyboardShortcut("g", modifiers: [.command, .shift])
                .help("Switch to \(label) (⌘⇧G)")
        } else {
            button
        }
    }
}
