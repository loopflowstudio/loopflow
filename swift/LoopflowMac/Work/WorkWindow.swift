import AppKit
import Foundation
import Loopflow
import Observation

@MainActor @Observable
final class WorkWindow {
    let store: WorkStore
    let deck: WorkSessionDeckStore
    @ObservationIgnored weak var nsWindow: NSWindow?
    var state: WorkWindowState {
        didSet { store.save(self) }
    }
    private(set) var navigationGeneration = 0
    fileprivate var waitingSelection: WaitingItem?
    var selectedWaitingItem: WaitingItem.ID? { waitingSelection?.id }
    let switcher = WorkPaletteController()
    var shellDock: WorkShellDockStore?
    @ObservationIgnored var narrowCanvas = false
    private(set) var visitFocus: PaneFocus?
    var sidebarCursor: WorkId?
    @ObservationIgnored var portfolioCursor: ViewAddress.Place?
    @ObservationIgnored private var scrollOffsetY: Double
    @ObservationIgnored private var companions: [ViewAddress.Place: WorkCompanionStore] = [:]
    @ObservationIgnored private var composers: [ViewAddress.Place: WorkComposer] = [:]
    private var selectionAnchor: WorkId?
    private var selectedWorkIDs: Set<WorkId> = []
    private enum UndoAction {
        case attend(WorkId, on: Set<String>)
        case reopen(WorkId)
    }
    private var undoBatches: [[UndoAction]] = []
    private(set) var triaging = false
    let notices = NoticeCenter()

    var canvas: ViewAddress.Place { restoringVisit.canvas }
    var scope: WorkId? { store.projection.resolvedScope(restoringVisit.scope, at: canvas) }
    var restoringVisit: WorkVisit { state.visits.current }

    init(store: WorkStore, state: WorkWindowState, deck: WorkSessionDeckStore) {
        self.store = store
        self.state = state
        self.deck = deck
        let focus = state.visits.current.focus
        visitFocus = focus == .shell ? .companion : focus
        scrollOffsetY = state.visits.current.scrollOffsetY
        portfolioCursor = state.visits.current.portfolioCursor
    }

    var portfolioSearch = "" { didSet { portfolioFocus = nil } }
    var portfolioFilter = WorkStatusFilter.all { didSet { portfolioFocus = nil } }
    var portfolioFocus: WorkId?

    var portfolioQuery: PortfolioQuery {
        PortfolioQuery(root: scope, records: state.portfolioRecords, filter: portfolioFilter, attended: store.attendedWork,
                       search: portfolioSearch.trimmingCharacters(in: .whitespacesAndNewlines),
                       expanded: state.expandedWork ?? [], focusBranch: portfolioFocus)
    }

    func drillDown(_ branch: WorkId, _ status: WorkStatusFilter) {
        portfolioSearch = ""
        portfolioFilter = status
        portfolioFocus = branch
    }

    var sidebarQuery: PortfolioQuery {
        let filter = state.sidebarFilter
        return PortfolioQuery(root: scope, filter: filter.run, attendedOnly: filter.attendedOnly, attended: store.attendedWork,
                              machine: store.machines.count > 1 ? filter.machine : nil,
                              expanded: scope == nil ? [] : state.expandedWork ?? [])
    }

    var sidebarEntries: [WorkTreeProjection.PortfolioRow] {
        store.projection.sidebarEntries(sidebarQuery)
    }

    var sidebarAncestor: WorkId? {
        let tree = store.projection
        guard let active = tree.workID(for: canvas) else { return nil }
        return tree.sidebarAncestor(of: active, in: sidebarQuery)
    }

    func selectSidebarWork(_ id: WorkId, ordered: [WorkId], extending: Bool, toggling: Bool) {
        if triaging {
            if !extending && !toggling { navigate(to: .init(place: .work(id))) }
            return
        }
        if extending, let anchor = selectionAnchor ?? store.projection.workID(for: canvas),
           let first = ordered.firstIndex(of: anchor), let last = ordered.firstIndex(of: id) {
            selectionAnchor = anchor
            selectedWorkIDs = Set(ordered[min(first, last)...max(first, last)])
        } else if extending || toggling {
            selectionAnchor = id
            if !toggling || selectedWorkIDs.remove(id) == nil { selectedWorkIDs.insert(id) }
        } else {
            clearSidebarSelection()
            navigate(to: .init(place: .work(id)))
        }
    }

    func clearSidebarSelection() {
        selectedWorkIDs.removeAll()
        selectionAnchor = nil
    }

    func isSelectedForTriage(_ id: WorkId) -> Bool { selectedWorkIDs.contains(id) }

    var sidebarSelection: [WorkId] {
        sidebarEntries.map(\.id).filter(selectedWorkIDs.contains)
    }

    struct EndingQuestion: Identifiable {
        let id = UUID()
        let ending: WorkEnding
        let works: [Work]
        let preview: CompletionPreview
    }

    var asking: EndingQuestion?
    var canStartTriage: Bool { !triaging && asking == nil }

    func canTriage(_ action: WorkTriageAction, selection: [WorkId]) -> Bool {
        canStartTriage && selection.contains { store.canApply(action, to: $0) }
    }

    private static let triageUnavailable = RegistryQueryError("Work is unavailable for this action.")

    private func preview(_ ending: WorkEnding, for works: [Work]) async -> EndingQuestion? {
        do {
            let preview = try await store.transport.completionPreview(works.map(\.id), ending: ending)
            return EndingQuestion(ending: ending, works: works, preview: preview)
        } catch {
            notices.post(Notice("Couldn’t check open children", failure: FailureText(error)))
            return nil
        }
    }

    func triage(_ action: WorkTriageAction, works: [WorkId]) async {
        guard canTriage(action, selection: works) else { return }
        triaging = true
        defer { triaging = false }
        if case .end(let ending) = action {
            let eligible = works.filter { store.canApply(action, to: $0) }.compactMap(store.projection.work)
            guard let question = await preview(ending, for: eligible) else { return }
            if ending == .abandon || !question.preview.parents.isEmpty {
                asking = question
                return
            }
        }
        await write(action, works: works, children: nil)
    }

    func answer(_ question: EndingQuestion, with policy: TaskChildPolicy?) async {
        guard asking?.id == question.id else { return }
        asking = nil
        triaging = true
        defer { triaging = false }
        let choice = policy.map { TaskChildChoice(policy: $0, seen: question.preview.descendants) }
        await write(.end(question.ending), works: question.works.map(\.id), children: choice)
    }

    private func write(_ action: WorkTriageAction, works: [WorkId], children: TaskChildChoice?) async {
        var undoable: [UndoAction] = []
        var retained: [(work: WorkId, sentence: String)] = []
        var parents: [Work] = []
        var unanswered: [(work: Work, error: ServerError)] = []
        var failed = false
        var waiting: Notice?
        // The sidebar is in preorder. Resolve selected children before their parent.
        for id in works.reversed() {
            // The open-only feed can drop the parent before the write returns.
            let work = store.projection.work(id)
            do {
                switch action {
                case .unattend:
                    guard let write = store.setAttended(false, for: id, notices: notices) else { throw Self.triageUnavailable }
                    let confirmed = await write.value
                    guard !confirmed.isEmpty else { continue }
                    undoable.append(.attend(id, on: confirmed))
                    if store.isAttended(id) { continue }
                case .pause:
                    guard let target = store.pauseTarget(for: id) else { throw Self.triageUnavailable }
                    try await store.transport.pauseWork(id, run: target.status.id, on: target.machine)
                case .end(let ending) where store.endRoute(ending, for: id) != .live:
                    throw Self.triageUnavailable
                case .end(.abandon):
                    let (revisions, receipt) = try await store.transport.abandonWork(id, children: children)
                    if let sentence = receipt.retained { retained.append((id, sentence)) }
                    store.confirm(id, ended: true, at: revisions)
                case .end(.complete):
                    guard let work else { throw Self.triageUnavailable }
                    let (revisions, receipt) = try await store.transport.completeWork(id, children: children)
                    if let pending = receipt.pending {
                        waiting = Notice(pending, key: "complete-\(id.rawValue)")
                        continue
                    }
                    store.confirm(id, ended: true, at: revisions)
                    if !receipt.children.isEmpty {
                        parents.append(work)
                    } else {
                        undoable.append(.reopen(id))
                    }
                }
                selectedWorkIDs.remove(id)
            } catch {
                if case .end = action, let work, let error = error as? ServerError, error.openChildren {
                    unanswered.append((work, error))
                    continue
                }
                failed = true
                notices.post(store.triageFailure(action.verb, for: id, error: error))
            }
        }
        if !undoable.isEmpty {
            undoBatches.append(undoable)
            if undoBatches.count > 20 { undoBatches.removeFirst() }
        }
        if !failed, let waiting {
            notices.post(waiting)
        } else if !failed, let first = parents.first {
            let text = parents.count == 1 ? first.displayName : "\(parents.count) parents"
            let key = parents.count == 1 ? "complete-\(first.id.rawValue)" : "complete-batch"
            let actions = parents.map { UndoAction.reopen($0.id) }
            notices.post(Notice("Completed \(text)", key: key, action: .init("Reopen") { [weak self] in
                Task { await self?.undo(actions) }
            }))
        }
        // Recheck only refused parents so a failed selected child now appears.
        if case .end(let ending) = action, let refusal = unanswered.first,
           let question = await preview(ending, for: unanswered.reversed().map(\.work)) {
            if question.preview.parents.isEmpty {
                notices.post(store.triageFailure(action.verb, for: refusal.work.id, error: refusal.error))
            } else {
                asking = question
            }
        }
        // Failed rows stay selected. A canceled row can already be gone from the open list.
        if retained.count == 1, let row = retained.first {
            notices.post(Notice(row.sentence, key: "abandon-retained", action: showRetained(row.work)))
        } else if retained.count > 1 {
            let sentence = "Canceled, but cleanup didn’t finish for \(retained.count) Work. Checkouts, branches or PRs may remain."
            notices.post(Notice(sentence, key: "abandon-retained"))
        }
    }

    private func showRetained(_ id: WorkId) -> Notice.Action? {
        guard retainedPlace(for: id) != nil else { return nil }
        return Notice.Action("Show") { [weak self] in
            guard let self else { return }
            // The Work list and Machine reports can arrive on either side of the receipt.
            guard let place = retainedPlace(for: id) else {
                notices.post(Notice("The retained checkout is no longer reported."))
                return
            }
            navigate(to: .init(place: place, target: .brief))
        }
    }

    private func retainedPlace(for id: WorkId) -> ViewAddress.Place? {
        let tree = store.projection
        let live = tree.checkouts(for: .work(id)).filter { store.isLive($0.machine) }
        if let retained = live.first(where: { tree.workspace($0.place)?.value.retirement != nil }) {
            return retained.place
        }
        // Before the retirement report arrives, only a single checkout is unambiguous.
        if live.count == 1 { return live.first?.place }
        return tree.work(id) == nil ? nil : .work(id)
    }

    var canUndoTriage: Bool { canStartTriage && !undoBatches.isEmpty }

    func undoTriage() async {
        guard canUndoTriage, let batch = undoBatches.popLast() else { return }
        triaging = true
        defer { triaging = false }
        let remaining = await undo(batch)
        if !remaining.isEmpty { undoBatches.append(remaining) }
    }

    @discardableResult
    private func undo(_ actions: [UndoAction]) async -> [UndoAction] {
        var remaining: [UndoAction] = []
        for action in actions.reversed() {
            switch action {
            case .attend(let id, let machines):
                var missing = machines.subtracting(store.holders(of: id))
                guard !missing.isEmpty else { continue }
                if let write = store.setAttended(true, for: id, on: missing, notices: notices) {
                    missing.subtract(await write.value)
                } else {
                    notices.post(store.triageFailure("attended", for: id, error: Self.triageUnavailable))
                }
                if !missing.isEmpty { remaining.append(.attend(id, on: missing)) }
            case .reopen(let id):
                do {
                    let revisions = try await store.transport.reopenWork(id)
                    store.confirm(id, ended: false, at: revisions)
                } catch {
                    notices.post(store.triageFailure("reopened", for: id, error: error))
                    remaining.append(action)
                }
            }
        }
        return remaining.reversed()
    }

    func moveHorizontally(in rows: [WorkTreeProjection.PortfolioRow], from index: Int, right: Bool) -> Int? {
        let row = rows[index]
        if let expanded = row.expanded, expanded != right {
            toggleBranch(row.id)
            return index
        }
        if right {
            let next = index + 1
            return rows.indices.contains(next) && rows[next].depth > row.depth ? next : nil
        }
        return rows[..<index].lastIndex { $0.depth < row.depth }
    }

    func toggleBranch(_ id: WorkId) {
        var expanded = state.expandedWork ?? []
        if !expanded.insert(id).inserted { expanded.remove(id) }
        state.expandedWork = expanded
    }

    func reveal(_ id: WorkId) {
        expand(store.projection.branchPath(to: id))
    }

    func revealChildren(of parent: WorkId) {
        expand(store.projection.branchPath(to: parent) + [parent])
    }

    private func expand(_ path: [WorkId]) {
        guard !path.isEmpty else { return }
        let expanded = state.expandedWork ?? []
        if !expanded.isSuperset(of: path) { state.expandedWork = expanded.union(path) }
    }

    func companion(for place: ViewAddress.Place) -> WorkCompanionStore {
        if let existing = companions[place] { return existing }
        let companion = WorkCompanionStore()
        if place == canvas, let target = restoringVisit.target { companion.select(target) }
        companions[place] = companion
        return companion
    }

    var companionWork: WorkId? { store.projection.workID(for: canvas) }

    func canShowCompanion(_ mode: CompanionMode) -> Bool {
        canvas.selection != nil && CompanionMode.modes(for: companionWork).contains(mode)
    }

    func showCompanion(_ mode: CompanionMode) {
        guard canShowCompanion(mode) else { return }
        let place = canvas
        navigate(to: .init(place: place, target: companion(for: place).destination(mode)))
    }

    func setScope(_ id: WorkId?) {
        if let id, !store.projection.scopePath(for: canvas).contains(id) {
            visit(.init(place: .portfolio), in: id)
        } else {
            visit(.init(place: canvas), in: id)
        }
    }

    func navigate(to address: ViewAddress, focus: PaneFocus? = nil) {
        store.route(address, from: self, focus: focus)
    }

    func visit(_ address: ViewAddress, in scope: WorkId?, focus: PaneFocus? = nil) {
        let canvas = address.place
        let focus: PaneFocus? = address.target == nil ? focus : .companion
        guard canvas != self.canvas || scope != restoringVisit.scope || focus != nil else { return }
        var log = capturedVisits
        let target = address.target ?? companions[canvas]?.target
        var visit = WorkVisit(canvas: canvas, scope: scope, target: target, focus: focus)
        if canvas == self.canvas, scope != restoringVisit.scope, canvas != .portfolio {
            visit.target = target ?? restoringVisit.target
            visit.focus = focus ?? visitFocus
            visit.scrollOffsetY = scrollOffsetY
        }
        log.record(visit)
        restore(log)
    }

    func noteFocus(_ focus: PaneFocus, on canvas: ViewAddress.Place) {
        if canvas == self.canvas { visitFocus = focus }
    }

    /// A change inside the displayed page updates this visit without navigating or taking focus.
    func noteTarget(_ target: ViewAddress.Target, replacing source: ViewAddress.Target, on canvas: ViewAddress.Place) {
        guard canvas == self.canvas else { return }
        let companion = companion(for: canvas)
        guard companion.target == source else { return }
        companion.select(target)
        state.visits.noteTarget(target)
    }

    func noteScroll(_ offset: Double, on canvas: ViewAddress.Place) {
        if canvas == self.canvas { scrollOffsetY = offset }
    }

    func saveViewport() { state.visits = capturedVisits }

    func canStep(_ direction: WorkHistoryDirection) -> Bool {
        direction == .back ? state.visits.canGoBack : state.visits.canGoForward
    }

    func step(_ direction: WorkHistoryDirection) {
        var log = capturedVisits
        guard log.step(direction) else { return }
        restore(log)
    }

    func revisit(_ place: ViewAddress.Place) {
        var log = capturedVisits
        log.revisit(place)
        restore(log)
    }

    var recent: [ViewAddress.Place] { state.visits.recent }

    func jumpToNextWaiting() {
        let waiting = store.projection.waiting
        guard !waiting.isEmpty else { return }
        let current = waiting.firstIndex { $0.id == selectedWaitingItem }
        openWaiting(waiting[current.map { ($0 + 1) % waiting.count } ?? 0])
    }

    func openWaiting(_ item: WaitingItem) {
        guard store.projection.waitingItems(for: item.work).contains(where: { $0.id == item.id }) else { return }
        store.openWaiting(item, from: self)
    }

    func focusCheckpoint(_ stop: WaitingStop) {
        store.openWaiting(.stop(stop), from: self)
    }

    func checkpointTarget(for work: WorkId) -> WaitingStop? {
        if case .stop(let selected) = waitingSelection, selected.work == work, canvas.selection == .work(work) {
            return store.projection.answeringCheckpoint(for: work, selected: selected.id) ?? selected
        }
        return store.checkpointTarget(for: work)
    }

    private var capturedVisits: WorkVisitLog {
        var log = state.visits
        log.updateCurrent(focus: visitFocus, scrollOffsetY: scrollOffsetY, portfolioCursor: portfolioCursor)
        return log
    }

    private func restore(_ log: WorkVisitLog) {
        navigationGeneration += 1
        waitingSelection = nil
        if restoringVisit.scope != log.current.scope {
            portfolioFocus = nil
            clearSidebarSelection()
        }
        if let place = log.current.canvas.selection {
            if let id = store.projection.workID(for: place) { reveal(id) }
            companion(for: place).select(log.current.target ?? .brief)
        }
        if canvas != log.current.canvas { shellDock = nil }
        visitFocus = log.current.focus == .shell && shellDock?.isDocked != true ? .companion : log.current.focus
        scrollOffsetY = log.current.scrollOffsetY
        portfolioCursor = log.current.portfolioCursor
        state.visits = log
    }

    func reviewComments(for selection: ViewAddress.Place) -> ReviewComments? {
        store.projection.workID(for: selection).map { deck.transcripts.reviewQueues[$0] }
    }

    func composer(for selection: ViewAddress.Place) -> WorkComposer {
        if let composer = composers[selection] { return composer }
        let composer = WorkComposer(selection: selection)
        composers[selection] = composer
        return composer
    }

    // Files open in the supplied place. Pages keep the canvas when its Review includes the owner.
    enum LinkFiles {
        case workspace(place: ViewAddress.Place, machine: String, workspace: WorkspaceId?, asking: WorkId?)
        case landed
    }

    func openLink(_ link: TerminalHyperlink, files: LinkFiles) {
        switch (link, files) {
        case (.web(let url), _), (.mail(let url), _):
            if !NSWorkspace.shared.open(url) { notices.post(Notice("No app could open the link.")) }
        case (.externalScheme(let url), _):
            notices.post(Notice(TerminalHyperlink.externalSchemeMessage(for: url)))
        case (.work(let url), _):
            openDeepLink(url, using: deck.query)
        case (.page, .landed), (.file, .landed):
            notices.post(Notice(ReviewLanding.filesUnavailable))
        case let (.page(path, fragment), .workspace(_, machine, workspace, asking)):
            let projection = store.projection
            let address = workspace.map { WorkspaceAddress(workspace: $0, machine: machine) }
            guard let owner = projection.pageOwner(address, asking: asking) else {
                notices.post(Notice("Review pages need a Work."))
                return
            }
            let inScope = companionWork.map { projection.includes(owner, under: $0) } ?? false
            let page = ViewAddress.Target.page(machineId: machine, workspace: workspace, path: path, fragment: fragment)
            navigate(to: .init(place: inScope ? canvas : .work(owner), target: page))
        case let (.file(file), .workspace(place, machine, workspace, _)):
            do {
                let checkout = store.activeCheckout(machine: machine, workspace: workspace)
                try openFileLink(file, in: place, machine: machine, checkout: checkout) {
                    NSWorkspace.shared.activateFileViewerSelecting([$0])
                }
            } catch { notices.post(Notice("File couldn’t be shown", failure: FailureText(error))) }
        case (.refused(let reason), _):
            notices.post(Notice(reason))
        }
    }

    func openDeepLink(_ url: URL, using query: RegistryQuery) {
        Task {
            do { try await openChatLink(url, using: query) }
            catch is CancellationError {}
            catch { notices.post(Notice("Link couldn’t be opened", failure: FailureText(error))) }
        }
    }

    func openChatLink(_ url: URL, using query: RegistryQuery) async throws {
        let generation = navigationGeneration
        let address = try await store.resolveLink(url, using: query)
        guard navigationGeneration == generation else { return }
        navigate(to: address)
    }

    func openFileLink(_ file: TerminalHyperlink.File, in place: ViewAddress.Place, machine: String,
                      checkout: Workspace?, reveal: @escaping (URL) -> Void) throws {
        let local = machine == store.localMachineId
        if local && !file.isLocal() { throw TerminalHyperlink.File.OpenError.anotherMachine }

        func open(_ path: String) throws {
            do {
                navigate(to: try store.fileAddress(in: place, machine: machine, checkout: checkout,
                                                   path: path, line: file.line))
            } catch where file.path.hasPrefix("/") {
                guard local else { throw RegistryQueryError("This file is on \(store.machineName(machine)).") }
                reveal(try file.openableURL())
            }
        }

        guard let checkout, let reference = file.reference(in: checkout.path) else {
            return try open(file.path)
        }

        // Finder accepts directories, but the Machine rejects them as file reads.
        func revealFolder(_ path: String) throws -> Bool {
            guard local, let folder = try TerminalHyperlink.File.localDirectory(path, in: checkout.path) else { return false }
            reveal(folder)
            return true
        }
        if try revealFolder(reference.path) { return }
        guard !reference.fallbacks.isEmpty else { return try open(reference.path) }

        let address = WorkspaceAddress(workspace: checkout.id, machine: machine)
        let generation = navigationGeneration
        Task {
            do {
                let path = try await reference.resolvedPath {
                    if local, $0 != reference.path,
                       try TerminalHyperlink.File.localDirectory($0, in: checkout.path) != nil { return false }
                    return try await deck.query.workspaceFile(address, path: $0, maxBytes: 0).state == .missing
                }
                guard navigationGeneration == generation else { return }
                if path != reference.path, try revealFolder(path) { return }
                try open(path)
            } catch {
                if navigationGeneration == generation { notices.post(Notice("File couldn’t be shown", failure: FailureText(error))) }
            }
        }
    }

    func stageDrops(_ drops: [Task<WorkDrop, any Error>], onto id: WorkId) async {
        var failure: FailureText?
        var confirmation: Notice?
        for drop in drops {
            do {
                let staged = try await stageDrop(drop.value, onto: id)
                notices.post(staged)
                confirmation = staged
            } catch {
                failure = FailureText(error)
            }
        }
        if let failure {
            let lead = confirmation.map { "\($0.text). Another item couldn’t be staged" } ?? "Drop couldn’t be staged"
            notices.post(Notice(lead, failure: failure, action: confirmation?.action))
        }
    }

    @discardableResult
    func stageDrop(_ drop: WorkDrop, onto id: WorkId) async throws -> Notice {
        let selection = ViewAddress.Place.work(id)
        let title = store.projection.title(for: selection)
        let text = try await drop.draftText(imageDirectory: store.imageDirectory)
        let composer = composer(for: selection)
        let destination = await dropDestination(for: id)
        do {
            if let destination {
                try composer.moveDraft(to: destination.transcript, appending: text)
            } else {
                let target = WorkSteerTarget(.work(workId: id), title: store.projection.work(id)?.title ?? title, machine: nil)
                try composer.stage(text, to: target)
            }
        } catch {
            if case .image = drop, let saved = URL(string: text) { try? FileManager.default.removeItem(at: saved) }
            throw error
        }
        let warning = destination?.transcript.draftFile.warning.map { " · " + $0 } ?? ""
        return Notice("Staged in \(title) draft" + warning, action: .init("Open") { [weak self] in
            guard let self else { return }
            let target = store.route(.init(place: selection), from: self, focus: .composer)
            guard let destination else { return }
            let sessions = store.projection.chatSessions(for: selection)
            guard sessions.contains(destination.address) else { return }
            target.deck.setMode(.chat, for: destination.address, model: destination.transcript.model)
            target.deck.panes(for: selection, sessions: sessions)?.show(destination.address)
        })
    }

    private func dropDestination(for id: WorkId) async
        -> (address: WorkTreeProjection.SessionAddress, transcript: SessionTranscriptStore)? {
        let projection = store.projection
        let selection = ViewAddress.Place.work(id)
        if canvas == selection, let focused = deck.existingPanes(for: selection)?.focused,
           projection.work(for: focused) == id,
           let pane = deck.presentation(for: focused, reading: nil, in: projection), pane.ownsChatComposer {
            return (focused, await deck.transcripts.open(pane.key, query: deck.query))
        }
        // An unmounted step can disappear from the Machine's list before the Work opens.
        guard let primary = projection.primarySession(for: id) else { return nil }
        let key = deck.transcriptKey(for: primary, in: projection)
        return (primary, await deck.transcripts.open(key, query: deck.query))
    }

    func bind(_ selection: ViewAddress.Place, to work: WorkId) async throws {
        guard case .session(let machine, let id) = selection, store.canBind(selection), store.projection.work(work) != nil else {
            throw WorkBindingUnavailable()
        }
        try await store.transport.bindSession(id, on: machine, to: work)
        if canvas == selection { navigate(to: .init(place: .work(work))) }
    }

    func perform(_ action: WorkspaceAction, on selection: ViewAddress.Place) async throws -> Workspace {
        guard case .workspace(let source, let id) = selection,
              store.canOperateWorkspace(selection) else { throw WorkspaceUnavailable() }
        if case .move(let destination) = action {
            guard store.workspaceDestinations(from: selection).contains(destination) else { throw WorkMachineUnavailable() }
        }
        let workspace = try await store.transport.perform(action, workspace: id, on: source)
        if case .move(let destination) = action, canvas == selection {
            navigate(to: .init(place: .workspace(machineId: destination, id: workspace.id)))
        }
        return workspace
    }
}

private struct WorkBindingUnavailable: LocalizedError {
    var errorDescription: String? { "Binding requires a live Machine and an unbound Session or Workspace." }
}

private struct WorkspaceUnavailable: LocalizedError {
    var errorDescription: String? { "Workspace actions require a live checkout." }
}

extension WorkStore {
    func openWaiting(_ item: WaitingItem, from origin: WorkWindow? = nil) {
        let focus: PaneFocus
        switch item {
        case .stop: focus = .checkpoint
        case .landing, .completion: focus = .companion
        }
        let target = route(.init(place: .work(item.work)), from: origin, focus: focus)
        target.waitingSelection = item
    }
}
