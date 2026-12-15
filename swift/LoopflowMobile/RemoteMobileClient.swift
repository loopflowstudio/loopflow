import Foundation
import Loopflow

/// An admitted terminal's byte stream. Closing wakes pending sends and reads.
@MainActor
protocol TerminalCarrier {
    func sendBytes(_ bytes: Data) async throws
    func receiveBytes() async throws -> Data
    func close()
    func keepAlive()
}

extension TerminalCarrier {
    func keepAlive() {}
}

/// One control connection to the Machine while the app is in use, opened on
/// first use and reopened after a loss; terminals get connections of their own.
@MainActor
public final class RemoteMobileClient: MobileTaskCreationClient {
    public let savedMachine: SavedMachine
    /// Where its control connections open.
    private let endpoint: ServerEndpoint
    private let openTerminal: @MainActor (URL, String) async throws -> any TerminalCarrier
    private var opening: Task<ServerLink, any Error>?
    private var connectionID: UUID?
    private weak var linkObserver: PendingChanges?

    private var invalidated = false
    private let terminalCache: SessionTranscriptCache
    private var repliesByTask: [String: TerminalReplies] = [:]

    public func terminalReplies(for task: String) -> TerminalReplies {
        if let replies = repliesByTask[task] { return replies }
        let replies = TerminalReplies(cache: invalidated ? nil : terminalCache, task: task)
        repliesByTask[task] = replies
        return replies
    }

    /// End this pairing even if its shared control connection is still opening.
    public func invalidate() {
        invalidated = true
        connectionID = nil
        linkObserver = nil
        if let opening {
            self.opening = nil
            opening.cancel()
            Task { try? await opening.value.close() }
        }
        for replies in repliesByTask.values { replies.invalidate() }
        repliesByTask.removeAll()
    }

    public func reportControlLink(to observer: PendingChanges) {
        linkObserver = observer
    }

    public convenience init(savedMachine: SavedMachine) {
        self.init(savedMachine: savedMachine, endpoint: .machine(savedMachine.endpoint))
    }

    init(savedMachine: SavedMachine, endpoint: ServerEndpoint,
         openTerminal: @escaping @MainActor (URL, String) async throws -> any TerminalCarrier = MachineSocket.terminal) {
        self.savedMachine = savedMachine
        terminalCache = SessionTranscriptCache(machineID: savedMachine.machineID)
        self.endpoint = endpoint
        self.openTerminal = openTerminal
    }

    public static func connect(endpoint: URL, replacing: SavedMachine? = nil) async throws -> SavedMachine {
        let link = try await ServerLink.open(.machine(endpoint))
        await link.close()
        let machineID = try identity(link.welcome)
        if let replacing, replacing.machineID != machineID {
            throw RegistryQueryError("This address belongs to a different Machine. Scan the code from your original Machine’s Mobile settings.")
        }
        try Task.checkCancellation()
        return SavedMachine(endpoint: endpoint, machineID: machineID)
    }

    /// Creations saved before their first send, for this Machine.
    private lazy var journal = creationJournal()

    private func creationJournal() -> CreationSubmissions {
        let directory = URL.applicationSupportDirectory.appending(path: "submissions-\(savedMachine.machineID)")
        let machineID = savedMachine.machineID
        return CreationSubmissions(directory: directory, machine: { machineID }, lookup: { [self] id, task in
            try await connection().read(.creationGet(requestID: id, task: task), deadline: ServerLink.readDeadline)
        }, send: { [self] payload in
            let creation = try JSONDecoder().decode(JSONValue.self, from: payload)
            return String(decoding: try await connection().request(.submittedCreation(creation)).bytes,
                          as: UTF8.self)
        })
    }

    /// The Machine's typed reads and writes, as Desktop makes them.
    public var query: RegistryQuery {
        RegistryQuery.served(readDeadline: ServerLink.readDeadline) { [self] in try await connection() }
    }

    /// Every repository's Tasks, kept current.
    public func observeTasks(saved: SavedReadings) -> RemoteTaskObservation {
        RemoteTaskObservation(saved: saved, machine: savedMachine.machineID) { observe($0) }
    }

    /// A Work's unfinished Sessions on the Machine that runs it, headless ones
    /// too, kept current.
    public func observeSessions(work: WorkId, machine: String?) -> ServerWatch<SubscriptionFrame<SessionPage>> {
        ServerLink.watchReadings(.sessionLs(work: work, headless: true, machine: machine, limit: 100),
                                 as: SessionPage.self, retry: .persistent()) { [self] in try await connection() }
    }

    func observeReady() -> ServerWatch<SubscriptionFrame<[MachineReading<MachineState>]>> {
        ServerLink.watchReadings(.machinesState(status: [.waiting]), as: [MachineReading<MachineState>].self,
                                 retry: .persistent()) { [self] in try await connection() }
    }

    func observeWorkTree() -> ServerWatch<SubscriptionFrame<WorkList>> {
        ServerLink.watchReadings(.workLs(), as: WorkList.self, retry: .persistent()) { [self] in
            try await connection()
        }
    }

    func observe(_ read: ServedRead, connecting: @escaping @MainActor @Sendable () -> Void = {}) -> ServerWatch<RawJSON> {
        ServerLink.subscribe(read, connect: { [self] in
            await connecting()
            return try await connection()
        }, map: { update in
            guard case .reading(let frame) = update else { return nil }
            return frame
        })
    }

    func steerSession(_ steer: PendingSessionSteer) async throws -> ChatSteerReceipt {
        guard steer.machineID == savedMachine.machineID else {
            throw SessionChatModel.SteerRejected("Reconnect the original Machine to resend.")
        }
        do {
            return try await query.steerSession(session: steer.sessionID, task: steer.task,
                                                message: steer.body, delivery: steer.delivery ?? .immediate, requestID: steer.id)
                .chatReceipt(task: steer.task)
        } catch let error as ServerError where error.code != nil && !error.mayHaveHappened {
            throw SessionChatModel.SteerRejected(error.message)
        }
    }

    /// The Machine's `theme:` text; nil when it names none.
    public func themeChoice() async throws -> String? {
        try await request(.config(.configTheme(value: nil))).decode(ConfigurationFileValue.self).text
    }

    private struct Ticket: Decodable {
        let ticket: String
        let expiresInMs: UInt64
        enum CodingKeys: String, CodingKey { case ticket, expiresInMs = "expires_in_ms" }
    }

    /// The Session the Task opens on, as the Machines report it; nil before it
    /// has one. An unreachable owner throws, so it never reads as none.
    public func primarySession(task: String) async throws -> String? {
        try await primarySession(of: query.workDetail(task).work)
    }

    private func primarySession(of work: Work) async throws -> String? {
        let owner = work.owner?.machineId
        var placements: [MobileTaskRow.Placement] = []
        var unread: String?
        let machines = try await connection().read(.machinesState(), deadline: ServerLink.readDeadline)
            .decode([MachineReading<MachineState>].self)
        for machine in machines {
            switch machine.reading {
            case .live(let state), .cached(_, let state):
                placements += state.works.filter { $0.workId == work.id }
                    .map { .init(machine: machine.machine, execution: $0) }
            case .unreachable(_, let reason):
                if machine.machine == owner { unread = reason }
            }
        }
        let row = MobileTaskRow(id: work.id, title: work.title, owner: owner, placements: placements)
        if let session = row.primarySession { return session }
        if let unread { throw RegistryQueryError(unread) }
        return nil
    }

    /// Open the byte stream without taking its grid. The view can close it
    /// while the attachment handshake is still waiting for the holder.
    func terminalAttachment(_ terminal: TerminalTarget, task: String,
                            isCurrent: () -> Bool) async throws -> RemoteAttachment {
        var current: Bool { !invalidated && isCurrent() && !Task.isCancelled }

        func redeem(_ resolved: (ticket: Ticket, address: TerminalAddress)) async throws -> RemoteAttachment {
            guard current else { throw CancellationError() }
            let carrier = try await openTerminal(savedMachine.endpoint, resolved.ticket.ticket)
            guard current else {
                carrier.close()
                throw CancellationError()
            }
            return RemoteAttachment(carrier, address: resolved.address, replies: terminalReplies(for: task))
        }

        guard current else { throw CancellationError() }
        let first = try await ticket(terminal, task: task)
        do {
            return try await redeem(first)
        } catch let expired as ServerError where expired.ticketExpired {
            guard current else { throw CancellationError() }
            do {
                return try await redeem(ticket(terminal, task: task))
            } catch is SessionNotRunning {
                // The shell may have ended in between. A retry of an attach
                // must not take the first-open path that starts a new shell.
                throw expired
            }
        }
    }

    /// A single-use ticket for the running terminal; `SessionNotRunning` when none runs.
    private func ticket(_ terminal: TerminalTarget, task: String) async throws -> (ticket: Ticket, address: TerminalAddress) {
        let operation: ServerOperation
        let address: TerminalAddress
        switch terminal {
        case .session(let id):
            address = .session(id)
            operation = .sessionAttach(session: id, task: task)
        case .shell:
            let shell = try await shell(task: task)
            address = .shell(machine: shell.machine, workspace: shell.0, shellID: shell.shellID)
            operation = .workspaceShellAttach(shell.0, machine: shell.machine, shellID: shell.shellID)
        }
        do { return (try await request(operation).decode(Ticket.self), address) }
        catch let error as ServerError where error.code == .notFound && !error.notStarted { throw SessionNotRunning() }
    }

    private struct Started: Decodable {
        let terminalID: String
        enum CodingKeys: String, CodingKey { case terminalID = "terminal_id" }
    }

    /// Start the terminal where the Task runs: continue a recorded conversation
    /// whose terminal stopped under a fresh request ID, or the
    /// phone's shell in the Task's checkout (repeating its ID starts nothing).
    func start(_ terminal: TerminalTarget, task: String, size: TerminalGeometry,
               progress: @escaping @Sendable (String) -> Void = { _ in }) async throws {
        let operation: ServerOperation
        switch terminal {
        case .session(let id):
            operation = .sessionOpen(session: id, request: UUID().uuidString.lowercased(),
                                     rows: size.rows, cols: size.columns, task: task)
        case .shell:
            let shell = try await shell(task: task)
            operation = .workspaceShellStart(shell.0, machine: shell.machine, shellID: shell.shellID,
                                             rows: size.rows, cols: size.columns)
        }
        // Starting a terminal can spawn its holder over SSH; wait for the server
        // rather than cancelling at the read deadline and leaving the outcome unknown.
        _ = try await connection().request(operation, progress: progress).decode(Started.self)
    }

    /// The phone's one shell in a Task, named the same on every Machine.
    static func shellID(task: String) -> String { "mobile-\(task)" }

    public func creationContext() async throws -> MobileCreationContext {
        var repositories: [MobileRepository] = []
        for work in try await query.works() where work.isRepository && work.ended == nil {
            var path: String?
            var failure: String?
            do { path = try await query.repositoryPath(work.id.rawValue) }
            // A repository this Machine holds no checkout for stays listed with the reason.
            catch let refusal as ServerError where refusal.code != nil { failure = refusal.message }
            repositories.append(MobileRepository(id: work.id, name: work.shortName ?? work.title, path: path, error: failure))
        }
        return MobileCreationContext(machineID: savedMachine.machineID, name: savedMachine.endpoint.host ?? "Machine",
                                     repositories: repositories)
    }

    /// Saved before it is sent, then sent once; the answer names the Task and
    /// its conversation, so opening it reads nothing more.
    public func startTask(_ submission: MobileTaskSubmission) async throws -> MobileTaskStart {
        try verifySubmission(submission)
        let id = submission.id.uuidString.lowercased()
        let answer = try await journal.submit(workCreate(submission, requestID: id), requestID: id)
        do { return MobileTaskStart(try RegistryQuery.decode(TaskCreated.self, from: answer)) }
        catch { throw SubmittedCreationError(requestID: id, cause: error) }
    }

    /// A saved request asks the Machine first and resends the same payload
    /// only when the Machine says to continue.
    public func recoverTask(_ submission: MobileTaskSubmission) async throws -> MobileTaskOutcome {
        try verifySubmission(submission)
        let id = submission.id.uuidString.lowercased()
        let record = try await journal.record(workCreate(submission, requestID: id), requestID: id)
        guard let lookup = try await journal.reconcile(record) else {
            throw RegistryQueryError("This request is already being sent")
        }
        guard lookup.kind == "work.create", lookup.run, let taskID = lookup.taskId else {
            throw RegistryQueryError("The Machine returned a different creation receipt")
        }
        let receipt = try lookup.result.map { try JSONDecoder().decode(TaskCreateReceipt.self, from: JSONEncoder().encode($0)) }
        guard receipt == nil || receipt?.task.id == taskID else {
            throw RegistryQueryError("The creation receipt names a different Work")
        }
        return MobileTaskOutcome(taskId: taskID,
            state: lookup.disposition == .complete ? .started : .unknown,
            receipt: receipt, message: lookup.disposition == .inspect ? lookup.explanation : nil)
    }

    private func workCreate(_ submission: MobileTaskSubmission, requestID: String) -> ServedWrite {
        .workCreate(creationID: requestID, parent: submission.repository, title: nil,
                    request: submission.request, flow: nil, session: nil, run: true)
    }

    /// The created Task is on screen: its saved creation is done.
    public func taskPresented(_ submission: MobileTaskSubmission) async throws {
        try await journal.presented(submission.id.uuidString.lowercased())
    }

    public func createdTask(_ submission: MobileTaskSubmission, taskID: String) async throws -> MobileTask {
        try verifySubmission(submission)
        return try await task(id: taskID)
    }

    /// One Task as `work.show` reads it, with the conversation it has now.
    public func task(id: String) async throws -> MobileTask {
        let detail = try await query.workDetail(id)
        return MobileTask(detail, primarySession: try await primarySession(of: detail.work))
    }

    private func verifySubmission(_ submission: MobileTaskSubmission) throws {
        guard submission.machineID == savedMachine.machineID else {
            throw RegistryQueryError("Reconnect \(submission.machineName) to recover this request. Nothing was sent to this Machine.")
        }
    }

    /// The Machine's identity from its welcome. The negotiated revision is the
    /// compatibility check; a server that speaks it offers every operation here.
    private static func identity(_ welcome: ServerWelcome) throws -> String {
        guard case .object(let fields) = welcome.machine, case .string(let machineID) = fields["id"], !machineID.isEmpty else {
            throw RegistryQueryError("The Machine did not return its identity")
        }
        return machineID
    }

    /// The live control connection, opened once for concurrent callers.
    /// Run a compiled page operation after the native page has confirmed it.
    public func runPageOperation(_ operation: JSONValue, requestID: String?) async throws -> RawJSON {
        try await connection().sendRawOperation(operation, requestID: requestID)
    }

    func connection() async throws -> ServerLink {
        while let cached = opening {
            let link = try await cached.value
            let closed = await link.isClosed
            guard !invalidated else { throw RegistryQueryError(ServerLink.closed) }
            if !closed { return link }
            if opening == cached {
                linkObserver?.linkLost()
                opening = nil
            }
        }
        guard !invalidated else { throw RegistryQueryError(ServerLink.closed) }
        let id = UUID()
        connectionID = id
        let task = Task {
            do {
                let link = try await openPairedLink()
                try await link.onClose { [weak self] in
                    Task { @MainActor in
                        guard let self, self.connectionID == id else { return }
                        self.connectionID = nil
                        self.linkObserver?.linkLost()
                    }
                }
                if connectionID == id { linkObserver?.linkReturned() }
                return link
            } catch {
                // Clear the failed opening before any waiter receives its error.
                opening = nil
                if ServerLink.lostLink(error) { linkObserver?.linkLost() }
                throw error
            }
        }
        opening = task
        let link = try await task.value
        guard !invalidated else { throw RegistryQueryError(ServerLink.closed) }
        return link
    }

    private func openPairedLink() async throws -> ServerLink {
        let link = try await ServerLink.open(endpoint)
        do {
            guard try Self.identity(link.welcome) == savedMachine.machineID else {
                throw RegistryQueryError("This address now identifies a different Machine. Forget this connection and scan its code again.")
            }
            return link
        } catch {
            await link.close()
            throw error
        }
    }

    /// A Task change under its request ID; a repeat after a lost answer runs nothing.
    public func change(_ change: ServedWrite, requestID: String) async throws -> Revisions? {
        try await connection().write(change, requestID: requestID).revisions
    }

    public func reply(_ value: String, to target: WaitingStop,
                      requestID: String) async throws -> CheckpointReplyResult {
        let write = ServedWrite.runAnswer(work: target.work, reply: target.answerRequest(value), machine: target.machine)
        let link = try await connection()
        return try await CheckpointReplyResult.read {
            try await link.write(write, requestID: requestID)
        }
    }

    public func checkpointOutcome(_ target: WaitingStop) async throws -> CheckpointOutcome {
        try await connection().read(.checkpointGet(runStepId: target.checkpoint.runStepId, generation: target.checkpoint.generation,
                                                   work: target.work, machine: target.machine),
                                    deadline: ServerLink.readDeadline).decode(CheckpointOutcome.self)
    }

    private func request(_ operation: ServerOperation) async throws -> RawJSON {
        try await connection().request(operation, deadline: ServerLink.readDeadline)
    }
}

@MainActor
final class RemoteAttachment {
    lazy var events = AsyncStream<TerminalEvent>(unfolding: { [weak self] in
        await self?.nextEvent()
    }, onCancel: { [weak self] in
        Task { @MainActor in self?.close() }
    })
    let address: TerminalAddress
    private let replies: TerminalReplies
    private var pendingReplies: Set<UUID> = []
    private var covered: (request: UInt64, ids: Set<UUID>)?
    private let connection: any TerminalCarrier
    private var decoder = OwnerStream()
    private var pendingEvents: ArraySlice<TerminalEvent> = []
    private var failure: String?
    private var writer: Task<Void, Never>?
    private var heartbeat: Task<Void, Never>?
    private let writes: AsyncStream<Data>
    private let outgoing: AsyncStream<Data>.Continuation
    private var pendingBytes = 0
    private var nextRequest: UInt64 = 1
    private var closed = false
    private var attachDeadline: Task<Void, Never>?

    init(_ connection: any TerminalCarrier, address: TerminalAddress, replies: TerminalReplies) {
        self.connection = connection
        self.address = address
        self.replies = replies
        (writes, outgoing) = AsyncStream.makeStream(bufferingPolicy: .bufferingOldest(64))
    }

    func attach(size: TerminalGeometry) async throws {
        do {
            try await connection.sendBytes(attachmentRequest(size))
            while !decoder.ready && !decoder.ended {
                let bytes = try await connection.receiveBytes()
                guard !closed else { throw CancellationError() }
                if let failure { throw RegistryQueryError(failure) }
                pendingEvents.append(contentsOf: try decoder.receive(bytes))
            }
            attachDeadline?.cancel()
            connection.keepAlive()
            startWriter()
            startHeartbeat()
        } catch {
            close()
            if let failure { throw RegistryQueryError(failure) }
            throw error
        }
    }

    /// Take the size back after another device took it.
    func takeSize(_ size: TerminalGeometry) throws {
        guard !closed, decoder.ready else { throw RegistryQueryError("The Session is not ready") }
        nextRequest += 1
        try enqueue(attachmentRequest(size))
    }

    func send(_ bytes: Data) throws {
        guard !closed, decoder.ready else { throw RegistryQueryError("The Session is not ready") }
        try enqueue(OwnerStream.input(bytes))
    }

    /// A reply as the Session should receive it: one paste, then Return, so a
    /// multi-line reply arrives whole. Nil when nothing printable is left.
    static func replyBytes(_ text: String, bracketed: Bool) -> Data? {
        let clean = String(text.unicodeScalars.filter {
            !CharacterSet.controlCharacters.contains($0) || $0 == "\n" || $0 == "\t"
        })
        guard !clean.isEmpty else { return nil }
        let body = bracketed ? "\u{1b}[200~\(clean)\u{1b}[201~" : clean.replacingOccurrences(of: "\n", with: " ")
        return Data((body + "\r").utf8)
    }

    func reply(_ text: String, bracketed: Bool) throws -> Bool {
        guard !closed, decoder.ready, let bytes = Self.replyBytes(text, bracketed: bracketed) else { return false }
        return try replies.submit(text, to: address) { id in
            try send(bytes)
            pendingReplies.insert(id)
        }
    }

    func resize(columns: Int, rows: Int) throws {
        guard !closed, decoder.sizing else { return }
        nextRequest += 1
        try enqueue(OwnerStream.resizeRequest(id: nextRequest, columns: columns, rows: rows))
    }

    func close() {
        guard !closed else { return }
        closed = true
        replies.disconnected(pendingReplies)
        pendingReplies.removeAll()
        covered = nil
        connection.close()
        writer?.cancel()
        heartbeat?.cancel()
        attachDeadline?.cancel()
        pendingEvents = []
        outgoing.finish()
    }

    /// The renderer pulls the next event. Keep only one decoded network batch;
    /// do not turn packet coalescing into an artificial slow-consumer failure.
    private func nextEvent() async -> TerminalEvent? {
        while !closed && !Task.isCancelled {
            if let event = pendingEvents.popFirst() {
                if pendingEvents.isEmpty { pendingEvents = [] }
                if case .sizing = event, decoder.awaitingAttachment { continue }
                return event
            }
            if decoder.ended { close(); return nil }
            do {
                let bytes = try await connection.receiveBytes()
                guard !closed, !Task.isCancelled else { break }
                pendingEvents = ArraySlice(try decoder.receive(bytes))
                if let covered, decoder.answeredHeartbeat == covered.request {
                    replies.confirmed(covered.ids)
                    pendingReplies.subtract(covered.ids)
                    self.covered = nil
                }
                if decoder.ready && !decoder.awaitingAttachment { attachDeadline?.cancel() }
                await Task.yield()
            } catch { fail("Session connection closed. Reconnect for a fresh screen; input was not retried.") }
        }
        guard !Task.isCancelled else { close(); return nil }
        defer { failure = nil }
        return failure.map(TerminalEvent.disconnected)
    }

    private func startWriter() {
        writer = Task { [weak self] in
            guard let self else { return }
            do {
                for await bytes in writes {
                    guard !closed else { return }
                    try await connection.sendBytes(bytes)
                    guard !closed else { return }
                    pendingBytes -= bytes.count
                }
            } catch { fail("Input delivery is uncertain. Reconnect and inspect the prompt before resubmitting.") }
        }
    }

    private func startHeartbeat() {
        heartbeat = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: .seconds(10)) } catch { return }
                guard let self, !closed else { return }
                do {
                    try sendHeartbeat()
                } catch {
                    fail("Session connection closed. Reconnect for a fresh screen; input was not retried.")
                    return
                }
            }
        }
    }

    /// The owner processes frames in order. Only replies ahead of this request
    /// have reached the owner when it answers, regardless of output or socket writes.
    func sendHeartbeat() throws {
        nextRequest += 1
        try enqueue(decoder.heartbeatRequest(id: nextRequest))
        covered = (nextRequest, pendingReplies)
    }

    private func enqueue(_ bytes: Data) throws {
        guard !closed, pendingBytes + bytes.count <= 65536,
              case .enqueued = outgoing.yield(bytes) else {
            throw RegistryQueryError("The connection cannot keep up with input")
        }
        pendingBytes += bytes.count
    }

    private func fail(_ reason: String) {
        guard !closed else { return }
        failure = reason
        close()
    }

    private func attachmentRequest(_ size: TerminalGeometry) throws -> Data {
        let request = try OwnerStream.attachRequest(id: nextRequest, columns: size.columns, rows: size.rows, name: "Loopflow iPhone")
        decoder.expectAttachment(nextRequest)
        attachDeadline?.cancel()
        attachDeadline = Task { [weak self] in
            do { try await Task.sleep(for: ServerLink.handshake) } catch { return }
            self?.fail(ServerLink.unanswered)
        }
        return request
    }
}
