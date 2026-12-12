import LoopflowDesign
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

    func focusCheckpoint(_ stop: WaitingStop, in selection: WorkPageSelection, presentations: [WorkSessionPresentation]) {
        guard let workspace = panes(for: selection, sessions: presentations.map(\.address)) else { return }
        let current = presentations.first { $0.address.paneId == workspace.multiplexer.focusedPaneId }
        let sameMachine = presentations.filter { $0.address.machine == stop.machine && !$0.isEndedHeadless }
        let destination = current.flatMap { candidate in sameMachine.contains { $0.address == candidate.address } ? candidate : nil }
            ?? sameMachine.first ?? current
        guard let destination else { return }
        setMode(.chat, for: destination.address, model: destination.transcript?.model)
        workspace.multiplexer.show(destination.address.paneId)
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

    @State private var readings: [Address: Session] = [:]
    @State private var errors: [Address: String] = [:]
    @State private var zoomed: WorkPageZoom?
    @State private var splitRatio = SplitSizing.goldenRatio
    @State private var pendingTerminalFocus: Address?
    @State private var stageFocus: WorkStageFocus = .session
    @State private var checkpointFocus: Int?
    @State private var dropHost = UUID()

    private var workspace: WorkPanes? { deck.existingPanes(for: selection) }

    var body: some View {
        let candidates = store.projection.chatSessions(for: selection)
        let panes = candidates.compactMap { address -> WorkSessionPresentation? in
            let reading = readings[address]
            if case .workspace(_, let id) = selection, reading?.workspaceId != id { return nil }
            return deck.presentation(for: address, reading: reading, in: store.projection)
        }
        let sessions = panes.map(\.address)
        let multiplexer = workspace?.multiplexer
        let visiblePanes = panes.filter { pane in
            zoomed != .brief && (multiplexer?.isVisible(pane.address.paneId) ?? (pane.address == sessions.first))
        }
        let visibleTerminals = Set(visiblePanes.filter(\.showsTerminal).map(\.address))
        let focused = sessions.first { $0.paneId == multiplexer?.focusedPaneId } ?? sessions.first
        let editable = visiblePanes.filter(\.ownsChatComposer).map(\.address)
        let composer = store.composer(for: selection)
        let preferredChat = editable.first { $0 == focused } ?? editable.first
        let dropPane = composer.pendingDrop.flatMap { drop in
            if let session = drop.session { return editable.first { $0 == session } }
            return preferredChat
        }
        let checkpoint = store.projection.workID(for: selection).flatMap { store.checkpointTarget(for: $0) }
        let checkpointPane = checkpoint.flatMap { _ in
            visiblePanes.first { $0.address == focused }?.address ?? visiblePanes.first?.address
        }
        let composerFocus = store.restoringVisit.focus == .composer && composer.receipt == nil ? dropPane ?? preferredChat : nil
        let pendingPane = panes.first { $0.address == pendingTerminalFocus }
        let sessionNotices = candidates.compactMap { address -> String? in
            guard let error = errors[address], store.projection.hasWakeableSession(address) else { return nil }
            return "Session \(address.id) unavailable · \(error)"
        }
        let work = store.projection.workID(for: selection)
        let emptySession = sessions.isEmpty && (checkpoint != nil ||
            (composer.hasDraft && work.map { store.projection.children(of: $0).isEmpty } == true))
        let pageOnly = zoomed == .brief || (!emptySession && sessions.isEmpty)
        VStack(alignment: .leading, spacing: 0) {
            let detailFocused = pageOnly || stageFocus == .detail
            let input = WorkSessionComposerView(store: store, selection: selection,
                workspaceSession: focused.flatMap { address in
                    store.projection.liveSession(at: address).map { (address, $0.title) }
                })
            let detail = Pane(isFocused: detailFocused) {
                VStack(alignment: .leading, spacing: 0) {
                    WorkDetailView(store: store, selection: selection,
                        zoomed: zoomed == .brief,
                        toggleZoom: sessions.isEmpty && !emptySession ? nil : { toggleZoom(.brief) }, focused: detailFocused,
                        sessionNotices: pageOnly ? sessionNotices : [],
                        didFocus: { stageFocus = .detail }, query: deck.query)
                    if pageOnly { input }
                }
            }
            .simultaneousGesture(TapGesture().onEnded { stageFocus = .detail })
            if pageOnly {
                detail
            } else if emptySession {
                let session = EmptyWorkSession(store: store, selection: selection, checkpoint: checkpoint,
                    focusRequest: checkpointFocus, zoomed: zoomed == .session, toggleZoom: { toggleZoom(.session) })
                if zoomed == .session { session }
                else {
                    RatioSplit(ratio: splitRatio, update: { splitRatio = $0 }) { session } second: { detail }
                }
            } else if let workspace {
                let deckView = sessionDeck(workspace, panes: panes, checkpoint: checkpoint, checkpointPane: checkpointPane,
                    dropPane: dropPane, composerFocus: composerFocus, checkpointFocus: checkpointFocus,
                    sessionNotices: sessionNotices)
                if zoomed == .session {
                    deckView
                } else {
                    RatioSplit(ratio: splitRatio, update: { splitRatio = $0 }) {
                        deckView
                    } second: { detail }
                }
            }
        }
        .background {
            if !sessions.isEmpty || emptySession {
                Button("") { toggleZoom(stageFocus == .detail ? .brief : .session) }
                    .keyboardShortcut(.return, modifiers: [.command, .shift])
                    .opacity(0)
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)
            }
            let readsAll = if case .workspace = selection { true } else { false }
            ForEach(readsAll ? candidates : visiblePanes.map(\.address), id: \.self) { address in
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
            stageFocus = focus == .page ? .detail : focus == .composer || focus == .checkpoint ? .composer : .session
            if focus == .page, zoomed == .session { zoomed = nil }
            checkpointFocus = nil
            if focus == .checkpoint, let checkpoint {
                if zoomed == .brief { zoomed = nil }
                deck.focusCheckpoint(checkpoint, in: selection, presentations: panes)
                checkpointFocus = store.navigationGeneration
            }
            if focus == .composer, let pending = composer.pendingDrop?.session,
               let pane = panes.first(where: { $0.address == pending }), !pane.isEndedHeadless {
                if zoomed == .brief { zoomed = nil }
                deck.setMode(.chat, for: pending, model: pane.transcript?.model)
                deck.panes(for: selection, sessions: sessions)?.multiplexer.show(pending.paneId)
            }
            if case .terminal(let address) = focus {
                pendingTerminalFocus = address
                restoreTerminalFocus(in: panes.first { $0.address == address })
            } else {
                pendingTerminalFocus = nil
            }
        }
    }

    private func toggleZoom(_ pane: WorkPageZoom) {
        if zoomed == pane { zoomed = nil }
        else {
            zoomed = pane
            stageFocus = pane == .brief ? .detail : .session
        }
    }

    private func restoreTerminalFocus(in pane: WorkSessionPresentation?) {
        guard let pane, let workspace else { return }
        let address = pane.address
        guard pendingTerminalFocus == address,
              store.restoringVisit.focus == .terminal(address) else { return }
        if zoomed == .brief { zoomed = nil }
        workspace.multiplexer.show(address.paneId)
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

private enum WorkPageZoom { case session, brief }

private extension WorkPage {
    func sessionDeck(_ workspace: WorkPanes, panes: [WorkSessionPresentation], checkpoint: WaitingStop?,
                     checkpointPane: Address?, dropPane: Address?, composerFocus: Address?, checkpointFocus: Int?,
                     sessionNotices: [String]) -> some View {
        let byPane = Dictionary(uniqueKeysWithValues: panes.map { ($0.address.paneId, $0) })
        return VStack(spacing: 0) {
            let noticePane = workspace.multiplexer.zoomedPaneId ?? workspace.multiplexer.visibleLayout?.paneIds.first
            WorkspacePaneLayout(panes: workspace, isFocused: stageFocus != .detail) { paneId, focused in
                if let presentation = byPane[paneId] {
                    let address = presentation.address
                    WorkSessionPane(store: store, deck: deck, workspace: workspace,
                        presentation: presentation, checkpoint: address == checkpointPane ? checkpoint : nil,
                        selection: selection, work: store.projection.workID(for: selection),
                        dropComposer: address == dropPane ? store.composer(for: selection) : nil,
                        zoomed: zoomed == .session, toggleZoom: { toggleZoom(.session) },
                        focused: focused, terminalFocused: focused && stageFocus == .session,
                        composerFocus: address == composerFocus ? store.navigationGeneration : nil,
                        checkpointFocus: address == checkpointPane ? checkpointFocus : nil,
                        sessionChoices: panes.filter { $0.address != address },
                        switchSession: { next, beside in
                            if beside { workspace.multiplexer.openBeside(next.address.paneId, from: address.paneId) }
                            else { workspace.multiplexer.show(next.address.paneId) }
                            focus(next.address, terminal: next.showsTerminal, in: workspace)
                        },
                        sessionNotices: paneId == noticePane ? sessionNotices : [],
                        focus: { terminal in focus(address, terminal: terminal, in: workspace) })
                }
            }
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
        }
    }

    func focus(_ address: Address, terminal: Bool, in workspace: WorkPanes) {
        workspace.multiplexer.setFocusedPane(address.paneId)
        if terminal { workspace.surfaces.focus(address.terminal) }
        checkpointFocus = nil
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
    let checkpoint: WaitingStop?
    let selection: WorkPageSelection
    let work: WorkId?
    let dropComposer: WorkComposer?
    let zoomed: Bool
    let toggleZoom: () -> Void
    let focused: Bool
    let terminalFocused: Bool
    let composerFocus: Int?
    let checkpointFocus: Int?
    let sessionChoices: [WorkSessionPresentation]
    let switchSession: (WorkSessionPresentation, Bool) -> Void
    let sessionNotices: [String]
    let focus: (Bool) -> Void
    @Environment(\.paneWindowVisible) private var windowVisible
    @State private var chatHost = UUID()
    @State private var steerFocus = 0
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
        Pane(isFocused: focused) {
            VStack(spacing: 0) {
                WorkSessionHeader(presence: presentation.status.value, viewers: presentation.reading?.viewers,
                    machine: remote ? store.machineName(address.machine) : nil,
                    zoomed: zoomed, toggleZoom: toggleZoom,
                    mode: presentation.canOpenTerminal ? presentation.mode : nil,
                    model: transcript?.model, focused: focused,
                    sessionSwitcher: sessionChoices.isEmpty ? nil : AnyView(sessionSwitcher),
                    terminalModel: showsTerminal ? terminalModel : nil,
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
                ForEach(sessionNotices, id: \.self) { sentence in
                    InlineCallout(sentence, tone: .available)
                        .padding(.horizontal, Spacing.paneInset)
                }
                if let message {
                    Text(message).font(Typography.meta).padding(Spacing.xs)
                }
                if showsTerminal {
                    if let model = transcript?.model {
                        HarnessModelSwitchFeedback(model: model).padding(.horizontal, Spacing.paneInset)
                    }
                    terminal()
                    if let checkpoint {
                        CheckpointCard(title: "", question: checkpoint.checkpoint.question,
                                       detail: store.machineName(checkpoint.machine)) { store.focusCheckpoint(checkpoint) }
                    }
                } else if let transcript {
                    chat(transcript)
                        .task(id: dropComposer?.busy == false ? dropComposer?.pendingDrop : nil) {
                            await dropComposer?.consumePendingDrop(into: transcript.model, at: address)
                        }
                        .onChange(of: composerFocus, initial: true) { _, request in
                            if request != nil { transcript.model.focusComposer() }
                        }
                } else {
                    if remote { StateView("Waking Machine…").frame(maxHeight: .infinity) }
                    else { ProgressView().accessibilityLabel("Reading transcript").frame(maxHeight: .infinity) }
                    if checkpoint != nil || store.composer(for: selection).receipt != nil { fallbackFooter }
                }
                if !showsTerminal && transcript != nil &&
                    (presentation.isEndedHeadless || (focused && store.composer(for: selection).receipt != nil)) {
                    fallbackFooter
                }
            }
        }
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
            WorkReviewPageSheet(page: page, query: deck.query, comments: deck.reviewComments(for: page.work),
                baseURL: localDirectory.map { URL(fileURLWithPath: $0).appending(path: page.path) },
                openDeepLink: { url in
                    reviewPage = nil
                    openDeepLink(url)
                })
        }
    }

    private var sessionSwitcher: some View {
        DropdownMenu(sessionLabel(presentation), truncates: true) {
            ForEach(sessionChoices, id: \.address) { pane in
                Button(sessionLabel(pane)) { switchSession(pane, false) }
            }
            Menu("Open beside") {
                ForEach(sessionChoices, id: \.address) { pane in
                    Button(sessionLabel(pane)) { switchSession(pane, true) }
                }
            }
        }
        .accessibilityLabel("Switch conversation")
        .accessibilityValue(sessionLabel(presentation))
        .accessibilityIdentifier("work-session-switcher")
    }

    private func sessionLabel(_ pane: WorkSessionPresentation) -> String {
        [pane.status.value.title, pane.address.machine == store.localMachineId ? nil : store.machineName(pane.address.machine)]
            .compactMap { $0 }.joined(separator: " · ")
    }

    private var terminalModel: AnyView? {
        guard let model = presentation.transcript?.model, let session = model.session else { return nil }
        return AnyView(HarnessModelSwitcherView(model: model, session: session, switcher: switcher,
                                               connected: model.awaitingFirstLive == nil, labelStyle: .icon))
    }

    private var fallbackFooter: some View {
        VStack(spacing: 0) {
            if let checkpoint, presentation.isEndedHeadless || presentation.transcript == nil {
                WorkCheckpointDock(store: store, stop: checkpoint, focusRequest: checkpointFocus) { steerFocus += 1 }
            }
            WorkSessionComposerView(store: store, selection: selection, workspaceSession: (address, presentation.status.value.title),
                              focusRequest: steerFocus, showsField: presentation.isEndedHeadless || presentation.transcript == nil)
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
                InlineCallout("Could not load more transcript.", machine: failure).padding(Spacing.sm)
            }
            SessionChatView(model: transcript.model, actions: chatActions(for: transcript),
                waitingInTerminal: deck.waitingInTerminal(for: address), referencePrefixes: prefixes,
                showsComposer: !presentation.isEndedHeadless,
                composerHeader: presentation.isEndedHeadless ? nil : checkpoint.map { stop in
                    AnyView(WorkCheckpointDock(store: store, stop: stop, focusRequest: checkpointFocus) {
                        transcript.model.focusComposer()
                    })
                },
                stageFocused: focused)
            .environment(\.extendsDiffSelection, { NSEvent.modifierFlags.contains(.shift) })
        }
        .simultaneousGesture(TapGesture().onEnded { focus(false) })
    }

    private func chatActions(for transcript: SessionTranscriptStore) -> SessionChatActions {
        let query = deck.query
        let key = presentation.key
        // Task-file reads follow the Work's checkout. A companion Session's
        // transcript and turn snapshots still belong to its reporting Machine.
        let filesWork: WorkId? = if key.machineId == nil || (!remote && checkout?.workId == work
            && work.flatMap({ store.projection.work($0)?.owner }) == nil) {
            key.task.map(WorkId.init)
        } else {
            nil
        }
        let files = filesWork.flatMap(checkoutFiles)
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
            reviewComments: filesWork.map(deck.reviewComments),
            readPage: files.map { files in
                { path, maxBytes in
                    try await query.workspaceFile(files.workspace, machine: files.machine, path: path, maxBytes: maxBytes)
                }
            },
            openPage: files.flatMap { files in filesWork.map { work in
                { path in
                    reviewPage = .init(work: work, files: files, path: path, remote: remote, repository: repository)
                }
            } },
            readTurnDiffs: {
                try await query.sessionTurnDiffs(session: key.sessionId, task: key.task, machine: key.machineId)
            },
            readPatch: filesWork.map { work in
                { before, after in
                    try await query.workDiff(work: work, base: before, head: after)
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

    /// The checkout whose files this Work reads: the Session's own when it is
    /// the Work's, else the first one a Machine reports for the Work.
    private func checkoutFiles(_ work: WorkId) -> WorkCheckoutFiles? {
        if let checkout, checkout.workId == work {
            return WorkCheckoutFiles(workspace: checkout.id, machine: address.machine)
        }
        return (store.projection.states[work] ?? []).lazy.compactMap { report in
            report.value.workspaces.first { $0.endedAt == nil }
                .map { WorkCheckoutFiles(workspace: $0.id, machine: report.machine) }
        }.first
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

    private func terminal() -> some View {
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
                    .padding(Spacing.paneInset)
            } else if readingAttachment {
                SessionOpeningView(screen: nil)
            } else {
                Spacer(minLength: 0)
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
        let work: WorkId
        let files: WorkCheckoutFiles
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
                        return try await query.repositoryPath(repository.rawValue)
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
                let snapshot = try await query.workspaceFile(page.files.workspace, machine: page.files.machine,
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

struct WorkCheckoutFiles: Hashable {
    let workspace: WorkspaceId
    let machine: String
}

struct WorkSessionHeader: View {
    let presence: SessionStatus
    let viewers: Viewers?
    let machine: String?
    var zoomed = false
    var toggleZoom: () -> Void = {}
    var mode: SessionChatStateStore.Mode? = nil
    var model: SessionChatModel? = nil
    var focused = false
    var sessionSwitcher: AnyView? = nil
    var terminalModel: AnyView? = nil
    var switchMode: @MainActor (SessionChatStateStore.Mode) -> Void = { _ in }
    let open: (WorkTerminalViewer) -> Void

    var body: some View {
        let title = [presence.title, machine].compactMap { $0 }.joined(separator: " · ")
        PaneHeader(leading: mode.map { .modes(title: title, items: [.init(.chat, "Chat"), .init(.tui, "TUI")], selection: $0) }
            ?? .label(title), focused: focused, titleControl: sessionSwitcher, select: switchMode) {
            RexIconButton(zoomed ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right",
                          zoomed ? "Restore panes (⇧⌘↩)" : "Zoom conversation (⇧⌘↩)", action: toggleZoom)
            terminalModel
            PaneOptionsMenu("Pane options") {
                if mode == .chat, let model {
                    ChatActivityPicker()
                    ChatLiveTailToggle(model: model)
                    Divider()
                }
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
            }
            .accessibilityIdentifier("work-terminal-options")
        }
        .background {
            if focused, let mode {
                let next: SessionChatStateStore.Mode = mode == .chat ? .tui : .chat
                Button("") { switchMode(next) }
                    .keyboardShortcut("g", modifiers: [.command, .shift])
                    .opacity(0)
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)
            }
        }
    }
}
