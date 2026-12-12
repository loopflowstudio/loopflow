import AppKit
import Loopflow
import SwiftUI

private typealias Address = WorkTreeProjection.SessionAddress

private extension Address {
    var paneId: String { "\(machine)/\(id)" }
    var terminal: TerminalIdentity { .session(id, machineId: machine) }
}

/// The window keeps pane layouts, but only visible TUI panes keep Session viewers.
@MainActor @Observable
final class WorkSessionDeckStore {
    let surfaces = GhosttySurfacePool()
    let query: RegistryQuery
    let transcripts: SessionTranscriptRegistry
    private var terminalModes: Set<Address> = []
    private var retained: [WorkPageSelection: WorkPanes] = [:]
    private var sessionAddresses: Set<Address> = []
    private var statusSurfaces: [Address: ProgramStatusSurface] = [:]
    private var attachments: [Address: WorkTerminalAttachment] = [:]
    @ObservationIgnored private var comments: [WorkId: ReviewComments] = [:]
    @ObservationIgnored private var companions: [WorkPageSelection: WorkCompanion] = [:]

    init(query: RegistryQuery = RegistryQueryLocal.shared, transcripts: SessionTranscriptRegistry = .shared) {
        self.query = query
        self.transcripts = transcripts
    }

    func reviewComments(for work: WorkId) -> ReviewComments {
        if let existing = comments[work] { return existing }
        let review = ReviewComments()
        comments[work] = review
        return review
    }

    func companion(for selection: WorkPageSelection) -> WorkCompanion {
        if let existing = companions[selection] { return existing }
        let companion = WorkCompanion(query: query)
        companions[selection] = companion
        return companion
    }

    func presentation(for address: WorkTreeProjection.SessionAddress, reading: Session?,
                      in projection: WorkTreeProjection) -> WorkSessionPresentation? {
        guard let status = projection.sessionStatus(at: address) else { return nil }
        let work = projection.work(for: address)
        let owner = work.flatMap { projection.work($0)?.owner?.machineId }
        let key = SessionTranscriptKey(machineId: owner == address.machine ? nil : address.machine,
                                       sessionId: address.id, task: work?.rawValue)
        return WorkSessionPresentation(key: key, status: status, reading: reading,
                                        transcript: transcripts.store(for: key), mode: mode(for: address))
    }

    func mode(for address: WorkTreeProjection.SessionAddress) -> SessionChatStateStore.Mode {
        terminalModes.contains(address) ? .tui : .chat
    }

    func setMode(_ mode: SessionChatStateStore.Mode, for address: WorkTreeProjection.SessionAddress, model: SessionChatModel?) {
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
            surfaces.release(address.terminal)
            sessionAddresses.remove(address)
        }
    }

    func existingPanes(for selection: WorkPageSelection) -> WorkPanes? { retained[selection] }

    func panes(for selection: WorkPageSelection, sessions: [WorkTreeProjection.SessionAddress]) -> WorkPanes? {
        let ids = sessions.map(\.paneId)
        guard let first = ids.first else { return nil }
        let panes = retained[selection] ?? WorkPanes(multiplexer: MultiplexerStore(paneId: first), surfaces: surfaces)
        retained[selection] = panes
        panes.multiplexer.reconcile(ids)
        return panes
    }

    func attachment(for address: WorkTreeProjection.SessionAddress, from store: WorkStore) async throws -> WorkTerminalAttachment? {
        guard mode(for: address) == .tui else { return nil }
        await surfaces.retirement(of: address.terminal)?.value
        try Task.checkCancellation()
        if let attachment = attachments[address] { return attachment }
        let attachment = try await store.attachment(for: address)
        try Task.checkCancellation()
        guard mode(for: address) == .tui else { return nil }
        attachments[address] = attachment
        return attachment
    }

    func waitingInTerminal(for address: WorkTreeProjection.SessionAddress) -> String? {
        guard let report = statusSurfaces[address]?.snapshot.summary, report.state == .blocked else { return nil }
        return report.displayText
    }

    func trackProgramStatus(_ surface: ProgramStatusSurface, for address: WorkTreeProjection.SessionAddress) {
        statusSurfaces[address] = surface
    }

    func retain(_ sessions: Set<WorkTreeProjection.SessionAddress>) {
        for address in sessionAddresses.subtracting(sessions) {
            attachments.removeValue(forKey: address)
            surfaces.release(address.terminal)
            terminalModes.remove(address)
        }
        sessionAddresses = sessions
    }

    func pruneStatuses(keeping sessions: Set<WorkTreeProjection.SessionAddress>) {
        statusSurfaces = statusSurfaces.filter { sessions.contains($0.key) }
        terminalModes.formIntersection(sessions)
    }
}

@MainActor
struct WorkSessionPresentation {
    let key: SessionTranscriptKey
    let status: WorkTreeProjection.Report<SessionStatus>
    let reading: Session?
    let transcript: SessionTranscriptStore?
    let mode: SessionChatStateStore.Mode

    var address: WorkTreeProjection.SessionAddress { .init(machine: status.machine, id: status.value.id) }

    private var ended: Bool { reading?.endedAt != nil || transcript?.model.session?.isEnded == true }
    private var interactive: Bool? { reading?.interactive ?? transcript?.model.session?.interactive }
    var canOpenTerminal: Bool {
        // A recorded agent end can coexist with a live, resumable Session, and
        // a parked one wakes when its terminal opens.
        status.cachedAt == nil && WorkTreeProjection.isWakeable(status.value) && interactive == true
    }
    var showsTerminal: Bool { mode == .tui && canOpenTerminal }
    var isEndedHeadless: Bool { ended && interactive == false }
    // Chat owns the composer before the async transcript cache read finishes.
    var ownsChatComposer: Bool { !showsTerminal && !isEndedHeadless }
}

struct WorkPage: View {
    let store: WorkStore
    let selection: WorkPageSelection
    let deck: WorkSessionDeckStore
    @Environment(\.palette) private var palette
    @Environment(\.stateTitleUsesSerif) private var stateTitleUsesSerif

    @State private var readings: [Address: Session] = [:]
    @State private var errors: [Address: String] = [:]
    @State private var splitWidth: CGFloat = 0
    @State private var pendingTerminalFocus: Address?
    @State private var stageFocus: WorkStageFocus = .session
    @State private var dropHost = UUID()

    private var workspace: WorkPanes? { deck.existingPanes(for: selection) }
    private var companion: WorkCompanion { deck.companion(for: selection) }

    var body: some View {
        let layout = companion.layout
        let checkout = store.projection.checkout(for: selection)
        let candidates = store.projection.chatSessions(for: selection)
        let panes = candidates.compactMap { address -> WorkSessionPresentation? in
            let reading = readings[address]
            if case .workspace(_, let id) = selection, reading?.workspaceId != id { return nil }
            return deck.presentation(for: address, reading: reading, in: store.projection)
        }
        let sessions = panes.map(\.address)
        let multiplexer = workspace?.multiplexer
        let visibleTerminals = Set(panes.compactMap { pane -> Address? in
            guard layout != .page, pane.showsTerminal else { return nil }
            guard let multiplexer else { return pane.address }
            return multiplexer.isVisible(pane.address.paneId)
                ? pane.address : nil
        })
        let focused = sessions.first { $0.paneId == multiplexer?.focusedPaneId } ?? sessions.first
        let editable = panes.filter { pane in
            guard layout != .page, pane.ownsChatComposer else { return false }
            guard let multiplexer else { return true }
            return multiplexer.isVisible(pane.address.paneId)
        }.map(\.address)
        let composer = store.composer(for: selection)
        let preferredChat = editable.first { $0 == focused } ?? editable.first
        let dropPane = composer.pendingDrop.flatMap { drop in
            if let session = drop.session { return editable.first { $0 == session } }
            return preferredChat
        }
        let checkpoint = store.projection.workID(for: selection).flatMap { store.projection.checkpoint(for: $0) }
        let checkpointPane = checkpoint.flatMap { report in
            preferredChat?.machine == report.machine ? preferredChat
                : editable.first { $0.machine == report.machine } ?? preferredChat
        }
        let composerFocus = store.restoringVisit.focus == .composer && composer.receipt == nil
            ? checkpointPane ?? preferredChat : nil
        let pendingPane = panes.first { $0.address == pendingTerminalFocus }
        VStack(alignment: .leading, spacing: 0) {
            ForEach(candidates.filter { errors[$0] != nil && store.projection.hasWakeableSession($0) }, id: \.self) { address in
                Text("Session \(address.id) unavailable · \(errors[address] ?? "")")
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
                    .padding(.horizontal, Spacing.xxl)
            }
            let detailFocused = sessions.isEmpty || layout == .page || stageFocus == .detail
            let interactive = panes.contains { pane in
                guard layout != .page, !pane.isEndedHeadless else { return false }
                guard let multiplexer else { return true }
                return multiplexer.isVisible(pane.address.paneId)
            }
            let showsInputBar = !interactive || composer.receipt != nil
            let detail = WorkCompanionPane(store: store, selection: selection, companion: companion, deck: deck,
                hasSessions: !sessions.isEmpty, focused: detailFocused,
                didFocus: { stageFocus = .detail },
                canNote: !editable.isEmpty, open: openCompanion)
            if sessions.isEmpty || layout == .page {
                VStack(alignment: .leading, spacing: 0) {
                    detail
                    if showsInputBar {
                        WorkInputLineView(store: store, selection: selection,
                            workspaceSession: focused.flatMap { address in
                                store.projection.liveSession(at: address).map { (address, $0.title) }
                            })
                    }
                }
                .paneStage(focused: true)
                .simultaneousGesture(TapGesture().onEnded { stageFocus = .detail })
            } else if let workspace {
                let stagedDetail = detail
                    .paneStage(focused: detailFocused)
                    .simultaneousGesture(TapGesture().onEnded { stageFocus = .detail })
                let deckView = sessionDeck(workspace, panes: panes, checkpoint: checkpoint,
                                           checkpointPane: checkpointPane, dropPane: dropPane, composerFocus: composerFocus)
                VStack(alignment: .leading, spacing: 0) {
                    // Keep the Chat subtree mounted when a card reveals the companion.
                    RatioSplit(axis: .vertical, ratio: companion.splitRatio,
                               update: { companion.splitRatio = $0 }, showsSecond: layout == .both) {
                        deckView.environment(\.stateTitleUsesSerif, layout == .session && stateTitleUsesSerif)
                    } second: { stagedDetail }
                        .onGeometryChange(for: CGFloat.self, of: { $0.size.width }) { splitWidth = $0 }
                    if showsInputBar {
                        WorkInputLineView(store: store, selection: selection,
                            workspaceSession: focused.flatMap { address in
                                store.projection.liveSession(at: address).map { (address, $0.title) }
                            })
                    }
                }
            }
        }
        .onChange(of: checkout, initial: true) { _, checkout in
            companion.follow(checkout)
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
            _ = deck.panes(for: selection, sessions: current)
            restoreTerminalFocus(in: pendingPane)
        }
        .onChange(of: visibleTerminals, initial: true) { _, current in
            if store.canvas.selection == selection { deck.retain(current) }
        }
        .onChange(of: composerFocus, initial: true) { _, address in
            if let address { workspace?.multiplexer.setFocusedPane(address.paneId) }
        }
        .onChange(of: preferredChat, initial: true) { _, address in
            composer.offerChatDropTarget(address, host: dropHost)
        }
        .onDisappear { composer.offerChatDropTarget(nil, host: dropHost) }
        .onChange(of: store.navigationGeneration, initial: true) { _, _ in
            guard store.canvas.selection == selection else { return }
            let focus = store.restoringVisit.focus
            stageFocus = focus == .page && layout != .session ? .detail : focus == .composer ? .composer : .session
            if case .terminal(let address) = focus {
                pendingTerminalFocus = address
                restoreTerminalFocus(in: panes.first { $0.address == address })
            } else {
                pendingTerminalFocus = nil
            }
        }
    }

    private func openCompanion(_ view: WorkCompanionView) {
        companion.follow(store.projection.checkout(for: selection))
        companion.open(view, splitWidth: splitWidth)
    }

    private func restoreTerminalFocus(in pane: WorkSessionPresentation?) {
        guard let pane, let workspace else { return }
        let address = pane.address
        guard pendingTerminalFocus == address,
              store.restoringVisit.focus == .terminal(address),
              workspace.multiplexer.layout.paneIds.contains(address.paneId) else { return }
        guard companion.layout != .page else { return }
        workspace.multiplexer.setFocusedPane(address.paneId)
        pendingTerminalFocus = nil
        if pane.showsTerminal {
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

enum WorkPageLayout: String, CaseIterable {
    case both = "Page + Session"
    case session = "Session"
    case page = "Page"
}

struct WorkPageLayoutPicker: View {
    @Binding var layout: WorkPageLayout

    var body: some View {
        Picker("Page layout", selection: $layout) {
            ForEach(WorkPageLayout.allCases, id: \.self) { Text($0.rawValue).tag($0) }
        }
    }
}

private extension WorkPage {
    func sessionDeck(_ workspace: WorkPanes, panes: [WorkSessionPresentation], checkpoint: WorkTreeProjection.Report<Checkpoint>?,
                     checkpointPane: Address?, dropPane: Address?, composerFocus: Address?) -> some View {
        @Bindable var companion = companion
        let byPane = Dictionary(uniqueKeysWithValues: panes.map { ($0.address.paneId, $0) })
        return VStack(spacing: 0) {
            let collapsed = workspace.multiplexer.collapsedPaneIds
            if !collapsed.isEmpty {
                Menu("Show pane") {
                    ForEach(panes.filter { collapsed.contains($0.address.paneId) }, id: \.address) { pane in
                        Button(pane.status.value.title) { focus(pane.address, terminal: pane.showsTerminal, in: workspace) }
                    }
                }
                .fixedSize()
                .frame(maxWidth: .infinity, alignment: .trailing)
                .padding(.trailing, Spacing.sm)
            }
            WorkspacePaneLayout(panes: workspace, isFocused: stageFocus != .detail) { paneId, focused in
                if let presentation = byPane[paneId] {
                    let address = presentation.address
                    WorkSessionPane(store: store, deck: deck, workspace: workspace,
                        presentation: presentation, checkpoint: address == checkpointPane ? checkpoint : nil,
                        selection: selection, work: store.projection.workID(for: selection),
                        dropComposer: address == dropPane ? store.composer(for: selection) : nil, layout: $companion.layout,
                        focused: focused, terminalFocused: focused && stageFocus == .session,
                        composerFocus: address == composerFocus ? store.navigationGeneration : nil,
                        focus: { terminal in focus(address, terminal: terminal, in: workspace) },
                        openCompanion: openCompanion)
                }
            }
        }
    }

    func focus(_ address: Address, terminal: Bool, in workspace: WorkPanes) {
        workspace.multiplexer.setFocusedPane(address.paneId)
        if terminal { workspace.surfaces.focus(address.terminal) }
        store.noteFocus(.terminal(address), on: .page(selection))
        stageFocus = .session
    }
}

/// Which companion pane holds the lit stage and keyboard focus.
enum WorkStageFocus { case session, composer, detail }

private struct WorkSessionPane: View {
    let store: WorkStore
    let deck: WorkSessionDeckStore
    let workspace: WorkPanes
    let presentation: WorkSessionPresentation
    let checkpoint: WorkTreeProjection.Report<Checkpoint>?
    let selection: WorkPageSelection
    let work: WorkId?
    let dropComposer: WorkComposer?
    @Binding var layout: WorkPageLayout
    let focused: Bool
    let terminalFocused: Bool
    let composerFocus: Int?
    let focus: (Bool) -> Void
    let openCompanion: (WorkCompanionView) -> Void
    @Environment(\.theme) private var theme
    @Environment(\.paneWindowVisible) private var windowVisible
    @State private var chatHost = UUID()
    @State private var compactTerminalSwitcher = true
    @State private var attachment: WorkTerminalAttachment?
    @State private var readingAttachment = true
    @State private var message: String?
    @State private var completions = SessionChatCompletions()
    @State private var reviewPage: WorkReviewPageSheet.Page?

    private var address: Address { presentation.address }
    private var remote: Bool { address.machine != store.localMachineId }

    private func switchMode(_ mode: SessionChatStateStore.Mode) {
        deck.setMode(mode, for: address, model: presentation.transcript?.model)
        focus(mode == .tui)
    }

    var body: some View {
        let key = presentation.key
        let transcript = presentation.transcript
        let showsTerminal = presentation.showsTerminal
        let visibility: SessionTranscriptStore.Presentation = !windowVisible ? .covered : showsTerminal ? .terminal : .chat
        VStack(spacing: 0) {
            WorkTerminalStrip(presence: presentation.status.value, viewers: presentation.reading?.viewers,
                machine: remote ? store.machineName(address.machine) : nil,
                crumb: repository.flatMap { store.projection.work($0) }.map { $0.shortName ?? $0.title },
                key: work.flatMap { store.projection.work($0)?.shortName }, layout: $layout,
                mode: presentation.canOpenTerminal ? presentation.mode : nil,
                model: transcript?.model, modeShortcut: focused, focused: focused,
                switchMode: switchMode) { viewer in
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
                .disabled(!workspace.multiplexer.canHide)
                Button("Hide pane") { workspace.setCollapsed(paneId: address.paneId, collapsed: true) }
                    .disabled(!workspace.multiplexer.canHide)
            }
            Rectangle().fill(focused ? theme.palette.stageEdge : .clear).frame(height: Mark.hairline)
            if let message {
                Text(message).font(Typography.meta).padding(Spacing.xs)
            }
            if showsTerminal {
                terminal(transcript)
            } else if let transcript {
                chat(transcript)
                    .task(id: dropComposer?.busy == false ? dropComposer?.pendingDrop : nil) {
                        await dropComposer?.consumePendingDrop(into: transcript.model, at: address, beside: checkpoint?.value)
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
        .paneStage(focused: focused)
        .task(id: key) { await deck.transcripts.open(key, query: deck.query) }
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
            WorkReviewPageSheet(page: page, query: deck.query, comments: deck.reviewComments(for: page.checkout.work),
                openDeepLink: { url in
                    reviewPage = nil
                    openDeepLink(url)
                })
        }
    }

    private var switcher: SessionChatActions.ModelSwitcher {
        let key = presentation.key
        return (address.machine, { refresh in
            try await deck.query.harnessCatalog(machine: address.machine, refresh: refresh)
        }, { agent, confirmed in
            try await deck.query.switchSession(id: address.id, task: key.task, machine: key.machineId,
                                               agent: agent, confirmRestart: confirmed)
        })
    }

    private func chat(_ transcript: SessionTranscriptStore) -> some View {
        let prefixes = work.flatMap { store.projection.work($0)?.tracker?.identifier }
            .flatMap { $0.split(separator: "-").first }.map { Set([String($0)]) } ?? []
        return VStack(spacing: 0) {
            if let failure = transcript.pagingFailure {
                FailureLine("Could not load more transcript.", machine: failure).padding(Spacing.sm)
            }
            SessionChatView(model: transcript.model, actions: chatActions(for: transcript),
                waitingInTerminal: deck.waitingInTerminal(for: address), referencePrefixes: prefixes,
                showsComposer: !presentation.isEndedHeadless, checkpoint: checkpoint?.value,
                checkpointShortcuts: focused,
                commandBarHeader: focused ? AnyView(WorkCommandSlipView(store: store)) : nil,
                stageFocused: focused)
            .environment(\.extendsDiffSelection, { NSEvent.modifierFlags.contains(.shift) })
        }
        .simultaneousGesture(TapGesture().onEnded { focus(false) })
    }

    private func chatActions(for transcript: SessionTranscriptStore) -> SessionChatActions {
        let query = deck.query
        let key = presentation.key
        let files = store.projection.checkout(for: selection)
        // Turn commits live in the Session's checkout and may be absent on other Machines.
        let turnCheckout = files.flatMap { files in
            files.machine == address.machine && files.workspace == self.checkout?.id ? files : nil
        }
        let directory = localDirectory
        let checkout = self.checkout.map { WorkspaceIdentity(machineId: address.machine, worktree: $0.path) }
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
        let runShell = directory.map { directory -> SessionChatActions.RunShell in
            { command in
                guard localDirectory == directory else {
                    throw RegistryQueryError("The Session’s local checkout changed.")
                }
                return try await ChatShellRunner.run(command, directory: directory)
            }
        }
        return SessionChatActions(
            steer: { body, requestID, delivery in
                try await transcript.steer(body: body, requestID: requestID, delivery: delivery)
            },
            loadEarlier: { Task { await transcript.loadEarlier() } },
            loadMore: { key in Task { await transcript.loadMore(key) } },
            retry: transcript.retry,
            openTerminal: presentation.canOpenTerminal ? { switchMode(.tui) } : nil,
            openReference: openReference,
            openDeepLink: openDeepLink,
            reviewComments: work.map(deck.reviewComments),
            readPage: files.map { files in
                { path, maxBytes in
                    try await query.workspaceFile(files.workspace, machine: files.machine, path: path, maxBytes: maxBytes)
                }
            },
            openPage: files.map { files in
                { path in
                    let report = store.projection.workspace(.workspace(machineId: files.machine, id: files.workspace))
                    let remote = files.machine != store.localMachineId
                    reviewPage = .init(checkout: files, path: path, remote: remote,
                        repository: report?.value.repository, directory: remote ? nil : report?.value.path)
                }
            },
            readTurnDiffs: {
                try await query.sessionTurnDiffs(session: key.sessionId, task: key.task, machine: key.machineId)
            },
            readPatch: turnCheckout.map { checkout in
                { before, after in
                    try await query.workDiff(work: checkout.work, base: before, head: after, machine: checkout.machine)
                }
            },
            openChanges: turnCheckout.map { checkout in
                { before, after in
                    guard store.projection.checkout(for: selection) == checkout else { return }
                    openCompanion(.changes(.turn(before: before, after: after)))
                }
            },
            completions: { trigger in
                switch trigger.kind {
                case .file:
                    return await completions.files(matching: trigger.query, key: files) { text in
                        guard let files else { throw CancellationError() }
                        return try await query.workspaceFind(files.workspace, machine: files.machine, query: text)
                    }
                case .work:
                    return SessionChatCompletions.work(matching: trigger.query,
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
            checkpointReply: work.flatMap { work in
                checkpoint.map { report -> SessionChatActions.CheckpointReply in
                    { request, id in try await store.reply(request, work: work, machine: report.machine, requestID: id) }
                }
            },
            forkTurn: remote ? nil : forkTurn
        )
    }

    private func forkTurn(afterOID: String) async throws -> TurnFork {
        try await deck.query.forkTurn(session: address.id, task: work?.rawValue, machine: nil, afterOID: afterOID)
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

    private func openTerminalLink(_ link: TerminalHyperlink) {
        switch link {
        case .defaultApp(let url):
            if !NSWorkspace.shared.open(url) { store.notices.post(Notice("No app could open the link.")) }
        case .externalScheme(let url):
            store.notices.post(Notice("Terminal links cannot start apps. Open it yourself: \(url.absoluteString)"))
        case .work(let url):
            openDeepLink(url)
        case .file(let file):
            // A path in a remote Session names a file on that Machine.
            guard address.machine == store.localMachineId else {
                store.notices.post(Notice("This file is on \(store.machineName(address.machine))."))
                return
            }
            // Reveal rather than launch, so a replaced or command-bearing file never executes.
            do { NSWorkspace.shared.activateFileViewerSelecting([try file.openableURL()]) }
            catch { store.notices.post(Notice(error.localizedDescription)) }
        case .refused(let reason):
            store.notices.post(Notice(reason))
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
            do { try WorkStore.revealChatFile(path, relativeTo: localDirectory) }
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
                    onSurfaceFailed: { message = $0 }, onFocus: { focus(true) },
                    onOpenLink: openTerminalLink)
                    .padding(PaneGeometry.inset)
            } else if readingAttachment {
                SessionOpeningView(screen: nil)
            } else {
                Spacer(minLength: 0)
            }
            if let transcript, let session = transcript.model.session {
                VStack(spacing: 0) {
                    if focused { WorkCommandSlipView(store: store).padding(.horizontal, Spacing.sm) }
                    HStack(spacing: Spacing.sm) {
                        HarnessModelSwitcherView(model: transcript.model, session: session, switcher: switcher,
                                                 connected: transcript.model.awaitingFirstLive == nil, compact: compactTerminalSwitcher)
                        HarnessModelSwitchFeedback(model: transcript.model).lineLimit(1)
                        Spacer(minLength: 0)
                    }
                    .padding(.horizontal, Spacing.sm)
                    .frame(height: 28)
                    .onGeometryChange(for: Bool.self) { $0.size.width < 640 } action: { compactTerminalSwitcher = $0 }
                    .accessibilityIdentifier("terminal-model-dock")
                }
                .background(focused ? theme.palette.commandBarBase : .clear)
                .overlay(alignment: .top) {
                    Rectangle().fill(focused ? theme.palette.stageEdge : .clear).frame(height: Mark.hairline)
                }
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

private struct WorkReviewPageSheet: View {
    struct Page: Hashable, Identifiable {
        let checkout: WorkCheckout
        let path: String
        let remote: Bool
        let repository: WorkId?
        let directory: String?
        var id: Self { self }
    }

    let page: Page
    let query: RegistryQuery
    let comments: ReviewComments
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
                        return try await query.repositoryPath(repository.rawValue)
                    }) : nil
                TaskHTMLView(html: html,
                    baseURL: page.directory.map { URL(fileURLWithPath: $0).appending(path: page.path) },
                    bridge: bridge, onOpenDeepLink: openDeepLink)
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
                let snapshot = try await query.workspaceFile(page.checkout.workspace, machine: page.checkout.machine,
                                                             path: page.path)
                try Task.checkCancellation()
                guard let content = snapshot.content else { throw RegistryQueryError("The page has no readable HTML.") }
                html = content
            } catch {
                if !Task.isCancelled { failure = error.localizedDescription }
            }
        }
    }
}

struct WorkTerminalStrip: View {
    let presence: SessionStatus
    let viewers: Viewers?
    let machine: String?
    var crumb: String? = nil
    var key: String? = nil
    @Binding var layout: WorkPageLayout
    var mode: SessionChatStateStore.Mode? = nil
    var model: SessionChatModel? = nil
    var modeShortcut = false
    var focused = false
    var switchMode: (SessionChatStateStore.Mode) -> Void = { _ in }
    let open: (WorkTerminalViewer) -> Void
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @AppStorage(UserDefaults.chatActivityKey) private var activity = ChatActivity.grouped

    var body: some View {
        HStack(spacing: Spacing.sm) {
            if let crumb {
                Text(verbatim: crumb + " /").lineLimit(1).foregroundStyle(palette.textSecondary)
            }
            if let key {
                Text(verbatim: key).font(Typography.metaMono).lineLimit(1)
                    .foregroundStyle(focused ? palette.text : palette.textSecondary)
            }
            Text(presence.title).scaledPaneTitle()
                .lineLimit(1)
                .foregroundStyle(palette.textSecondary)
                .layoutPriority(1)
                .help(presence.title)
            if let machine {
                Text(machine).lineLimit(1).foregroundStyle(palette.textSecondary)
            }
            Spacer(minLength: 0)
            if let mode {
                if mode == .chat, let model {
                    DropdownMenu("Activity: \(activity.rawValue)") {
                        ChatActivityPicker()
                        ChatLiveTailToggle(model: model)
                    }
                    .accessibilityIdentifier("work-activity-menu")
                }
                SegmentedSwitch(
                    items: [.init(.chat, "Chat"), .init(.tui, "TUI")],
                    selection: mode,
                    compact: true,
                    select: switchMode
                )
                .background {
                    if modeShortcut {
                        let next: SessionChatStateStore.Mode = mode == .chat ? .tui : .chat
                        Button("") { switchMode(next) }
                            .keyboardShortcut("g", modifiers: [.command, .shift])
                            .opacity(0)
                            .allowsHitTesting(false)
                            .accessibilityHidden(true)
                    }
                }
            }
            Menu {
                WorkPageLayoutPicker(layout: $layout)
                Divider()
                Menu("Open in…") {
                    ForEach(WorkTerminalViewer.allCases, id: \.self) { viewer in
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
                Image(systemName: "ellipsis")
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
                    .frame(width: HitTarget.minimum, height: HitTarget.minimum)
                    .contentShape(Rectangle())
            }
            .menuStyle(.button)
            .buttonStyle(LoopflowButtonStyle(.quiet))
            .menuIndicator(.hidden)
            .fixedSize()
            .accessibilityLabel("Pane options")
            .accessibilityIdentifier("work-terminal-options")
        }
        .font(Typography.meta)
        .frame(height: density.stripHeight)
        .padding(.leading, density.columnInset + density.textInset)
        .padding(.trailing, PaneGeometry.inset)
        .contentShape(Rectangle())
    }
}
