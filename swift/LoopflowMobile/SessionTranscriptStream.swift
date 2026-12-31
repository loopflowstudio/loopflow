import Foundation
import Loopflow
import Observation

/// One Session's Chat, on the paired Machine's control connection.
@MainActor
@Observable
public final class SessionTranscriptStream {
    fileprivate enum Route {
        case work(WorkId)
        case machine(String)

        var work: WorkId? {
            if case .work(let id) = self { return id }
            return nil
        }

        var machine: String? {
            if case .machine(let id) = self { return id }
            return nil
        }
    }

    public let model: SessionChatModel
    public let sessionID: String
    private let route: Route
    public var work: WorkId? { route.work }
    public var showsComposer: Bool { work != nil }
    public private(set) var sessionMissing = false
    public private(set) var isLive = false
    public private(set) var notice: String?
    public var draftWarning: String? { draftFile?.warning }

    private static let waitingForTranscript = FailureText.sentence("Waiting for a live transcript.")
    private let client: RemoteMobileClient
    private let cache: SessionTranscriptCache
    private var draftFile: ChatDraftFile?

    @ObservationIgnored private var window = SessionTranscriptWindow(earlierLimit: 8, expansionBytes: 2 * 1024 * 1024)
    @ObservationIgnored private var watch: ServerWatch<ServerSubscriptionUpdate>?
    @ObservationIgnored private var reader: Task<Void, Never>?
    @ObservationIgnored private var delivery: SteerDeliverySubscriptions?
    @ObservationIgnored private var pageRead: UUID?
    @ObservationIgnored private var invalidated = false
    @ObservationIgnored private lazy var continuity = SessionContinuityController(
        model: model, query: client.query, session: sessionID, task: work, device: "iPhone"
    )
    @ObservationIgnored private lazy var liveTail = SessionLiveTailController(
        model: model, query: client.query, session: sessionID, task: work
    )
    fileprivate var liveTailVisible = true {
        didSet {
            if reader != nil, liveTailVisible != oldValue { liveTail.setVisible(liveTailVisible) }
        }
    }

    fileprivate init(sessionID: String, route: Route, client: RemoteMobileClient, cache: SessionTranscriptCache,
                     review: ReviewComments?, invalidated: Bool) {
        model = SessionChatModel(review: review)
        self.sessionID = sessionID
        self.route = route
        self.client = client
        self.cache = cache
        self.invalidated = invalidated
        guard !invalidated else { return }
        if let saved = cache.tails.load(sessionID) {
            window.replaceTail(saved.page)
            model.apply(.unavailable(lastGood: window.transcript, reason: Self.waitingForTranscript),
                        receivedAt: saved.receivedAt)
            model.markTranscriptGap(since: saved.receivedAt)
        }
        if showsComposer {
            draftFile = ChatDraftFile(url: cache.draftURL(sessionID), machineID: cache.machineID,
                                      sessionID: sessionID, model: model)
        }
    }

    deinit {
        reader?.cancel()
        watch?.cancel()
    }

    public func resume() {
        guard reader == nil, !invalidated else { return }
        model.beginWaking()
        if showsComposer {
            if draftWarning != nil { retryStorage() }
            continuity.start()
            liveTail.setVisible(liveTailVisible)
            delivery = SteerDeliverySubscriptions(model: model, query: client.query)
        }
        sessionMissing = false
        let watch = client.observe(.sessionTranscript(id: sessionID, task: work, before: nil, machine: route.machine))
        self.watch = watch
        let (updates, continuation) = AsyncThrowingStream<TailUpdate, any Error>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let decoder = Task.detached {
            do {
                for try await update in watch.updates {
                    continuation.yield(try TailUpdate(update))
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
                    guard let self, !Task.isCancelled else { return }
                    receive(update)
                }
                throw RegistryQueryError("Transcript updates ended. Retry to reconnect.")
            } catch {
                guard let self, !Task.isCancelled else { return }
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
            unavailable(Self.waitingForTranscript)
        }
    }

    public func retry() {
        stop()
        unavailable(Self.waitingForTranscript)
        resume()
    }

    fileprivate func invalidate() {
        suspend()
        invalidated = true
        draftFile = nil
        model.resetComposer()
    }

    private func stop() {
        isLive = false
        reader?.cancel()
        reader = nil
        watch?.cancel()
        watch = nil
        delivery = nil
        pageRead = nil
        if showsComposer {
            continuity.stop()
            liveTail.setVisible(false)
        }
    }

    private func ended(_ error: any Error) {
        stop()
        model.stopWaitingForMachine()
        persistDraft()
        sessionMissing = (error as? ServerError)?.code == .notFound
        unavailable(FailureText(error))
    }

    private func receive(_ update: TailUpdate) {
        switch update {
        case .reconnecting:
            // A link retry isn't an answer from the Machine. Keep the original
            // waking time and any held message until the first answer.
            unavailable(.sentence("Reconnecting for a live transcript."))
        case .unavailable(let reason):
            model.stopWaitingForMachine()
            persistDraft()
            unavailable(reason)
        case .page(let page, let receivedAt, let anchor):
            receive(page, receivedAt: receivedAt, anchor: anchor)
        }
    }

    private func receive(_ page: SessionTranscriptPage, receivedAt: Date, anchor: String?) {
        guard page.sessionId == sessionID else {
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
            cache.tails.save(.init(receivedAt: receivedAt, page: page))
            applyWindow(receivedAt: receivedAt)
            if showsComposer { liveTail.setTranscriptAnchor(anchor) }
        }
        model.machineAnswered(page)
    }

    private enum TailUpdate: Sendable {
        case reconnecting
        case unavailable(FailureText)
        case page(SessionTranscriptPage, receivedAt: Date, anchor: String?)

        init(_ update: ServerSubscriptionUpdate) throws {
            if case .unavailable = update {
                self = .reconnecting
                return
            }
            let receivedAt = Date.now
            let frame = try SubscriptionFrame<SessionTranscriptPage>(update)
            if let reason = frame.unavailable {
                self = .unavailable(reason)
            } else if let page = frame.body {
                self = .page(page, receivedAt: receivedAt, anchor: page.liveTailAnchor)
            } else {
                throw RegistryQueryError("The Machine did not return this Session's transcript.")
            }
        }
    }

    private func unavailable(_ reason: FailureText) {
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
            try await client.query.sessionTranscript(id: sessionID, task: work, before: cursor, machine: route.machine)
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
            try await client.query.sessionTranscriptChunk(id: sessionID, task: work, more: request.token, machine: route.machine)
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
        } catch let error as ServerError where error.cursorExpired {
            guard pageRead == id else { return }
            window.discardHistory()
            notice = "The transcript changed. Reloading the latest page."
            retry()
        } catch {
            guard pageRead == id, !Task.isCancelled else { return }
            notice = error.localizedDescription
        }
    }

    public func retryStorage() { draftFile?.retryStorage() }

    func persistDraft() { draftFile?.flush() }

    public func loadTurnDiffs() async throws -> [SessionTurnDiff] {
        try await client.query.sessionTurnDiffs(session: sessionID, task: work, machine: route.machine)
    }

    public func loadTurnPatch(before: String, after: String) async throws -> WorkspaceDiffSnapshot {
        try await client.query.sessionTurnPatch(session: sessionID, task: work, machine: route.machine,
                                                before: before, after: after, path: nil)
    }

    public func forkTurn(afterOID: String) async throws -> TurnFork {
        try await client.query.forkTurn(session: sessionID, task: work, machine: route.machine, afterOID: afterOID)
    }

    public func loadHarnessCatalog(machine: String, refresh: Bool) async throws -> HarnessCatalog {
        try await client.query.harnessCatalog(machine: machine, refresh: refresh)
    }

    public func switchAgent(_ agent: String, confirmRestart: Bool) async throws -> SessionSwitchResult {
        guard isLive else { throw RegistryQueryError("Wait for a live transcript.") }
        return try await client.query.switchSession(id: sessionID, task: work, machine: route.machine, agent: agent,
                                                    confirmRestart: confirmRestart)
    }

    public func saveImage(_ image: ChatImagePayload) async throws -> ChatAttachment {
        guard isLive else { throw RegistryQueryError("Wait for a live transcript.") }
        return try await image.upload(session: sessionID, task: work, machine: route.machine, using: client.query)
    }

    /// A held submission keeps this action until the first live transcript.
    public var steer: SessionChatModel.Steer {
        { [weak self] body, requestID, delivery in
            guard let self else { throw SessionChatModel.SteerRejected("The Session closed.") }
            guard isLive else { throw SessionChatModel.SteerRejected("Wait for a live transcript.") }
            guard let pending = try draftFile?.prepareSteer(body: body, requestID: requestID, task: work, delivery: delivery) else {
                throw SessionChatModel.SteerRejected("The Session closed.")
            }
            guard pending.machineID == client.machineID else {
                throw SessionChatModel.SteerRejected("Reconnect the original Machine to resend.")
            }
            return try await pending.send(using: client.query, machine: nil)
        }
    }
}

/// Keep Chat models across pane switches. Only the deck and the top sheet page stream.
@MainActor
@Observable
public final class SessionChats {
    public private(set) var reviewQueues = ReviewQueues()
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

    private func makeStream(_ sessionID: String, route: SessionTranscriptStream.Route) -> SessionTranscriptStream {
        SessionTranscriptStream(sessionID: sessionID, route: route, client: client, cache: cache,
                                review: route.work.map { reviewQueues[$0] }, invalidated: invalidated)
    }

    public func stream(for sessionID: String, work: WorkId) -> SessionTranscriptStream {
        if let stream = streams[sessionID], stream.work == work { return stream }
        streams[sessionID]?.invalidate()
        let stream = makeStream(sessionID, route: .work(work))
        streams[sessionID] = stream
        return stream
    }

    public func preview(for sessionID: String, on machine: String) -> SessionTranscriptStream {
        let preview = makeStream(sessionID, route: .machine(machine))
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

    /// Agent tiles read already shown streams without starting any.
    public func liveSnippet(for sessionID: String) -> AgentSnippet {
        guard let stream = shown.first(where: { $0.sessionID == sessionID }), stream.isLive,
              let text = stream.model.reading.current?.agentSnippet else { return .none }
        return .live(text)
    }

    public func cachedSnippet(for sessionID: String) async -> AgentSnippet {
        guard !invalidated else { return .none }
        let cache = self.cache
        let snippet = await Task.detached(priority: .utility) { () -> AgentSnippet in
            guard let saved = cache.tails.load(sessionID) else { return .none }
            var window = SessionTranscriptWindow(earlierLimit: 0, expansionBytes: 0)
            window.replaceTail(saved.page)
            guard let text = window.transcript?.agentSnippet else { return .none }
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
        reviewQueues = ReviewQueues()
    }

    public func forget() throws {
        invalidate()
        try cache.forget()
    }
}
