import Foundation
import Loopflow
import Observation

struct SessionTranscriptKey: Hashable {
    let machineId: String?
    let sessionId: String

    @MainActor
    init?(pane: PaneState, workspace: SessionsWorkspace) {
        guard let sessionId = pane.sessionId else { return nil }
        machineId = pane.content.location?.machineId ?? workspace.location?.machineId ?? workspace.localMachineId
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
        let store = SessionTranscriptStore(sessionID: key.sessionId, directory: sessions.repoPath, query: sessions.query)
        entries[key, default: Entry()].store = store
        return store
    }
}

typealias SessionSteerTransport = @Sendable (_ operation: JSONValue, _ requestID: String?) async throws -> RawJSON

@MainActor
@Observable
final class SessionTranscriptStore {
    let model = SessionChatModel()
    private(set) var pagingFailure: String?

    private let sessionID: String
    private let directory: String
    private let query: RegistryQuery
    private let operate: SessionSteerTransport

    @ObservationIgnored private var window = SessionTranscriptWindow()
    // SwiftUI can mount a replacement before dismantling the previous host
    // of the same Session, for example when zooming a pane.
    @ObservationIgnored private var hosts: Set<UUID> = []
    @ObservationIgnored private var visibility = 0
    @ObservationIgnored private var tailRevision = 0
    @ObservationIgnored private var readingTask: Task<Void, Never>?
    @ObservationIgnored private var paging = false
    @ObservationIgnored private var deliveryTask: Task<Void, Never>?
    @ObservationIgnored private var refreshRequested = false
    @ObservationIgnored private var nextReceipt = 0

    init(sessionID: String, directory: String, query: RegistryQuery,
         operate: @escaping SessionSteerTransport = { try await ServerClient.rawOperation($0, requestID: $1) }) {
        self.sessionID = sessionID
        self.directory = directory
        self.query = query
        self.operate = operate
    }

    private var visible: Bool { !hosts.isEmpty }

    func activate(_ host: UUID) {
        let wasVisible = visible
        hosts.insert(host)
        guard !wasVisible else { return }
        follow()
    }

    func deactivate(_ host: UUID) {
        guard hosts.remove(host) != nil, !visible else { return }
        visibility += 1
        paging = false
        readingTask?.cancel()
        readingTask = nil
        deliveryTask?.cancel()
        deliveryTask = nil
        refreshRequested = false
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
    }

    private func follow() {
        readingTask = Task { [weak self, query, sessionID] in
            guard !Task.isCancelled else { return }
            // RegistryQuery only throws here when live reads aren't implemented
            // by this transport. A failed live link never chooses a new route.
            guard let stream = try? query.subscribeSessionTranscript(id: sessionID) else {
                do {
                    let page = try await query.sessionTranscript(id: sessionID)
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
        requestDeliveryRefresh()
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
            try await query.sessionTranscript(id: sessionID, before: cursor)
        }) { page, cursor in
            if case .unreadable(let reason, _) = page.sourceState {
                pagingFailure = reason
                return
            }
            window.prepend(page, before: cursor)
            publish(readAt: model.reading.readAt)
        }
    }

    func loadMore(_ key: ChatItemKey) async {
        guard let slot = window.nextChunk(for: key) else { return }
        await loadPage(cursor: { window.chunkCursor(at: slot) }, read: { cursor in
            try await query.sessionTranscriptChunk(id: sessionID, more: cursor)
        }) { chunk, cursor in
            window.append(chunk, at: slot, after: cursor)
            publish(readAt: model.reading.readAt)
        }
    }

    private func loadPage<Page>(cursor currentCursor: () -> String?, read: (String) async throws -> Page,
                                apply: (Page, String) -> Void) async {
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
        window.invalidateCursors()
        let revision = tailRevision
        do {
            let page = try await query.sessionTranscript(id: sessionID)
            guard visibility == generation, tailRevision == revision, !Task.isCancelled else { return }
            acceptTail(page, readAt: nil)
        } catch {
            guard visibility == generation, tailRevision == revision, !Task.isCancelled else { return }
            failed(error.localizedDescription)
        }
    }

    func steer(body: String, requestID: String) async throws -> ChatSteerReceipt {
        do {
            let response = try await operate(.object([
                "kind": .string("session.steer"),
                "directory": .string(directory),
                "session": .string(sessionID),
                "message": .string(body),
            ]), requestID)
            return try response.decode(SteerReceiptWire.self).receipt
        } catch let error as ServerError where error.code != nil && !error.mayHaveHappened {
            throw SessionChatModel.SteerRejected(error.message)
        }
    }

    private func requestDeliveryRefresh() {
        refreshRequested = true
        guard deliveryTask == nil, !savedSteers.isEmpty else { return }
        deliveryTask = Task { [weak self] in
            while !Task.isCancelled, let self, self.refreshRequested {
                self.refreshRequested = false
                await self.refreshDelivery()
            }
            if !Task.isCancelled { self?.deliveryTask = nil }
        }
    }

    private var savedSteers: [String] {
        model.submissions.compactMap {
            if case .saved(let receipt) = $0.state { return receipt.steerID }
            return nil
        }
    }

    private func refreshDelivery() async {
        let steers = savedSteers
        guard !steers.isEmpty else { return }
        // The read gives sentences, not a delivered flag. Rotate a bounded
        // batch instead of guessing from prose or polling every saved steer.
        for _ in 0..<min(4, steers.count) {
            let steer = steers[nextReceipt % steers.count]
            nextReceipt = (nextReceipt + 1) % steers.count
            do {
                let answer = try await operate(.object(["kind": .string("steer.delivery"), "steer": .string(steer)]), nil)
                try Task.checkCancellation()
                if let sentence = try answer.decode(SteerReadersWire.self).sentence(for: sessionID) {
                    model.apply(sentence, forSteer: steer)
                }
            } catch {
                // A missing delivery update doesn't revoke a saved receipt.
                return
            }
        }
    }
}
