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
    private var undoBatches: [(action: WorkTriageAction, works: [WorkId])] = []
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

    struct ChildQuestion: Identifiable {
        struct Parent: Identifiable {
            let id: WorkId
            let title: String
            let children: [Child]
        }

        struct Child: Identifiable {
            let id: WorkId
            let title: String
        }

        let id = UUID()
        let works: [WorkId]
        let parents: [Parent]
        let moveButtonTitle: String
        let endsGrandchildren: Bool

        var shown: Set<WorkId> { Set(parents.flatMap(\.children).map(\.id)) }
    }

    private(set) var completing: ChildQuestion?

    func canTriage(_ action: WorkTriageAction, selection: [WorkId]) -> Bool {
        !triaging && completing == nil && selection.contains { store.canApply(action, to: $0) }
    }

    private static let triageUnavailable = RegistryQueryError("Work is unavailable for this action.")

    private func childQuestion(for works: [WorkId], completed: Set<WorkId> = []) -> ChildQuestion? {
        let tree = store.projection
        let selected = Set(works.filter { store.canApply(.complete, to: $0) })
        let excluded = selected.union(completed)
        var parents: [ChildQuestion.Parent] = []
        var destinations: Set<WorkId?> = []
        var endsGrandchildren = false
        for id in works where selected.contains(id) {
            let children = tree.openChildren(of: id).filter { !excluded.contains($0) }
            guard !children.isEmpty else { continue }
            parents.append(.init(id: id, title: tree.title(for: .work(id)), children: children.map {
                .init(id: $0, title: tree.title(for: .work($0)))
            }))
            destinations.insert(tree.rehomeDestination(of: id, excluding: excluded))
            if children.contains(where: tree.hasOpenChildren) { endsGrandchildren = true }
        }
        guard !parents.isEmpty else { return nil }
        let move: String
        if destinations.count == 1, let destination = destinations.first {
            move = destination.map { "Move Children to \(tree.title(for: .work($0)))" } ?? "Move Children to Top Level"
        } else {
            move = "Move Children Up"
        }
        return ChildQuestion(works: works, parents: parents, moveButtonTitle: move, endsGrandchildren: endsGrandchildren)
    }

    func cancelCompleting() { completing = nil }

    func answerCompleting(_ policy: TaskChildPolicy) async {
        guard let question = completing else { return }
        completing = nil
        await applyTriage(.complete, works: question.works, answer: (policy, question.shown))
    }

    func triage(_ action: WorkTriageAction, works: [WorkId]) async {
        guard canTriage(action, selection: works) else { return }
        if action == .complete, let question = childQuestion(for: works) {
            completing = question
            return
        }
        await applyTriage(action, works: works, answer: nil)
    }

    private func applyTriage(_ action: WorkTriageAction, works: [WorkId],
                             answer: (policy: TaskChildPolicy, shown: Set<WorkId>)?) async {
        triaging = true
        defer { triaging = false }
        var undoable: [WorkId] = []
        var completed: Set<WorkId> = []
        var rehomedInto: Set<WorkId> = []
        var parents: [(id: WorkId, title: String)] = []
        var unanswered: [WorkId] = []
        var failed = false
        // The sidebar is in preorder. Resolve selected children before their parent.
        for id in works.reversed() {
            guard store.canApply(action, to: id) else {
                notices.post(store.triageFailure(action.verb, for: id, error: Self.triageUnavailable))
                failed = true
                continue
            }
            do {
                switch action {
                case .unattend:
                    guard let write = store.setAttended(false, for: id, notices: notices), await write.value else { continue }
                    undoable.append(id)
                case .pause:
                    guard let run = store.currentRun(of: id) else { continue }
                    try await store.transport.pauseWork(id, run: run)
                case .complete:
                    let remaining = store.projection.openChildren(of: id).filter { !completed.contains($0) }
                    var policy: TaskChildPolicy?
                    if !remaining.isEmpty || rehomedInto.contains(id) {
                        // An inherited child was shown under its original parent. A new or failed child wasn't.
                        guard let answer, answer.shown.isSuperset(of: remaining) else {
                            unanswered.append(id)
                            continue
                        }
                        policy = answer.policy
                    }
                    // The open-only feed can drop the parent before the write returns.
                    let title = store.projection.title(for: .work(id))
                    let destination = policy == .rehome ? store.projection.rehomeDestination(of: id) : nil
                    let revisions = try await store.transport.completeWork(id, children: policy)
                    store.confirm(id, ended: true, at: revisions)
                    completed.insert(id)
                    if policy != nil {
                        parents.append((id, title))
                        if let destination { rehomedInto.insert(destination) }
                    } else {
                        undoable.append(id)
                    }
                }
                selectedWorkIDs.remove(id)
            } catch {
                failed = true
                notices.post(store.triageFailure(action.verb, for: id, error: error))
            }
        }
        if !undoable.isEmpty {
            undoBatches.append((action, undoable))
            if undoBatches.count > 20 { undoBatches.removeFirst() }
        }
        if !failed, let first = parents.first {
            let text = parents.count == 1 ? first.title : "\(parents.count) parents"
            let key = parents.count == 1 ? "complete-\(first.id.rawValue)" : "complete-batch"
            let ids = parents.map(\.id)
            notices.post(Notice("Completed \(text)", key: key, action: .init("Reopen") { [weak self] in
                Task { await self?.reopen(ids) }
            }))
        }
        if !unanswered.isEmpty {
            completing = childQuestion(for: unanswered.reversed(), completed: completed)
        }
    }

    var canUndoTriage: Bool { !triaging && completing == nil && !undoBatches.isEmpty }

    @discardableResult
    private func reopen(_ works: [WorkId]) async -> [WorkId] {
        var remaining: [WorkId] = []
        for id in works.reversed() {
            do {
                let revisions = try await store.transport.reopenWork(id)
                store.confirm(id, ended: false, at: revisions)
            } catch {
                notices.post(store.triageFailure("reopened", for: id, error: error))
                remaining.append(id)
            }
        }
        return remaining.reversed()
    }

    func undoTriage() async {
        guard canUndoTriage, let batch = undoBatches.popLast() else { return }
        triaging = true
        defer { triaging = false }
        var remaining: [WorkId] = []
        if batch.action == .complete {
            remaining = await reopen(batch.works)
        } else {
            for id in batch.works.reversed() {
                guard !store.isAttended(id) else { continue }
                guard store.canSetAttended(id), let write = store.setAttended(true, for: id, notices: notices) else {
                    notices.post(store.triageFailure("attended", for: id, error: Self.triageUnavailable))
                    remaining.append(id)
                    continue
                }
                if !(await write.value) { remaining.append(id) }
            }
            remaining.reverse()
        }
        if !remaining.isEmpty { undoBatches.append((batch.action, remaining)) }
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
        case .landing: focus = .companion
        }
        let target = route(.init(place: .work(item.work)), from: origin, focus: focus)
        target.waitingSelection = item
    }
}
