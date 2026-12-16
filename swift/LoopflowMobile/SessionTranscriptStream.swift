import Foundation
import Loopflow
import Observation
import os

/// One Session's Chat, on the paired Machine's control connection.
@MainActor
@Observable
public final class SessionTranscriptStream {
    enum Route: Equatable {
        case work(String)
        case machine(String)

        var task: String? {
            if case .work(let id) = self { return id }
            return nil
        }

        var machine: String? {
            if case .machine(let id) = self { return id }
            return nil
        }
    }

    public let model = SessionChatModel()
    public let sessionID: String
    let route: Route
    public var work: WorkId? { route.task.map { WorkId($0) } }
    public var showsComposer: Bool { route.task != nil }
    public private(set) var sessionMissing = false
    public private(set) var isLive = false
    public private(set) var notice: String?
    public private(set) var draftWarning: String?

    private let client: RemoteMobileClient
    private let cache: SessionTranscriptCache
    private var draft: SessionTranscriptCache.Draft?

    @ObservationIgnored private var window = SessionTranscriptWindow(earlierLimit: 8, expansionBytes: 2 * 1024 * 1024)
    @ObservationIgnored private var watch: ServerWatch<RawJSON>?
    @ObservationIgnored private var reader: Task<Void, Never>?
    @ObservationIgnored private var deadline: Task<Void, Never>?
    @ObservationIgnored private var delivery: SteerDeliverySubscriptions?
    @ObservationIgnored private var active: UUID?
    @ObservationIgnored private var pageRead: UUID?
    @ObservationIgnored private var requiredCheckpoint: Int?
    @ObservationIgnored private var invalidated = false
    @ObservationIgnored private lazy var continuity = SessionContinuityController(
        model: model, query: client.query, session: sessionID, task: route.task, device: "iPhone"
    )
    @ObservationIgnored private lazy var liveTail = SessionLiveTailController(
        model: model, query: client.query, session: sessionID, task: route.task
    )
    fileprivate var liveTailVisible = true {
        didSet {
            if active != nil, liveTailVisible != oldValue { liveTail.setVisible(liveTailVisible) }
        }
    }

    private static let log = Logger(subsystem: "studio.loopflow", category: "SessionChat")

    init(sessionID: String, route: Route, client: RemoteMobileClient, cache: SessionTranscriptCache,
         invalidated: Bool = false) {
        self.sessionID = sessionID
        self.route = route
        self.client = client
        self.cache = cache
        self.invalidated = invalidated
        guard !invalidated else { return }
        if let saved = cache.tails.load(sessionID) {
            window.replaceTail(saved.page)
            model.apply(.unavailable(lastGood: window.transcript, reason: "Waiting for a live transcript."),
                        receivedAt: saved.receivedAt)
            model.markTranscriptGap(since: saved.receivedAt)
        }
        if showsComposer {
            model.isDraftLoaded = { [weak self] in self?.draft != nil }
            model.onRecoveryChange = { [weak self] id, state in self?.reconcile(id, state: state) }
            retryStorage()
        }
    }

    deinit {
        reader?.cancel()
        deadline?.cancel()
        watch?.cancel()
    }

    public func resume() {
        guard active == nil, !invalidated else { return }
        model.beginWaking()
        if showsComposer {
            if draftWarning != nil { retryStorage() }
            continuity.start()
            liveTail.setVisible(liveTailVisible)
            delivery = SteerDeliverySubscriptions(model: model, query: client.query)
        }
        let run = UUID()
        active = run
        sessionMissing = false
        requiredCheckpoint = nil
        let watch = client.observe(.sessionTranscript(id: sessionID, task: route.task, before: nil, machine: route.machine)) { [weak self] in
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
        if invalidated { return }
        model.stopWaitingForMachine()
        persistDraft()
        let wasLive = isLive
        stop()
        window.discardHistory()
        if wasLive || model.reading.value != nil {
            unavailable("Waiting for a live transcript.")
        }
    }

    public func retry() {
        stop()
        unavailable("Waiting for a live transcript.")
        resume()
    }

    fileprivate func invalidate() {
        suspend()
        invalidated = true
        draft = nil
        model.resetComposer()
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
        delivery = nil
        pageRead = nil
        if showsComposer {
            continuity.stop()
            liveTail.setVisible(false)
        }
    }

    private func connecting(_ run: UUID) {
        guard active == run else { return }
        if let previous = requiredCheckpoint {
            unavailable("Reconnecting for a live transcript.")
            if showsComposer {
                continuity.stop()
                continuity.start()
            }
            // An unchanged subscription can resume silently. Require a fresh acknowledgement.
            let next = previous + 1
            requiredCheckpoint = next
            watch?.checkpoint(UInt64(next))
        } else {
            requiredCheckpoint = 0
        }
        deadline?.cancel()
        deadline = Task { [weak self] in
            do { try await Task.sleep(for: ServerLink.readDeadline) } catch { return }
            guard let self, active == run else { return }
            ended(RegistryQueryError("The Machine did not answer the transcript subscription in time."))
        }
    }

    private func ended(_ error: any Error) {
        stop()
        model.stopWaitingForMachine()
        persistDraft()
        sessionMissing = (error as? ServerError)?.code == .notFound
        unavailable(error.localizedDescription)
    }

    private func receive(_ update: TailUpdate) {
        guard let requiredCheckpoint, update.confirmed >= requiredCheckpoint else { return }
        deadline?.cancel()
        deadline = nil
        if let reason = update.unavailable {
            model.stopWaitingForMachine()
            persistDraft()
            unavailable(reason)
            return
        }
        guard let page = update.page, page.sessionId == sessionID else {
            ended(RegistryQueryError("The Machine did not return this Session's transcript."))
            return
        }
        isLive = true
        if case .unreadable(let reason, _) = page.conversation?.content {
            // This Machine can still receive a steer. Don't replace or re-date
            // the available rows with an unreadable provider source.
            model.apply(.available(ChatTranscript(source: .unreadable(reason: reason), session: page.session)))
        } else {
            let sourceChanged = !window.isSameSource(as: page)
            if window.replaceTail(page) {
                pageRead = nil
                notice = "The live transcript moved past the loaded history. Load earlier to read it again."
            }
            if sourceChanged { pageRead = nil }
            cache.tails.save(.init(receivedAt: update.receivedAt, page: page))
            applyWindow(receivedAt: update.receivedAt)
            if showsComposer { liveTail.setTranscriptAnchor(update.anchor) }
        }
        model.machineAnswered(page)
    }

    private struct TailUpdate: Sendable {
        var confirmed: Int
        let receivedAt: Date
        let unavailable: String?
        let page: SessionTranscriptPage?
        let anchor: String?

        init(_ raw: RawJSON) throws {
            receivedAt = .now
            let frame = try raw.decode(SubscriptionFrame<SessionTranscriptPage>.self)
            confirmed = frame.answers ?? 0
            unavailable = frame.unavailable
            page = frame.body
            anchor = page?.liveTailAnchor
        }
    }

    private func unavailable(_ reason: String) {
        isLive = false
        pageRead = nil
        model.apply(.unavailable(lastGood: window.transcript, reason: reason))
    }

    private func applyWindow(receivedAt: Date? = nil) {
        guard let transcript = window.transcript else { return }
        model.apply(.available(transcript), receivedAt: receivedAt)
    }

    public func loadEarlier() async {
        guard model.reading.current != nil, let cursor = window.older else { return }
        guard !window.atHistoryLimit else {
            notice = model.session?.isHeadless == true
                ? "Eight earlier pages are loaded."
                : "Eight earlier pages are loaded. Use the terminal for more history."
            return
        }
        await readPage {
            try await client.query.sessionTranscript(id: sessionID, task: route.task, before: cursor, machine: route.machine)
        } apply: { page in
            guard window.older == cursor else { return }
            guard page.sessionId == sessionID, window.prepend(page, before: cursor) else {
                throw RegistryQueryError("The Machine did not return an earlier transcript page.")
            }
            applyWindow()
        }
    }

    public func loadMore(_ key: ChatItemKey) async {
        guard model.reading.current != nil, let request = window.nextChunk(for: key) else { return }
        await readPage {
            try await client.query.sessionTranscriptChunk(id: sessionID, task: route.task, more: request.token, machine: route.machine)
        } apply: { chunk in
            switch window.append(chunk, for: request) {
            case .applied:
                if let transcript = window.transcript { model.applyExpandedContent(.available(transcript)) }
            case .stale: break
            case .invalid: throw RegistryQueryError("The Machine did not return the next part of this item.")
            case .full:
                notice = model.session?.isHeadless == true
                    ? "Expanded text has reached its memory limit."
                    : "Expanded text has reached its memory limit. Use the terminal for the full output."
            }
        }
    }

    private func readPage<T>(_ read: () async throws -> T, apply: (T) throws -> Void) async {
        guard pageRead == nil else { return }
        let id = UUID()
        pageRead = id
        defer { if pageRead == id { pageRead = nil } }
        notice = nil
        do {
            let page = try await read()
            guard pageRead == id, model.reading.current != nil else { return }
            try apply(page)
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

    public func retryStorage() {
        guard showsComposer, !invalidated else { return }
        if draft != nil { persistDraft(); return }
        do {
            let saved = try cache.loadDraft(sessionID)
            draft = saved
            model.stageDraft(saved.text)
            for pending in saved.pending {
                model.restoreSubmission(id: pending.id, body: pending.body, state: pending.failed == true
                    ? .failed(reason: "The Machine rejected this steer.")
                    : .unconfirmed(reason: "No receipt was saved on this phone."),
                    delivery: pending.delivery ?? .immediate)
            }
            draftWarning = nil
            persistDraft()
        } catch {
            draftWarning = "Couldn't read the saved draft or steers. They won't be overwritten. Retry to read them again."
            Self.log.error("Couldn't read a Session's saved draft or steers")
        }
    }

    /// Resolve only this request against the current draft, even while the view is closed.
    private func reconcile(_ id: String, state: SessionChatModel.Submission.State?) {
        guard var saved = draft else { return }
        if let index = saved.pending.firstIndex(where: { $0.id == id }) {
            switch state {
            case nil: saved.pending.remove(at: index)
            case .failed: saved.pending[index].failed = true
            default: break
            }
        }
        saveDraft(saved)
    }

    public func persistDraft() {
        if let draft { saveDraft(draft) }
    }

    @discardableResult
    private func saveDraft(_ next: SessionTranscriptCache.Draft) -> Bool {
        var saved = next
        saved.text = model.draftTextForPersistence
        if saved == draft && draftWarning == nil { return true }
        draft = saved
        do {
            try cache.saveDraft(saved, sessionID: sessionID)
            draftWarning = nil
            return true
        } catch {
            draftWarning = "Couldn't save the draft or update saved steers on this phone."
            Self.log.error("Couldn't save a Session's draft or steers")
            return false
        }
    }

    public func loadTurnDiffs() async throws -> [SessionTurnDiff] {
        try await client.query.sessionTurnDiffs(session: sessionID, task: route.task, machine: route.machine)
    }

    public func forkTurn(afterOID: String) async throws -> TurnFork {
        try await client.query.forkTurn(session: sessionID, task: route.task, machine: route.machine, afterOID: afterOID)
    }

    public func loadHarnessCatalog(machine: String, refresh: Bool) async throws -> HarnessCatalog {
        try await client.query.harnessCatalog(machine: machine, refresh: refresh)
    }

    public func switchAgent(_ agent: String, confirmRestart: Bool) async throws -> SessionSwitchResult {
        guard isLive else { throw RegistryQueryError("Wait for a live transcript.") }
        return try await client.query.switchSession(id: sessionID, task: route.task, machine: route.machine, agent: agent,
                                                    confirmRestart: confirmRestart)
    }

    public func saveImage(_ image: ChatImagePayload) async throws -> ChatAttachment {
        guard isLive else { throw RegistryQueryError("Wait for a live transcript.") }
        return try await image.upload(session: sessionID, task: route.task, machine: route.machine, using: client.query)
    }

    /// A held submission keeps this action until the first live transcript.
    public var steer: SessionChatModel.Steer {
        { [weak self] body, requestID, delivery in
            guard let self else { throw SessionChatModel.SteerRejected("The Session closed.") }
            let pending = try prepareSteer(body: body, requestID: requestID, delivery: delivery)
            return try await client.steerSession(pending)
        }
    }

    private func prepareSteer(body: String, requestID: String, delivery: SteerDeliveryMode) throws -> PendingSessionSteer {
        guard isLive else {
            throw SessionChatModel.SteerRejected("Wait for a live transcript.")
        }
        guard let task = route.task, var saved = draft else {
            throw SessionChatModel.SteerRejected("Couldn't read saved steers. Nothing was sent.")
        }
        if let pending = saved.pending.first(where: { $0.id == requestID }) {
            // Older local steers have no Work. Keep their original local route.
            guard pending.failed != true, pending.task == nil || pending.task == task,
                  pending.body == body, (pending.delivery ?? .immediate) == delivery else {
                throw SessionChatModel.SteerRejected("This steer doesn't match the saved request for this Work.")
            }
            return pending
        }
        let pending = PendingSessionSteer(id: requestID, body: body, machineID: cache.machineID,
                                          sessionID: sessionID, task: task, delivery: delivery)
        saved.pending.append(pending)
        guard saveDraft(saved) else {
            throw SessionChatModel.SteerRejected("Couldn't save this steer on the phone. Nothing was sent.")
        }
        return pending
    }
}

/// Keep Chat models across pane switches. Only the deck and the top sheet page stream.
@MainActor
@Observable
public final class SessionChats {
    private let client: RemoteMobileClient
    private let cache: SessionTranscriptCache
    @ObservationIgnored private var streams: [String: SessionTranscriptStream] = [:]
    @ObservationIgnored private let previews = NSHashTable<SessionTranscriptStream>.weakObjects()
    private var invalidated = false
    private var shown: [SessionTranscriptStream] = []
    private var foreground = false

    public convenience init(client: RemoteMobileClient) {
        self.init(client: client, cache: client.recoveryCache)
    }

    init(client: RemoteMobileClient, cache: SessionTranscriptCache) {
        self.client = client
        self.cache = cache
    }

    public func stream(for sessionID: String, task: String) -> SessionTranscriptStream {
        let route = SessionTranscriptStream.Route.work(task)
        if let stream = streams[sessionID], stream.route == route { return stream }
        streams[sessionID]?.invalidate()
        let stream = SessionTranscriptStream(sessionID: sessionID, route: route, client: client, cache: cache,
                                             invalidated: invalidated)
        streams[sessionID] = stream
        return stream
    }

    public func preview(for sessionID: String, on machine: String) -> SessionTranscriptStream {
        let preview = SessionTranscriptStream(sessionID: sessionID, route: .machine(machine), client: client,
                                              cache: cache, invalidated: invalidated)
        previews.add(preview)
        return preview
    }

    public func show(deck: SessionTranscriptStream?, sheet: SessionTranscriptStream?, previewSessionID: String? = nil) {
        let next = [deck, sheet === deck ? nil : sheet].compactMap { $0 }
        for stream in next { stream.liveTailVisible = stream.sessionID == previewSessionID }
        if foreground {
            for stream in shown where !next.contains(where: { $0 === stream }) { stream.suspend() }
            for stream in next where !shown.contains(where: { $0 === stream }) { stream.resume() }
        }
        shown = next
    }

    public func setForeground(_ foreground: Bool) {
        guard self.foreground != foreground else { return }
        self.foreground = foreground
        for stream in shown {
            if foreground { stream.resume() } else { stream.suspend() }
        }
    }

    public func retryUnavailable() {
        for stream in shown where !stream.isLive { stream.retry() }
    }

    /// Overview is a read of already shown streams, never a reason to start one.
    public func liveSnippet(for sessionID: String) -> SessionOverviewCard.Snippet {
        guard let stream = shown.first(where: { $0.sessionID == sessionID }), stream.isLive,
              let text = stream.model.reading.current?.overviewSnippet else { return .none }
        return .live(text)
    }

    public func cachedSnippet(for sessionID: String) async -> SessionOverviewCard.Snippet {
        guard !invalidated else { return .none }
        let cache = self.cache
        let snippet = await Task.detached(priority: .utility) { () -> SessionOverviewCard.Snippet in
            guard let saved = cache.tails.load(sessionID) else { return .none }
            var window = SessionTranscriptWindow(earlierLimit: 0, expansionBytes: 0)
            window.replaceTail(saved.page)
            guard let text = window.transcript?.overviewSnippet else { return .none }
            return .cached(text, asOf: saved.receivedAt)
        }.value
        return invalidated ? .none : snippet
    }

    /// Retire the old writers before a verified replacement opens the same files.
    public func invalidate() {
        guard !invalidated else { return }
        invalidated = true
        for stream in streams.values { stream.invalidate() }
        for preview in previews.allObjects { preview.invalidate() }
        shown = []
        streams.removeAll()
        previews.removeAllObjects()
    }

    public func forget() throws {
        invalidate()
        try cache.forget()
    }
}
