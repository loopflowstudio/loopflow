import Foundation
import Loopflow

/// Shared reads and idempotent writes on Desktop's local server link.
actor LiveAtlasTransport: AtlasTransport {
    let location: ServerLocation
    private let runLf: RegistryRunner
    private var repositoryPaths: [String: String] = [:]
    private var machineID: String?

    init(location: ServerLocation = .shared, runLf: @escaping RegistryRunner = { args, cwd in
        try await LocalWaveAgentLauncher.queryLf(args, cwd: cwd)
    }) {
        self.location = location
        self.runLf = runLf
    }

    nonisolated func observeWorkList() -> AsyncThrowingStream<Reading<WorkList>, any Error> {
        readings(.workList)
    }

    nonisolated func observeFleet() -> AsyncStream<AtlasFleetUpdate> {
        AsyncStream { continuation in
            let task = Task {
                async let state: Void = forward(.machinesState, as: AtlasFleetUpdate.state, to: continuation)
                async let ready: Void = forward(.machinesReady, as: AtlasFleetUpdate.ready, to: continuation)
                _ = await (state, ready)
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    func workDetail(_ work: WorkId) async throws -> WorkDetail {
        // A canonical ID resolves in the entire saved tree even without a local checkout.
        try await read(.workGet(directory: "/", work: work.rawValue))
    }

    func setWorkOpen(_ work: WorkId, open: Bool, requestID: String) async throws -> Int64? {
        try await write(.workOpen(directory: "/", work: work, open: open), requestID: requestID).decode()
    }

    func reply(_ request: CheckpointReplyRequest, work: WorkId, requestID: String) async throws -> CheckpointReplyResult {
        try await write(.checkpointReply(directory: "/", work: work, reply: request), requestID: requestID).decode()
    }

    func routing(for work: WorkId) async throws -> [ConfigExplain] {
        let detail = try await workDetail(work)
        let directory: String
        if let repository = detail.lineage.first(where: \.isRepository)?.repositoryId {
            directory = try await repositoryPath(repository)
        } else {
            directory = "/"
        }
        struct Entry: Decodable, Sendable { let kind: String; let name: String }
        let entries: [Entry] = try await read(.skillList(directory: directory, path: ["skill"]))
        var explanations: [ConfigExplain] = []
        for key in Set(entries.filter { $0.kind == "skill" }.map { "agents.\($0.name)" }).sorted() {
            explanations.append(try await explain(key, at: work))
        }
        return explanations
    }

    func usage(for work: WorkId) async throws -> UsageReport? {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = .gmt
        let today = calendar.startOfDay(for: .now)
        let format = Date.ISO8601FormatStyle(timeZone: .gmt).year().month().day().dateSeparator(.dash)
        let from = today.addingTimeInterval(-29 * 86_400).formatted(format)
        let before = today.addingTimeInterval(86_400).formatted(format)
        return try await read(.usageReport(work: work, from: from, before: before), as: UsageReport.self)
    }

    func setAgent(_ agent: String?, for key: String, in work: WorkId) async throws -> ConfigExplain {
        let args = if let agent {
            ["set", configurationKey(key), String(decoding: try JSONEncoder().encode(agent), as: UTF8.self)]
        } else {
            ["unset", configurationKey(key)]
        }
        _ = try await runLf(["--work", work.rawValue, "config"] + args + ["--json"], "/")
        return try await explain(key, at: work)
    }

    private func explain(_ key: String, at work: WorkId) async throws -> ConfigExplain {
        // The served config.explain destinations address config files. The
        // Work selector resolves the inherited declarations in the planning store.
        let json = try await runLf(["--work", work.rawValue, "config", "explain", configurationKey(key), "--json"], "/")
        let route = try RegistryQuery.decode(ConfigExplain.self, from: json)
        return ConfigExplain(key: key, value: route.value, layers: route.layers)
    }

    private func configurationKey(_ key: String) -> String {
        guard key.hasPrefix("agents.") else { return key }
        return "skill.\(key.dropFirst("agents.".count)).agent"
    }

    func previewSteer(_ target: SteerTarget) async throws -> SteerReaders? {
        try await operation(.steerPreview(target: target)).decode()
    }

    func sendSteer(_ body: String, to target: SteerTarget, task: WorkId?,
                   delivery: SteerDeliveryMode, requestID: String) async throws -> SteerReceipt {
        let change: ServedWrite
        switch target {
        case .session(let id):
            change = .sessionSteer(directory: "/", session: id, wave: nil, task: task?.rawValue,
                                   message: body, delivery: delivery)
        case .work(let id):
            let detail = try await workDetail(id)
            guard let repository = detail.lineage.first(where: \.isRepository)?.repositoryId else {
                throw AtlasTransportUnavailable(action: "Steering", target: detail.work.title)
            }
            let directory = try await repositoryPath(repository)
            if detail.work.isRepository {
                change = .sessionSteer(directory: directory, session: nil, wave: nil, task: nil, message: body, delivery: delivery)
            } else {
                let areas: [WaveSnapshot] = try await read(.waveList)
                if let area = areas.first(where: { $0.id == id.rawValue }) {
                    change = .sessionSteer(directory: directory, session: nil, wave: area.name, task: nil,
                                           message: body, delivery: delivery)
                } else {
                    guard delivery == .immediate else {
                        throw AtlasTransportUnavailable(action: "After-turn Work steering", target: detail.work.title)
                    }
                    change = .taskSteer(directory: directory, issue: id.rawValue, message: body)
                }
            }
        }
        return try await write(change, requestID: requestID).decode()
    }

    nonisolated func observeSteer(_ id: String, task: String?) -> AsyncThrowingStream<Steer, any Error> {
        let updates: AsyncThrowingStream<Reading<Steer?>, any Error> = readings(.steerGet(steer: id, task: task))
        return Self.stream { continuation in
            for try await reading in updates {
                if let value = reading.current, let steer = value { continuation.yield(steer) }
                else if let failure = reading.failure, failure != ServerLink.disconnected {
                    throw RegistryQueryError(failure)
                }
            }
        }
    }

    func retractSteer(_ id: String, requestID: String) async throws -> SteerRetraction {
        try await write(.steerRetract(directory: "/", steer: id), requestID: requestID).decode()
    }

    func run(_ id: RunId, on machine: String) async throws -> Run {
        try await requireLocal(machine, action: "Run details")
        return try await read(.runGet(id))
    }

    nonisolated func observeSession(_ id: String, on machine: String) -> AsyncThrowingStream<Session, any Error> {
        Self.stream { continuation in
            try await self.requireLocal(machine, action: "Session details")
            let updates: AsyncThrowingStream<Reading<[Remote<MachineState>]>, any Error> = self.readings(.machinesState)
            var last: Session?
            for try await reading in updates where reading.current != nil {
                let session = try await self.operation(.sessionGet(session: id)).decode(Session?.self)
                guard let session else { return }
                if session != last { continuation.yield(session) }
                last = session
            }
        }
    }

    func bindSession(_ id: String, on machine: String, to work: WorkId) async throws -> Session {
        try await requireLocal(machine, action: "Binding the Session")
        _ = try await write(.sessionBind(directory: "/", id: id, task: work.rawValue, preview: false),
                            requestID: UUID().uuidString)
        guard let session = try await operation(.sessionGet(session: id)).decode(Session?.self) else {
            throw RegistryQueryError("Session \(id) was bound but its current details are unavailable.")
        }
        return session
    }

    func bindWorkspace(_ id: WorkspaceId, on machine: String, to work: WorkId) throws -> Workspace {
        throw AtlasTransportUnavailable(action: "Binding the Workspace", target: machine)
    }

    func perform(_ action: AtlasWorkspaceAction, workspace id: WorkspaceId, on machine: String) async throws -> Workspace {
        try await requireLocal(machine, action: "Workspace actions")
        let checkout = try await workspace(id)
        switch action {
        case .sync:
            _ = try await write(.checkoutSync(directory: checkout.path), requestID: UUID().uuidString)
            return checkout
        case .publish:
            _ = try await runLf(["ws", "publish", "--json"], checkout.path)
            return try await workspace(id)
        case .land:
            // The CLI can publish a new head before arming landing. The Page
            // confirms an exact PR head, so it needs an operation with that precondition.
            throw AtlasTransportUnavailable(action: "Landing the selected PR head", target: machine)
        case .move(let destination):
            guard let work = checkout.workId else {
                throw AtlasTransportUnavailable(action: "Moving an unbound Workspace", target: machine)
            }
            _ = try await write(.taskMove(directory: checkout.path, issue: work.rawValue, wave: nil, machine: destination),
                                requestID: UUID().uuidString)
            let rows: [Remote<MachineState>] = try await read(.machinesState)
            for case .live(let state) in rows where state.machine.id == destination {
                if let moved = state.works.first(where: { $0.workId == work })?.workspaces
                    .first(where: { $0.repositoryId == checkout.repositoryId }) { return moved }
            }
            throw RegistryQueryError("Work moved to \(destination); its Workspace report is unavailable.")
        }
    }

    func attachment(for session: String, on machine: String) async throws -> AtlasTerminalAttachment? {
        let lf = try LocalWaveAgentLauncher.machineLf().path
        let args = try await terminalArguments(session: session, machine: machine)
        return AtlasTerminalAttachment(workingDirectory: FileManager.default.homeDirectoryForCurrentUser.path,
                                       executable: lf, arguments: args)
    }

    func openViewer(_ viewer: AtlasTerminalViewer, argv: [String], on machine: String) async throws {
        guard let session = argv.last else { return }
        switch viewer {
        case .ghostty:
            let lf = try LocalWaveAgentLauncher.machineLf().path
            let args = try await terminalArguments(session: session, machine: machine)
            let result = try await LocalWaveAgentLauncher.run(
                ["/usr/bin/open", "-na", "Ghostty", "--args", "-e", lf] + args)
            guard result.status == 0 else { throw RegistryQueryError(result.stderr) }
        case .herdr, .rex:
            _ = try await runLf(
                ["open", "--machine", machine, "--session", session, "--host", viewer.rawValue, "--tab"], "/")
        }
    }

    private func terminalArguments(session: String, machine: String) async throws -> [String] {
        if try await localMachine() == machine { return ["session", "resume", session] }
        // The global `lf --machine … session resume` moves a Session.
        return ["open", "--machine", machine, "--session", session, "--here"]
    }

    private func workspace(_ id: WorkspaceId) async throws -> Workspace {
        let list: WorkspaceList = try await read(.workspaceList)
        guard let checkout = list.workspaces.first(where: { $0.id == id && $0.endedAt == nil }) else {
            throw RegistryQueryError("Workspace \(id.rawValue) is no longer available on this Machine.")
        }
        return checkout
    }

    private func localMachine() async throws -> String {
        if let machineID { return machineID }
        struct Identity: Decodable, Sendable { let id: String }
        let identity: Identity = try await read(.machineSelf)
        machineID = identity.id
        return identity.id
    }

    private func requireLocal(_ machine: String, action: String) async throws {
        guard try await localMachine() == machine else {
            throw AtlasTransportUnavailable(action: action, target: machine)
        }
    }

    private func repositoryPath(_ repository: String) async throws -> String {
        if let path = repositoryPaths[repository] { return path }
        let path: String = try await read(.repoPath(id: repository))
        repositoryPaths[repository] = path
        return path
    }

    private nonisolated func read<Value: Decodable & Sendable>(_ query: ServedRead, as type: Value.Type = Value.self) async throws -> Value {
        try await ServerClient.read(query, location: location).decode(type)
    }

    private nonisolated func operation(_ operation: ServerOperation) async throws -> RawJSON {
        try await ServerClient.request(operation, location: location, deadline: ServerLink.readDeadline)
    }

    private nonisolated func write(_ change: ServedWrite, requestID: String) async throws -> RawJSON {
        var delay = Duration.milliseconds(250)
        while true {
            do {
                return try await ServerClient.change(change, requestID: requestID, location: location).result
            } catch where ServerLink.lostLink(error) {
                try await Task.sleep(for: delay)
                delay = min(delay * 2, .seconds(4))
            }
        }
    }

    private nonisolated func forward<Value: Decodable & Sendable>(
        _ query: ServedRead,
        as update: @Sendable (Reading<Value>) -> AtlasFleetUpdate,
        to continuation: AsyncStream<AtlasFleetUpdate>.Continuation
    ) async {
        do {
            for try await reading: Reading<Value> in readings(query) {
                continuation.yield(update(reading))
            }
        } catch {
            if !Task.isCancelled {
                continuation.yield(update(.unavailable(lastGood: nil, reason: error.localizedDescription)))
            }
        }
    }

    private nonisolated func readings<Value: Decodable & Sendable>(_ query: ServedRead)
        -> AsyncThrowingStream<Reading<Value>, any Error>
    {
        Self.stream { continuation in
            let subscription = ServerClient.subscribe(query, location: self.location)
            let checkpoint = subscription.checkpoint
            defer { subscription.onReconnect({}) }
            subscription.onReconnect {
                continuation.yield(.unavailable(lastGood: nil, reason: ServerLink.disconnected))
                checkpoint(0)
            }
            do {
                for try await line in subscription.lines {
                    let frame: SubscriptionFrame<Value>
                    do { frame = try JSONDecoder().decode(SubscriptionFrame<Value>.self, from: line) }
                    catch {
                        throw RegistryQueryError(subscription.unreadable() ?? error.localizedDescription)
                    }
                    if let failure = frame.unavailable {
                        continuation.yield(.unavailable(lastGood: nil, reason: failure, readAt: frame.readAt))
                    } else if let value = frame.body {
                        continuation.yield(.available(value, readAt: frame.readAt))
                    }
                }
            } catch {
                await subscription.cancel()
                throw error
            }
            await subscription.cancel()
        }
    }

    private nonisolated static func stream<Value: Sendable>(
        _ produce: @escaping @Sendable (AsyncThrowingStream<Value, any Error>.Continuation) async throws -> Void
    ) -> AsyncThrowingStream<Value, any Error> {
        AsyncThrowingStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let task = Task {
                do {
                    try await produce(continuation)
                    continuation.finish()
                } catch {
                    continuation.finish(throwing: error)
                }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }
}

struct AtlasTransportUnavailable: LocalizedError {
    let action: String
    let target: String

    var errorDescription: String? { "\(action) is unavailable for \(target)." }
}
