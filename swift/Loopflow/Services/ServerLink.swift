import Foundation
import Synchronization

/// How one connection's messages travel: a Unix socket on the Machine, a
/// WebSocket over Tailscale. A carrier moves whole messages and knows nothing
/// of what they say.
public protocol ServerCarrier: Sendable {
    /// Sends one whole message. A failed send leaves the carrier closed.
    func send(_ message: Data) async throws
    /// The next whole message; nil once the peer closed between messages.
    func receive() async throws -> Data?
    /// Ends the connection; a pending `send` or `receive` fails.
    func close() async
}

/// Where a client reaches one server, and who it says it is.
public struct ServerEndpoint: Sendable {
    public let client: ServerClientIdentity
    /// Opens the control connection.
    public let control: @Sendable () async throws -> any ServerCarrier
    /// Opens a connection that presents one ticket.
    public let ticketed: @Sendable () async throws -> any ServerCarrier

    public init(client: ServerClientIdentity,
                control: @escaping @Sendable () async throws -> any ServerCarrier,
                ticketed: @escaping @Sendable () async throws -> any ServerCarrier) {
        self.client = client
        self.control = control
        self.ticketed = ticketed
    }
}

/// One server connection: hello and welcome once, then requests, subscriptions
/// and cancels by id. One reader demultiplexes answers. Losing the connection
/// fails pending requests; watches resume their retained stream on the next
/// link. Messages over the control limit travel on ticketed connections.
public actor ServerLink {
    public nonisolated let welcome: ServerWelcome
    private nonisolated let endpoint: ServerEndpoint
    private let carrier: any ServerCarrier
    private var order = ServerMessageOrder()
    private typealias Progress = @Sendable (String) -> Void
    private var progressByRequest: [String: Progress] = [:]
    private var pending: [String: CheckedContinuation<ServerAnswer, any Error>] = [:]
    private var subscriptions: [String: ServerSubscription] = [:]
    private var failure: (any Error)?
    private var closeAction: (@Sendable () -> Void)?
    private var unansweredReads = 0

    /// How long the server has to welcome a connection or admit a ticket.
    public static let handshake = Duration.seconds(10)
    /// How long one ticketed message may take to arrive.
    public static let transfer = Duration.seconds(60)
    /// How long an admission refusal is retried before it is reported.
    public static let busyWait = Duration.seconds(60)
    /// Bounded requests in a row that went unanswered before the link counts as stalled.
    public static let stalledReads = 3
    /// A lost connection: requests in flight have unknown outcomes, not failures.
    public static let disconnected = "Server disconnected; refresh state before retrying a command"
    public static let closed = "Server connection closed"
    public static let unanswered = "Loopflow server did not answer in time; check `lf server status`"
    static let handshakeExpired = "Loopflow server did not answer within 10s; check `lf server status`"

    /// Whether `error` lost the connection before an answer arrived, so a
    /// change sent again under its request ID still runs once.
    public static func lostLink(_ error: any Error) -> Bool {
        if let error = error as? URLError {
            switch error.code {
            case .networkConnectionLost, .notConnectedToInternet, .cannotConnectToHost,
                 .cannotFindHost, .dnsLookupFailed, .timedOut:
                return true
            default:
                return false
            }
        }
        if let error = error as? RegistryQueryError {
            return [disconnected, handshakeExpired, unanswered].contains(error.message)
        }
        return (error as NSError).domain == NSPOSIXErrorDomain
    }

    public static func open(_ endpoint: ServerEndpoint) async throws -> ServerLink {
        let carrier = try await endpoint.control()
        do {
            let welcome = try await bounded(handshake, carrier, expired: handshakeExpired) {
                try await carrier.send(try line(.hello(ServerHello(
                    revision: ServerProtocol.revision, minRevision: ServerProtocol.minRevision, client: endpoint.client))))
                guard let first = try await carrier.receive() else {
                    throw RegistryQueryError("Loopflow server closed the connection without answering; it may speak an older protocol; update the selected installation")
                }
                switch try ServerMessage(line: first) {
                case .welcome(let welcome): return welcome
                case .error(_, let code, let message, let data, _): throw ServerError(code: code, message: message, data: data)
                default: throw RegistryQueryError("Server did not welcome the connection")
                }
            }
            let link = ServerLink(endpoint: endpoint, carrier: carrier, welcome: welcome)
            await link.read()
            return link
        } catch {
            await carrier.close()
            throw error
        }
    }

    private init(endpoint: ServerEndpoint, carrier: any ServerCarrier, welcome: ServerWelcome) {
        self.endpoint = endpoint
        self.carrier = carrier
        self.welcome = welcome
    }

    public var isClosed: Bool { failure != nil }

    /// Observe this control connection itself, before its subscriptions recover.
    /// A connection that has already ended rejects the observation.
    public func onClose(_ action: @escaping @Sendable () -> Void) throws {
        if let failure { throw failure }
        closeAction = action
    }

    /// What a window says of a reading from this server that this build can't
    /// decode: the two are different builds, and the sentence names both.
    public nonisolated var unreadable: String {
        "This Loopflow (\(endpoint.client.version)) can't read what the server (\(welcome.build)) sent."
    }

    /// The server (`refused_operation` in `rust/loopflow/src/server/service.rs`) refuses a
    /// request it can't decode as `invalid`, with the operation's `kind` and a message
    /// starting "<kind>: ". Released servers send that shape, so it is matched as sent.
    /// Either build may be the older one, so the sentence names both.
    private func answered(_ code: String, _ message: String, _ data: JSONValue, _ revisions: Revisions?) -> ServerError {
        var message = message
        if code == ServerErrorCode.invalid.rawValue, case .string(let kind) = data["kind"], message.hasPrefix("\(kind): ") {
            message = "The server (\(welcome.build)) can't read what this Loopflow (\(endpoint.client.version)) asked. Update the older one."
        }
        return ServerError(code: code, message: message, data: data, revisions: revisions)
    }

    /// Ends the connection on purpose: requests fail and watches end rather than resume.
    public func close() async {
        fail(RegistryQueryError(Self.closed), resumable: false)
    }

    // MARK: Requests

    /// What `operation` returned. With a `deadline`, an unanswered request is
    /// cancelled and reported; `stalledReads` in a row end the connection, so a
    /// stalled server shows as unavailable rather than current. Without one the
    /// request waits, because its outcome would otherwise become unknown.
    public func request(_ operation: ServerOperation, deadline: Duration? = nil) async throws -> RawJSON {
        try await request(operation, requestID: nil, deadline: deadline).result
    }

    /// Startup updates arrive under the same request ID as the final answer.
    public func request(_ operation: ServerOperation, progress: @escaping @Sendable (String) -> Void) async throws -> RawJSON {
        try await admitted { try await self.requestOnce(operation, requestID: nil, progress: progress) }.result
    }

    /// A write under `requestID`, answered with the revisions it advanced. A
    /// repeat under the same ID, on this or a later connection, gets the same
    /// answer and runs nothing. A failed write throws a `ServerError` whose
    /// `revisions` lists domains that advanced while it ran, including other writes.
    public func write(_ change: ServedWrite, requestID: String) async throws -> ServerAnswer {
        try await request(.command(change), requestID: requestID, deadline: nil)
    }

    /// Forward a pre-validated JSON operation object (e.g. from a review page's
    /// `data-lf` button) without adding a typed `ServerOperation` case.
    public func sendRawOperation(_ operation: JSONValue, requestID: String? = nil) async throws -> RawJSON {
        try await admitted {
            let id = UUID().uuidString
            let message = try Self.rawOperationLine(id: id, operation: operation, requestID: requestID)
            return try await self.sendRequest(id: id, message: message)
        }.result
    }

    private func request(_ operation: ServerOperation, requestID: String?, deadline: Duration?) async throws -> ServerAnswer {
        let measured: ServerOperation? = switch operation {
        case .read(let query): .measuredRead(query)
        case .command(let change): .measuredWrite(change)
        case .submittedCreation(let payload): .measuredSubmission(payload)
        default: nil
        }
        if let measured, let work = InteractionTrace.current?.work, !work.isSealed {
            if case .read = operation { work.servedRead() } else { work.servedWrite() }
            defer { work.requestFinished() }
            if welcome.revision < 6 {
                work.sqlUnavailable()
                return try await InteractionTrace.$current.withValue(nil) {
                    try await self.request(operation, requestID: requestID, deadline: deadline)
                }
            }
            do {
                let response = try await request(measured, requestID: requestID, deadline: deadline)
                let fields = try response.result.fields()
                struct Receipt: Decodable { let id: String; let statements: UInt64; let rows: UInt64 }
                guard let result = fields["result"] else {
                    throw RegistryQueryError("Measured read is missing its result")
                }
                if let counts = try? fields["work"]?.decode(Receipt.self) {
                    work.sql(statements: counts.statements, rows: counts.rows, receipt: counts.id)
                } else { work.sqlUnavailable() }
                return ServerAnswer(result: result, revisions: response.revisions)
            } catch {
                work.sqlUnavailable()
                throw error
            }
        }
        guard let deadline else { return try await admitted(operation, requestID: requestID) }
        struct Expired: Error {}
        do {
            let value = try await withThrowingTaskGroup(of: ServerAnswer.self) { group in
                group.addTask { try await self.admitted(operation, requestID: requestID) }
                group.addTask {
                    try await Task.sleep(for: deadline)
                    throw Expired()
                }
                defer { group.cancelAll() }
                return try await group.next()!
            }
            unansweredReads = 0
            return value
        } catch is Expired {
            unansweredReads += 1
            if unansweredReads >= Self.stalledReads { await carrier.close() }
            throw RegistryQueryError(Self.unanswered)
        }
    }

    /// Admission refusals ran nothing. Give ordinary concurrent loading time to
    /// drain without replaying a dispatched or disconnected command.
    private func admitted(_ operation: ServerOperation, requestID: String?) async throws -> ServerAnswer {
        try await admitted { try await self.requestOnce(operation, requestID: requestID) }
    }

    private func admitted(_ attempt: () async throws -> ServerAnswer) async throws -> ServerAnswer {
        let deadline = ContinuousClock.now + Self.busyWait
        var delay = Duration.milliseconds(100)
        while true {
            do { return try await attempt() }
            catch let error as ServerError {
                guard ContinuousClock.now < deadline, error.code == .busy,
                      case .integer = error.data["max"],
                      case .string(let limit) = error.data["limit"],
                      ["open", "writes", "retained_bytes"].contains(limit) else { throw error }
                try await Task.sleep(for: min(delay, ContinuousClock.now.duration(to: deadline)))
                delay = min(delay * 2, .milliseconds(1600))
            }
        }
    }

    private struct Ticket: Decodable { let ticket: String }

    private struct RawOperationRequest: Encodable {
        let id: String
        let operation: JSONValue
        let requestID: String?

        private enum Keys: String, CodingKey {
            case type, id, operation, select, sender, requestID = "request_id"
        }

        func encode(to encoder: Encoder) throws {
            var box = encoder.container(keyedBy: Keys.self)
            try box.encode("request", forKey: .type)
            try box.encode(id, forKey: .id)
            try box.encode(operation, forKey: .operation)
            try box.encodeNil(forKey: .select)
            try box.encodeNil(forKey: .sender)
            try box.encode(requestID, forKey: .requestID)
        }
    }

    private static func rawOperationLine(id: String, operation: JSONValue, requestID: String?) throws -> Data {
        try encodeLine(RawOperationRequest(id: id, operation: operation, requestID: requestID))
    }

    private func requestOnce(_ operation: ServerOperation, requestID: String?, progress: Progress? = nil) async throws -> ServerAnswer {
        let id = UUID().uuidString
        let message = try Self.line(.request(id: id, operation: operation, select: nil, requestID: requestID))
        progressByRequest[id] = progress
        defer { progressByRequest.removeValue(forKey: id) }
        return try await sendRequest(id: id, message: message)
    }

    private func sendRequest(id: String, message: Data) async throws -> ServerAnswer {
        if message.count <= ServerProtocol.maxMessage {
            return try await answer(id) { try await self.send(message) }
        }
        // An upload ticket admits a second connection carrying this one request;
        // its answer arrives here under the request's own id.
        let ticket = try await requestOnce(.requestUpload(bytes: message.count), requestID: nil).result.decode(Ticket.self).ticket
        return try await answer(id) {
            try await self.ticketed(ticket) { try await $0.send(message) }
        }
    }

    /// Cancelling sends `cancel` and releases the wait; a command already
    /// dispatched may still complete.
    private func answer(_ id: String, deliver: @escaping @Sendable () async throws -> Void) async throws -> ServerAnswer {
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                if let failure { continuation.resume(throwing: failure); return }
                if Task.isCancelled { continuation.resume(throwing: CancellationError()); return }
                pending[id] = continuation
                Task {
                    do { try await deliver() } catch { await self.settle(id, throwing: error) }
                }
            }
        } onCancel: {
            Task { await self.abandon(id) }
        }
    }

    private func abandon(_ id: String) {
        order.discard(id)
        guard let waiting = pending.removeValue(forKey: id) else { return }
        Task { try? await self.send(Self.line(.cancel(id: id))) }
        waiting.resume(throwing: CancellationError())
    }

    /// Fail the request or subscription `id` without touching the connection.
    private func settle(_ id: String, throwing error: any Error) {
        order.discard(id)
        if let waiting = pending.removeValue(forKey: id) { waiting.resume(throwing: error); return }
        subscriptions.removeValue(forKey: id)?.finish(throwing: error)
    }

    // MARK: Subscriptions

    /// `query`'s readings, and its events when `events`, mapped by `map`; nil
    /// skips an update. After a reading, connection loss resumes the same stream
    /// on the link `connect` returns. `checkpoint(n)` asks for a reading whose
    /// `answers` is `n`; `cancel` ends it.
    public nonisolated static func subscribe<Output: Sendable>(
        _ query: ServedRead, events: Bool = false, buffer: Int = 8,
        connect: @escaping @Sendable () async throws -> ServerLink,
        map: @escaping @Sendable (ServerSubscriptionUpdate) throws -> Output?
    ) -> ServerWatch<Output> {
        let (updates, continuation) = AsyncThrowingStream<Output, any Error>.makeStream(bufferingPolicy: .bufferingOldest(buffer))
        let subscription = ServerSubscription(continuation, query: query, events: events, encode: map, connect: connect)
        subscription.begin()
        return ServerWatch(updates: updates, checkpoint: subscription.checkpoint, cancel: subscription.cancel)
    }

    public nonisolated static func lines(_ query: ServedRead,
                                         connect: @escaping @Sendable () async throws -> ServerLink) -> LineSubscription {
        // The newest link's sentence for a reading this build can't decode; nil before one connects.
        let unreadable = Mutex<String?>(nil)
        let reconnected = Mutex<(@Sendable () async -> Void)?>(nil)
        let watch = ServerLink.subscribe(query, connect: {
            if unreadable.withLock({ $0 != nil }) {
                let notify = reconnected.withLock { $0 }
                await notify?()
            }
            let link = try await connect()
            unreadable.withLock { $0 = link.unreadable }
            return link
        }) { update -> Data? in
            guard case .reading(let frame) = update else { return nil }
            return Data(frame.bytes)
        }
        return LineSubscription(lines: watch.updates, checkpoint: { id in
            guard let number = UInt64(exactly: id) else { watch.cancel(); return }
            watch.checkpoint(number)
        }, cancel: watch.cancel, unreadable: { unreadable.withLock { $0 } }, onReconnect: { notify in
            reconnected.withLock { $0 = notify }
        })
    }

    fileprivate func register(_ subscription: ServerSubscription, query: ServedRead, resume: String?) async throws {
        if let failure { throw failure }
        subscriptions[subscription.id] = subscription
        do { try await send(Self.line(.subscribe(id: subscription.id, operation: query, select: nil, resume: resume))) } catch {
            subscriptions.removeValue(forKey: subscription.id)
            throw error
        }
    }

    fileprivate func checkpoint(_ id: String, _ checkpoint: UInt64) async throws {
        if let failure { throw failure }
        try await send(Self.line(.mark(id: id, mark: checkpoint)))
    }

    fileprivate func unsubscribe(_ id: String) async {
        order.discard(id)
        guard subscriptions.removeValue(forKey: id) != nil, failure == nil else { return }
        try? await send(Self.line(.cancel(id: id)))
    }

    // MARK: Connection

    /// A torn message would corrupt whatever follows it: a failed send ends the connection.
    private func send(_ message: Data) async throws {
        if let failure { throw failure }
        do { try await carrier.send(message) } catch {
            await carrier.close()
            throw error
        }
    }

    private func read() {
        Task { [carrier] in
            let ended: any Error
            do {
                while let message = try await carrier.receive() { try await self.dispatch(message) }
                ended = RegistryQueryError(Self.disconnected)
            } catch { ended = error }
            await self.fail(ended, resumable: true)
        }
    }

    private func dispatch(_ line: Data) throws {
        guard failure == nil else { return }
        do {
            if let message = try order.receive(line) { try deliver(message) }
        } catch is ServerEventSequenceGap {
            for subscription in subscriptions.values { subscription.eventGap() }
        }
    }

    private func deliver(_ message: ServerMessage) throws {
        switch message {
        case .response(let id, _, let result, let revisions):
            pending.removeValue(forKey: id)?.resume(returning: ServerAnswer(result: result, revisions: revisions))
            // A null result confirms a registered subscription; anything else is
            // a late answer to a forgotten request.
        case .progress(let id, let step):
            progressByRequest[id]?(step)
        case .reading(let id, let resume, let frame):
            subscriptions[id]?.receive(frame, resume: resume)
        case .bulk(let id, let ticket, _):
            // Fetched off the reader, so other answers never wait behind it.
            Task {
                do {
                    let payload = try await ticketed(ticket) { carrier in
                        guard let message = try await carrier.receive() else {
                            throw RegistryQueryError("Server closed the bulk connection without its message")
                        }
                        return message
                    }
                    try await completeBulk(id, payload: payload)
                } catch { settle(id, throwing: error) }
            }
        case .event(let id, _, let event):
            subscriptions[id]?.receive(event)
        case .ended(let id):
            subscriptions.removeValue(forKey: id)?.end()
        case .error(let id?, let code, let message, let data, let revisions):
            settle(id, throwing: answered(code, message, data, revisions))
        case .error(nil, let code, let message, let data, _):
            throw ServerError(code: code, message: message, data: data)
        case .welcome, .status, .bridged, .admitted:
            throw RegistryQueryError("Server repeated its greeting; update the client")
        }
    }

    private func completeBulk(_ id: String, payload: Data) throws {
        guard failure == nil, let (message, queued) = try order.complete(id, payload: payload) else { return }
        try deliver(message)
        for (message, size) in queued {
            if let next = try order.resume(message, bytes: size) { try deliver(next) }
        }
    }

    /// A ticketed connection: present `ticket`, read `admitted`, then `body` has
    /// the connection to itself.
    private nonisolated func ticketed<T: Sendable>(_ ticket: String, _ body: @Sendable (any ServerCarrier) async throws -> T) async throws -> T {
        let carrier = try await endpoint.ticketed()
        do {
            try await Self.bounded(Self.handshake, carrier, expired: Self.handshakeExpired) {
                try await carrier.send(Self.line(.attach(ticket: ticket)))
                guard let first = try await carrier.receive() else {
                    throw RegistryQueryError("Server closed the ticketed connection without admitting it")
                }
                switch try ServerMessage(line: first) {
                case .admitted: break
                case .error(_, let code, let message, let data, _): throw ServerError(code: code, message: message, data: data)
                default: throw RegistryQueryError("Server did not admit the ticket; update the client")
                }
            }
            let value = try await Self.bounded(Self.transfer, carrier, expired: Self.unanswered) { try await body(carrier) }
            await carrier.close()
            return value
        } catch {
            await carrier.close()
            throw error
        }
    }

    private func fail(_ error: any Error, resumable: Bool) {
        guard failure == nil else { return }
        failure = error
        closeAction?()
        closeAction = nil
        order = ServerMessageOrder()
        let (waiting, watching) = (pending.values, subscriptions.values)
        pending = [:]
        subscriptions = [:]
        for continuation in waiting { continuation.resume(throwing: RegistryQueryError(Self.disconnected)) }
        for subscription in watching {
            if resumable { subscription.disconnected(from: self, error: error) } else { subscription.finish(throwing: error) }
        }
        Task { [carrier] in await carrier.close() }
    }

    /// `body` within `limit`; on expiry the carrier closes and the failure reads as a timeout.
    static func bounded<T: Sendable>(_ limit: Duration, _ carrier: any ServerCarrier, expired message: String,
                                     _ body: () async throws -> T) async throws -> T {
        let expired = Expiry()
        let timer = Task {
            try await Task.sleep(for: limit)
            expired.fire()
            await carrier.close()
        }
        defer { timer.cancel() }
        do { return try await body() } catch {
            if expired.fired { throw RegistryQueryError(message) }
            throw error
        }
    }

    static func line(_ message: ServerClientMessage) throws -> Data {
        try encodeLine(message)
    }

    private static func encodeLine(_ message: some Encodable) throws -> Data {
        let encoder = JSONEncoder()
        // Escaping slashes can push even an in-limit base64 image over maxBulk.
        encoder.outputFormatting = .withoutEscapingSlashes
        let line = try encoder.encode(message)
        guard line.count <= ServerProtocol.maxBulk else { throw RegistryQueryError("Server request exceeds its limit") }
        return line
    }
}

private final class Expiry: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false
    var fired: Bool { lock.withLock { value } }
    func fire() { lock.withLock { value = true } }
}

extension ServerLink {
    /// Leave time for a peer Machine to answer before a client gives up on a read.
    public static let readDeadline = Duration.seconds(60)

    public func read(_ query: ServedRead, deadline: Duration?) async throws -> ReadOutput {
        let result = try await request(.read(query), deadline: deadline)
        return ReadOutput(result, unreadable: unreadable)
    }
}

extension RegistryQuery {
    /// Typed reads and writes over the server `link` returns; nothing runs `lf`.
    /// Reads can expire at `readDeadline`. Writes wait for the answer.
    public static func served(readDeadline: Duration?, link: @escaping @Sendable () async throws -> ServerLink) -> RegistryQuery {
        RegistryQuery(serve: { read in
            try await link().read(read, deadline: readDeadline)
        }, write: { change in
            String(decoding: try await link().request(.command(change)).bytes, as: UTF8.self)
        }, change: { change, requestID in
            try await link().write(change, requestID: requestID)
        }, operate: { operation in
            try await link().request(operation)
        }, subscribeRead: { read in
            ServerLink.lines(read, connect: link)
        }) { args, _ in
            throw RegistryQueryError("`lf \(args.joined(separator: " "))` runs only on the Machine")
        }
    }
}

public enum ServerSubscriptionUpdate: Sendable {
    case reading(RawJSON)
    case event(SubscriptionEvent)
}

/// A live subscription's updates and its two controls.
public struct ServerWatch<Output: Sendable>: Sendable {
    public let updates: AsyncThrowingStream<Output, any Error>
    public let checkpoint: @Sendable (UInt64) -> Void
    public let cancel: @Sendable () -> Void
}

/// One subscription's updates across links; checkpoints before a link is ready wait.
final class ServerSubscription: @unchecked Sendable {
    let id = UUID().uuidString
    private let deliver: @Sendable (ServerSubscriptionUpdate) throws -> Bool
    private let finishStream: @Sendable ((any Error)?) -> Void
    private let lock = NSLock()
    private var link: ServerLink?
    /// The server coalesces confirmations: the newest reading answers earlier ones too.
    private var pending: UInt64?
    private var resumeToken: String?
    private var eventBaseline = false
    private var recovery: Task<Void, Never>?
    private let query: ServedRead
    private let consumesEvents: Bool
    private let connect: @Sendable () async throws -> ServerLink
    private var stopped = false
    private let work: InteractionWork?
    private var initialReceipt = true

    init<Output: Sendable>(_ continuation: AsyncThrowingStream<Output, any Error>.Continuation,
                           query: ServedRead, events: Bool,
                           encode: @escaping @Sendable (ServerSubscriptionUpdate) throws -> Output?,
                           connect: @escaping @Sendable () async throws -> ServerLink) {
        self.query = query
        self.consumesEvents = events
        self.connect = connect
        self.work = InteractionTrace.current?.work
        self.work?.servedRead()
        self.deliver = { update in
            guard let output = try encode(update) else { return true }
            switch continuation.yield(output) {
            case .enqueued, .terminated: return true
            case .dropped: return false
            @unknown default: return false
            }
        }
        self.finishStream = { continuation.finish(throwing: $0) }
        continuation.onTermination = { [weak self] reason in
            guard case .cancelled = reason else { return }
            // Cancellation can invoke this while holding a Swift task lock.
            // A sender holding our lock may be resuming that same task.
            Task { self?.stop(nil) }
        }
    }

    /// Connect on a task `stop` cancels, so a cancelled watch never opens a link.
    func begin() {
        lock.withLock {
            guard !stopped else { return }
            recovery = Task { [self] in
                do { try await start() }
                catch is CancellationError { }
                catch { finish(throwing: error) }
            }
        }
    }

    private func start() async throws {
        try Task.checkCancellation()
        let link = try await connect()
        try Task.checkCancellation()
        // Events need this link's baseline. Clear it before subscribing: the
        // baseline reading can arrive before `register` returns.
        let (stopped, resume) = lock.withLock {
            eventBaseline = false
            return (self.stopped, consumesEvents ? nil : resumeToken)
        }
        guard !stopped else { return }
        try await link.register(self, query: query, resume: resume)
        let (registered, checkpoint): (Bool, UInt64?) = lock.withLock {
            guard !self.stopped else { return (false, nil) }
            self.link = link
            return (true, pending)
        }
        if !registered {
            // Stop could not cancel on the wire while registration was in flight.
            Task { [id] in await link.unsubscribe(id) }
            return
        }
        // A failed send ends the link; its failure resumes this watch.
        if let checkpoint { try? await link.checkpoint(id, checkpoint) }
    }

    /// Keep queued readings in this same stream: the resume token never outruns
    /// the baseline its consumer receives. A new stream starts without a token.
    func disconnected(from link: ServerLink, error: any Error) {
        let resume = lock.withLock {
            guard !stopped, self.link === link else { return true }
            self.link = nil
            guard resumeToken != nil else { return false }
            recovery = Task { [self] in
                do {
                    try await Task.sleep(for: .milliseconds(100))
                    try await start()
                } catch is CancellationError { }
                catch { finish(throwing: error) }
            }
            return true
        }
        if !resume { finish(throwing: error) }
    }

    func checkpoint(_ checkpoint: UInt64) {
        let target: ServerLink? = lock.withLock {
            guard !stopped else { return nil }
            pending = checkpoint
            return link
        }
        guard let target else { return }
        // A failed send ends the link. Its disconnect retains this unanswered
        // confirmation and resumes it with the watch.
        Task { [id] in try? await target.checkpoint(id, checkpoint) }
    }

    /// From the link's reader: one complete reading, ordered before its events.
    func receive(_ frame: RawJSON, resume: String) {
        do {
            let delivered = try lock.withLock {
                guard !stopped else { return true }
                if resume != resumeToken, let work {
                    struct Receipt: Decodable { let id: String; let statements: UInt64; let rows: UInt64 }
                    if let receipt = try? frame.fields()["work"]?.decode(Receipt.self) {
                        work.sql(statements: receipt.statements, rows: receipt.rows, receipt: receipt.id)
                    } else { work.sqlUnavailable() }
                    if initialReceipt { work.requestFinished(); initialReceipt = false }
                }
                guard try deliver(.reading(frame)) else { return false }
                resumeToken = resume
                eventBaseline = true
                if let pending, try frame.fields()["answers"]?.decode(UInt64?.self) == pending {
                    self.pending = nil
                }
                return true
            }
            if !delivered { finish(throwing: RegistryQueryError("Server subscription fell behind; reconnect for current Work")) }
        } catch { finish(throwing: error) }
    }

    func receive(_ event: SubscriptionEvent) {
        guard consumesEvents else { return }
        if case .unknown(let kind) = event {
            finish(throwing: RegistryQueryError("Unknown subscription event \(kind); subscribe again for current Work"))
            return
        }
        do {
            let delivered = try lock.withLock {
                guard !stopped, eventBaseline else { return true }
                return try deliver(.event(event))
            }
            if !delivered { finish(throwing: RegistryQueryError("Server event consumer fell behind; subscribe again for current Work")) }
        } catch { finish(throwing: error) }
    }

    func eventGap() {
        guard consumesEvents else { return }
        finish(throwing: RegistryQueryError("Server event sequence has a gap; subscribe again for current Work"))
    }

    /// The server ended this subscription, or the connection failed.
    func finish(throwing error: any Error) { stop(error) }

    /// The server sent this subscription's last reading.
    func end() { stop(nil) }

    func cancel() { stop(nil) }

    /// The first end wins; the server hears `cancel` once and the stream ends once.
    private func stop(_ error: (any Error)?) {
        let cleanup: (ServerLink?, Task<Void, Never>?)? = lock.withLock {
            guard !stopped else { return nil }
            stopped = true
            defer { recovery = nil }
            return (link, recovery)
        }
        guard let (link, recovery) = cleanup else { return }
        recovery?.cancel()
        if let link { Task { [id] in await link.unsubscribe(id) } }
        finishStream(error)
    }
}
