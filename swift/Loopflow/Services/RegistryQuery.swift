// RegistryQuery — typed `lf` reads over the machine registry.
//
// History and explicit lookups are one-shot queries. What a window shows is kept
// current by the same reads `--subscribe` streams, one served subscription per part.
//
// On macOS the Work subscriptions, `ServedRead` reads and `ServedWrite` writes run
// through the local server; other commands run the `lf`
// selected for the Machine.
// Every read decodes shared wire types into app models. There is no HTTP
// fallback; remote reads use the same CLI with explicit Machine selectors.

import Foundation

/// One `lf` query failed — the subprocess errored, or its JSON didn't decode.
/// `stdout` is what a failed command printed before it exited, such as the
/// receipt of a Task filed before its run failed.
public struct RegistryQueryError: LocalizedError, Sendable {
    public let message: String
    public let stdout: String
    public init(_ message: String, stdout: String = "") {
        self.message = message
        self.stdout = stdout
    }
    public var errorDescription: String? { message }
}

/// Runs an `lf` command in the given directory and returns captured stdout.
public typealias RegistryRunner = @Sendable (_ lfArgs: [String], _ cwd: String?) async throws -> String

/// Server reads sent by Desktop or iOS, encoded as Rust's `Read`.
public enum ServedRead: Equatable, Sendable, Encodable {
    case harnessCatalog(task: String?, machine: String?, refresh: Bool)
    case sessionTranscript(id: String, task: String?, before: String?, machine: String? = nil)
    case sessionTranscriptChunk(id: String, task: String?, more: String, machine: String? = nil)
    case sessionTurnDiffs(session: String, task: String?, machine: String? = nil)
    case workProof(work: String)
    case sessionContinuity(session: String, task: String?, machine: String? = nil)
    case sessionLiveTail(session: String, task: String?, machine: String? = nil)
    case sessionShow(session: String, task: String?, machine: String? = nil)
    case steerGet(steer: String, task: String?, machine: String? = nil)
    case creationGet(requestID: String, task: String?, machine: String? = nil)
    case checkpointGet(runStepId: RunStepId, generation: UInt64, work: WorkId?, machine: String?)
    case workShow(work: String)
    /// What the Work's checkout changed, without patches.
    case workChanges(work: WorkId, base: String, head: String?, machine: String?)
    case workDiff(work: WorkId, path: String?, base: String, head: String?, draft: String?, machine: String?)
    case workspaceFileRead(WorkspaceId, machine: String?, path: String, at: String?, maxBytes: UInt64?)
    case workspaceFilesFind(WorkspaceId, machine: String?, query: String?, limit: UInt?)
    case workspaceFilesLs(WorkspaceId, machine: String?, path: String, cursor: String?, showIgnored: Bool)
    case workspaceFilesWatch(WorkspaceId, machine: String?)
    case workLs(root: WorkId? = nil, depth: UInt32? = nil, includeEnded: Bool = false)
    case machinesState(status: [WorkExecutionStatus]? = nil)
    case workspaceLs(work: WorkId? = nil, machine: String? = nil)
    case runShow(RunId, task: String?, machine: String? = nil)
    /// One page of a Work's unfinished Sessions, on the Machine that runs it.
    case sessionLs(work: WorkId?, headless: Bool, machine: String?, limit: Int)
    case usageReport(work: WorkId?, from: String, before: String)
    case configExplain(destination: JSONValue, key: String)
    case configScope(directory: String?, workId: WorkId?, target: ConfigurationTarget)
    case configShow(directory: String, skill: String?, flow: String?, step: String?)
    case flowLs(directory: String)
    case machineLs
    case repoTracker(directory: String)
    case memoryLs(directory: String, args: MemoryListArgs)
    case workLinkResolve(directory: String, url: String)
    case repoPath(id: String)
    case machineDoctor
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

    /// The equivalent `lf` command where one exists, `--json` included.
    public var argv: [String]? {
        switch self {
        case .sessionTranscript(let id, let task, let before, let machine):
            return (machine.map { ["--machine", $0] } ?? []) + argument("--work", task) + ["session", "transcript", id, "--json"] + argument("--before", before)
        case .sessionTranscriptChunk(let id, let task, let more, let machine):
            return (machine.map { ["--machine", $0] } ?? []) + argument("--work", task) + ["session", "transcript", id, "--json", "--more", more]
        case .creationGet(let requestID, let task, let machine):
            return ["server", "receipt", requestID] + argument("--task", task) + argument("--origin-machine", machine) + ["--json"]
        case .workShow(let work):
            return ["work", "show", work, "--json"]
        case .workLs: return nil
        case .machinesState(nil): return ["machine", "state", "--json"]
        case .machinesState: return nil
        case .workspaceLs(nil, nil): return ["worktree", "ls", "--json"]
        case .workspaceLs: return nil
        case .runShow(let id, _, let machine): return (machine.map { ["--machine", $0] } ?? []) + ["run", "show", id.rawValue, "--json"]
        case .usageReport, .configExplain: return nil
        case .steerGet, .sessionContinuity,
             .sessionTurnDiffs, .sessionLiveTail, .sessionShow, .harnessCatalog, .workProof, .checkpointGet, .workChanges,
             .workDiff, .workspaceFileRead, .workspaceFilesFind,
             .workspaceFilesLs, .workspaceFilesWatch, .sessionLs:
            return nil
        case .configShow(_, let skill, let flow, let step):
            var argv = ["config", "show", "--json"] + argument("--skill", skill)
            argv += argument("--flow", flow)
            return argv + argument("--step", step)
        case .configScope(let directory, let workId, let target):
            return argument("--work", workId?.rawValue) + ["config", "scope", "--json"] + target.arguments
                + (directory == nil ? ["--global"] : [])
        case .flowLs:
            return ["flow", "ls", "--json"]
        case .machineLs:
            return ["machine", "list", "--json"]
        case .memoryLs(_, let args):
            return ["memory", "list", "--json"] + args.target.flags
                + (args.local ? ["--local"] : []) + (args.retired ? ["--retired"] : [])
        case .repoTracker:
            return ["repo", "tracker", "--json"]
        case .workLinkResolve(_, let url):
            return ["open", url, "--link", "--json"]
        case .repoPath(let id):
            return ["repo", "path", id]
        case .machineDoctor:
            return ["machine", "doctor", "--json"]
        case .skillLs:
            return nil
        }
    }

    /// The directory `argv` reads from; Rust's `--cwd`.
    public var cwd: String? {
        tagged.fields.first { $0.key == "directory" }?.value as? String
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
        case .workProof(let work): TaggedFields("work.proof", ["work_id": work, "machine": nil as String?])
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
        case .workChanges(let work, let base, let head, let machine):
            TaggedFields("work.changes", ["work_id": work, "base": base, "head": head, "machine": machine])
        case .workDiff(let work, let path, let base, let head, let draft, let machine):
            TaggedFields("work.diff", ["work_id": work, "path": path, "base": base, "head": head,
                                       "draft": draft, "machine": machine])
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
        case .runShow(let id, let task, let machine): TaggedFields("run.show", ["run_id": id, "work_id": task, "machine": machine])
        case .sessionLs(let work, let headless, let machine, let limit):
            TaggedFields("session.ls", ["work_id": work, "machine": machine, "headless": headless, "finished": false,
                                        "since": String?.none, "after": String?.none, "limit": limit])
        case .usageReport(let work, let from, let before):
            TaggedFields("usage.report", ["work_id": work, "from": from, "before": before])
        case .configExplain(let destination, let key):
            TaggedFields("config.explain", ["destination": destination, "key": key])
        case .configScope(let directory, let workId, let target):
            TaggedFields("config.scope", ["directory": directory, "work_id": workId, "target": target])
        case .configShow(let directory, let skill, let flow, let step):
            TaggedFields("config.show", ["directory": directory, "skill": skill, "flow": flow, "step": step])
        case .flowLs(let directory): TaggedFields("flow.ls", ["directory": directory])
        case .machineLs: TaggedFields("machine.ls")
        case .repoTracker(let directory): TaggedFields("repo.tracker", ["directory": directory])
        case .memoryLs(let directory, let args):
            TaggedFields("memory.ls", ["directory": directory, "args": args])
        case .workLinkResolve(let directory, let url):
            TaggedFields("work.link.resolve", ["directory": directory, "url": url])
        case .repoPath(let id): TaggedFields("repo.path", ["id": id])
        case .machineDoctor: TaggedFields("machine.doctor")
        case .skillLs(let directory, let path): TaggedFields("skill.ls", ["directory": directory, "path": path])
        }
    }

    public func encode(to encoder: any Encoder) throws {
        try tagged.encode(to: encoder, tag: "kind")
    }
}

/// What completing a parent does with its open children, as Rust's `ChildPolicy`.
public enum TaskChildPolicy: String, Equatable, Sendable {
    /// Direct open children move up to the nearest open ancestor, or to the top level.
    case rehome
    /// Merged descendants are done; the rest are abandoned.
    case abandon

    /// What Desktop and the phone ask before completing a parent: `Complete LOO-12? 3 children are open`.
    public static func question(issue: String, openChildren: Int) -> String {
        openChildren == 1
            ? "Complete \(issue)? 1 child is open"
            : "Complete \(issue)? \(openChildren) children are open"
    }
}

/// Server writes sent by Desktop or iOS, encoded as Rust's `Write`.
public enum ServedWrite: Equatable, Sendable, Encodable {
    case memoryAdd(directory: String, target: MemoryTarget, body: String)
    case memoryEdit(directory: String, id: String, body: String)
    /// `.ambient` moves the note one step up.
    case memoryPromote(directory: String, id: String, target: MemoryTarget)
    case memoryRetire(directory: String, id: String)
    /// File Work under `parent`, a repository's Work for top-level; `run` also starts it.
    case workCreate(creationID: String, parent: WorkId, title: String?, request: String?, flow: String?, session: String?, run: Bool)
    case workComplete(work: WorkId, children: TaskChildPolicy?)
    case workReopen(work: WorkId)
    case workAbandon(work: WorkId)
    case workClaim(work: WorkId)
    case workUnassign(work: WorkId)
    case workMove(work: WorkId, machine: String)
    /// Hold the Work behind its current Run.
    case runPause(work: WorkId, run: RunId, stop: Bool = false, machine: String?)
    /// Continue the Work's primary Run, or start one; nil keeps what runs next.
    case runContinue(work: WorkId, flow: String? = nil, from: String? = nil, agent: String? = nil, machine: String? = nil)
    case runAdmit(RunAdmitRequest)
    case workAttend(work: WorkId, attended: Bool, machine: String?)
    case workAuto(work: WorkId, auto: Bool, reason: String?, machine: String?)
    case runAnswer(work: WorkId?, reply: CheckpointReplyRequest, machine: String? = nil)
    case steerRetract(steer: String, task: String?, machine: String? = nil)
    case workspaceSync(workspace: String)
    case sessionRename(id: String, name: String, work: String?, machine: String?)
    /// `work` is a Session target's Work, so the server finds where it runs.
    case steerSend(target: SteerTarget, body: String, delivery: SteerDeliveryMode, work: String?, machine: String? = nil)
    /// One Program Status reading from the terminal showing a Session. `stream`
    /// names the observer and `sequence` counts its readings from 1.
    case sessionStatus(id: String, terminal: String, agentProcess: String?, stream: String,
                       sequence: Int, records: ProgramStatusRecords)
    /// With `preview`, the Task a bind would assign, assigning nothing.
    case sessionBind(id: String, task: String, preview: Bool, work: String?, machine: String?)
    /// Fork the turn ending at capture `afterOID` into a child Work whose checkout holds that turn's tree.
    case sessionTurnFork(session: String, afterOID: String, task: String?, machine: String?)
    case flowCustomize(directory: String, name: String)
    /// Started detached and headless; the result is the Process carrying the run.
    case skillRun(directory: String, name: String, message: String?, agent: String?)

    /// The envelope's `idempotency_key` for a change submitted under `requestID`.
    /// Creations, checkpoint answers and revision-checked saves carry their own
    /// identity or precondition, and the server refuses a key on them.
    func idempotencyKey(_ requestID: String) -> String? {
        switch self {
        case .workCreate, .runAnswer, .runAdmit: nil
        default: requestID
        }
    }

    /// The equivalent `lf` command where one exists, without its `--cwd`.
    public var argv: [String]? {
        switch self {
        case .workCreate, .workAttend, .workAuto, .runAnswer, .steerSend, .steerRetract, .workspaceSync, .sessionTurnFork:
            return nil
        case .memoryAdd(_, let target, _):
            return ["memory", "add", "--json"] + target.flags
        case .memoryEdit(_, let id, _):
            return ["memory", "edit", id, "--json"]
        case .memoryPromote(_, let id, let target):
            return ["memory", "promote", id, "--json"] + target.flags
        case .memoryRetire(_, let id):
            return ["memory", "retire", id, "--json"]
        case .skillRun(_, let name, let message, let agent):
            let launch = ["--batch"] + argument("--agent", agent) + ["skill", "run"]
            if name.hasPrefix("-") {
                return launch + ["--", name] + argument(nil, message)
            }
            return launch + [name] + (message.map { ["--", $0] } ?? [])
        case .workComplete(let work, let children):
            return ["work", "complete", work.rawValue] + (children.map { ["--children", $0.rawValue] } ?? []) + ["--json"]
        case .workReopen(let work): return ["work", "reopen", work.rawValue, "--json"]
        case .workAbandon, .workClaim, .workUnassign: return nil
        case .workMove(let work, let machine): return ["work", "move", work.rawValue, "--machine", machine, "--json"]
        case .runPause, .runContinue: return nil
        case .runAdmit(let request):
            guard request.machine == nil else { return nil }
            var argv = request.approve ? ["--batch"] : []
            argv += argument("--agent", request.agent) + ["work", "admit", "--json", "--request-id=\(request.creationId)"]
            if let from = request.from { argv.append("--from=\(from)") }
            switch request.flow {
            case .inline(let yaml):
                return argv + ["--flow=\(yaml)", "--", request.workId]
            case .named(let name):
                return argv + ["--", request.workId, name]
            case nil:
                return argv + ["--", request.workId]
            }
        case .sessionRename(let id, let name, _, _): return ["session", "rename", "--json", "--", id, name]
        case .sessionStatus(let id, let terminal, let agentProcess, let stream, let sequence, _):
            return ["session", "observe-status", "--json", id, "--terminal", terminal, "--stream", stream,
                    "--sequence", String(sequence)] + argument("--agent-process", agentProcess)
        case .sessionBind(let id, let task, let preview, _, _):
            return ["session", "bind", "--json", "--task", task] + (preview ? ["--dry-run"] : []) + ["--", id]
        case .flowCustomize(_, let name): return ["flow", "customize", name, "--json"]
        }
    }

    /// The directory `argv` runs in; Rust's `--cwd`.
    public var cwd: String {
        tagged.fields.first { $0.key == "directory" }?.value as? String ?? "/"
    }

    public var input: String? {
        switch self {
        case .memoryAdd(_, _, let body), .memoryEdit(_, _, let body): body
        case .sessionStatus(_, _, _, _, _, let records):
            (try? JSONEncoder().encode(records)).map { String(decoding: $0, as: UTF8.self) }
        default: nil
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
                "generation": reply.generation, "value": reply.value, "session_id": String?.none])
        case .steerSend(let target, let body, let delivery, let work, let machine):
            TaggedFields("steer.send", ["target": target, "body": body, "delivery": delivery.rawValue,
                                        "work_id": work, "machine": machine])
        case .steerRetract(let steer, let task, let machine):
            TaggedFields("steer.retract", ["steer_id": steer, "work_id": task, "machine": machine])
        case .workspaceSync(let workspace):
            TaggedFields("workspace.sync", ["workspace_id": workspace, "machine": String?.none, "onto": String?.none,
                "preview": false, "manual": false, "continue": false, "abort": false, "adopt": false])
        case .memoryAdd(let directory, let target, let body):
            TaggedFields("memory.add", ["directory": directory, "target": target, "body": body])
        case .memoryEdit(let directory, let id, let body):
            TaggedFields("memory.edit", ["directory": directory, "id": id, "body": body])
        case .memoryPromote(let directory, let id, let target):
            TaggedFields("memory.promote", ["directory": directory, "id": id, "target": target])
        case .memoryRetire(let directory, let id):
            TaggedFields("memory.retire", ["directory": directory, "id": id])
        case .workCreate(let creationID, let parent, let title, let request, let flow, let session, let run):
            TaggedFields("work.create", ["creation_id": creationID, "parent_id": parent, "title": title,
                "request": request, "flow": flow, "session_id": session, "run": run])
        case .workComplete(let work, let children):
            TaggedFields("work.complete", ["work_id": work, "children": children?.rawValue])
        case .workReopen(let work):
            TaggedFields("work.reopen", ["work_id": work])
        case .workAbandon(let work):
            TaggedFields("work.abandon", ["work_id": work])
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
        case .sessionBind(let id, let task, let preview, let work, let machine):
            TaggedFields("session.bind", ["session_id": id, "work_id": work, "machine": machine, "task": task, "preview": preview])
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

/// The output of one read and, for a server response, the build that supplied it.
public struct ReadOutput: Sendable {
    private let json: RawJSON
    public var text: String { String(decoding: json.bytes, as: UTF8.self) }
    private let unreadable: String?

    public init(_ text: String) {
        self.init(RawJSON(Data(text.utf8)))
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
            throw RegistryQueryError("lf query JSON did not decode: \(error)")
        }
    }
}

public struct RegistryQuery: Sendable {
    private var run: RegistryRunner
    private var runWithInput: @Sendable ([String], String?, String) async throws -> String
    /// What a `ServedRead`'s `argv` prints: served in the app when the
    /// transport can, else run.
    private var serve: @Sendable (ServedRead) async throws -> ReadOutput
    /// What a `ServedWrite`'s `argv` prints: made in the app when the
    /// transport can, else run.
    private var write: @Sendable (ServedWrite) async throws -> String
    /// A change under its request ID, with its result and any advanced revisions.
    private var change: @Sendable (ServedWrite, String) async throws -> ServerAnswer
    private let operate: @Sendable (ServerOperation) async throws -> RawJSON
    /// A served subscription; nil where the transport has none (the CLI).
    private let observeRead: (@Sendable (ServedRead) -> LineSubscription)?

    public init(
        runWithInput: @escaping @Sendable ([String], String?, String) async throws -> String = { _, _, _ in
            throw RegistryQueryError("Draft comparison is unavailable on this transport")
        },
        serve: (@Sendable (ServedRead) async throws -> ReadOutput)? = nil,
        write: (@Sendable (ServedWrite) async throws -> String)? = nil,
        change: (@Sendable (ServedWrite, String) async throws -> ServerAnswer)? = nil,
        operate: @escaping @Sendable (ServerOperation) async throws -> RawJSON = { _ in
            throw RegistryQueryError("This operation requires a Machine server")
        },
        subscribeRead: (@Sendable (ServedRead) -> LineSubscription)? = nil,
        run: @escaping RegistryRunner
    ) {
        self.runWithInput = runWithInput
        self.serve = serve ?? { query in
            guard let argv = query.argv else { throw RegistryQueryError("This read requires a Machine server") }
            let output = try await run(argv, query.cwd)
            // These CLI commands print bare text. Their served reads return JSON strings.
            switch query {
            case .repoPath:
                let path = output.hasSuffix("\n") ? String(output.dropLast()) : output
                return ReadOutput(RawJSON(try JSONEncoder().encode(path)))
            default:
                return ReadOutput(output)
            }
        }
        let write = write ?? { change in
            guard let argv = change.argv else { throw RegistryQueryError("This write requires a Machine server") }
            if let input = change.input { return try await runWithInput(argv, change.cwd, input) }
            return try await run(argv, change.cwd)
        }
        self.write = write
        self.change = change ?? { change, _ in
            let stdout = try await write(change)
            return ServerAnswer(result: RawJSON(Data(stdout.utf8)), revisions: nil)
        }
        self.run = run
        self.operate = operate
        self.observeRead = subscribeRead
    }

    /// A copy that also reports each successful read's wire text, so a caller
    /// can retain exactly what it decoded.
    public func recording(_ record: @escaping @Sendable (_ stdout: String) -> Void) -> RegistryQuery {
        var query = self
        query.run = { [run] args, cwd in
            let stdout = try await run(args, cwd)
            record(stdout)
            return stdout
        }
        query.serve = { [serve] read in
            let stdout = try await serve(read)
            record(stdout.text)
            return stdout
        }
        query.write = { [write] change in
            let stdout = try await write(change)
            record(stdout)
            return stdout
        }
        return query
    }

    /// Explicit workspace opening binds a plain repository to its local plan.
    /// Registration runs the complete CLI command.
    public func repositoryIdentity(cwd: String) async throws -> RepositoryIdentity {
        try Self.decode(RepositoryIdentity.self, from: await run(["config", "repo", "--json"], cwd))
    }

    public func repositoryPath(id: String) async throws -> String {
        try await serve(.repoPath(id: id)).decode(String.self)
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

    // Task content reads and saves address the Task by issue and run outside its
    // checkout, so a Desktop poll is never counted as the Task's execution.

    /// Planning and local spend, without the Machine's Workspace or Run.
    public func workDetail(_ work: String) async throws -> WorkDetail {
        try await serve(.workShow(work: work)).decode(WorkDetail.self)
    }

    /// The Work `selector` names in the checkout at `directory`. A name is not an
    /// ID, so `lf` resolves it there.
    public func workDetail(selector: String, directory: String) async throws -> WorkDetail {
        try Self.decode(WorkDetail.self, from: await run(["work", "show", selector, "--json"], directory))
    }

    /// One Run and every step it took, from the Machine that carries it.
    public func runShow(_ id: RunId, work: WorkId, machine: String?) async throws -> Run {
        try await serve(.runShow(id, task: work.rawValue, machine: machine)).decode(Run.self)
    }

    /// After a lost reply, resubmit the exact request to the same Machine.
    /// The body identifies the admission. Its answer describes the Run now.
    public func admitRun(_ request: RunAdmitRequest) async throws -> RunAdmitResult {
        try await Self.decode(RunAdmitResult.self, from: write(.runAdmit(request)))
    }

    public func harnessCatalog(task: String? = nil, machine: String? = nil, refresh: Bool = false) async throws -> HarnessCatalog {
        try await serve(.harnessCatalog(task: task, machine: machine, refresh: refresh)).decode(HarnessCatalog.self)
    }

    public func switchSession(id: String, task: String?, machine: String?, agent: String,
                              confirmRestart: Bool) async throws -> SessionSwitchResult {
        try await operate(.sessionRestart(
            session: id, work: task, machine: machine, agent: agent, confirmRestart: confirmRestart,
            creationID: UUID().uuidString))
            .decode(SessionSwitchResult.self)
    }

    public func saveSessionImage(id: String, task: String?, machine: String?, name: String,
                                 contentBase64: String) async throws -> SessionImageSaved {
        try await operate(.sessionImageSave(
            session: id, task: task, machine: machine, name: name, contentBase64: contentBase64))
            .decode(SessionImageSaved.self)
    }

    /// The live tail, or the earlier page named by an opaque window cursor.
    public func sessionTranscript(id: String, task: String?, before: String? = nil, machine: String? = nil) async throws -> SessionTranscriptPage {
        try await serve(.sessionTranscript(id: id, task: task, before: before, machine: machine)).decode(SessionTranscriptPage.self)
    }

    /// Continue a preview using its opaque more token.
    public func sessionTranscriptChunk(id: String, task: String?, more: String, machine: String? = nil) async throws -> TranscriptItemChunk {
        try await serve(.sessionTranscriptChunk(id: id, task: task, more: more, machine: machine)).decode(TranscriptItemChunk.self)
    }

    public func sessionTurnDiffs(session: String, task: String?, machine: String? = nil) async throws -> [SessionTurnDiff] {
        try await serve(.sessionTurnDiffs(session: session, task: task, machine: machine)).decode([SessionTurnDiff].self)
    }

    public func workProof(work: String) async throws -> WorkProof {
        try await serve(.workProof(work: work)).decode(WorkProof.self)
    }

    /// Replacement tail pages as `SubscriptionFrame<SessionTranscriptPage>` lines.
    public func subscribeSessionTranscript(id: String, task: String?, machine: String? = nil) throws -> LineSubscription {
        try subscribe(.sessionTranscript(id: id, task: task, before: nil, machine: machine))
    }

    public func sessionContinuity(session: String, task: String?) async throws -> SessionContinuity {
        try await serve(.sessionContinuity(session: session, task: task)).decode(SessionContinuity.self)
    }

    public func subscribeSessionContinuity(session: String, task: String?, machine: String? = nil) throws -> LineSubscription {
        try subscribe(.sessionContinuity(session: session, task: task, machine: machine))
    }

    public func subscribeSessionLiveTail(session: String, task: String?, machine: String? = nil) throws -> LineSubscription {
        try subscribe(.sessionLiveTail(session: session, task: task, machine: machine))
    }

    public func setSessionDraft(session: String, task: String?, seat: ContinuitySeat, text: String,
                                machine: String? = nil) async throws -> SessionContinuity {
        try await operate(.sessionDraftSet(session: session, task: task, seat: seat, text: text, machine: machine)).decode()
    }

    public func claimSessionDraft(session: String, task: String?, seat: ContinuitySeat,
                                  machine: String? = nil) async throws -> SessionDraftClaim {
        try await operate(.sessionDraftClaim(session: session, task: task, seat: seat, machine: machine)).decode()
    }

    public func handoffSessionReading(session: String, task: String?, seat: ContinuitySeat,
                                      lastReadKey: TranscriptItemKey, machine: String? = nil, draft: String? = nil,
                                      expectedDraftRevision: String? = nil) async throws -> SessionContinuity {
        try await operate(.sessionReadingHandoff(session: session, task: task, seat: seat, lastReadKey: lastReadKey,
                                                 machine: machine, draft: draft, expectedDraftRevision: expectedDraftRevision)).decode()
    }

    public func watchMemory(directory: String, args: MemoryListArgs) throws -> LineSubscription {
        try subscribe(.memoryLs(directory: directory, args: args))
    }

    private func subscribe(_ read: ServedRead) throws -> LineSubscription {
        guard let observeRead else { throw RegistryQueryError("Live observation is unavailable on this transport") }
        return observeRead(read)
    }

    /// Every selectable Graph with the topology it would capture, via the shared loader.
    public func graphCatalog(cwd: String?) async throws -> [GraphCatalogEntry] {
        // Without a repository the catalog resolves from `/`, where the app runs.
        try await serve(.flowLs(directory: cwd ?? "/")).decode([GraphCatalogEntry].self)
    }

    public func customizeGraph(_ name: String, cwd: String?) async throws -> String {
        // Without a repository it customizes from `/`, where the app runs.
        struct Customized: Decodable { let path: String }
        return try Self.decode(Customized.self, from: await write(.flowCustomize(directory: cwd ?? "/", name: name))).path
    }

    /// `lf -b skill <name>` in `checkout`, started detached: returns once it
    /// runs, with the log its output goes to.
    public func runSkill(_ name: String, checkout: String) async throws -> String {
        struct Launched: Decodable { let log: String }
        return try Self.decode(Launched.self, from: await write(.skillRun(directory: checkout, name: name, message: nil, agent: nil))).log
    }

    /// Send `change` under `requestID`; a repeat under it gets the first answer.
    /// Returns the revisions observed across the write. A Machine failure
    /// carries its code and revisions in `ServerError`.
    public func change(_ change: ServedWrite, requestID: String) async throws -> Revisions? {
        try await self.change(change, requestID).revisions
    }

    public func steerSession(session: String, task: String?, message: String,
                             delivery: SteerDeliveryMode, requestID: String, machine: String? = nil) async throws -> SteerReceipt {
        try await change(.steerSend(target: .session(sessionId: session), body: message, delivery: delivery,
                                    work: task, machine: machine), requestID)
            .result.decode()
    }

    public func steer(steerID: String, task: String?) async throws -> Steer? {
        try await serve(.steerGet(steer: steerID, task: task)).decode(Steer?.self)
    }

    /// The saved steer as `SubscriptionFrame<Steer>` lines.
    public func subscribeSteer(steerID: String, task: String?, machine: String? = nil) throws -> LineSubscription {
        try subscribe(.steerGet(steer: steerID, task: task, machine: machine))
    }

    /// Your registered Machines. This Machine appears only when a default names it.
    public func machines() async throws -> [Machine] {
        try await serve(.machineLs).decode([Machine].self)
    }

    /// What the Work's checkout changed, without patches, from wherever the Work runs.
    public func workChanges(work: WorkId, base: String = "parent", head: String? = nil,
                            machine: String? = nil) async throws -> TaskChangesSnapshot {
        try await serve(.workChanges(work: work, base: base, head: head, machine: machine))
            .decode(TaskChangesSnapshot.self)
    }

    /// One Work's Workspaces on the Machine that runs it.
    public func workspaces(of work: WorkId, machine: String?) async throws -> [Workspace] {
        try await serve(.workspaceLs(work: work, machine: machine)).decode(WorkspaceList.self).workspaces
    }

    /// One page of a Workspace directory's immediate entries, directories first;
    /// `cursor` is the previous page's `nextCursor`. The empty path is the root.
    public func workspaceFiles(_ workspace: WorkspaceId, machine: String?, directory: String,
                               cursor: String? = nil) async throws -> TaskDirectory {
        try await serve(.workspaceFilesLs(workspace, machine: machine, path: directory.isEmpty ? "." : directory,
                                            cursor: cursor, showIgnored: false)).decode(TaskDirectory.self)
    }

    /// One Work's complete patch, or the patch for a selected changed file.
    public func workDiff(work: WorkId, path: String? = nil, base: String = "parent", head: String? = nil,
                         draft: String? = nil, machine: String? = nil) async throws -> TaskDiffSnapshot {
        try await serve(.workDiff(work: work, path: path, base: base, head: head, draft: draft, machine: machine))
            .decode(TaskDiffSnapshot.self)
    }

    /// One file of a Workspace, read on the Machine that holds it.
    public func workspaceFile(_ workspace: WorkspaceId, machine: String?, path: String, at: String? = nil,
                              maxBytes: UInt64? = nil) async throws -> TaskFileSnapshot {
        try await serve(.workspaceFileRead(workspace, machine: machine, path: path, at: at, maxBytes: maxBytes))
            .decode(TaskFileSnapshot.self)
    }

    /// Matching paths across a Workspace.
    public func workspaceFind(_ workspace: WorkspaceId, machine: String?, query: String? = nil,
                              limit: UInt? = nil) async throws -> TaskFileInventory {
        try await serve(.workspaceFilesFind(workspace, machine: machine, query: query, limit: limit))
            .decode(TaskFileInventory.self)
    }

    public func forkTurn(session: String, task: String?, machine: String?, afterOID: String) async throws -> TurnFork {
        try Self.decode(TurnFork.self, from: await write(
            .sessionTurnFork(session: session, afterOID: afterOID, task: task, machine: machine)))
    }

    public func bindSession(id: String, taskId: String) async throws -> SessionRecord {
        let stdout = try await write(.sessionBind(id: id, task: taskId, preview: false, work: nil, machine: nil))
        return try Self.decode(SessionRecord.self, from: stdout)
    }

    public func usageReport() async throws -> UsageReport {
        try await serve(.recentUsage(work: nil)).decode(UsageReport.self)
    }

    /// The checkout this Machine holds for a repository.
    public func repositoryPath(_ id: String) async throws -> String {
        try await serve(.repoPath(id: id)).decode(String.self)
    }

    public func works() async throws -> [Work] {
        try await serve(.workLs(includeEnded: true)).decode(WorkList.self).works
    }

    /// The ledger's self-audit, including continuity and lineage tripwires.
    public func doctor() async throws -> DoctorReport {
        try await serve(.machineDoctor).decode(DoctorReport.self)
    }

    /// Decode retained wire text through the decoder live reads use.
    public static func decode<T: Decodable>(_ type: T.Type, from stdout: String) throws -> T {
        try ReadOutput(stdout).decode(type)
    }
}

// MARK: - Wire snapshots (mirror the Rust `--json` types)

/// `lf task create REQUEST --run --json`: the created Task, the graph it took
/// up and its admitted conversation, nil after a headless run. Both are nil
/// when the run failed after the Task was filed.
public struct TaskCreateReceipt: Codable, Sendable, Hashable {
    public struct CreatedTask: Codable, Sendable, Hashable {
        public let id: String
        public let identifier: String
        public let title: String
        public let shortName: String?
        public let parentId: String?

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

/// The creation receipt and the primary conversation's record. The server
/// also returns the planning row for immediate presentation in Desktop.
public struct TaskCreated: Decodable, Sendable {
    public let receipt: TaskCreateReceipt
    public let session: SessionRecord?
    /// The Task's row in the Work projection's shape, so a window selects the
    /// Task before its planning subscription lists it.
    public let row: RoadmapTask?

    enum CodingKeys: String, CodingKey {
        case session, row
    }

    public init(from decoder: Decoder) throws {
        receipt = try TaskCreateReceipt(from: decoder)
        let values = try decoder.container(keyedBy: CodingKeys.self)
        session = try values.decode(SessionRecord?.self, forKey: .session)
        row = try values.decodeIfPresent(RoadmapTask.self, forKey: .row)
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

/// `WaveSnapshot` (`lf/commands/waves.rs`) — every field present, Optionals
/// explicit. The Wave inventory omits removed areas, which the roadmap can read.
public struct WaveSnapshot: Decodable, Sendable, Hashable, Identifiable {
    public let id: String
    public let name: String
    public let status: WorkStatus
    public let goal: String
    public let repo: String
    public let activeTasks: Int
    public let createdAt: String?
    public let parentWaveId: String?
    public let retiredAt: String?
    public let supersededByWaveId: String?
    public let retirementReason: String?
    public let machine: Machine?

    public var displayName: String { toWave().displayName }

    enum CodingKeys: String, CodingKey {
        case id, name, status, goal, repo, machine
        case activeTasks = "active_tasks"
        case createdAt = "created_at"
        case parentWaveId = "parent_wave_id"
        case retiredAt = "retired_at"
        case supersededByWaveId = "superseded_by_wave_id"
        case retirementReason = "retirement_reason"
    }

    /// Map the registry snapshot to the app's Wave row, carrying the shared
    /// liveness, active-work, and ancestry facts the surface renders.
    public func toWave() -> Wave {
        Wave(
            id: id,
            name: name,
            repo: repo,
            status: status,
            activeTasks: activeTasks,
            parentWaveId: parentWaveId
        )
    }
}

public struct WaveRoadmap: Sendable, Hashable {
    /// The graph the Wave's Tasks take up by default.
    public let graph: String?
    public let wave: WaveSnapshot
    /// The Wave's one Project; nil when the Wave has made none yet.
    public let project: WorkReading<ProjectPlanningSnapshot?>
    /// This Wave's share of the roadmap's Tasks, which the wire sends once.
    public let tasks: WorkEvidence<RoadmapTask>

    public var workMap: WaveWorkMap {
        WaveWorkMap(objective: wave.goal, project: project, tasks: tasks)
    }

    enum CodingKeys: String, CodingKey {
        case wave, project, graph
    }

    init(from decoder: Decoder, roadmapTasks: WorkEvidence<RoadmapTask>) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        graph = try container.decode(String?.self, forKey: .graph)
        let wave = try container.decode(WaveSnapshot.self, forKey: .wave)
        self.wave = wave
        project = try container.decode(WorkReading<ProjectPlanningSnapshot?>.self, forKey: .project)
        tasks = roadmapTasks.filter { $0.task.areaId == wave.id }
    }
}

public struct DoctorReport: Decodable, Sendable {
    public let checks: [DoctorCheck]
}

public struct DoctorCheck: Decodable, Sendable, Identifiable {
    public var id: String { name }

    public let name: String
    public let status: String
    public let detail: String
}

/// `[flag, value]` for a present value, the bare value with no flag, nothing when absent.
private func argument(_ flag: String?, _ value: String?) -> [String] {
    guard let value else { return [] }
    return (flag.map { [$0] } ?? []) + [value]
}
