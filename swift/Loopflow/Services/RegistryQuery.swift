import Foundation

public struct RegistryQueryError: StructuredError, Sendable {
    public let failure: FailureText
    public let loss: LinkLoss?

    public init(_ sentence: String, machine: String? = nil) {
        self.init(failure: .sentence(sentence, machine: machine))
    }

    public init(machine: String) { self.init(failure: .machine(machine)) }

    public init(failure: FailureText) {
        self.failure = failure
        loss = nil
    }

    public init(lost loss: LinkLoss, machine: String? = nil) {
        failure = .sentence(loss.sentence, machine: machine)
        self.loss = loss
    }

    public var message: String { failure.line }
}

/// Runs an `lf` command in the given directory and returns captured stdout.
public typealias RegistryRunner = @Sendable (_ lfArgs: [String], _ cwd: String?) async throws -> String

/// Server reads sent by Desktop or iOS, encoded as Rust's `Read`.
public enum ServedRead: Equatable, Sendable, Encodable {
    case harnessCatalog(task: WorkId?, machine: String?, refresh: Bool)
    case sessionTranscript(id: String, task: WorkId?, before: String?, machine: String? = nil)
    case sessionTranscriptChunk(id: String, task: WorkId?, more: String, machine: String? = nil)
    case sessionTurnDiffs(session: String, task: WorkId?, machine: String? = nil)
    case sessionTurnChanges(session: String, task: WorkId?, machine: String?, before: String, after: String)
    case sessionTurnPatch(session: String, task: WorkId?, machine: String?, before: String, after: String, path: String?)
    case sessionTurnFile(session: String, task: WorkId?, machine: String?, before: String, after: String,
                         side: ReviewSelection.Side, path: String, maxBytes: UInt64?)
    case workReviewPage(work: WorkId, path: String, machine: String?)
    case workReviewPr(work: WorkId, machine: String?)
    case workReview(work: WorkId, limit: Int?, after: WorkId?, machine: String?)
    case workCompletion(works: [WorkId], ending: WorkEnding)
    case workProof(work: WorkId, machine: String?)
    case sessionContinuity(session: String, task: WorkId?, machine: String? = nil)
    case sessionLiveTail(session: String, task: WorkId?, machine: String? = nil)
    case sessionShow(session: String, task: WorkId?, machine: String? = nil)
    case steerGet(steer: String, task: WorkId?, machine: String? = nil)
    case creationGet(requestID: String, task: WorkId?, machine: String? = nil)
    case checkpointGet(runStepId: RunStepId, generation: UInt64, work: WorkId?, machine: String?)
    case workShow(work: WorkId)
    case workspaceChanges(WorkspaceId, machine: String?, base: String, head: String?)
    case workspaceDiff(WorkspaceId, machine: String?, path: String?, base: String, head: String?, draft: String?)
    case workspaceFileRead(WorkspaceId, machine: String?, path: String, at: String?, maxBytes: UInt64?)
    case workspaceFilesFind(WorkspaceId, machine: String?, query: String?, limit: UInt?)
    case workspaceFilesLs(WorkspaceId, machine: String?, path: String, cursor: String?, showIgnored: Bool)
    case workspaceFilesWatch(WorkspaceId, machine: String?)
    case workLs(root: WorkId? = nil, depth: UInt32? = nil, includeEnded: Bool = false)
    case machinesState(status: [WorkExecutionStatus]? = nil)
    case workspaceLs(work: WorkId? = nil, machine: String? = nil)
    case runLs(work: WorkId?, machine: String?, after: RunId?, limit: UInt32)
    case runShow(RunId, work: WorkId?, machine: String? = nil)
    /// One page of a Work's unfinished Sessions, on the Machine that runs it.
    case sessionLs(work: WorkId?, headless: Bool, machine: String?, limit: Int)
    case usageRepositories(asOf: UnixSeconds)
    case repositoriesGet
    case usageReport(work: WorkId?, from: String, before: String)
    case configRoutes(destination: JSONValue)
    case configExplain(destination: JSONValue, key: String)
    case configScope(directory: String?, workId: WorkId?, target: ConfigurationTarget)
    case configShow(directory: String, skill: String?, flow: String?, step: String?)
    case flowLs(directory: String)
    case machineLs
    case repoTracker(directory: String)
    case memoryLs(repository: WorkId, workId: WorkId, local: Bool, retired: Bool)
    case workLinkResolve(directory: String, url: String)
    case repoPath(id: WorkId)
    case machineDoctor
    case machineFileAccess
    /// The discoverable commands, Skills, Flows and Waves under `path`.
    case skillLs(directory: String, path: [String])

    /// The last 30 UTC days, today included.
    public static func recentUsage(work: WorkId?) -> ServedRead {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = .gmt
        let today = calendar.startOfDay(for: .now)
        let format = Date.ISO8601FormatStyle(timeZone: .gmt).year().month().day().dateSeparator(.dash)
        return .usageReport(work: work, from: today.addingTimeInterval(-29 * 86_400).formatted(format),
                            before: today.addingTimeInterval(86_400).formatted(format))
    }

    private var tagged: TaggedFields {
        switch self {
        case .harnessCatalog(let task, let machine, let refresh):
            TaggedFields("harness.catalog", ["work_id": task, "machine": machine, "refresh": refresh])
        case .sessionTranscript(let id, let task, let before, let machine):
            TaggedFields("session.transcript", ["session_id": id, "work_id": task, "machine": machine, "before": before])
        case .sessionTranscriptChunk(let id, let task, let more, let machine):
            TaggedFields("session.transcript.chunk", ["session_id": id, "work_id": task, "machine": machine, "more": more])
        case .sessionTurnDiffs(let session, let task, let machine):
            TaggedFields("session.turn_diffs", ["session_id": session, "work_id": task, "machine": machine])
        case .sessionTurnChanges(let session, let task, let machine, let before, let after):
            TaggedFields("session.turn_changes", ["session_id": session, "work_id": task, "machine": machine,
                                                  "before_oid": before, "after_oid": after])
        case .sessionTurnPatch(let session, let task, let machine, let before, let after, let path):
            TaggedFields("session.turn_patch", ["session_id": session, "work_id": task, "machine": machine,
                                                "before_oid": before, "after_oid": after, "path": path])
        case .sessionTurnFile(let session, let task, let machine, let before, let after, let side, let path, let maxBytes):
            TaggedFields("session.turn_file", ["session_id": session, "work_id": task, "machine": machine,
                                               "before_oid": before, "after_oid": after, "side": side.rawValue,
                                               "path": path, "max_bytes": maxBytes])
        case .workReviewPage(let work, let path, let machine):
            TaggedFields("work.review.page", ["work_id": work, "path": path, "machine": machine])
        case .workReviewPr(let work, let machine):
            TaggedFields("work.review.pr", ["work_id": work, "machine": machine])
        case .workReview(let work, let limit, let after, let machine):
            TaggedFields("work.review", ["work_id": work, "landed_limit": limit, "landed_after": after, "machine": machine])
        case .workCompletion(let works, let ending):
            TaggedFields("work.completion", ["work_ids": works, "ending": ending])
        case .workProof(let work, let machine): TaggedFields("work.proof", ["work_id": work, "machine": machine])
        case .sessionContinuity(let session, let task, let machine):
            TaggedFields("session.continuity", ["session_id": session, "work_id": task, "machine": machine])
        case .sessionLiveTail(let session, let task, let machine):
            TaggedFields("session.live_tail", ["session_id": session, "work_id": task, "machine": machine])
        case .sessionShow(let session, let task, let machine):
            TaggedFields("session.show", ["session_id": session, "work_id": task, "machine": machine])
        case .steerGet(let steer, let task, let machine):
            TaggedFields("steer.get", ["steer_id": steer, "work_id": task, "machine": machine])
        case .creationGet(let requestID, let task, let machine): TaggedFields("creation.get", ["creation_id": requestID, "work_id": task, "machine": machine])
        case .checkpointGet(let step, let generation, let work, let machine):
            TaggedFields("checkpoint.get", ["run_step_id": step, "generation": generation, "work_id": work, "machine": machine])
        case .workspaceChanges(let workspace, let machine, let base, let head):
            TaggedFields("workspace.changes", ["workspace_id": workspace.rawValue, "machine": machine,
                                               "base": base, "head": head])
        case .workspaceDiff(let workspace, let machine, let path, let base, let head, let draft):
            TaggedFields("workspace.diff", ["workspace_id": workspace.rawValue, "machine": machine,
                                            "path": path, "base": base, "head": head, "draft": draft])
        case .workspaceFileRead(let workspace, let machine, let path, let at, let maxBytes):
            TaggedFields("workspace.file.read", ["workspace_id": workspace.rawValue, "machine": machine,
                                                 "path": path, "at": at, "max_bytes": maxBytes])
        case .workspaceFilesFind(let workspace, let machine, let query, let limit):
            TaggedFields("workspace.files.find", ["workspace_id": workspace.rawValue, "machine": machine,
                                                  "query": query, "limit": limit])
        case .workShow(let work):
            TaggedFields("work.show", ["work_id": work])
        case .workLs(let root, let depth, let includeEnded):
            TaggedFields("work.ls", ["root": root, "depth": depth, "include_ended": includeEnded])
        case .machinesState(let status): TaggedFields("machines.state", ["status": status])
        case .workspaceLs(let work, let machine):
            TaggedFields("workspace.ls", ["work_id": work, "machine": machine])
        case .workspaceFilesLs(let workspace, let machine, let path, let cursor, let showIgnored):
            TaggedFields("workspace.files.ls", ["workspace_id": workspace.rawValue, "machine": machine,
                                                "path": path, "cursor": cursor, "show_ignored": showIgnored])
        case .workspaceFilesWatch(let workspace, let machine):
            TaggedFields("workspace.files.watch", ["workspace_id": workspace.rawValue, "machine": machine])
        case .runLs(let work, let machine, let after, let limit):
            TaggedFields("run.ls", ["work_id": work, "machine": machine, "current": false, "after": after, "limit": limit])
        case .runShow(let id, let work, let machine): TaggedFields("run.show", ["run_id": id, "work_id": work, "machine": machine])
        case .sessionLs(let work, let headless, let machine, let limit):
            TaggedFields("session.ls", ["work_id": work, "machine": machine, "headless": headless, "finished": false,
                                        "since": String?.none, "after": String?.none, "limit": limit])
        case .usageRepositories(let asOf): TaggedFields("usage.repositories", ["as_of": asOf])
        case .repositoriesGet: TaggedFields("repositories.get")
        case .usageReport(let work, let from, let before):
            TaggedFields("usage.report", ["work_id": work, "from": from, "before": before])
        case .configRoutes(let destination):
            TaggedFields("config.routes", ["destination": destination])
        case .configExplain(let destination, let key):
            TaggedFields("config.explain", ["destination": destination, "key": key])
        case .configScope(let directory, let workId, let target):
            TaggedFields("config.scope", ["directory": directory, "work_id": workId, "target": target])
        case .configShow(let directory, let skill, let flow, let step):
            TaggedFields("config.show", ["directory": directory, "skill": skill, "flow": flow, "step": step])
        case .flowLs(let directory): TaggedFields("flow.ls", ["directory": directory])
        case .machineLs: TaggedFields("machine.ls")
        case .repoTracker(let directory): TaggedFields("repo.tracker", ["directory": directory])
        case .memoryLs(let repository, let workId, let local, let retired):
            TaggedFields("memory.ls", ["repository": repository, "work_id": workId, "local": local, "retired": retired])
        case .workLinkResolve(let directory, let url):
            TaggedFields("work.link.resolve", ["directory": directory, "url": url])
        case .repoPath(let id): TaggedFields("repo.path", ["id": id])
        case .machineDoctor: TaggedFields("machine.doctor")
        case .machineFileAccess: TaggedFields("machine.file_access")
        case .skillLs(let directory, let path): TaggedFields("skill.ls", ["directory": directory, "path": path])
        }
    }

    public func encode(to encoder: any Encoder) throws {
        try tagged.encode(to: encoder, tag: "kind")
    }
}

/// What happens to open children when their parent ends, as Rust's `ChildPolicy`.
public enum TaskChildPolicy: String, Encodable, Equatable, Sendable {
    /// Direct open children move up to the nearest open ancestor, or to the top level.
    case rehome
    /// Merged descendants are done; the rest are abandoned.
    case abandon
}

public struct TaskChildChoice: Encodable, Equatable, Sendable {
    public let policy: TaskChildPolicy
    /// Desktop and Mobile always echo the descendants from the preview.
    public let seen: [WorkId]

    public init(policy: TaskChildPolicy, seen: [WorkId]) {
        self.policy = policy
        self.seen = seen
    }
}

/// Server writes sent by Desktop or iOS, encoded as Rust's `Write`.
public enum ServedWrite: Equatable, Sendable, Encodable {
    case memoryAdd(repository: WorkId, workId: WorkId, body: String)
    case memoryEdit(repository: WorkId, id: String, body: String)
    /// `nil` moves the note one step up.
    case memoryPromote(repository: WorkId, id: String, target: WorkId?)
    case memoryRetire(repository: WorkId, id: String)
    /// File Work under `parent`, a repository's Work for top-level; `run` also starts it.
    case workCreate(creationID: String, parent: WorkId, title: String?, request: String?, flow: String?, session: String?, run: Bool, follows: WorkFollows?)
    case workComplete(work: WorkId, children: TaskChildChoice?)
    case workReopen(work: WorkId)
    case workAbandon(work: WorkId, children: TaskChildChoice?)
    case workClaim(work: WorkId)
    case workUnassign(work: WorkId)
    case workMove(work: WorkId, machine: String)
    /// Hold the Work behind its current Run.
    case runPause(work: WorkId, run: RunId, stop: Bool = false, machine: String?)
    /// Continue the Work's primary Run, or start one; nil keeps what runs next.
    case runContinue(work: WorkId, flow: String? = nil, from: String? = nil, agent: String? = nil, machine: String? = nil)
    case repositoriesSet(RepositoryChange, machine: String?)
    case runAdmit(RunAdmitRequest)
    case workAttend(work: WorkId, attended: Bool, machine: String?)
    case workAuto(work: WorkId, auto: Bool, reason: String?, machine: String?)
    case runAnswer(work: WorkId?, reply: CheckpointReplyRequest, machine: String? = nil)
    case steerRetract(steer: String, task: WorkId?, machine: String? = nil)
    case workspaceSync(workspace: String)
    case sessionRename(id: String, name: String, work: WorkId?, machine: String?)
    /// `work` is a Session target's Work, so the server finds where it runs.
    case steerSend(target: SteerTarget, body: String, delivery: SteerDeliveryMode, work: WorkId?, machine: String? = nil)
    /// One Program Status reading from the terminal showing a Session. `stream`
    /// names the observer and `sequence` counts its readings from 1.
    case sessionStatus(id: String, terminal: String, agentProcess: String?, stream: String,
                       sequence: Int, records: ProgramStatusRecords)
    /// With `preview`, the Task a bind would assign, assigning nothing.
    case sessionBind(id: String, target: WorkId, preview: Bool, work: WorkId?, machine: String?)
    /// Fork the turn ending at capture `afterOID` into a child Work whose checkout holds that turn's tree.
    case sessionTurnFork(session: String, afterOID: String, task: WorkId?, machine: String?)
    case flowCustomize(directory: String, name: String)
    /// Started detached and headless; the result is the Process carrying the run.
    case skillRun(directory: String, name: String, message: String?, agent: String?)

    /// The routing pin, matching the server's address_of. Work Move names a destination instead.
    var machine: String? {
        switch self {
        case .workAttend(_, _, let machine), .workAuto(_, _, _, let machine),
             .runPause(_, _, _, let machine), .runContinue(_, _, _, _, let machine),
             .runAnswer(_, _, let machine), .steerRetract(_, _, let machine),
             .steerSend(_, _, _, _, let machine), .repositoriesSet(_, let machine),
             .sessionRename(_, _, _, let machine), .sessionBind(_, _, _, _, let machine),
             .sessionTurnFork(_, _, _, let machine): machine
        default: nil
        }
    }

    /// The envelope's `idempotency_key` for a change submitted under `requestID`.
    /// Creations, checkpoint answers and revision-checked saves carry their own
    /// identity or precondition, and the server refuses a key on them.
    func idempotencyKey(_ requestID: String) -> String? {
        switch self {
        case .workCreate, .runAnswer, .runAdmit: nil
        default: requestID
        }
    }

    private var tagged: TaggedFields {
        switch self {
        case .workAuto(let work, let auto, let reason, let machine):
            TaggedFields("work.auto", ["work_id": work, "auto": auto, "reason": reason, "machine": machine])
        case .workAttend(let work, let attended, let machine):
            TaggedFields("work.attend", ["work_id": work, "attended": attended, "machine": machine])
        case .runAnswer(let work, let reply, let machine):
            TaggedFields("run.answer", ["work_id": work, "machine": machine, "run_step_id": reply.runStepId,
                "generation": reply.generation, "value": reply.value, "reason": reply.reason, "session_id": String?.none])
        case .steerSend(let target, let body, let delivery, let work, let machine):
            TaggedFields("steer.send", ["sender_session_id": String?.none,
                                        "target": target, "body": body, "delivery": delivery.rawValue,
                                        "work_id": work, "machine": machine])
        case .steerRetract(let steer, let task, let machine):
            TaggedFields("steer.retract", ["steer_id": steer, "work_id": task, "machine": machine])
        case .workspaceSync(let workspace):
            TaggedFields("workspace.sync", ["workspace_id": workspace, "machine": String?.none, "onto": String?.none,
                "preview": false, "manual": false, "continue": false, "abort": false, "adopt": false])
        case .memoryAdd(let repository, let workId, let body):
            TaggedFields("memory.add", ["repository": repository, "work_id": workId, "body": body])
        case .memoryEdit(let repository, let id, let body):
            TaggedFields("memory.edit", ["repository": repository, "id": id, "body": body])
        case .memoryPromote(let repository, let id, let target):
            TaggedFields("memory.promote", ["repository": repository, "id": id, "target": target])
        case .memoryRetire(let repository, let id):
            TaggedFields("memory.retire", ["repository": repository, "id": id])
        case .workCreate(let creationID, let parent, let title, let request, let flow, let session, let run, let follows):
            TaggedFields("work.create", ["creation_id": creationID, "parent_id": parent, "title": title,
                "request": request, "flow": flow, "session_id": session, "run": run, "follows": follows])
        case .workComplete(let work, let children):
            TaggedFields("work.complete", ["work_id": work, "children": children])
        case .workReopen(let work):
            TaggedFields("work.reopen", ["work_id": work])
        case .workAbandon(let work, let children):
            TaggedFields("work.abandon", ["work_id": work, "children": children])
        case .workClaim(let work):
            TaggedFields("work.claim", ["work_id": work])
        case .workUnassign(let work):
            TaggedFields("work.unassign", ["work_id": work])
        case .runPause(let work, let run, let stop, let machine):
            TaggedFields("run.pause", ["work_id": work, "run_id": run.rawValue, "stop": stop, "machine": machine])
        case .runContinue(let work, let flow, let from, let agent, let machine):
            TaggedFields("run.continue", ["work_id": work, "flow": flow, "from": from, "agent": agent, "machine": machine])
        case .workMove(let work, let machine):
            TaggedFields("work.move", ["work_id": work, "machine": machine])
        case .repositoriesSet(let change, let machine): TaggedFields("repositories.set", ["change": change, "machine": machine])
        case .runAdmit(let request):
            TaggedFields("run.admit", ["creation_id": request.creationId,
                "work_id": request.workId, "machine": request.machine, "flow": request.flow, "from": request.from, "agent": request.agent,
                "approve": request.approve])
        case .sessionRename(let id, let name, let work, let machine):
            TaggedFields("session.rename", ["session_id": id, "work_id": work, "machine": machine, "name": name])
        case .sessionStatus(let id, let terminal, let agentProcess, let stream, let sequence, let records):
            TaggedFields("session.status", ["session_id": id, "terminal": terminal,
                                            "agent_process": agentProcess, "stream": stream, "sequence": sequence,
                                            "records": records])
        case .sessionBind(let id, let target, let preview, let work, let machine):
            TaggedFields("session.bind", ["session_id": id, "work_id": work, "machine": machine, "task": target, "preview": preview])
        case .sessionTurnFork(let session, let afterOID, let task, let machine):
            TaggedFields("session.turn_fork", ["session_id": session, "work_id": task, "machine": machine, "after_oid": afterOID])
        case .flowCustomize(let directory, let name):
            TaggedFields("flow.customize", ["directory": directory, "name": name])
        case .skillRun(let directory, let name, let message, let agent):
            TaggedFields("skill.run", ["directory": directory, "name": name, "message": message, "agent": agent])
        }
    }

    public func encode(to encoder: any Encoder) throws {
        try tagged.encode(to: encoder, tag: "kind")
    }
}

/// One variant of a Rust enum serde tags internally: its name beside its
/// fields, `null` for an absent one.
struct TaggedFields {
    let name: String
    let fields: KeyValuePairs<String, (any Encodable)?>

    init(_ name: String, _ fields: KeyValuePairs<String, (any Encodable)?> = [:]) {
        self.name = name
        self.fields = fields
    }

    func encode(to encoder: any Encoder, tag: String) throws {
        var container = encoder.container(keyedBy: Key.self)
        try container.encode(name, forKey: Key(tag))
        for (key, value) in fields {
            if let value {
                try container.encode(value, forKey: Key(key))
            } else {
                try container.encodeNil(forKey: Key(key))
            }
        }
    }

    private struct Key: CodingKey {
        let stringValue: String
        var intValue: Int? { nil }
        init(_ string: String) { stringValue = string }
        init?(stringValue: String) { self.stringValue = stringValue }
        init?(intValue: Int) { nil }
    }
}

private extension DecodingError {
    /// Where decoding stopped, for the log and the Notice: "(missing owned_by_you at body.tasks.0)".
    var place: String {
        // An array position names itself "Index 0"; the path says 0.
        func path(_ context: Context) -> String {
            if context.codingPath.isEmpty { return "root" }
            return context.codingPath.map { $0.intValue.map(String.init) ?? $0.stringValue }.joined(separator: ".")
        }
        return switch self {
        case .keyNotFound(let key, let context): "(missing \(key.stringValue) at \(path(context)))"
        case .valueNotFound(_, let context), .typeMismatch(_, let context), .dataCorrupted(let context):
            "(unexpected value at \(path(context)))"
        @unknown default: "(unreadable)"
        }
    }
}

/// The output of one read and, for a server response, the build that supplied it.
public struct ReadOutput: Sendable {
    private let json: RawJSON
    private let unreadable: String?
    public var bytes: Data { json.bytes }
    public var text: String { String(decoding: bytes, as: UTF8.self) }

    public init(_ text: String) {
        self.init(Data(text.utf8))
    }

    public init(_ bytes: Data) {
        self.init(RawJSON(bytes))
    }

    init(_ json: RawJSON, unreadable: String? = nil) {
        self.json = json
        self.unreadable = unreadable
    }

    public func decode<T: Decodable>(_ type: T.Type) throws -> T {
        do {
            return try json.decode(type)
        } catch {
            if let unreadable, let error = error as? DecodingError {
                throw RegistryQueryError("\(unreadable) \(error.place)")
            }
            throw RegistryQueryError("lf query JSON did not decode", machine: String(describing: error))
        }
    }
}

public struct RegistryQuery: Sendable {
    private let run: RegistryRunner
    private let serve: @Sendable (ServedRead) async throws -> ReadOutput
    /// Reusing a request ID returns the first answer, including its revisions.
    public let change: @Sendable (_ write: ServedWrite, _ requestID: String) async throws -> ServerAnswer
    private let operate: @Sendable (ServerOperation) async throws -> RawJSON
    private let observeRead: (@Sendable (ServedRead) -> ServerWatch<ServerSubscriptionUpdate>)?

    public init(
        serve: @escaping @Sendable (ServedRead) async throws -> ReadOutput = { _ in
            throw RegistryQueryError("This read requires a Machine server")
        },
        change: @escaping @Sendable (ServedWrite, String) async throws -> ServerAnswer = { _, _ in
            throw RegistryQueryError("This write requires a Machine server")
        },
        operate: @escaping @Sendable (ServerOperation) async throws -> RawJSON = { _ in
            throw RegistryQueryError("This operation requires a Machine server")
        },
        subscribeRead: (@Sendable (ServedRead) -> ServerWatch<ServerSubscriptionUpdate>)? = nil,
        run: @escaping RegistryRunner = { args, _ in
            throw RegistryQueryError("This command runs only on the Machine", machine: "lf \(args.joined(separator: " "))")
        }
    ) {
        self.serve = serve
        self.change = change
        self.run = run
        self.operate = operate
        self.observeRead = subscribeRead
    }

    /// Resolve a public Work address through Rust's repository and Work owners.
    /// Reads only: no checkout, Session or window is prepared.
    public func workLink(_ url: URL) async throws -> WorkLink {
        let links = try await serve(.workLinkResolve(directory: "/", url: url.absoluteString)).decode([WorkLink].self)
        guard let link = links.first, links.count == 1 else {
            throw RegistryQueryError("The Work link did not resolve to one destination.")
        }
        return link
    }

    public func machineStates() async throws -> [MachineReading<MachineState>] {
        try await serve(.machinesState()).decode(FleetState.self).machines
    }

    /// Planning and local spend, without the Machine's Workspace or Run.
    public func workDetail(_ work: WorkId) async throws -> WorkDetail {
        try await serve(.workShow(work: work)).decode(WorkDetail.self)
    }

    /// The Work `selector` names in the checkout at `directory`. A name is not an
    /// ID, so `lf` resolves it there.
    public func workDetail(selector: String, directory: String) async throws -> WorkDetail {
        try Self.decode(WorkDetail.self, from: await run(["work", "show", selector, "--json"], directory))
    }

    /// One Run and every step it took, from the Machine that carries it.
    public func runLs(work: WorkId, machine: String?, after: RunId? = nil) async throws -> RunList {
        try await serve(.runLs(work: work, machine: machine, after: after, limit: 20)).decode(RunList.self)
    }

    public func runShow(_ id: RunId, work: WorkId, machine: String?) async throws -> Run {
        try await serve(.runShow(id, work: work, machine: machine)).decode(Run.self)
    }

    private func write<T: Decodable>(_ command: ServedWrite, as type: T.Type = T.self) async throws -> T {
        try await ReadOutput(operate(.command(command))).decode(type)
    }

    /// After a lost reply, resubmit the exact request to the same Machine.
    /// The body identifies the admission. Its answer describes the Run now.
    public func admitRun(_ request: RunAdmitRequest) async throws -> RunAdmitResult {
        try await write(.runAdmit(request))
    }

    public func harnessCatalog(task: WorkId? = nil, machine: String? = nil, refresh: Bool = false) async throws -> HarnessCatalog {
        try await serve(.harnessCatalog(task: task, machine: machine, refresh: refresh)).decode(HarnessCatalog.self)
    }

    public func switchSession(id: String, task: WorkId?, machine: String?, agent: String,
                              confirmRestart: Bool) async throws -> SessionSwitchResult {
        try await operate(.sessionRestart(
            session: id, work: task, machine: machine, agent: agent, confirmRestart: confirmRestart,
            creationID: UUID().uuidString))
            .decode(SessionSwitchResult.self)
    }

    public func saveSessionImage(id: String, task: WorkId?, machine: String?, name: String,
                                 contentBase64: String) async throws -> SessionImageSaved {
        try await operate(.sessionImageSave(
            session: id, task: task, machine: machine, name: name, contentBase64: contentBase64))
            .decode(SessionImageSaved.self)
    }

    /// The live tail, or the earlier page named by an opaque window cursor.
    public func sessionTranscript(id: String, task: WorkId?, before: String? = nil, machine: String? = nil) async throws -> SessionTranscriptPage {
        try await serve(.sessionTranscript(id: id, task: task, before: before, machine: machine)).decode(SessionTranscriptPage.self)
    }

    /// Continue a preview using its opaque more token.
    public func sessionTranscriptChunk(id: String, task: WorkId?, more: String, machine: String? = nil) async throws -> TranscriptItemChunk {
        try await serve(.sessionTranscriptChunk(id: id, task: task, more: more, machine: machine)).decode(TranscriptItemChunk.self)
    }

    public func sessionTurnDiffs(session: String, task: WorkId?, machine: String? = nil) async throws -> [SessionTurnDiff] {
        try await serve(.sessionTurnDiffs(session: session, task: task, machine: machine)).decode([SessionTurnDiff].self)
    }

    public func sessionTurnChanges(session: String, task: WorkId?, machine: String?,
                                   before: String, after: String) async throws -> [SessionTurnFile] {
        try await serve(.sessionTurnChanges(session: session, task: task, machine: machine, before: before, after: after))
            .decode([SessionTurnFile].self)
    }

    public func sessionTurnPatch(session: String, task: WorkId?, machine: String?,
                                 before: String, after: String, path: String?) async throws -> SessionTurnPatch {
        try await serve(.sessionTurnPatch(session: session, task: task, machine: machine,
                                          before: before, after: after, path: path))
            .decode(SessionTurnPatch.self)
    }

    public func sessionTurnFile(session: String, task: WorkId?, machine: String?, before: String, after: String,
                                side: ReviewSelection.Side, path: String, maxBytes: UInt64?) async throws -> WorkspaceFileSnapshot {
        try await serve(.sessionTurnFile(session: session, task: task, machine: machine, before: before, after: after,
                                         side: side, path: path, maxBytes: maxBytes))
            .decode(WorkspaceFileSnapshot.self)
    }

    public func workCompletion(_ works: [WorkId], ending: WorkEnding) async throws -> CompletionPreview {
        try await serve(.workCompletion(works: works, ending: ending)).decode(CompletionPreview.self)
    }

    public func workReview(_ work: WorkId, after: WorkId?, on machine: String) async throws -> WorkReview {
        try await serve(.workReview(work: work, limit: nil, after: after, machine: machine)).decode(WorkReview.self)
    }

    public func workReviewPr(_ work: WorkId, on machine: String?) async throws -> LandedPr {
        try await serve(.workReviewPr(work: work, machine: machine)).decode(LandedPr.self)
    }

    public func workReviewPage(_ work: WorkId, path: String, on machine: String) async throws -> RetainedReviewPage {
        try await serve(.workReviewPage(work: work, path: path, machine: machine)).decode(RetainedReviewPage.self)
    }

    public func fileFollowUp(_ submission: FollowUpSubmission) async throws -> TaskCreateReceipt {
        try await change(submission.write, submission.id).result.decode(TaskCreateReceipt.self)
    }

    public func workProof(work: WorkId, machine: String? = nil) async throws -> WorkProof {
        try await serve(.workProof(work: work, machine: machine)).decode(WorkProof.self)
    }

    public func subscribeSessionTranscript(
        id: String, task: WorkId?, machine: String? = nil
    ) throws -> ServerWatch<SubscriptionFrame<SessionTranscriptPage>> {
        try watch(.sessionTranscript(id: id, task: task, before: nil, machine: machine))
    }

    public func subscribeSessionContinuity(
        session: String, task: WorkId?, machine: String? = nil
    ) throws -> ServerWatch<SubscriptionFrame<SessionContinuity>> {
        try watch(.sessionContinuity(session: session, task: task, machine: machine))
    }

    public func subscribeSessionLiveTail(
        session: String, task: WorkId?, machine: String? = nil
    ) throws -> ServerWatch<SubscriptionFrame<SessionLiveTail>> {
        try watch(.sessionLiveTail(session: session, task: task, machine: machine))
    }

    public func setSessionDraft(session: String, task: WorkId?, seat: ContinuitySeat, text: String, draftID: String?,
                                machine: String? = nil) async throws -> SessionContinuity {
        try await operate(.sessionDraftSet(session: session, task: task, seat: seat, text: text, draftID: draftID, machine: machine)).decode()
    }

    public func claimSessionDraft(session: String, task: WorkId?, seat: ContinuitySeat,
                                  machine: String? = nil) async throws -> SessionDraftClaim {
        try await operate(.sessionDraftClaim(session: session, task: task, seat: seat, machine: machine)).decode()
    }

    public func handoffSessionReading(session: String, task: WorkId?, seat: ContinuitySeat,
                                      lastReadKey: TranscriptItemKey, machine: String? = nil, draft: String?, draftID: String?,
                                      expectedDraftRevision: String?) async throws -> SessionContinuity {
        try await operate(.sessionReadingHandoff(session: session, task: task, seat: seat, lastReadKey: lastReadKey,
                                                 machine: machine, draft: draft, draftID: draftID,
                                                 expectedDraftRevision: expectedDraftRevision)).decode()
    }

    public func watchMemory(repository: WorkId, workId: WorkId) throws -> ServerWatch<SubscriptionFrame<WorkMemoryReading>> {
        try watch(.memoryLs(repository: repository, workId: workId, local: false, retired: false))
    }

    private func watch<Value: Decodable & Sendable>(_ read: ServedRead) throws -> ServerWatch<SubscriptionFrame<Value>> {
        guard let observeRead else { throw RegistryQueryError("Live observation is unavailable on this transport") }
        return observeRead(read).frames(Value.self)
    }

    /// Every selectable Graph with the topology it would capture, via the shared loader.
    public func graphCatalog(cwd: String?) async throws -> [GraphCatalogEntry] {
        // Without a repository the catalog resolves from `/`, where the app runs.
        try await serve(.flowLs(directory: cwd ?? "/")).decode([GraphCatalogEntry].self)
    }

    public func customizeGraph(_ name: String, cwd: String?) async throws -> String {
        // Without a repository it customizes from `/`, where the app runs.
        struct Customized: Decodable { let path: String }
        return try await write(.flowCustomize(directory: cwd ?? "/", name: name), as: Customized.self).path
    }

    public func steerSession(session: String, task: WorkId?, message: String,
                             delivery: SteerDeliveryMode, requestID: String, machine: String? = nil) async throws -> SteerReceipt {
        try await change(.steerSend(target: .session(sessionId: session), body: message, delivery: delivery,
                                    work: task, machine: machine), requestID)
            .result.decode()
    }

    public func subscribeSteer(
        steerID: String, task: WorkId?, machine: String? = nil
    ) throws -> ServerWatch<SubscriptionFrame<Steer>> {
        try watch(.steerGet(steer: steerID, task: task, machine: machine))
    }

    /// Your registered Machines. This Machine appears only when a default names it.
    public func machines() async throws -> [Machine] {
        try await serve(.machineLs).decode([Machine].self)
    }

    /// One Work's Workspaces on the Machine that runs it.
    public func workspaces(of work: WorkId, machine: String?) async throws -> [Workspace] {
        try await serve(.workspaceLs(work: work, machine: machine)).decode(WorkspaceList.self).workspaces
    }

    public func watchFiles(_ address: WorkspaceAddress) throws -> ServerWatch<SubscriptionFrame<WorkspaceFilesRevision>> {
        try watch(.workspaceFilesWatch(address.workspace, machine: address.machine))
    }

    /// One page of a Workspace directory's immediate entries, directories first;
    /// `cursor` is the previous page's `nextCursor`. The empty path is the root.
    public func workspaceFiles(_ address: WorkspaceAddress, directory: String, cursor: String? = nil) async throws -> WorkspaceDirectory {
        try await serve(.workspaceFilesLs(address.workspace, machine: address.machine,
                                          path: directory.isEmpty ? "." : directory, cursor: cursor, showIgnored: false))
            .decode(WorkspaceDirectory.self)
    }

    public func workspaceChanges(_ address: WorkspaceAddress, base: String = "parent") async throws -> WorkspaceChangesSnapshot {
        try await serve(.workspaceChanges(address.workspace, machine: address.machine, base: base, head: nil))
            .decode(WorkspaceChangesSnapshot.self)
    }

    public func workspaceDiff(_ address: WorkspaceAddress, path: String? = nil, base: String = "parent",
                              draft: String? = nil) async throws -> WorkspaceDiffSnapshot {
        try await serve(.workspaceDiff(address.workspace, machine: address.machine, path: path,
                                       base: base, head: nil, draft: draft))
            .decode(WorkspaceDiffSnapshot.self)
    }

    /// One file of a Workspace, read on the Machine that holds it.
    public func workspaceFile(_ address: WorkspaceAddress, path: String, at: String? = nil,
                              maxBytes: UInt64? = nil) async throws -> WorkspaceFileSnapshot {
        try await serve(.workspaceFileRead(address.workspace, machine: address.machine, path: path, at: at, maxBytes: maxBytes))
            .decode(WorkspaceFileSnapshot.self)
    }

    /// Matching paths across a Workspace.
    public func workspaceFind(_ address: WorkspaceAddress, query: String? = nil,
                              limit: UInt? = nil) async throws -> WorkspaceFileInventory {
        try await serve(.workspaceFilesFind(address.workspace, machine: address.machine, query: query, limit: limit))
            .decode(WorkspaceFileInventory.self)
    }

    public func forkTurn(session: String, task: WorkId?, machine: String?, afterOID: String) async throws -> TurnFork {
        try await write(.sessionTurnFork(session: session, afterOID: afterOID, task: task, machine: machine))
    }

    /// The checkout this Machine holds for a repository.
    public func repositoryPath(_ id: WorkId) async throws -> String {
        try await serve(.repoPath(id: id)).decode(String.self)
    }

    public func works(root: WorkId? = nil, depth: UInt32? = nil) async throws -> [Work] {
        try await serve(.workLs(root: root, depth: depth, includeEnded: true)).decode(WorkList.self).works
    }

    /// Decode retained wire text through the decoder live reads use.
    public static func decode<T: Decodable>(_ type: T.Type, from stdout: String) throws -> T {
        try ReadOutput(stdout).decode(type)
    }
}

// MARK: - Wire snapshots (mirror the Rust `--json` types)

/// `lf task create REQUEST --run --json`: the created Task, the graph it took
/// up and its admitted conversation, nil after a headless run. An admitted conversation
/// keeps its ID even when the first launch fails.
public struct TaskCreateReceipt: Codable, Sendable, Hashable {
    public struct CreatedTask: Codable, Sendable, Hashable {
        public let id: WorkId
        public let identifier: String
        public let title: String
        public let shortName: String?
        public let parentId: WorkId?

        enum CodingKeys: String, CodingKey {
            case id, identifier, title
            case shortName = "short_name"
            case parentId = "parent_id"
        }
    }
    public let task: CreatedTask
    public let graph: String?
    public let sessionId: String?
    public let milestone: String

    enum CodingKeys: String, CodingKey {
        case task, graph, milestone
        case sessionId = "session_id"
    }
}

extension TaskCreateReceipt.CreatedTask {
    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        id = try values.decode(WorkId.self, forKey: .id)
        identifier = try values.decode(String.self, forKey: .identifier)
        title = try values.decode(String.self, forKey: .title)
        shortName = try values.decode(String?.self, forKey: .shortName)
        parentId = try values.decode(WorkId?.self, forKey: .parentId)
    }

    public func encode(to encoder: Encoder) throws {
        var values = encoder.container(keyedBy: CodingKeys.self)
        try values.encode(id, forKey: .id)
        try values.encode(identifier, forKey: .identifier)
        try values.encode(title, forKey: .title)
        try values.encode(shortName, forKey: .shortName)
        try values.encode(parentId, forKey: .parentId)
    }
}

extension TaskCreateReceipt {
    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        task = try values.decode(CreatedTask.self, forKey: .task)
        graph = try values.decode(String?.self, forKey: .graph)
        sessionId = try values.decode(String?.self, forKey: .sessionId)
        milestone = try values.decode(String.self, forKey: .milestone)
    }

    public func encode(to encoder: Encoder) throws {
        var values = encoder.container(keyedBy: CodingKeys.self)
        try values.encode(task, forKey: .task)
        try values.encode(graph, forKey: .graph)
        try values.encode(sessionId, forKey: .sessionId)
        try values.encode(milestone, forKey: .milestone)
    }
}

/// The creation receipt and the primary conversation's record.
public struct TaskCreated: Decodable, Sendable {
    public let receipt: TaskCreateReceipt
    public let session: SessionRecord?
    public let launchError: String?

    enum CodingKeys: String, CodingKey {
        case session
        case launchError = "launch_error"
    }

    public init(from decoder: Decoder) throws {
        receipt = try TaskCreateReceipt(from: decoder)
        let values = try decoder.container(keyedBy: CodingKeys.self)
        session = try values.decode(SessionRecord?.self, forKey: .session)
        launchError = try values.decode(String?.self, forKey: .launchError)
    }
}

/// Durable execution authority and its mutable observed route.
public struct Machine: Decodable, Sendable, Hashable {
    public let label: String?
    public let id: String
    public let route: String
    public let createdAt: String
    public let observedAt: String

    enum CodingKeys: String, CodingKey {
        case id, route, label
        case createdAt = "created_at"
        case observedAt = "observed_at"
    }
}
