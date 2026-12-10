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

    nonisolated func observeWorkTree(includeEnded: Bool) -> AsyncThrowingStream<Reading<WorkList>, any Error> {
        readings(.workTree(includeEnded: includeEnded), retry: .persistent())
    }

    nonisolated func observeFleet() -> AsyncThrowingStream<Reading<[MachineReading<MachineState>]>, any Error> {
        readings(.machinesState(), retry: .persistent())
    }

    func workDetail(_ work: WorkId) async throws -> WorkDetail {
        // A canonical ID resolves in the entire saved tree even without a local checkout.
        try await read(.workGet(directory: "/", work: work.rawValue))
    }

    func workProof(_ work: WorkId) async throws -> WorkProof {
        try await read(.workProof(work: work.rawValue))
    }

    func attendWork(_ work: WorkId, attended: Bool, requestID: String) async throws -> AttendReceipt {
        let answer = try await answer(.workAttend(work: work, attended: attended, machine: nil), requestID: requestID)
        guard let revisions = answer.revisions else {
            throw RegistryQueryError("work.attend answered without revisions")
        }
        return AttendReceipt(attendance: try answer.result.decode(), revisions: revisions)
    }

    func pauseWork(_ work: WorkId) async throws {
        _ = try await write(.taskPause(directory: "/", issue: work.rawValue), requestID: UUID().uuidString)
    }

    func completeWork(_ work: WorkId) async throws {
        _ = try await write(.taskComplete(directory: "/", issue: work.rawValue, children: nil), requestID: UUID().uuidString)
    }

    func reopenWork(_ work: WorkId) async throws {
        _ = try await write(.taskReopen(directory: "/", issue: work.rawValue), requestID: UUID().uuidString)
    }

    func stageSessionDraft(session: String, work: WorkId, machine: String, seat: ContinuitySeat, text: String) async throws {
        _ = try await operation(.sessionDraftSet(session: session, task: work.rawValue, seat: seat, text: text, machine: machine))
    }

    func reply(_ request: CheckpointReplyRequest, work: WorkId, machine: String, requestID: String) async throws -> CheckpointReplyResult {
        let change = ServedWrite.checkpointReply(directory: "/", work: work, reply: request, machine: machine)
        return try await ReplySend.checkpoint { [location] in
            try await ServerClient.change(change, requestID: requestID, location: location)
        }
    }

    func routing(for work: WorkId) async throws -> [ConfigExplain] {
        let detail = try await workDetail(work)
        let directory: String
        if let repository = detail.lineage.first(where: \.isRepository)?.id.rawValue {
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

    func previewSteer(_ target: SteerTarget, on machine: String?) async throws -> SteerReaders? {
        try await operation(.steerPreview(target: target, machine: machine)).decode()
    }

    func sendSteer(_ body: String, to target: SteerTarget, task: WorkId?, on machine: String?,
                   delivery: SteerDeliveryMode, requestID: String) async throws -> SteerReceipt {
        let change: ServedWrite
        switch target {
        case .session(let id):
            change = .sessionSteer(directory: "/", session: id, wave: nil, task: task?.rawValue,
                                   message: body, delivery: delivery, machine: machine)
        case .work(let id):
            let detail = try await workDetail(id)
            guard let repository = detail.lineage.first(where: \.isRepository)?.id.rawValue else {
                throw AtlasTransportUnavailable(action: "Steering", target: detail.work.title)
            }
            let directory = try await repositoryPath(repository)
            if detail.work.isRepository {
                change = .sessionSteer(directory: directory, session: nil, wave: nil, task: nil, message: body, delivery: delivery, machine: machine)
            } else {
                let areas: [WaveSnapshot] = try await read(.waveList)
                if let area = areas.first(where: { $0.id == id.rawValue }) {
                    change = .sessionSteer(directory: directory, session: nil, wave: area.name, task: nil,
                                           message: body, delivery: delivery, machine: machine)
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

    nonisolated func observeSteer(_ id: String, on machine: String?) -> AsyncThrowingStream<Steer, any Error> {
        let updates: AsyncThrowingStream<Reading<Steer?>, any Error> = readings(.steerGet(steer: id, task: nil, machine: machine))
        return Self.stream { continuation in
            for try await reading in updates {
                if let value = reading.current, let steer = value { continuation.yield(steer) }
                else if let failure = reading.failure, failure != ServerLink.disconnected {
                    throw RegistryQueryError(failure)
                }
            }
        }
    }

    func retractSteer(_ id: String, on machine: String?, requestID: String) async throws -> SteerRetraction {
        try await write(.steerRetract(directory: "/", steer: id, machine: machine), requestID: requestID).decode()
    }

    func run(_ id: RunId, on machine: String) async throws -> Run {
        try await read(.runGet(id, machine: machine))
    }

    nonisolated func observeSession(_ id: String, on machine: String) -> AsyncThrowingStream<Session, any Error> {
        let updates: AsyncThrowingStream<Reading<Session>, any Error> = readings(.sessionGet(session: id, machine: machine))
        return Self.stream { continuation in
            for try await reading in updates {
                if let session = reading.current { continuation.yield(session) }
                else if let failure = reading.failure, failure != ServerLink.disconnected {
                    throw RegistryQueryError(failure)
                }
                // The Session subscription resumes on reconnect without remounting the Page.
            }
        }
    }

    func bindSession(_ id: String, on machine: String, to work: WorkId) async throws {
        try await requireLocal(machine, action: "Binding the Session")
        _ = try await write(.sessionBind(directory: "/", id: id, task: work.rawValue, preview: false),
                            requestID: UUID().uuidString)
    }

    func bindWorkspace(_ id: WorkspaceId, on machine: String, to work: WorkId) throws {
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
            let rows: [MachineReading<MachineState>] = try await read(.machinesState())
            for row in rows where row.machine == destination {
                guard case .live(let state) = row.reading else { break }
                if let moved = state.works.first(where: { $0.workId == work })?.workspaces
                    .first(where: { $0.repository == checkout.repository }) { return moved }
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

    func openViewer(_ viewer: AtlasTerminalViewer, session: String, on machine: String) async throws {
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
        // Open a view on the resident Session without moving it.
        return ["open", "--machine", machine, "--session", session, "--here"]
    }

    private func workspace(_ id: WorkspaceId) async throws -> Workspace {
        let list: WorkspaceList = try await read(.workspaceList)
        guard let checkout = list.workspaces.first(where: { $0.id == id && $0.endedAt == nil }) else {
            throw RegistryQueryError("Workspace \(id.rawValue) is no longer available on this Machine.")
        }
        return checkout
    }

    func localMachine() async throws -> String {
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
        try await answer(change, requestID: requestID).result
    }

    /// Resend across a lost link for a minute. A later resend could replay a
    /// click the person has long moved past, so the outcome is then unknown.
    private nonisolated func answer(_ change: ServedWrite, requestID: String) async throws -> ServerAnswer {
        var delay = Duration.milliseconds(250)
        // Wall time: a continuous Mac sleep must count against the minute.
        let deadline = Date.now.addingTimeInterval(60)
        while true {
            do {
                return try await ServerClient.change(change, requestID: requestID, location: location)
            } catch where ServerLink.lostLink(error) {
                guard Date.now < deadline else {
                    throw ServerError(code: ServerErrorCode.outcomeUnknown.rawValue,
                                      message: "The server link was lost before the change was confirmed",
                                      data: .null)
                }
                try await Task.sleep(for: delay)
                delay = min(delay * 2, .seconds(4))
            }
        }
    }

    private nonisolated func readings<Value: Decodable & Sendable>(_ query: ServedRead,
                                                                   retry: ServerWatchRetry = .afterBaseline)
        -> AsyncThrowingStream<Reading<Value>, any Error>
    {
        Self.stream { continuation in
            if case .persistent = retry {
                let watch = ServerClient.watchReadings(query, as: Value.self, location: self.location, retry: retry)
                defer { watch.cancel() }
                for try await frame in watch.updates {
                    Self.deliver(frame, to: continuation)
                }
                return
            }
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
                    Self.deliver(frame, to: continuation)
                }
            } catch {
                await subscription.cancel()
                throw error
            }
            await subscription.cancel()
        }
    }

    private nonisolated static func deliver<Value: Decodable & Sendable>(
        _ frame: SubscriptionFrame<Value>, to continuation: AsyncThrowingStream<Reading<Value>, any Error>.Continuation
    ) {
        if let failure = frame.unavailable {
            continuation.yield(.unavailable(lastGood: nil, reason: failure, readAt: frame.readAt))
        } else if let value = frame.body {
            continuation.yield(.available(value, readAt: frame.readAt))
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
