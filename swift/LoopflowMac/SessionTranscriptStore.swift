import AppKit
import Foundation
import Loopflow
import Observation

struct SessionTranscriptKey: Hashable {
    let machineId: String?
    let sessionId: String
    let task: String?

    var route: String {
        if let task, let machineId { return "peer-\(Self.routeComponent(machineId))@\(Self.routeComponent(task))" }
        if let task { return "task-" + Self.routeComponent(task) }
        if let machineId { return "machine-" + Self.routeComponent(machineId) }
        return "local"
    }

    static func routeComponent(_ value: String) -> String {
        let allowed = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_")
        return value.addingPercentEncoding(withAllowedCharacters: allowed) ?? ""
    }

    init(machineId: String?, sessionId: String, task: String?) {
        self.machineId = machineId
        self.sessionId = sessionId
        self.task = task
    }

    @MainActor
    init?(pane: PaneState, workspace: SessionsWorkspace) {
        guard let sessionId = pane.sessionId else { return nil }
        task = workspace.key.taskId
        // The Task route stays the same when the owner changes.
        machineId = task == nil
            ? pane.content.location?.machineId ?? workspace.location?.machineId ?? workspace.localMachineId
            : nil
        self.sessionId = sessionId
    }
}

@MainActor
@Observable
final class SessionTranscriptRegistry {
    static let shared: SessionTranscriptRegistry = {
        let registry = SessionTranscriptRegistry(directory: WorkCache.homeDirectory)
        NotificationCenter.default.addObserver(forName: NSApplication.willTerminateNotification, object: nil,
                                               queue: .main) { [weak registry] _ in
            MainActor.assumeIsolated { registry?.states.values.forEach { $0.flush() } }
        }
        return registry
    }()

    private let directory: URL
    @ObservationIgnored private var states: [SessionTranscriptKey: SessionChatStateStore] = [:]
    private var stores: [SessionTranscriptKey: SessionTranscriptStore] = [:]

    init(directory: URL) { self.directory = directory }

    func mode(for key: SessionTranscriptKey) -> SessionChatStateStore.Mode { state(for: key).mode }

    func setMode(_ mode: SessionChatStateStore.Mode, for key: SessionTranscriptKey) {
        state(for: key).setMode(mode)
    }

    private func state(for key: SessionTranscriptKey) -> SessionChatStateStore {
        if let state = states[key] { return state }
        let state = SessionChatStateStore(directory: directory.appending(path: "session-chat-state"), key: key)
        states[key] = state
        return state
    }

    func store(for key: SessionTranscriptKey) -> SessionTranscriptStore? { stores[key] }

    @discardableResult
    func open(_ key: SessionTranscriptKey, in sessions: SessionsStore) async -> SessionTranscriptStore {
        await open(key, directory: sessions.repoPath, query: sessions.query)
    }

    @discardableResult
    func open(_ key: SessionTranscriptKey, directory: String, query: RegistryQuery) async -> SessionTranscriptStore {
        if let existing = store(for: key) { return existing }
        let cache = ChatTranscriptTailCache(directory: self.directory.appending(path: "session-chat-tails").appending(component: key.route))
        let saved = await Task.detached { cache.load(key.sessionId) }.value
        // Another window may have opened this Session during the disk read.
        if let existing = store(for: key) { return existing }
        let store = SessionTranscriptStore(sessionID: key.sessionId, task: key.task,
                                           directory: directory, query: query, machine: key.machineId,
                                           state: state(for: key), cache: cache, saved: saved)
        stores[key] = store
        return store
    }
}

extension SessionsStore {
    func interactiveSession(in pane: PaneState) -> SessionItem? {
        guard let id = pane.sessionId else { return nil }
        return sessions.first { $0.id == id && $0.record.interactive }
    }

    func showsTerminal(in pane: PaneState, for item: SessionItem) -> Bool {
        guard item.surface?.workspace?.identity == pane.content.location, let terminal = pane.terminal else { return false }
        return surfaces.hasSurface(terminal)
    }

    func sessionMode(_ key: SessionTranscriptKey, in pane: PaneState) -> SessionChatStateStore.Mode {
        guard SessionTranscriptRegistry.shared.mode(for: key) == .tui,
              let item = interactiveSession(in: pane) else { return .chat }
        return switch item.state {
        case .opening, .prepared, .failed: .tui
        case .live: showsTerminal(in: pane, for: item) ? .tui : .chat
        case .pending, .ended: .chat
        }
    }

    func showSessionMode(_ mode: SessionChatStateStore.Mode, in pane: PaneState, workspace: SessionsWorkspace) {
        guard let key = SessionTranscriptKey(pane: pane, workspace: workspace),
              let item = interactiveSession(in: pane) else { return }
        let registry = SessionTranscriptRegistry.shared
        if mode != sessionMode(key, in: pane), let model = registry.store(for: key)?.model {
            switch mode {
            case .tui:
                model.saveChatViewport()
                if let terminal = pane.terminal { surfaces.enterTerminal(terminal, from: model) }
            case .chat:
                if let terminal = pane.terminal { surfaces.returnToChat(terminal, model: model) }
                else { model.returnToChat(offset: nil, atBottom: false) { nil } }
            }
        }
        registry.setMode(mode, for: key)
        guard mode == .tui else { return }
        workspace.visit()
        guard !showsTerminal(in: pane, for: item), item.state != .opening else { return }

        Perf.userAction(.taskWorkspaceReady, scenario: "session", id: item.id,
                        repository: repoPath, liveSessions: sessions.count, owner: workspace.performanceOwner) {
            beginPaneLoad(item.id)
            Perf.acknowledged(.taskWorkspaceReady, id: item.id, owner: workspace.performanceOwner)
            Task { @MainActor in
                if case .prepared = item.state, attachment(item.id) == .failed { await refresh(item.id) }
                else { await select(item.id) }
            }
        }
    }
}

@MainActor
@Observable
final class SessionTranscriptStore {
    enum Presentation {
        case chat, terminal, covered
    }

    let model: SessionChatModel
    private(set) var pagingFailure: String?

    private let sessionID: String
    private let task: String?
    private let machine: String?
    private let directory: String
    private let query: RegistryQuery
    @ObservationIgnored private let continuity: SessionContinuityController
    @ObservationIgnored private let liveTail: SessionLiveTailController
    @ObservationIgnored private let state: SessionChatStateStore?
    @ObservationIgnored private let cache: ChatTranscriptTailCache?

    @ObservationIgnored private var window = SessionTranscriptWindow()
    // SwiftUI can mount a replacement before dismantling the previous host
    // of the same Session, for example when zooming a pane.
    @ObservationIgnored private var hosts: [UUID: Presentation] = [:]
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var pendingTail: Tail?

    private struct Tail {
        let page: SessionTranscriptPage
        let anchor: String?
        let readAt: Revisions?
        let receivedAt = Date()
        var failure: String?
    }

    @ObservationIgnored private var tailRevision = 0
    @ObservationIgnored private var readingTask: Task<Void, Never>?
    @ObservationIgnored private var checkpoint: (@Sendable (Int) -> Void)?
    @ObservationIgnored private var checkpointSequence = 0
    @ObservationIgnored private var awaitingCheckpoint: Int?
    @ObservationIgnored private var sleeping = false
    @ObservationIgnored private var remote = false
    @ObservationIgnored private var paging = false
    @ObservationIgnored private var delivery: SteerDeliverySubscriptions?

    init(sessionID: String, task: String?, directory: String, query: RegistryQuery, machine: String? = nil,
         state: SessionChatStateStore? = nil, cache: ChatTranscriptTailCache? = nil,
         saved: ChatTranscriptTailCache.Tail? = nil) {
        let model = SessionChatModel()
        self.model = model
        self.sessionID = sessionID
        self.task = task
        self.machine = machine
        self.directory = directory
        self.query = query
        self.state = state
        self.cache = cache
        self.continuity = SessionContinuityController(model: model, query: query, session: sessionID,
                                                      task: task, device: "Mac", machine: machine)
        self.liveTail = SessionLiveTailController(model: model, query: query, session: sessionID, task: task, machine: machine)
        if let saved {
            window.replaceTail(saved.page)
            model.apply(.unavailable(lastGood: window.transcript, reason: "Waiting for a fresh transcript"),
                        receivedAt: saved.receivedAt)
            model.markTranscriptGap(since: saved.receivedAt)
        }
        if let state {
            model.restoreReadingPlace(state.place, savedAt: state.savedAt) { [weak self] place in
                guard self?.drawable == true else { return }
                state.setPlace(place)
            }
        }
    }

    deinit {
        readingTask?.cancel()
    }

    private var mounted: Bool { !hosts.isEmpty }
    private var drawable: Bool { hosts.values.contains { $0 != .covered } }
    private var showsChat: Bool { hosts.values.contains(.chat) }

    func activate(_ host: UUID, as presentation: Presentation = .chat, remote: Bool = false) {
        let wasMounted = mounted
        if self.remote, !remote { model.stopWaitingForMachine() }
        self.remote = remote
        hosts[host] = presentation
        if !wasMounted {
            if remote { model.beginWaking() }
            continuity.start()
            follow()
            delivery = SteerDeliverySubscriptions(model: model, query: query, machine: machine)
        }
        if drawable, let pendingTail {
            self.pendingTail = nil
            project(pendingTail)
        }
        liveTail.setVisible(showsChat && !sleeping)
    }

    func deactivate(_ host: UUID) {
        guard hosts.removeValue(forKey: host) != nil else { return }
        liveTail.setVisible(showsChat && !sleeping)
        guard !mounted else { return }
        state?.flush()
        stopReading()
        model.stopWaitingForMachine()
        sleeping = false
        delivery = nil
        if let last = model.reading.current {
            model.apply(.unavailable(lastGood: last, reason: "Waiting for a fresh transcript", readAt: model.reading.readAt))
        } else if model.reading.failure != nil {
            model.apply(model.reading)
        }
    }

    func retry() {
        guard mounted, !sleeping else { return }
        stopReading()
        if remote { model.beginWaking() }
        failed("Waiting for a fresh transcript", explicit: false)
        continuity.start()
        follow()
        liveTail.setVisible(showsChat)
        delivery?.refresh()
    }

    func sleep() {
        guard mounted, !sleeping else { return }
        sleeping = true
        stopReading()
        failed("Waiting for a fresh transcript", explicit: false)
    }

    func wake() {
        guard sleeping else { return }
        sleeping = false
        retry()
    }

    private func stopReading() {
        generation += 1
        pendingTail = nil
        paging = false
        readingTask?.cancel()
        readingTask = nil
        checkpoint = nil
        awaitingCheckpoint = nil
        continuity.stop()
        liveTail.setVisible(false)
    }

    private func reconnecting(generation: Int) {
        guard self.generation == generation else { return }
        failed("Reconnecting for a fresh transcript", explicit: false)
        continuity.stop()
        continuity.start()
        checkpointSequence += 1
        awaitingCheckpoint = checkpointSequence
        checkpoint?(checkpointSequence)
    }

    private func follow() {
        readingTask = Task { [weak self, query, sessionID, task, machine, generation] in
            guard !Task.isCancelled else { return }
            // RegistryQuery only throws here when live reads aren't implemented
            // by this transport. A failed live link never chooses a new route.
            guard let stream = try? query.subscribeSessionTranscript(id: sessionID, task: task, machine: machine) else {
                do {
                    let page = try await query.sessionTranscript(id: sessionID, task: task, machine: machine)
                    if !Task.isCancelled { self?.acceptTail(page, anchor: page.liveTailAnchor, readAt: nil) }
                } catch {
                    if !Task.isCancelled { self?.failed(error.localizedDescription) }
                }
                return
            }
            self?.checkpoint = stream.checkpoint
            stream.onReconnect { [weak self] in
                guard !Task.isCancelled else { return }
                await self?.reconnecting(generation: generation)
            }
            do {
                for try await bytes in stream.lines {
                    let (frame, anchor) = try await Self.decodeFrame(bytes)
                    guard let self, !Task.isCancelled else { break }
                    if let awaitingCheckpoint {
                        guard let answers = frame.answers, answers >= awaitingCheckpoint else { continue }
                        self.awaitingCheckpoint = nil
                    }
                    if let reason = frame.unavailable { failed(reason) }
                    else if let page = frame.body { acceptTail(page, anchor: anchor, readAt: frame.readAt) }
                    else { failed("The Machine did not return a transcript") }
                }
                if !Task.isCancelled { self?.failed("Transcript stream closed") }
            } catch {
                if !Task.isCancelled {
                    self?.failed(stream.unreadable() ?? error.localizedDescription)
                }
            }
            await stream.cancel()
        }
    }

    @concurrent
    private static func decodeFrame(_ bytes: Data) async throws -> sending (SubscriptionFrame<SessionTranscriptPage>, String?) {
        let frame = try JSONDecoder().decode(SubscriptionFrame<SessionTranscriptPage>.self, from: bytes)
        return (frame, frame.body?.liveTailAnchor)
    }

    private func acceptTail(_ page: SessionTranscriptPage, anchor: String?, readAt: Revisions?) {
        guard page.sessionId == sessionID else {
            failed("The Machine did not return this Session's transcript")
            return
        }
        tailRevision += 1
        let tail = Tail(page: page, anchor: anchor, readAt: readAt)
        cache?.save(.init(receivedAt: tail.receivedAt, page: page))
        if drawable {
            project(tail)
        } else {
            // Frames replace the entire tail. A covered window needs only the
            // newest reading, not the projections it would have skipped.
            pendingTail = tail
        }
        model.machineAnswered(page)
    }

    private func project(_ tail: Tail) {
        let page = tail.page
        if case .unreadable(let reason, _) = page.conversation?.content {
            model.apply(.available(ChatTranscript(source: .unreadable(reason: reason), session: page.session),
                                   readAt: tail.readAt))
            if let reason = tail.failure { model.apply(model.reading.failed(reason)) }
        } else {
            window.replaceTail(page)
            publish(readAt: tail.readAt, receivedAt: tail.receivedAt, failure: tail.failure)
            liveTail.setTranscriptAnchor(tail.anchor)
        }
    }

    private func publish(readAt: Revisions?, receivedAt: Date? = nil, failure: String? = nil) {
        guard let transcript = window.transcript else { return }
        let reading = Reading.available(transcript, readAt: readAt)
        model.apply(failure.map(reading.failed) ?? reading, receivedAt: receivedAt)
    }

    private func failed(_ reason: String, explicit: Bool = true) {
        tailRevision += 1
        if explicit { model.stopWaitingForMachine() }
        // A good page received before a broken link is still useful on reveal,
        // but it must arrive as stale rather than clearing the failure.
        pendingTail?.failure = reason
        model.apply(model.reading.failed(reason))
    }

    func loadEarlier() async {
        await loadPage(cursor: { window.older }, read: { cursor in
            try await query.sessionTranscript(id: sessionID, task: task, before: cursor, machine: machine)
        }) { page, cursor in
            if case .unreadable(let reason, _) = page.conversation?.content {
                pagingFailure = reason
                return
            }
            guard window.prepend(page, before: cursor) else { return }
            publish(readAt: model.reading.readAt)
        }
    }

    func loadMore(_ key: ChatItemKey) async {
        await loadPage(cursor: { window.nextChunk(for: key) }, read: { request in
            try await query.sessionTranscriptChunk(id: sessionID, task: task, more: request.token, machine: machine)
        }) { chunk, request in
            guard window.append(chunk, for: request) == .applied, let transcript = window.transcript else { return }
            model.applyExpandedContent(.available(transcript, readAt: model.reading.readAt))
        }
    }

    private func loadPage<Cursor: Equatable, Page>(cursor currentCursor: () -> Cursor?, read: (Cursor) async throws -> Page,
                                                   apply: (Page, Cursor) -> Void) async {
        guard mounted, !paging, model.reading.current != nil, let cursor = currentCursor() else { return }
        let generation = self.generation
        func stillCurrent() -> Bool {
            self.generation == generation && !Task.isCancelled && model.reading.current != nil && currentCursor() == cursor
        }

        paging = true
        pagingFailure = nil
        defer { if self.generation == generation { paging = false } }
        do {
            let page = try await read(cursor)
            if stillCurrent() { apply(page, cursor) }
        } catch {
            if stillCurrent() { await pagingFailed(error, generation: generation) }
        }
    }

    private func pagingFailed(_ error: any Error, generation: Int) async {
        guard let error = error as? ServerError, error.code == .invalid, error.message == "cursor_expired" else {
            pagingFailure = error.localizedDescription
            return
        }
        window.discardHistory()
        let revision = tailRevision
        do {
            let page = try await query.sessionTranscript(id: sessionID, task: task, machine: machine)
            guard self.generation == generation, tailRevision == revision, !Task.isCancelled else { return }
            acceptTail(page, anchor: page.liveTailAnchor, readAt: nil)
        } catch {
            guard self.generation == generation, tailRevision == revision, !Task.isCancelled else { return }
            failed(error.localizedDescription)
        }
    }

    func steer(body: String, requestID: String, delivery: SteerDeliveryMode, directoryOverride: String? = nil) async throws -> ChatSteerReceipt {
        do {
            return try await query.steerSession(directory: directoryOverride ?? directory, session: sessionID, task: task,
                                                message: body, delivery: delivery, requestID: requestID, machine: machine)
                .chatReceipt(task: task)
        } catch let error as ServerError where error.code != nil && !error.mayHaveHappened {
            throw SessionChatModel.SteerRejected(error.message)
        }
    }
}
