import LoopflowDesign
import AppKit
import Loopflow
import SwiftUI

private typealias Address = WorkTreeProjection.SessionAddress

private extension Address {
    var terminal: TerminalIdentity { .session(id, machineId: machine) }
}

/// The window keeps pane layouts, but only mounted TUI panes keep Session viewers.
@MainActor @Observable
final class WorkSessionDeckStore {
    let windowID = UUID()
    let surfaces = GhosttySurfacePool()
    let query: RegistryQuery
    let transcripts: SessionTranscriptRegistry
    private var terminalModes: Set<Address> = []
    private var retained: [ViewAddress.Place: WorkPanes] = [:]
    private var sessionAddresses: Set<Address> = []
    private var statusSurfaces: [Address: ProgramStatusSurface] = [:]
    private var attachments: [Address: WorkTerminalAttachment] = [:]

    init(query: RegistryQuery = RegistryQueryLocal.shared, transcripts: SessionTranscriptRegistry) {
        self.query = query
        self.transcripts = transcripts
    }

    func transcriptKey(for address: WorkTreeProjection.SessionAddress, in projection: WorkTreeProjection) -> SessionTranscriptKey {
        let work = projection.work(for: address)
        let owner = work.flatMap { projection.work($0)?.owner?.machineId }
        return SessionTranscriptKey(machineId: owner == address.machine ? nil : address.machine,
                                    sessionId: address.id, task: work)
    }

    func presentation(for address: WorkTreeProjection.SessionAddress, reading: Session?,
                      in projection: WorkTreeProjection) -> WorkSessionPresentation? {
        guard let status = projection.sessionStatus(at: address) else { return nil }
        let key = transcriptKey(for: address, in: projection)
        return WorkSessionPresentation(key: key, status: status, reading: reading,
                                        transcript: transcripts.store(for: key), mode: mode(for: address),
                                        holdsTerminal: surfaces.hasSurface(address.terminal))
    }

    func mode(for address: WorkTreeProjection.SessionAddress) -> SessionChatStateStore.Mode {
        terminalModes.contains(address) ? .tui : .chat
    }

    func setMode(_ mode: SessionChatStateStore.Mode, for address: WorkTreeProjection.SessionAddress, model: SessionChatModel?) {
        guard mode != self.mode(for: address) else { return }
        switch mode {
        case .tui:
            terminalModes.insert(address)
            if let model { surfaces.enterTerminal(address.terminal, from: model) }
        case .chat:
            terminalModes.remove(address)
            if let model { surfaces.returnToChat(address.terminal, model: model, window: windowID) }
            surfaces.release(address.terminal)
            sessionAddresses.remove(address)
        }
    }

    func existingPanes(for selection: ViewAddress.Place) -> WorkPanes? { retained[selection] }

    func panes(for selection: ViewAddress.Place, sessions: [WorkTreeProjection.SessionAddress]) -> WorkPanes? {
        guard let first = sessions.first else { return nil }
        let panes = retained[selection] ?? WorkPanes(first)
        retained[selection] = panes
        panes.reconcile(sessions)
        return panes
    }

    func focusCheckpoint(_ stop: WaitingStop, in selection: ViewAddress.Place, presentations: [WorkSessionPresentation]) {
        guard let workspace = panes(for: selection, sessions: presentations.map(\.address)) else { return }
        let current = presentations.first { $0.address == workspace.focused }
        let sameMachine = presentations.filter { $0.address.machine == stop.machine && !$0.isEndedHeadless }
        let destination = current.flatMap { candidate in sameMachine.contains { $0.address == candidate.address } ? candidate : nil }
            ?? sameMachine.first ?? current
        guard let destination else { return }
        setMode(.chat, for: destination.address, model: destination.transcript?.model)
        workspace.show(destination.address)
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
        statusSurfaces[address]?.snapshot.blockedPrompt
    }

    func trackProgramStatus(_ surface: ProgramStatusSurface, for address: WorkTreeProjection.SessionAddress) {
        statusSurfaces[address] = surface
    }

    func detach(_ address: WorkTreeProjection.SessionAddress) {
        attachments.removeValue(forKey: address)
        surfaces.release(address.terminal)
    }

    func retain(_ sessions: Set<WorkTreeProjection.SessionAddress>) {
        for address in sessionAddresses.subtracting(sessions) {
            detach(address)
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
    let holdsTerminal: Bool

    var address: WorkTreeProjection.SessionAddress { .init(machine: status.machine, id: status.value.id) }

    private var ended: Bool { reading?.endedAt != nil || transcript?.model.session?.isEnded == true }
    private var interactive: Bool? { reading?.interactive ?? transcript?.model.session?.interactive }
    var canOpenTerminal: Bool {
        // A recorded agent end can coexist with a live, resumable Session, and
        // a parked one wakes when its terminal opens.
        status.cachedAt == nil && WorkTreeProjection.isWakeable(status.value) && interactive == true
    }
    var showsTerminal: Bool { mode == .tui && (canOpenTerminal || holdsTerminal) }
    var isEndedHeadless: Bool { ended && interactive == false }
    // Chat owns the composer before the async transcript cache read finishes.
    var ownsChatComposer: Bool { !showsTerminal && !isEndedHeadless }
}

struct SessionNotice: Identifiable {
    enum Reason {
        case closed
        case failed(FailureText)
    }

    let id: WorkTreeProjection.SessionAddress
    let title: String
    let reason: Reason
    let retry: @MainActor () -> Void

    @MainActor var callout: InlineCallout<Button<Text>?> {
        let name = title.trimmingCharacters(in: .whitespacesAndNewlines)
        let subject = name.isEmpty ? "Session" : "Session “\(name)”"
        switch reason {
        case .closed:
            return InlineCallout("\(subject) feed closed", tone: .neutral) { Button<Text>?.none }
        case .failed(let error):
            return InlineCallout("\(subject) unavailable", failure: error) {
                Button("Retry", action: retry)
            }
        }
    }
}

struct WorkPage: View {
    let window: WorkWindow
    let selection: ViewAddress.Place
    private var deck: WorkSessionDeckStore { window.deck }

    private struct Feed {
        var reading: Session?
        var interruption: SessionNotice.Reason?
        var attempt = 0
    }

    @State private var feeds: [Address: Feed] = [:]
    @Environment(\.interfaceDensity) private var density
    @State private var pendingTerminalFocus: Address?
    @State private var checkpointFocus: Int?

    private var workspace: WorkPanes? { deck.existingPanes(for: selection) }

    var body: some View {
        let sessions = window.store.projection.chatSessions(for: selection)
        let panes = sessions.compactMap { address in
            deck.presentation(for: address, reading: feeds[address]?.reading, in: window.store.projection)
        }
        let mounted = WorkPanes.mounted(in: sessions, keeping: workspace?.open ?? [])
        let terminals = Set(panes.filter { $0.showsTerminal && mounted.contains($0.address) }.map(\.address))
        let composer = window.composer(for: selection)
        let work = window.store.projection.workID(for: selection)
        let checkpoint = work.flatMap { window.checkpointTarget(for: $0) }
        let pendingPane = panes.first { $0.address == pendingTerminalFocus }
        let sessionNotices = mounted.compactMap { address -> SessionNotice? in
            guard let reason = feeds[address]?.interruption,
                  let session = window.store.projection.wakeableSession(at: address) else { return nil }
            return SessionNotice(id: address, title: session.title, reason: reason) {
                feeds[address]?.attempt += 1
            }
        }
        let emptySession = sessions.isEmpty && (checkpoint != nil ||
            (composer.hasDraft && work.map { window.store.projection.children(of: $0).isEmpty } == true))
        GeometryReader { geometry in
            canvas(size: geometry.size, panes: panes, emptySession: emptySession,
                   checkpoint: checkpoint, sessionNotices: sessionNotices)
        }
        .background {
            ForEach(mounted, id: \.self) { address in
                let attempt = feeds[address]?.attempt ?? 0
                Color.clear.task(id: [attempt, window.store.observationGeneration]) { await read(address) }
            }
        }
        .onChange(of: sessions, initial: true) { _, current in
            let available = Set(current)
            feeds = feeds.filter { available.contains($0.key) }
            _ = deck.panes(for: selection, sessions: current)
            restoreTerminalFocus(in: pendingPane)
        }
        .onChange(of: terminals, initial: true) { _, current in
            if window.canvas.selection == selection { deck.retain(current) }
        }
        .onChange(of: window.navigationGeneration, initial: true) { _, _ in
            guard window.canvas.selection == selection else { return }
            let focus = window.visitFocus
            checkpointFocus = nil
            if focus == .checkpoint, let checkpoint {
                deck.focusCheckpoint(checkpoint, in: selection, presentations: panes)
                checkpointFocus = window.navigationGeneration
            }
            if case .terminal(let address) = focus {
                pendingTerminalFocus = address
                restoreTerminalFocus(in: panes.first { $0.address == address })
            } else {
                pendingTerminalFocus = nil
            }
        }
    }

    private func canvas(size: CGSize, panes: [WorkSessionPresentation], emptySession: Bool,
                        checkpoint: WaitingStop?, sessionNotices: [SessionNotice]) -> some View {
        let composer = window.composer(for: selection)
        let workspace = panes.isEmpty ? nil : self.workspace
        let conversations = (workspace?.visible ?? []).map(WorkCanvasPane.session) + (emptySession ? [.empty] : [])
        let active: WorkCanvasPane = emptySession ? .empty : workspace.map { .session($0.focused) } ?? .companion
        let dock = window.shellDock
        let shell = dock.flatMap { $0.isDocked ? WorkCanvasPane.shell($0.checkout, $0.selected) : nil }
        let focused: WorkCanvasPane = switch window.visitFocus {
        case .shell: shell ?? active
        case .companion: .companion
        default: active
        }
        let zoomed = window.state.zoomed && (!conversations.isEmpty || shell != nil)
        let layout = CanvasLayout(size: size, density: density, focused: focused.slot, zoomed: zoomed,
                                  sessionCount: conversations.count, primarySplitRatio: window.state.primarySplitRatio,
                                  sessionSplitRatio: workspace?.ratio ?? 0.5,
                                  shellHeightRatio: shell == nil ? nil : window.state.shellHeightRatio ?? 0.35)
        var mounted = (workspace?.open ?? []).map(WorkCanvasPane.session) + (emptySession ? [.empty] : []) + [.companion]
        if let dock {
            mounted += dock.mountedTabs.map { .shell(dock.checkout, $0) }
        }
        var frames = paneFrames(layout, conversations: conversations, active: active)
        if let shell { frames[shell] = layout.frames[.shell] }
        let fallback = emptySession || frames[active] == nil ? WorkCanvasPane.companion : active
        let notices = Dictionary(grouping: sessionNotices) { notice in
            let pane = WorkCanvasPane.session(notice.id)
            return frames[pane] == nil ? fallback : pane
        }
        let editable = panes.filter { frames[.session($0.address)] != nil && $0.ownsChatComposer }.map(\.address)
        let preferredChat = editable.first { $0 == workspace?.focused } ?? editable.first
        let composerFocus = window.visitFocus == .composer && composer.receipt == nil ? preferredChat : nil
        var destinations: [ModeStrip<CanvasLayout.Slot>.Item] = []
        if !conversations.isEmpty { destinations.append(.init(.conversation, "Conversation", symbol: "bubble.left")) }
        destinations.append(.init(.companion, "Companion", symbol: "doc.text"))
        if shell != nil { destinations.append(.init(.shell, "Shell", symbol: "terminal", shortcut: "⌘J")) }
        let switcher = layout.narrow && destinations.count > 1 ? AnyView(
            ModeStrip(items: destinations, selection: focused.slot) { destination in
                if destination == .companion { focusDetail() }
                else if destination == .shell { window.noteFocus(.shell, on: selection) }
                else if let workspace { focus(workspace.focused, terminal: true, in: workspace) }
                else { window.noteFocus(.composer, on: selection) }
            }
        ) : nil

        return WorkCanvasHost(mountedPanes: mounted, frames: frames, dividers: layout.dividers, resize: resize) { pane, visible in
            let lit = pane == focused
            switch pane {
            case .shell(_, let id):
                if let dock {
                    WorkShellDockView(window: window, dock: dock, id: id, focused: lit,
                                      visible: visible, destinationSwitcher: switcher)
                }
            case .companion:
                Pane(isFocused: lit, isVisible: visible) {
                    VStack(alignment: .leading, spacing: 0) {
                        let zoom: (() -> Void)? = (conversations.isEmpty && shell == nil) || layout.narrow ? nil : { toggleZoom(.companion) }
                        WorkDetailView(window: window, selection: selection, zoomed: zoomed,
                            toggleZoom: zoom, focused: lit, destinationSwitcher: switcher,
                            sessionNotices: notices[pane] ?? [],
                            didFocus: focusDetail)
                        if panes.isEmpty && !emptySession {
                            WorkSessionComposerView(window: window, selection: selection)
                        }
                    }
                }
            case .empty:
                EmptyWorkSession(window: window, selection: selection, checkpoint: checkpoint,
                    focusRequest: checkpointFocus, focused: lit, visible: visible, destinationSwitcher: switcher,
                    zoomed: zoomed, toggleZoom: { toggleZoom(pane) })
                    .simultaneousGesture(TapGesture().onEnded {
                        if visible && !lit { window.noteFocus(.composer, on: selection) }
                    })
            case .session(let address):
                if let workspace, let presentation = panes.first(where: { $0.address == address }) {
                    WorkSessionPane(window: window, workspace: workspace,
                        presentation: presentation, checkpoint: pane == active ? checkpoint : nil,
                        selection: selection, work: window.store.projection.workID(for: selection),
                        preferredChat: address == preferredChat && !composer.busy,
                        zoomed: zoomed, toggleZoom: { toggleZoom(pane) },
                        focused: lit, terminalFocused: lit && window.visitFocus != .composer && window.visitFocus != .checkpoint,
                        visible: visible, destinationSwitcher: switcher, canOpenBeside: layout.canOpenBeside,
                        composerFocus: address == composerFocus ? window.navigationGeneration : nil,
                        checkpointFocus: pane == active ? checkpointFocus : nil,
                        sessionChoices: panes.filter { $0.address != address },
                        switchSession: { next, beside in
                            if beside { workspace.openBeside(next.address, from: address) }
                            else { workspace.focus(address); workspace.show(next.address) }
                            focus(next.address, terminal: next.showsTerminal, in: workspace)
                        },
                        sessionNotices: notices[pane] ?? [],
                        focus: { terminal in focus(address, terminal: terminal, in: workspace) })
                }
            }
        }
        .onChange(of: composerFocus, initial: true) { _, address in
            if let address { workspace?.focus(address) }
        }
        .onChange(of: workspace?.hidden) { _, _ in endWorkspaceAction() }
        .onChange(of: layout.narrow, initial: true) { _, narrow in window.narrowCanvas = narrow }
        .onChange(of: zoomed) { _, _ in endWorkspaceAction() }
    }

    private func paneFrames(_ layout: CanvasLayout, conversations: [WorkCanvasPane],
                            active: WorkCanvasPane) -> [WorkCanvasPane: CGRect] {
        var frames: [WorkCanvasPane: CGRect] = [:]
        frames[.companion] = layout.frames[.companion]
        if let beside = layout.frames[.beside] {
            frames[conversations[0]] = layout.frames[.conversation]
            frames[conversations[1]] = beside
        } else if let single = layout.frames[.conversation] {
            frames[active] = single
        }
        return frames
    }

    private func resize(_ seam: CanvasLayout.Seam, ratio: Double) {
        switch seam {
        case .primary: window.state.primarySplitRatio = ratio
        case .sessions: workspace?.ratio = ratio
        case .shell: window.state.shellHeightRatio = 1 - ratio
        }
    }

    private func focusDetail() {
        window.noteFocus(.companion, on: selection)
    }

    private func toggleZoom(_ pane: WorkCanvasPane) {
        if let workspace {
            Perf.begin(Perf.retainedWorkspaceAction, window.state.zoomed ? "restore" : "focus",
                       id: "workspace", owner: workspace.performanceOwner)
        }
        switch pane {
        case .shell: window.noteFocus(.shell, on: selection)
        case .companion: focusDetail()
        case .session(let address):
            if let workspace { focus(address, terminal: true, in: workspace) }
        case .empty: window.noteFocus(.composer, on: selection)
        }
        window.state.zoomed.toggle()
    }

    private func endWorkspaceAction() {
        if let workspace {
            Perf.stateObserved(Perf.retainedWorkspaceAction, id: "workspace", owner: workspace.performanceOwner)
        }
    }

    private func restoreTerminalFocus(in pane: WorkSessionPresentation?) {
        guard let pane, let workspace else { return }
        let address = pane.address
        guard pendingTerminalFocus == address,
              window.visitFocus == .terminal(address) else { return }
        workspace.show(address)
        pendingTerminalFocus = nil
        if pane.showsTerminal {
            deck.surfaces.focus(address.terminal)
        }
    }

    private func read(_ address: Address) async {
        feeds[address]?.interruption = nil
        let interruption: SessionNotice.Reason
        do {
            for try await session in await window.store.observeSession(address) {
                guard !Task.isCancelled else { return }
                feeds[address, default: Feed()].reading = session
            }
            interruption = .closed
        } catch {
            interruption = .failed(FailureText(error))
        }
        guard !Task.isCancelled else { return }
        feeds[address, default: Feed()].interruption = interruption
    }
}

private extension WorkPage {
    func focus(_ address: Address, terminal: Bool, in workspace: WorkPanes) {
        workspace.focus(address)
        if terminal { deck.surfaces.focus(address.terminal) }
        checkpointFocus = nil
        window.noteFocus(.terminal(address), on: selection)
    }
}

enum PaneNotice {
    case openViewerFailed(FailureText)
    case insertNotesFailed(FailureText)
    case waitForTerminal

    @MainActor var callout: InlineCallout<EmptyView> {
        switch self {
        case .openViewerFailed(let error):
            InlineCallout("Could not open viewer", failure: error)
        case .insertNotesFailed(let error):
            InlineCallout("Could not insert notes", failure: error)
        case .waitForTerminal:
            InlineCallout("Wait for the terminal to open before inserting notes.", tone: .neutral)
        }
    }
}

private struct WorkSessionPane: View {
    let window: WorkWindow
    private var deck: WorkSessionDeckStore { window.deck }
    let workspace: WorkPanes
    let presentation: WorkSessionPresentation
    let checkpoint: WaitingStop?
    let selection: ViewAddress.Place
    let work: WorkId?
    let preferredChat: Bool
    let zoomed: Bool
    let toggleZoom: () -> Void
    let focused: Bool
    let terminalFocused: Bool
    let visible: Bool
    let destinationSwitcher: AnyView?
    let canOpenBeside: Bool
    let composerFocus: Int?
    let checkpointFocus: Int?
    let sessionChoices: [WorkSessionPresentation]
    let switchSession: (WorkSessionPresentation, Bool) -> Void
    let sessionNotices: [SessionNotice]
    let focus: (Bool) -> Void
    @Environment(\.paneWindowVisible) private var windowVisible
    @State private var paneID = UUID()
    @State private var steerFocus = 0
    @State private var terminalState: TerminalState = .opening
    @State private var confirmingTakeOver: ServerConnection.TakeOver?
    @State private var notice: PaneNotice?
    @State private var insertion: Task<Void, Never>?
    @State private var completions = SessionChatCompletions()

    private var address: Address { presentation.address }
    private var remote: Bool { address.machine != window.store.localMachineId }

    private func switchMode(_ mode: SessionChatStateStore.Mode) {
        if mode == .chat { cancelInsertion() }
        deck.setMode(mode, for: address, model: presentation.transcript?.model)
        focus(mode == .tui)
    }

    var body: some View {
        let key = presentation.key
        let transcript = presentation.transcript
        let showsTerminal = presentation.showsTerminal
        let host = ChatHost(window: deck.windowID, showing: showsTerminal ? .terminal : .chat, visible: windowVisible)
        Pane(isFocused: focused, isVisible: visible) {
            VStack(spacing: 0) {
                WorkSessionHeader(presence: presentation.status.value, viewers: presentation.reading?.viewers,
                    machine: remote ? window.store.machineName(address.machine) : nil,
                    zoomed: zoomed, toggleZoom: toggleZoom,
                    mode: presentation.canOpenTerminal || showsTerminal ? presentation.mode : nil,
                    model: transcript?.model, focused: focused,
                    sessionSwitcher: titleControl, narrow: destinationSwitcher != nil,
                    terminalModel: showsTerminal ? terminalModel : nil,
                    switchMode: switchMode) { viewer in
                    Task {
                        do {
                            try await window.store.openViewer(viewer, for: address)
                            notice = nil
                        } catch { notice = .openViewerFailed(FailureText(error)) }
                    }
                }
                .onTapGesture { if !focused { focus(showsTerminal) } }
                .contextMenu {
                    if destinationSwitcher == nil {
                        Button(zoomed ? "Restore panes" : "Zoom pane", action: toggleZoom)
                    }
                    if workspace.canHide {
                        Button("Hide pane") {
                            workspace.hide(address)
                            window.noteFocus(.terminal(workspace.focused), on: selection)
                        }
                    }
                }
                ForEach(sessionNotices) { interruption in
                    interruption.callout.padding([.horizontal, .top], Spacing.paneInset)
                }
                if let notice {
                    notice.callout.padding([.horizontal, .top], Spacing.paneInset)
                }
                if showsTerminal {
                    if let model = transcript?.model {
                        HarnessModelSwitchFeedback(model: model).padding(.horizontal, Spacing.paneInset)
                    }
                    terminal()
                    if let comments = window.reviewComments(for: selection), !comments.items.isEmpty {
                        let blocked = insertionBlockedReason
                        QueuedNotesLine.terminal(comments) { insertNotes(comments) }
                            .disabled(blocked != nil || insertion != nil)
                            .help(blocked ?? "")
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.horizontal, Spacing.paneInset)
                            .padding(.bottom, Spacing.xs)
                    }
                    if let checkpoint {
                        CheckpointCard(title: "", question: checkpoint.checkpoint.question,
                                       detail: window.store.machineName(checkpoint.machine)) { window.focusCheckpoint(checkpoint) }
                    }
                } else if let transcript {
                    chat(transcript)
                        .onChange(of: presentation.isEndedHeadless, initial: true) { _, ended in
                            guard ended, case .work(let id) = selection,
                                  let work = window.store.projection.work(id) else { return }
                            let target = WorkSteerTarget(.work(workId: id), title: work.title, machine: nil)
                            window.composer(for: selection).recoverDraft(from: transcript, to: target)
                        }
                        .onChange(of: preferredChat, initial: true) { _, preferred in
                            if preferred { try? window.composer(for: selection).moveDraft(to: transcript) }
                        }
                        .onChange(of: composerFocus, initial: true) { _, request in
                            if request != nil { transcript.model.focusComposer() }
                        }
                } else {
                    if remote { StateView("Waking Machine…").frame(maxHeight: .infinity) }
                    else { ProgressView().accessibilityLabel("Reading transcript").frame(maxHeight: .infinity) }
                    if checkpoint != nil || window.composer(for: selection).receipt != nil { fallbackFooter }
                }
                if !showsTerminal && transcript != nil &&
                    (presentation.isEndedHeadless || (focused && window.composer(for: selection).receipt != nil)) {
                    fallbackFooter
                }
                if workspace.focused == address, let work {
                    WorkAgentsDrawer(window: window, scope: work)
                }
            }
        }
        .task(id: key) { await deck.transcripts.open(key, query: deck.query) }
        .background {
            if let transcript {
                Color.clear
                    .onChange(of: host, initial: true) {
                        transcript.activate(paneID, as: host, remote: remote)
                    }
                    .onChange(of: remote) {
                        transcript.activate(paneID, as: host, remote: remote)
                    }
                    .onDisappear { transcript.deactivate(paneID) }
                    .id(key)
            }
        }
        .onReceive(NSWorkspace.shared.notificationCenter.publisher(for: NSWorkspace.willSleepNotification)) { _ in
            transcript?.sleep()
        }
        .onReceive(NSWorkspace.shared.notificationCenter.publisher(for: NSWorkspace.didWakeNotification)) { _ in
            transcript?.wake()
        }
    }

    private var titleControl: AnyView? {
        guard destinationSwitcher != nil || !sessionChoices.isEmpty else { return nil }
        return AnyView(HStack(spacing: Spacing.sm) {
            destinationSwitcher
            if !sessionChoices.isEmpty { sessionSwitcher }
        })
    }

    private var sessionSwitcher: some View {
        DropdownMenu(sessionLabel(presentation), truncates: true) {
            ForEach(sessionChoices, id: \.address) { pane in
                Button(sessionLabel(pane)) { switchSession(pane, false) }
            }
            if canOpenBeside {
                Menu("Open beside") {
                    ForEach(sessionChoices, id: \.address) { pane in
                        Button(sessionLabel(pane)) { switchSession(pane, true) }
                    }
                }
            }
        }
        .accessibilityLabel("Switch conversation")
        .accessibilityValue(sessionLabel(presentation))
        .accessibilityIdentifier("work-session-switcher")
    }

    private func sessionLabel(_ pane: WorkSessionPresentation) -> String {
        [pane.status.value.title, pane.address.machine == window.store.localMachineId ? nil : window.store.machineName(pane.address.machine)]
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
                WorkCheckpointDock(store: window.store, notices: window.notices, stop: checkpoint, focusRequest: checkpointFocus) { steerFocus += 1 }
            }
            WorkSessionComposerView(window: window, selection: selection, workspaceSession: (address, presentation.status.value.title),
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
        let generation = window.navigationGeneration
        let prefixes = work.flatMap { window.store.projection.work($0)?.tracker?.identifier }
            .flatMap { $0.split(separator: "-").first }.map { Set([String($0)]) } ?? []
        return VStack(spacing: 0) {
            if let warning = transcript.draftFile.warning {
                InlineCallout(warning, tone: .warning) {
                    Button("Retry", action: transcript.draftFile.retryStorage)
                }.padding([.horizontal, .top], Spacing.paneInset)
            }
            if let failure = transcript.pagingFailure {
                InlineCallout("Could not load more transcript.", failure: failure)
                    .padding([.horizontal, .top], Spacing.paneInset)
            }
            SessionChatView(model: transcript.model, actions: chatActions(for: transcript), windowID: deck.windowID,
                waitingInTerminal: deck.waitingInTerminal(for: address), referencePrefixes: prefixes,
                showsComposer: !presentation.isEndedHeadless,
                composerHeader: presentation.isEndedHeadless ? nil : checkpoint.map { stop in
                    AnyView(WorkCheckpointDock(store: window.store, notices: window.notices, stop: stop, focusRequest: checkpointFocus) {
                        transcript.model.focusComposer()
                    })
                },
                stageFocused: focused)
            .environment(\.extendsDiffSelection, { NSEvent.modifierFlags.contains(.shift) })
        }
        .simultaneousGesture(TapGesture().onEnded {
            if generation == window.navigationGeneration { focus(false) }
        })
    }

    private func attachImage(in directory: String?) -> SessionChatActions.AttachImage {
        let query = deck.query
        let key = presentation.key
        return { payload in
            if let directory {
                guard localDirectory == directory else {
                    throw RegistryQueryError("The Session’s local checkout changed.")
                }
                return try await payload.save(in: directory)
            }
            guard presentation.transcript?.model.awaitingFirstLive == nil else {
                throw RegistryQueryError("Wait for the Machine to wake before attaching images.")
            }
            return try await payload.upload(session: key.sessionId, task: key.task, machine: key.machineId, using: query)
        }
    }

    private func chatActions(for transcript: SessionTranscriptStore) -> SessionChatActions {
        let query = deck.query
        let key = presentation.key
        let projection = window.store.projection
        let files = projection.checkout(for: address)
        let forkTurn = key.task.map { task -> SessionChatActions.ForkTurn in
            { afterOID in
                try await query.forkTurn(session: key.sessionId, task: task, machine: key.machineId, afterOID: afterOID)
            }
        }
        let directory = localDirectory
        let checkout = self.checkout.map { WorkspaceIdentity(machineId: address.machine, worktree: $0.path) }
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
            openTask: openTask,
            openPullRequest: { openLink(TerminalHyperlink(pullRequest: $0, beside: self.checkout?.pullRequest?.url)) },
            openLink: openLink,
            pages: files.flatMap { files in
                guard let owner = projection.pageOwner(files, asking: key.task) else { return nil }
                return ChatPages(
                    comments: deck.transcripts.reviewQueues[owner],
                    read: { path, maxBytes in try await query.workspaceFile(files, path: path, maxBytes: maxBytes) },
                    open: { path in openLink(.page(path: path, fragment: nil), in: files.workspace) },
                    destination: owner == key.task ? nil : (
                        title: projection.title(for: .work(owner)),
                        open: { window.navigate(to: .init(place: .work(owner))) }
                    )
                )
            },
            openChanges: { before, after in
                let turn = ViewAddress.Turn(machine: address.machine, session: address.id, before: before, after: after)
                window.navigate(to: .init(place: selection, target: .turn(turn)))
            },
            readTurnDiffs: {
                try await query.sessionTurnDiffs(session: key.sessionId, task: key.task, machine: key.machineId)
            },
            readPatch: { before, after in
                try await query.sessionTurnPatch(session: key.sessionId, task: key.task, machine: key.machineId,
                                                 before: before, after: after, path: nil)
            },
            completions: { trigger in
                switch trigger.kind {
                case .file:
                    return await completions.files(matching: trigger.query, key: files) { text in
                        guard let files else { throw CancellationError() }
                        return try await query.workspaceFind(files, query: text)
                    }
                case .work:
                    return SessionChatCompletions.work(matching: trigger.query,
                        projection: window.store.projection, attended: window.store.attendedWork, pullRequest: self.checkout?.pullRequest)
                case .skill:
                    guard let checkout, directory != nil else {
                        return ChatCompletions([], note: "Skill completion needs a local checkout.")
                    }
                    return await completions.skills(matching: trigger.query, checkout: checkout)
                }
            },
            completionCheckout: checkout,
            attachImage: attachImage(in: directory),
            runShell: runShell,
            shellUnavailable: remote
                ? "Shell commands run locally. This Session is on \(window.store.machineName(address.machine))."
                : "Shell commands need this Session’s local checkout.",
            modelSwitcher: switcher,
            forkTurn: remote ? nil : forkTurn
        )
    }

    private var checkout: Workspace? {
        window.store.activeCheckout(machine: address.machine, workspace: presentation.status.value.workspaceId)
    }

    private var repository: WorkId? {
        checkout?.repository ?? work.flatMap { id in
            if window.store.projection.work(id)?.isRepository == true { return id }
            return window.store.projection.ancestors(of: id).first(where: \.isRepository)?.id
        }
    }

    private var localDirectory: String? {
        guard address.machine == window.store.localMachineId, let path = checkout?.path,
              path.hasPrefix("/") else { return nil }
        var directory = ObjCBool(false)
        guard FileManager.default.fileExists(atPath: path, isDirectory: &directory), directory.boolValue else { return nil }
        return path
    }

    private func openLink(_ link: TerminalHyperlink) {
        openLink(link, in: presentation.status.value.workspaceId)
    }

    private func openLink(_ link: TerminalHyperlink, in workspace: WorkspaceId?) {
        window.openLink(link, files: .workspace(place: selection, machine: address.machine,
                                                workspace: workspace, asking: presentation.key.task))
    }

    private func openTask(_ id: String) {
        var link = URLComponents()
        link.scheme = "loopflow"
        link.host = "work"
        link.path = "/task/\(id)"
        link.queryItems = repository.map { [URLQueryItem(name: "repository", value: $0.rawValue)] }
        if let url = link.url { window.openDeepLink(url, using: deck.query) }
    }

    private var insertionBlockedReason: String? {
        if case .failed = terminalState { return "Reattach the terminal before inserting notes" }
        if deck.waitingInTerminal(for: address) != nil { return "Answer the terminal prompt first" }
        return nil
    }

    private func cancelInsertion() {
        insertion?.cancel()
        insertion = nil
    }

    private func insertNotes(_ comments: ReviewComments) {
        guard insertion == nil else { return }
        let terminal = address.terminal
        guard let surface = deck.surfaces.surfaceIncarnation(for: terminal) else {
            notice = .waitForTerminal
            return
        }
        notice = nil
        insertion = Task {
            defer { if !Task.isCancelled { insertion = nil } }
            do {
                let images = try await comments.savedImages(using: attachImage(in: localDirectory))
                guard !Task.isCancelled, deck.mode(for: address) == .tui,
                      deck.waitingInTerminal(for: address) == nil else { return }
                try comments.insert(route: .terminal) { note in
                    let line = ReviewComment.line(note, images: images)
                    try deck.surfaces.insertText(line, terminal: terminal, surface: surface)
                    return true
                }
                focus(true)
            } catch {
                if !Task.isCancelled { notice = .insertNotesFailed(FailureText(error)) }
            }
        }
    }

    private enum TerminalState {
        case opening
        case attached(WorkTerminalAttachment, mount: UUID)
        case failed(FailureText)
    }

    private func terminal() -> some View {
        VStack(spacing: 0) {
            switch terminalState {
            case .opening:
                SessionOpeningView().task { await attach() }
            case .failed(let failure):
                StateView("Terminal unavailable", failure: failure) {
                    Button("Reattach", action: reattach)
                }
            case .attached(let attachment, let mount):
                GhosttyTerminalView(attachment: attachment, terminal: address.terminal, surfacePool: deck.surfaces,
                    isFocused: terminalFocused,
                    onSurfaceCreated: {
                        Task {
                            guard case .attached(_, mount) = terminalState else { return }
                            if case .waitForTerminal = notice { notice = nil }
                            if let status = deck.surfaces.programStatus(for: address.terminal) {
                                deck.trackProgramStatus(status, for: address)
                            }
                        }
                    },
                    onSurfaceFailed: { error in
                        Task {
                            guard case .attached(_, mount) = terminalState else { return }
                            terminalFailed(error)
                        }
                    },
                    recovery: presentation.canOpenTerminal ? .init(
                        reattach: reattach, takeOver: { confirmingTakeOver = $0 }
                    ) : nil,
                    onFocus: { focus(true) },
                    chatModel: presentation.transcript?.model, onOpenLink: openLink)
                    .padding(Spacing.paneInset)
            }
        }
        .background {
            Color.clear.sheet(item: $confirmingTakeOver) { offer in
                TakeOverConfirmationSheet(cost: offer.cost, confirm: offer.confirm)
            }
        }
        .onDisappear {
            confirmingTakeOver = nil
            cancelInsertion()
            switch notice {
            case .waitForTerminal, .insertNotesFailed: notice = nil
            case .openViewerFailed, nil: break
            }
            terminalState = .opening
        }
    }

    private func reattach() {
        deck.detach(address)
        terminalState = .opening
    }

    private func attach() async {
        do {
            let attachment = try await deck.attachment(for: address, from: window.store)
            try Task.checkCancellation()
            if let attachment {
                terminalState = .attached(attachment, mount: UUID())
            } else if deck.mode(for: address) == .tui {
                terminalFailed(.sentence("Use Open in… to try another viewer."))
            }
        } catch {
            if !Task.isCancelled { terminalFailed(FailureText(error)) }
        }
    }

    private func terminalFailed(_ failure: FailureText) {
        guard !deck.surfaces.hasSurface(address.terminal) else { return }
        if case .waitForTerminal = notice { notice = nil }
        terminalState = .failed(failure)
    }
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
    var narrow = false
    var terminalModel: AnyView? = nil
    var switchMode: @MainActor (SessionChatStateStore.Mode) -> Void = { _ in }
    let open: (WorkTerminalViewer) -> Void

    var body: some View {
        let title = [presence.title, machine].compactMap { $0 }.joined(separator: " · ")
        PaneHeader(leading: mode.map { .modes(title: title, items: [.init(.chat, "Chat"), .init(.tui, "TUI")], selection: $0) }
            ?? .label(title), focused: focused, titleControl: sessionSwitcher, select: switchMode) {
            if !narrow {
                RexIconButton(zoomed ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right",
                              zoomed ? "Restore panes (⇧⌘↩)" : "Zoom conversation (⇧⌘↩)", action: toggleZoom)
            }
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
