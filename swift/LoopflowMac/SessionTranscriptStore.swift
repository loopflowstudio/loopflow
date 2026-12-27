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

    func file(in directory: URL) -> URL {
        directory.appending(component: route).appending(component: Self.routeComponent(sessionId) + ".json")
    }

    static func routeComponent(_ value: String) -> String {
        let allowed = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_")
        return value.addingPercentEncoding(withAllowedCharacters: allowed) ?? ""
    }
}

@MainActor
@Observable
final class SessionTranscriptRegistry {
    static let shared: SessionTranscriptRegistry = {
        let registry = SessionTranscriptRegistry(directory: DesktopPaths.homeDirectory)
        NotificationCenter.default.addObserver(forName: NSApplication.willTerminateNotification, object: nil,
                                               queue: .main) { [weak registry] _ in
            MainActor.assumeIsolated { registry?.flush() }
        }
        return registry
    }()

    private let directory: URL
    @ObservationIgnored private var states: [SessionTranscriptKey: SessionChatStateStore] = [:]
    private var stores: [SessionTranscriptKey: SessionTranscriptStore] = [:]

    init(directory: URL) { self.directory = directory }

    func flush() {
        states.values.forEach { $0.flush() }
        stores.values.forEach { $0.draftFile.flush() }
    }

    func mode(for key: SessionTranscriptKey) -> SessionChatStateStore.Mode? { state(for: key).mode }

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
    func open(_ key: SessionTranscriptKey, query: RegistryQuery) async -> SessionTranscriptStore {
        if let existing = store(for: key) { return existing }
        let cache = ChatTranscriptTailCache(directory: self.directory.appending(path: "session-chat-tails").appending(component: key.route))
        let saved = await Task.detached { cache.load(key.sessionId) }.value
        // Another window may have opened this Session during the disk read.
        if let existing = store(for: key) { return existing }
        let draftURL = key.file(in: directory.appending(path: "session-chat-drafts"))
        let store = SessionTranscriptStore(key: key, query: query, draftURL: draftURL,
                                           state: state(for: key), cache: cache, saved: saved)
        stores[key] = store
        return store
    }
}

@MainActor
@Observable
final class SessionTranscriptStore {
    enum Presentation {
        case chat, terminal, covered
    }

    let model: SessionChatModel
    let draftFile: ChatDraftFile
    private(set) var pagingFailure: String?

    private let key: SessionTranscriptKey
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
        let readAt: Revisions?
        let receivedAt = Date()
        var failure: String?
    }

    @ObservationIgnored private var tailRevision = 0
    @ObservationIgnored private var readingTask: Task<Void, Never>?
    @ObservationIgnored private var sleeping = false
    @ObservationIgnored private var remote = false
    @ObservationIgnored private var paging = false
    @ObservationIgnored private var delivery: SteerDeliverySubscriptions?

    init(key: SessionTranscriptKey, query: RegistryQuery, draftURL: URL,
         state: SessionChatStateStore? = nil, cache: ChatTranscriptTailCache? = nil,
         saved: ChatTranscriptTailCache.Tail? = nil) {
        let model = SessionChatModel()
        self.model = model
        self.key = key
        self.query = query
        self.state = state
        self.cache = cache
        self.draftFile = ChatDraftFile(url: draftURL, machineID: key.machineId, sessionID: key.sessionId, model: model)
        self.continuity = SessionContinuityController(model: model, query: query, session: key.sessionId,
                                                      task: key.task, device: "Mac", machine: key.machineId)
        self.liveTail = SessionLiveTailController(model: model, query: query, session: key.sessionId, task: key.task, machine: key.machineId)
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
            delivery = SteerDeliverySubscriptions(model: model, query: query, machine: key.machineId)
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
        draftFile.flush()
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
        continuity.stop()
        liveTail.setVisible(false)
    }

    private func follow() {
        readingTask = Task { [weak self, query, key] in
            guard !Task.isCancelled else { return }
            // RegistryQuery only throws here when live reads aren't implemented
            // by this transport. A failed live link never chooses a new route.
            guard let stream = try? query.subscribeSessionTranscript(id: key.sessionId, task: key.task, machine: key.machineId) else {
                do {
                    let page = try await query.sessionTranscript(id: key.sessionId, task: key.task, machine: key.machineId)
                    if !Task.isCancelled { self?.acceptTail(page, readAt: nil) }
                } catch {
                    if !Task.isCancelled { self?.failed(error.localizedDescription) }
                }
                return
            }
            do {
                for try await frame in stream.updates {
                    guard let self, !Task.isCancelled else { break }
                    if let reason = frame.unavailable { failed(reason) }
                    else if let page = frame.body { acceptTail(page, readAt: frame.readAt) }
                    else { failed("The Machine did not return a transcript") }
                }
                if !Task.isCancelled { self?.failed("Transcript stream closed") }
            } catch {
                if !Task.isCancelled { self?.failed(error.localizedDescription) }
            }
            stream.cancel()
        }
    }

    private func acceptTail(_ page: SessionTranscriptPage, readAt: Revisions?) {
        guard page.sessionId == key.sessionId else {
            failed("The Machine did not return this Session's transcript")
            return
        }
        tailRevision += 1
        let tail = Tail(page: page, readAt: readAt)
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
            liveTail.setTranscriptAnchor(page.liveTailAnchor)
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
            try await query.sessionTranscript(id: key.sessionId, task: key.task, before: cursor, machine: key.machineId)
        }) { page, cursor in
            if case .unreadable(let reason, _) = page.conversation?.content {
                pagingFailure = reason
                return
            }
            guard window.prepend(page, before: cursor) else { return }
            publish(readAt: model.reading.readAt)
        }
    }

    func loadMore(_ item: ChatItemKey) async {
        await loadPage(cursor: { window.nextChunk(for: item) }, read: { request in
            try await query.sessionTranscriptChunk(id: key.sessionId, task: key.task, more: request.token, machine: key.machineId)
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
            let page = try await query.sessionTranscript(id: key.sessionId, task: key.task, machine: key.machineId)
            guard self.generation == generation, tailRevision == revision, !Task.isCancelled else { return }
            acceptTail(page, readAt: nil)
        } catch {
            guard self.generation == generation, tailRevision == revision, !Task.isCancelled else { return }
            failed(error.localizedDescription)
        }
    }

    func steer(body: String, requestID: String, delivery: SteerDeliveryMode) async throws -> ChatSteerReceipt {
        let pending = try draftFile.prepareSteer(body: body, requestID: requestID, task: key.task, delivery: delivery)
        do {
            return try await query.steerSession(session: pending.sessionID, task: pending.task, message: pending.body,
                                                delivery: delivery, requestID: pending.id, machine: pending.machineID)
                .chatReceipt(task: pending.task)
        } catch let error as ServerError where error.isDefiniteRefusal {
            throw SessionChatModel.SteerRejected(error.chatSteerRejection)
        }
    }
}
