import Foundation
import Loopflow
import Observation
import os

/// One Session's Chat, on the paired Machine's control connection.
@MainActor
@Observable
public final class SessionTranscriptStream {
    public let model = SessionChatModel()
    public let sessionID: String
    public private(set) var sessionMissing = false
    public private(set) var isLive = false
    public private(set) var notice: String?
    public private(set) var draftWarning: String?
    public private(set) var isSending = false

    private let client: RemoteMobileClient
    private let cache: SessionTranscriptCache
    private var draft: SessionTranscriptCache.Draft?
    private var restoredIDs: Set<String> = []

    @ObservationIgnored private var window = SessionTranscriptAssembler()
    @ObservationIgnored private var watch: ServerWatch<RawJSON>?
    @ObservationIgnored private var reader: Task<Void, Never>?
    @ObservationIgnored private var deadline: Task<Void, Never>?
    @ObservationIgnored private var receiptRefresh: Task<Void, Never>?
    @ObservationIgnored private var active: UUID?
    @ObservationIgnored private var pageRead: UUID?
    @ObservationIgnored private var hasConnected = false
    @ObservationIgnored private var checkpoint: Int = 0
    @ObservationIgnored private var awaitingCheckpoint = false
    @ObservationIgnored private var forgotten = false

    private static let log = Logger(subsystem: "studio.loopflow", category: "SessionChat")

    init(sessionID: String, client: RemoteMobileClient, cache: SessionTranscriptCache) {
        self.sessionID = sessionID
        self.client = client
        self.cache = cache
        if let saved = cache.loadTail(sessionID), saved.page.sessionId == sessionID {
            window.replaceTail(saved.page)
            model.apply(.unavailable(lastGood: window.transcript, reason: "Waiting for a live transcript."),
                        receivedAt: saved.receivedAt)
        }
        restoreDraft()
    }

    deinit {
        reader?.cancel()
        deadline?.cancel()
        watch?.cancel()
        receiptRefresh?.cancel()
    }

    public var restoredUnconfirmed: [PendingSessionSteer] {
        draft?.pending.filter { restoredIDs.contains($0.id) } ?? []
    }

    public var canResendRestored: Bool { isLive && !isSending && draft != nil }

    public func resume() {
        guard active == nil, !forgotten else { return }
        restoreDraft()
        let run = UUID()
        active = run
        sessionMissing = false
        hasConnected = false
        awaitingCheckpoint = false
        let watch = client.observeSessionTranscript(id: sessionID) { [weak self] in
            self?.connecting(run)
        }
        self.watch = watch
        let (updates, continuation) = AsyncThrowingStream<TailUpdate, any Error>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let decoder = Task.detached {
            do {
                var confirmed = 0
                for try await raw in watch.updates {
                    var update = try TailUpdate(raw)
                    // An acknowledgement survives replacement by a newer frame.
                    confirmed = max(confirmed, update.confirmed)
                    update.confirmed = confirmed
                    continuation.yield(update)
                }
                continuation.finish()
            } catch {
                continuation.finish(throwing: error)
            }
        }
        reader = Task { [weak self] in
            defer { decoder.cancel() }
            do {
                for try await update in updates {
                    guard let self, active == run else { return }
                    receive(update)
                }
                throw RegistryQueryError("Transcript updates ended. Retry to reconnect.")
            } catch {
                guard let self, active == run else { return }
                ended(error)
            }
        }
    }

    public func suspend() {
        if forgotten { return }
        persistDraft()
        stop()
        window.discardHistory()
        if model.reading.value != nil {
            unavailable("Waiting for a live transcript.")
        }
    }

    public func retry() {
        stop()
        unavailable("Waiting for a live transcript.")
        resume()
    }

    fileprivate func forget() {
        forgotten = true
        stop()
        draft = nil
        restoredIDs.removeAll()
        model.draft = ""
    }

    private func stop() {
        active = nil
        isLive = false
        reader?.cancel()
        reader = nil
        deadline?.cancel()
        deadline = nil
        watch?.cancel()
        watch = nil
        receiptRefresh?.cancel()
        receiptRefresh = nil
        pageRead = nil
    }

    private func connecting(_ run: UUID) {
        guard active == run else { return }
        if hasConnected {
            unavailable("Reconnecting for a live transcript.")
            // An unchanged subscription can resume without sending a reading.
            // Ask it to confirm a fresh baseline before making Chat writable.
            awaitingCheckpoint = true
            checkpoint += 1
            watch?.checkpoint(UInt64(checkpoint))
        }
        hasConnected = true
        deadline?.cancel()
        deadline = Task { [weak self] in
            do { try await Task.sleep(for: ServerLink.readDeadline) } catch { return }
            guard let self, active == run else { return }
            ended(RegistryQueryError("The Machine did not answer the transcript subscription in time."))
        }
    }

    private func ended(_ error: any Error) {
        stop()
        sessionMissing = (error as? ServerError)?.code == .notFound
        unavailable(error.localizedDescription)
    }

    private func receive(_ update: TailUpdate) {
        if awaitingCheckpoint {
            guard update.confirmed >= checkpoint else { return }
            awaitingCheckpoint = false
        }
        deadline?.cancel()
        deadline = nil
        if let reason = update.unavailable {
            unavailable(reason)
            return
        }
        guard let page = update.page, page.sessionId == sessionID else {
            ended(RegistryQueryError("The Machine did not return this Session's transcript."))
            return
        }
        isLive = true
        if case .unreadable(let reason, _) = page.sourceState {
            // This Machine can still receive a steer. Don't replace or re-date
            // the available rows with an unreadable provider source.
            model.apply(.available(ChatTranscript(source: .unreadable(reason: reason))))
        } else {
            let sourceChanged = window.tail?.window.sourceGen != page.window.sourceGen
            if window.replaceTail(page) {
                pageRead = nil
                notice = "The live transcript moved past the loaded history. Load earlier to read it again."
            }
            if sourceChanged { pageRead = nil }
            if let bytes = update.cacheBytes {
                do { try cache.saveTail(bytes, sessionID: sessionID) }
                catch { Self.log.error("Couldn't cache a Session transcript") }
            }
            applyWindow(receivedAt: update.receivedAt)
        }
        refreshSavedReceipts()
    }

    private struct TailUpdate: Sendable {
        var confirmed: Int
        let receivedAt: Date
        let unavailable: String?
        let page: SessionTranscriptPage?
        let cacheBytes: Data?

        init(_ raw: RawJSON) throws {
            receivedAt = .now
            let frame = try raw.decode(SubscriptionFrame<SessionTranscriptPage>.self)
            confirmed = frame.answers ?? 0
            unavailable = frame.unavailable
            page = frame.body
            if let page, unavailable == nil, case .unreadable = page.sourceState {
                cacheBytes = nil
            } else if let page, unavailable == nil {
                cacheBytes = try? JSONEncoder().encode(SessionTranscriptCache.Tail(receivedAt: receivedAt, page: page))
            } else {
                cacheBytes = nil
            }
        }
    }

    private func unavailable(_ reason: String) {
        isLive = false
        pageRead = nil
        model.apply(.unavailable(lastGood: window.transcript, reason: reason), receivedAt: model.receivedAt)
    }

    private func applyWindow(receivedAt: Date? = nil) {
        guard let transcript = window.transcript else { return }
        model.apply(.available(transcript), receivedAt: receivedAt ?? model.receivedAt)
    }

    public func loadEarlier() async {
        guard model.reading.current != nil, let cursor = window.older else { return }
        guard !window.atHistoryLimit else {
            notice = "Eight earlier pages are loaded. Use the terminal for more history."
            return
        }
        await readPage { [self] read in
            let page = try await client.query.sessionTranscript(id: sessionID, before: cursor)
            guard pageRead == read, model.reading.current != nil, window.older == cursor else { return }
            guard page.sessionId == sessionID, window.prepend(page, before: cursor) else {
                throw RegistryQueryError("The Machine did not return an earlier transcript page.")
            }
            applyWindow()
        }
    }

    public func loadMore(_ key: ChatItemKey) async {
        guard model.reading.current != nil, let request = window.more(key) else { return }
        await readPage { [self] read in
            let chunk = try await client.query.sessionTranscriptChunk(id: sessionID, more: request.token)
            guard pageRead == read, model.reading.current != nil else { return }
            switch window.append(chunk, for: request) {
            case .applied: applyWindow()
            case .stale: break
            case .invalid: throw RegistryQueryError("The Machine did not return the next part of this item.")
            case .full: notice = "Expanded text has reached its memory limit. Use the terminal for the full output."
            }
        }
    }

    private func readPage(_ read: (UUID) async throws -> Void) async {
        guard pageRead == nil else { return }
        let id = UUID()
        pageRead = id
        defer { if pageRead == id { pageRead = nil } }
        notice = nil
        do {
            try await read(id)
        } catch let error as ServerError where error.code == .invalid && error.message == "cursor_expired" {
            guard pageRead == id else { return }
            window.discardHistory()
            notice = "The transcript changed. Reloading the latest page."
            retry()
        } catch {
            guard pageRead == id, !Task.isCancelled else { return }
            notice = error.localizedDescription
        }
    }

    private func restoreDraft() {
        guard draft == nil else { return }
        do {
            let saved = try cache.loadDraft(sessionID)
            if model.draft.isEmpty { model.draft = saved.text }
            draft = saved
            restoredIDs = Set(saved.pending.map(\.id))
            draftWarning = nil
        } catch {
            draftWarning = "Couldn't read the saved draft or steers. They won't be overwritten. Retry to read them again."
            Self.log.error("Couldn't read a Session's saved draft or steers")
        }
    }

    /// Call on draft or submission edits, including Dismiss in the shared composer.
    public func persistDraft() {
        guard !forgotten, var saved = draft else { return }
        let visible = Set(model.submissions.map(\.id)).union(restoredIDs)
        saved.pending.removeAll { !visible.contains($0.id) }
        saved.text = model.draft
        if saved != draft || draftWarning != nil { saveDraft(saved) }
    }

    private func saveDraft(_ saved: SessionTranscriptCache.Draft) {
        guard !forgotten else { return }
        draft = saved
        do {
            try cache.saveDraft(saved, sessionID: sessionID)
            draftWarning = nil
        } catch {
            draftWarning = "Couldn't save the draft or update unconfirmed steers on this phone."
            Self.log.error("Couldn't save a Session's draft or steers")
        }
    }

    public func steer(body: String, requestID: String, directory: String) async throws -> ChatSteerReceipt {
        guard !forgotten, isLive, !isSending else {
            throw SessionChatModel.SteerRejected("Wait for a live transcript and any current send to finish.")
        }
        guard var saved = draft else {
            throw SessionChatModel.SteerRejected("Couldn't read saved steers. Nothing was sent.")
        }
        if let pending = saved.pending.first(where: { $0.id == requestID }) {
            return try await send(pending, firstSend: false)
        }

        let pending = PendingSessionSteer(id: requestID, body: body, machineID: cache.machineID,
                                          sessionID: sessionID, directory: directory)
        saved.text = model.draft
        saved.pending.append(pending)
        do {
            try cache.saveDraft(saved, sessionID: sessionID)
            draft = saved
            draftWarning = nil
        } catch {
            throw SessionChatModel.SteerRejected("Couldn't save this steer on the phone. Nothing was sent.")
        }
        return try await send(pending, firstSend: true)
    }

    public func resendRestored(_ id: String) async {
        guard canResendRestored, let pending = restoredUnconfirmed.first(where: { $0.id == id }) else { return }
        do {
            notice = try await send(pending, firstSend: false).sentence
        } catch {
            let reason = (error as? SessionChatModel.SteerRejected)?.reason ?? error.localizedDescription
            notice = "Delivery still unconfirmed. \(reason)"
        }
    }

    public func dismissRestored(_ id: String) {
        guard !isSending, restoredIDs.contains(id) else { return }
        removePending(id)
    }

    private func send(_ pending: PendingSessionSteer, firstSend: Bool) async throws -> ChatSteerReceipt {
        isSending = true
        defer { isSending = false }
        do {
            let receipt = try await client.steerSession(pending)
            removePending(pending.id)
            return receipt
        } catch let rejection as SessionChatModel.SteerRejected {
            if firstSend { removePending(pending.id, restore: pending.body) }
            throw rejection
        }
    }

    private func removePending(_ id: String, restore body: String? = nil) {
        guard !forgotten, var saved = draft else { return }
        restoredIDs.remove(id)
        saved.pending.removeAll { $0.id == id }
        saved.text = model.draft.isEmpty ? body ?? "" : model.draft
        saveDraft(saved)
    }

    private func refreshSavedReceipts() {
        guard receiptRefresh == nil else { return }
        let ids = model.submissions.compactMap { submission -> String? in
            if case .saved(let receipt) = submission.state { return receipt.steerID }
            return nil
        }
        guard !ids.isEmpty else { return }
        let client = client
        receiptRefresh = Task { [weak self] in
            for id in ids {
                guard !Task.isCancelled else { return }
                let readers = try? await client.steerDelivery(steerID: id)
                guard !Task.isCancelled, let self else { return }
                if let summary = readers?.summary {
                    model.apply("Saved \(id) · \(summary)", forSteer: id)
                }
            }
            if !Task.isCancelled { self?.receiptRefresh = nil }
        }
    }
}

/// Keep Chat models across pane switches, with one live transcript per paired Machine.
@MainActor
public final class SessionChats {
    private let client: RemoteMobileClient
    private let cache: SessionTranscriptCache
    private var streams: [String: SessionTranscriptStream] = [:]
    private var selected: SessionTranscriptStream?
    private var foreground = false

    public convenience init(client: RemoteMobileClient) {
        self.init(client: client, cache: SessionTranscriptCache(machineID: client.savedMachine.machineID))
    }

    init(client: RemoteMobileClient, cache: SessionTranscriptCache) {
        self.client = client
        self.cache = cache
    }

    public func stream(for sessionID: String) -> SessionTranscriptStream {
        if let stream = streams[sessionID] { return stream }
        let stream = SessionTranscriptStream(sessionID: sessionID, client: client, cache: cache)
        streams[sessionID] = stream
        return stream
    }

    public func select(_ sessionID: String?) {
        guard selected?.sessionID != sessionID else { return }
        selected?.suspend()
        selected = sessionID.map { stream(for: $0) }
        if foreground { selected?.resume() }
    }

    public func setForeground(_ foreground: Bool) {
        guard self.foreground != foreground else { return }
        self.foreground = foreground
        if foreground { selected?.resume() } else { selected?.suspend() }
    }

    public func forget() throws {
        for stream in streams.values { stream.forget() }
        selected = nil
        streams.removeAll()
        try cache.forget()
    }
}
