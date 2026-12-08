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

    fileprivate func trackProgramStatus(_ address: Address) {
        statusSurfaces[address] = surfaces.programStatus(for: address.terminal)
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
    var hasEditableChatComposer: Bool { !showsTerminal && transcript != nil && !isEndedHeadless }
}

struct AtlasPage: View {
    let store: AtlasStore
    let selection: AtlasSelection
    let deck: AtlasTerminalDeckStore
    @Environment(\.palette) private var palette

    @State private var readings: [Address: Session] = [:]
    @State private var errors: [Address: String] = [:]
    @State private var workspace: SessionsWorkspace?
    @State private var layout: AtlasPageLayout = .both
    @State private var pendingTerminalFocus: Address?
    @State private var wantsPageFocus = false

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
            guard layout != .page, let multiplexer, let pane = multiplexer.layout.pane(for: address.paneId) else { return false }
            return multiplexer.isVisible(pane) && presentations[address]?.hasEditableChatComposer == true
        }
        let composer = store.composer(for: selection)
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
                        checkpointPane: checkpointPane, composerFocus: composerFocus, layout: $layout,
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
            workspace = deck.workspace(for: selection, title: store.projection.title(for: selection), sessions: current)
            restoreTerminalFocus(in: current)
        }
        .onChange(of: composerFocus, initial: true) { _, address in
            if let address { workspace?.multiplexer.setFocusedPane(address.paneId) }
        }
        .onChange(of: store.navigationGeneration, initial: true) { _, _ in
            guard store.canvas.selection == selection else { return }
            let focus = store.restoringVisit.focus
            wantsPageFocus = focus == .page || focus == .composer
            if focus == .page, layout == .terminal { layout = .both }
            if case .terminal(let address) = focus {
                pendingTerminalFocus = address
                restoreTerminalFocus(in: sessions)
            } else {
                pendingTerminalFocus = nil
            }
        }
    }

    private func restoreTerminalFocus(in sessions: [Address]) {
        guard let address = pendingTerminalFocus, sessions.contains(address), let workspace else { return }
        pendingTerminalFocus = nil
        if layout == .page { layout = .both }
        workspace.multiplexer.setFocusedPane(address.paneId)
        if deck.presentation(for: address, reading: readings[address], in: store.projection)?.showsTerminal == true {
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
                            work: store.projection.workID(for: selection), layout: $layout,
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
        let reply: SessionChatActions.CheckpointReply?
        if let work {
            reply = { request, requestID in try await store.reply(request, work: work, requestID: requestID) }
        } else {
            reply = nil
        }
        return VStack(spacing: 0) {
            if let failure = transcript.pagingFailure {
                FailureLine("Could not load more transcript.", machine: failure).padding(Spacing.sm)
            }
            SessionChatView(model: transcript.model, actions: SessionChatActions(
                steer: { body, requestID, delivery in
                    try await transcript.steer(body: body, requestID: requestID, delivery: delivery)
                },
                loadEarlier: { Task { await transcript.loadEarlier() } },
                loadMore: { key in Task { await transcript.loadMore(key) } },
                retry: transcript.retry,
                openTerminal: presentation.canOpenTerminal ? {
                    deck.setMode(.tui, for: address, model: transcript.model)
                    focus(true)
                } : nil,
                openReference: { _ in },
                modelSwitcher: switcher,
                checkpointReply: reply
            ), showsComposer: !presentation.isEndedHeadless, checkpoint: checkpoint, checkpointShortcuts: focused)
        }
        .simultaneousGesture(TapGesture().onEnded { focus(false) })
    }

    private func terminal(_ transcript: SessionTranscriptStore?) -> some View {
        VStack(spacing: 0) {
            if let attachment {
                GhosttyTerminalView(workingDirectory: attachment.workingDirectory, argv: attachment.argv,
                    terminal: address.terminal, surfacePool: workspace.surfaces, isFocused: terminalFocused,
                    onSurfaceCreated: { Task { deck.trackProgramStatus(address) } },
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
