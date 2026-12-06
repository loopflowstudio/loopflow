import Foundation
import Loopflow
import Observation

struct SessionTranscriptKey: Hashable {
    let machineId: String?
    let sessionId: String
    let task: String?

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

enum SessionPaneMode: String, CaseIterable {
    case chat = "Chat"
    case tui = "TUI"
}

@MainActor
@Observable
final class SessionTranscriptRegistry {
    static let shared = SessionTranscriptRegistry()

    private struct Entry {
        var mode: SessionPaneMode = .tui
        var store: SessionTranscriptStore?
    }

    private var entries: [SessionTranscriptKey: Entry] = [:]

    func mode(for key: SessionTranscriptKey) -> SessionPaneMode { entries[key]?.mode ?? .tui }

    func setMode(_ mode: SessionPaneMode, for key: SessionTranscriptKey) {
        entries[key, default: Entry()].mode = mode
    }

    func toggle(_ key: SessionTranscriptKey) {
        setMode(mode(for: key) == .chat ? .tui : .chat, for: key)
    }

    func store(for key: SessionTranscriptKey) -> SessionTranscriptStore? { entries[key]?.store }

    @discardableResult
    func open(_ key: SessionTranscriptKey, in sessions: SessionsStore) -> SessionTranscriptStore {
        if let existing = store(for: key) { return existing }
        let store = SessionTranscriptStore(sessionID: key.sessionId, task: key.task,
                                           directory: sessions.repoPath, query: sessions.query)
        entries[key, default: Entry()].store = store
        return store
    }
}

@MainActor
@Observable
final class SessionTranscriptStore {
    let model = SessionChatModel()
    private(set) var pagingFailure: String?

    private let sessionID: String
    private let task: String?
    private let directory: String
    private let query: RegistryQuery

    @ObservationIgnored private var window = SessionTranscriptWindow()
    // SwiftUI can mount a replacement before dismantling the previous host
    // of the same Session, for example when zooming a pane.
    @ObservationIgnored private var hosts: Set<UUID> = []
    @ObservationIgnored private var visibility = 0
    @ObservationIgnored private var tailRevision = 0
    @ObservationIgnored private var readingTask: Task<Void, Never>?
    @ObservationIgnored private var paging = false
    @ObservationIgnored private var deliveryTasks: [String: Task<Void, Never>] = [:]

    init(sessionID: String, task: String?, directory: String, query: RegistryQuery) {
        self.sessionID = sessionID
        self.task = task
        self.directory = directory
        self.query = query
        model.onSavedSteersChanged = { [weak self] in self?.syncDeliveryWatches($0) }
    }

    deinit {
        readingTask?.cancel()
        for task in deliveryTasks.values { task.cancel() }
    }

    private var visible: Bool { !hosts.isEmpty }

    func activate(_ host: UUID) {
        let wasVisible = visible
        hosts.insert(host)
        guard !wasVisible else { return }
        follow()
        syncDeliveryWatches(model.savedSteerIDs)
    }

    func deactivate(_ host: UUID) {
        guard hosts.remove(host) != nil, !visible else { return }
        visibility += 1
        paging = false
        readingTask?.cancel()
        readingTask = nil
        syncDeliveryWatches([])
        if let last = model.reading.current {
            model.apply(.unavailable(lastGood: last, reason: "Waiting for a fresh transcript", readAt: model.reading.readAt))
        } else if model.reading.failure != nil {
            model.apply(model.reading)
        }
    }

    func retry() {
        guard visible else { return }
        readingTask?.cancel()
        follow()
        syncDeliveryWatches(model.savedSteerIDs)
    }

    private func follow() {
        readingTask = Task { [weak self, query, sessionID, task] in
            guard !Task.isCancelled else { return }
            // RegistryQuery only throws here when live reads aren't implemented
            // by this transport. A failed live link never chooses a new route.
            guard let stream = try? query.subscribeSessionTranscript(id: sessionID, task: task) else {
                do {
                    let page = try await query.sessionTranscript(id: sessionID, task: task)
                    if !Task.isCancelled { self?.acceptTail(page, readAt: nil) }
                } catch {
                    if !Task.isCancelled { self?.failed(error.localizedDescription) }
                }
                return
            }
            do {
                for try await bytes in stream.lines {
                    let frame = try await Self.decodeFrame(bytes)
                    guard !Task.isCancelled else { break }
                    if let reason = frame.unavailable { self?.failed(reason) }
                    else if let page = frame.body { self?.acceptTail(page, readAt: frame.readAt) }
                    else { self?.failed("The Machine did not return a transcript") }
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
    private static func decodeFrame(_ bytes: Data) async throws -> sending SubscriptionFrame<SessionTranscriptPage> {
        try JSONDecoder().decode(SubscriptionFrame<SessionTranscriptPage>.self, from: bytes)
    }

    private func acceptTail(_ page: SessionTranscriptPage, readAt: Revisions?) {
        tailRevision += 1
        if case .unreadable(let reason, _) = page.sourceState {
            model.apply(.available(ChatTranscript(source: .unreadable(reason: reason)), readAt: readAt))
        } else {
            window.replaceTail(page)
            publish(readAt: readAt, receivedAt: Date())
        }
    }

    private func publish(readAt: Revisions?, receivedAt: Date? = nil) {
        guard let transcript = window.transcript else { return }
        model.apply(.available(transcript, readAt: readAt), receivedAt: receivedAt)
    }

    private func failed(_ reason: String) {
        tailRevision += 1
        model.apply(model.reading.failed(reason))
    }

    func loadEarlier() async {
        await loadPage(cursor: { window.older }, read: { cursor in
            try await query.sessionTranscript(id: sessionID, task: task, before: cursor)
        }) { page, cursor in
            if case .unreadable(let reason, _) = page.sourceState {
                pagingFailure = reason
                return
            }
            guard window.prepend(page, before: cursor) else { return }
            publish(readAt: model.reading.readAt)
        }
    }

    func loadMore(_ key: ChatItemKey) async {
        await loadPage(cursor: { window.nextChunk(for: key) }, read: { request in
            try await query.sessionTranscriptChunk(id: sessionID, task: task, more: request.token)
        }) { chunk, request in
            guard window.append(chunk, for: request) == .applied else { return }
            publish(readAt: model.reading.readAt)
        }
    }

    private func loadPage<Cursor: Equatable, Page>(cursor currentCursor: () -> Cursor?, read: (Cursor) async throws -> Page,
                                                   apply: (Page, Cursor) -> Void) async {
        guard visible, !paging, model.reading.current != nil, let cursor = currentCursor() else { return }
        let generation = visibility
        func stillCurrent() -> Bool {
            visibility == generation && !Task.isCancelled && model.reading.current != nil && currentCursor() == cursor
        }

        paging = true
        pagingFailure = nil
        defer { if visibility == generation { paging = false } }
        do {
            let page = try await read(cursor)
            if stillCurrent() { apply(page, cursor) }
        } catch {
            if stillCurrent() { await pagingFailed(error, visibility: generation) }
        }
    }

    private func pagingFailed(_ error: any Error, visibility generation: Int) async {
        guard let error = error as? ServerError, error.code == .invalid, error.message == "cursor_expired" else {
            pagingFailure = error.localizedDescription
            return
        }
        window.discardHistory()
        let revision = tailRevision
        do {
            let page = try await query.sessionTranscript(id: sessionID, task: task)
            guard visibility == generation, tailRevision == revision, !Task.isCancelled else { return }
            acceptTail(page, readAt: nil)
        } catch {
            guard visibility == generation, tailRevision == revision, !Task.isCancelled else { return }
            failed(error.localizedDescription)
        }
    }

    func steer(body: String, requestID: String) async throws -> ChatSteerReceipt {
        do {
            return try await query.steerSession(directory: directory, session: sessionID, task: task,
                                                message: body, requestID: requestID)
                .chatReceipt
        } catch let error as ServerError where error.code != nil && !error.mayHaveHappened {
            throw SessionChatModel.SteerRejected(error.message)
        }
    }

    private func syncDeliveryWatches(_ saved: [String]) {
        let wanted = visible ? Set(saved.suffix(SessionChatModel.deliveryWatchLimit)) : []
        for id in deliveryTasks.keys where !wanted.contains(id) {
            deliveryTasks.removeValue(forKey: id)?.cancel()
        }
        for id in wanted where deliveryTasks[id] == nil {
            guard let stream = try? query.subscribeSteerDelivery(steerID: id, task: task) else { continue }
            deliveryTasks[id] = Task { [weak self] in
                do {
                    for try await bytes in stream.lines {
                        guard !Task.isCancelled else { break }
                        if let frame = try? JSONDecoder().decode(SubscriptionFrame<SteerDelivery>.self, from: bytes),
                           frame.unavailable == nil, let delivery = frame.body {
                            self?.model.apply(delivery.sentence, forSteer: id)
                        }
                    }
                } catch {
                    // The last saved sentence survives a failed stream.
                }
                await stream.cancel()
                if !Task.isCancelled { self?.deliveryTasks.removeValue(forKey: id) }
            }
        }
    }
}
