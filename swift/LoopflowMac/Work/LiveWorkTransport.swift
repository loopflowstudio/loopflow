import Foundation
import Loopflow

/// Shared reads and idempotent writes on Desktop's local server link.
actor LiveWorkTransport: WorkTransport {
    let location: ServerLocation
    private let runLf: RegistryRunner
    private var catalogRead: Task<HarnessCatalog, any Error>?
    private var repositoryPaths: [String: String] = [:]

    init(location: ServerLocation = .shared, runLf: @escaping RegistryRunner = { args, cwd in
        try await LocalWaveAgentLauncher.queryLf(args, cwd: cwd)
    }) {
        self.location = location
        self.runLf = runLf
    }

    nonisolated func observeWorkTree(includeEnded: Bool) -> AsyncThrowingStream<Reading<WorkList>, any Error> {
        readings(.workLs(includeEnded: includeEnded), retry: .persistent())
    }

    nonisolated func observeFleet() -> AsyncThrowingStream<Reading<[MachineReading<MachineState>]>, any Error> {
        readings(.machinesState(), retry: .persistent())
    }

    func workDetail(_ work: WorkId) async throws -> WorkDetail {
        // A canonical ID resolves in the entire saved tree even without a local checkout.
        try await read(.workShow(work: work.rawValue))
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

    func pauseWork(_ work: WorkId, run: RunId) async throws {
        _ = try await write(.runPause(work: work, run: run, machine: nil), requestID: UUID().uuidString)
    }

    func completeWork(_ work: WorkId) async throws {
        _ = try await write(.workComplete(work: work, children: nil), requestID: UUID().uuidString)
    }

    func reopenWork(_ work: WorkId) async throws {
        _ = try await write(.workReopen(work: work), requestID: UUID().uuidString)
    }

    func stageSessionDraft(session: String, work: WorkId, machine: String, seat: ContinuitySeat, text: String) async throws {
        _ = try await operation(.sessionDraftSet(session: session, task: work.rawValue, seat: seat, text: text, machine: machine))
    }

    func checkpointOutcome(_ stop: WaitingStop) async throws -> CheckpointOutcome {
        try await read(.checkpointGet(runStepId: stop.id.runStepId, generation: stop.id.generation,
                                      work: stop.work, machine: stop.machine))
    }

    func reply(_ value: String, to target: WaitingStop, requestID: String) async throws -> CheckpointReplyResult {
        let change = ServedWrite.runAnswer(work: target.work, reply: target.answerRequest(value), machine: target.machine)
        return try await CheckpointReplyResult.read { [location] in
            try await ServerClient.change(change, requestID: requestID, location: location)
        }
    }

    func routing(for work: WorkId) async throws -> [ConfigExplain] {
        let detail = try await workDetail(work)
        // Skills are listed from a repository; Work outside one has none to route.
        guard let repository = detail.lineage.first(where: \.isRepository)?.id.rawValue else { return [] }
        let directory = try await repositoryPath(repository)
        struct Entry: Decodable, Sendable { let kind: String; let name: String }
        let entries: [Entry] = try await read(.skillLs(directory: directory, path: ["skill"]))
        var explanations: [ConfigExplain] = []
        for key in Set(entries.filter { $0.kind == "skill" }.map { "agents.\($0.name)" }).sorted() {
            explanations.append(try await setting(key, in: work))
        }
        return explanations
    }

    func usage(for work: WorkId) async throws -> UsageReport? {
        try await read(.recentUsage(work: work), as: UsageReport.self)
    }

    func repositoryUsage(asOf: UnixSeconds) async throws -> RepositoryUsageSeries {
        try await read(.usageRepositories(asOf: asOf))
    }

    func portfolio() async throws -> Portfolio {
        try await read(.portfolioGet)
    }

    func changePortfolio(_ change: PortfolioChange, on machine: String?) async throws -> Portfolio {
        try await write(.portfolioSet(change, machine: machine), requestID: UUID().uuidString).decode()
    }

    func continueRun(_ work: WorkId, on machine: String) async throws {
        _ = try await write(.runContinue(work: work, machine: machine), requestID: UUID().uuidString)
    }

    func harnessCatalog() async throws -> HarnessCatalog {
        // A cold model probe can occupy the server for seconds. Reopening
        // Repositories should join that read and leave room for usage.
        if let catalogRead { return try await catalogRead.value }
        let task = Task<HarnessCatalog, any Error> {
            try await read(.harnessCatalog(task: nil, machine: nil, refresh: false))
        }
        catalogRead = task
        defer { catalogRead = nil }
        return try await task.value
    }

    func trackerStatus(at directory: String) async throws -> RepoTrackerStatus {
        try await read(.repoTracker(directory: directory))
    }

    func setSetting(_ value: String?, for key: String, in work: WorkId) async throws -> ConfigExplain {
        let destination = workSettings(work)
        let change: ConfigOperation = if let value {
            .configSet(destination: destination, key: configurationKey(key),
                       value: String(decoding: try JSONEncoder().encode(value), as: UTF8.self))
        } else {
            .configUnset(destination: destination, key: configurationKey(key))
        }
        _ = try await ServerClient.configuration(change, location: location)
        return try await setting(key, in: work)
    }

    func setting(_ key: String, in work: WorkId) async throws -> ConfigExplain {
        let route: ConfigExplain = try await read(
            .configExplain(destination: workSettings(work), key: configurationKey(key)))
        return ConfigExplain(key: key, value: route.value, layers: route.layers)
    }

    private func workSettings(_ work: WorkId) -> JSONValue {
        .object(["kind": .string("work"), "work_id": .string(work.rawValue)])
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
        let change = ServedWrite.steerSend(target: target, body: body, delivery: delivery,
                                           work: task?.rawValue, machine: machine)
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
        try await write(.steerRetract(steer: id, task: nil, machine: machine), requestID: requestID).decode()
    }

    nonisolated func observeFiles(_ workspace: WorkspaceId, on machine: String)
        -> AsyncThrowingStream<Reading<TaskFilesRevision>, any Error> {
        readings(.workspaceFilesWatch(workspace, machine: machine), retry: .persistent())
    }

    func run(_ id: RunId, on machine: String) async throws -> Run {
        try await read(.runShow(id, task: nil, machine: machine))
    }

    nonisolated func observeSession(_ id: String, on machine: String) -> AsyncThrowingStream<Session, any Error> {
        let updates: AsyncThrowingStream<Reading<Session>, any Error> = readings(.sessionShow(session: id, task: nil, machine: machine))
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
        _ = try await write(.sessionBind(id: id, task: work.rawValue, preview: false, work: nil, machine: machine),
                            requestID: UUID().uuidString)
    }

    func perform(_ action: WorkspaceAction, workspace id: WorkspaceId, on machine: String) async throws -> Workspace {
        try await requireLocal(machine, action: "Workspace actions")
        let checkout = try await workspace(id)
        switch action {
        case .sync:
            _ = try await write(.workspaceSync(workspace: id.rawValue), requestID: UUID().uuidString)
            return checkout
        case .publish:
            _ = try await runLf(["ws", "publish", "--json"], checkout.path)
            return try await workspace(id)
        case .move(let destination):
            guard let work = checkout.workId else {
                throw WorkTransportUnavailable(action: "Moving an unbound Workspace", target: machine)
            }
            _ = try await write(.workMove(work: work, machine: destination),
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

    func attachment(for session: String, on machine: String) async throws -> WorkTerminalAttachment? {
        let lf = try LocalWaveAgentLauncher.machineLf().path
        let args = try await terminalArguments(session: session, machine: machine)
        return WorkTerminalAttachment(workingDirectory: FileManager.default.homeDirectoryForCurrentUser.path,
                                       executable: lf, arguments: args)
    }

    func shellAttachment(_ id: String, in workspace: WorkspaceId, on machine: String, create: Bool) throws -> WorkTerminalAttachment {
        let args = try Self.shellArguments(id, in: workspace, on: machine, create: create)
        return try WorkTerminalAttachment(workingDirectory: FileManager.default.homeDirectoryForCurrentUser.path,
                                          executable: LocalWaveAgentLauncher.machineLf().path, arguments: args)
    }

    static func shellArguments(_ id: String, in workspace: WorkspaceId, on machine: String, create: Bool) throws -> [String] {
        var args = ["server", "shell", "--workspace", workspace.rawValue, "--machine", machine, "--id", id]
        if create { args += ["--bootstrap", try desktopShellBootstrap()] }
        return args
    }

    func closeShell(_ id: String, in workspace: WorkspaceId, on machine: String) async throws {
        _ = try await operation(.workspaceShellClose(workspace, machine: machine, shellID: id))
    }

    func openViewer(_ viewer: WorkTerminalViewer, session: String, on machine: String) async throws {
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
        let list: WorkspaceList = try await read(.workspaceLs())
        guard let checkout = list.workspaces.first(where: { $0.id == id && $0.endedAt == nil }) else {
            throw RegistryQueryError("Workspace \(id.rawValue) is no longer available on this Machine.")
        }
        return checkout
    }

    func localMachine() async throws -> String {
        try await ServerClient.machineID(location: location)
    }

    private func requireLocal(_ machine: String, action: String) async throws {
        guard try await localMachine() == machine else {
            throw WorkTransportUnavailable(action: action, target: machine)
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
        var retryingSteer = false
        // Wall time: a continuous Mac sleep must count against the minute.
        let deadline = Date.now.addingTimeInterval(60)
        while true {
            do {
                return try await ServerClient.change(change, requestID: requestID, location: location)
            } catch let error as ServerError where retryingSteer && error.isDefiniteRefusal {
                // A refused retry says nothing about the first send.
                break
            } catch where ServerLink.lostLink(error) {
                guard Date.now < deadline else { break }
                if case .steerSend = change { retryingSteer = true }
                try await Task.sleep(for: delay)
                delay = min(delay * 2, .seconds(4))
            }
        }
        throw ServerError(code: ServerErrorCode.outcomeUnknown.rawValue,
                          message: "The server link was lost before the change was confirmed",
                          data: .null)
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

struct WorkTransportUnavailable: LocalizedError {
    let action: String
    let target: String

    var errorDescription: String? { "\(action) is unavailable for \(target)." }
}
