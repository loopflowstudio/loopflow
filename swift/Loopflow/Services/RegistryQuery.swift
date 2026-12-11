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
    case sessionHistoryGet(id: String)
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
    case desktopViewList(directory: String)
    case sessionList(directory: String, headless: Bool, after: String?, limit: Int?, task: String?)
    case taskGet(directory: String, issue: String)
    case workShow(work: String)
    /// What the Work's checkout changed, without patches.
    case workChanges(work: WorkId, base: String, head: String?, machine: String?)
    case workDiff(work: WorkId, path: String?, base: String, head: String?, draft: String?, machine: String?)
    case workspaceFileRead(WorkspaceId, machine: String?, path: String, at: String?, maxBytes: UInt64?)
    case workspaceFilesFind(WorkspaceId, machine: String?, query: String?, limit: UInt?)
    case workLs(root: WorkId? = nil, depth: UInt32? = nil, includeEnded: Bool = false)
    case machinesState(status: [WorkExecutionStatus]? = nil)
    case workspaceLs
    case runShow(RunId, task: String?, machine: String? = nil)
    case syncStatus
    case usageReport(work: WorkId?, from: String, before: String)
    case configExplain(destination: JSONValue, key: String)
    case viewSelect(expression: String?)
    case taskDetail(directory: String, issue: String)
    case taskChanges(issue: String, base: String, head: String?)
    case taskDiff(issue: String, path: String?, base: String, head: String?, draft: String?)
    case taskFile(issue: String, path: String, at: String?, maxBytes: UInt64? = nil)
    case taskFilesSymbols(issue: String, name: String, path: String?)
    case taskFilesGrep(issue: String, query: String, wholeWord: Bool)
    case taskFilesFind(issue: String, query: String?, limit: UInt?)
    case taskFiles(issue: String, path: String, cursor: String?, showIgnored: Bool)
    case waveList
    case machineSelf
    case desktopPortfolio
    case configScope(directory: String?, workId: WorkId?, target: ConfigurationTarget)
    case configShow(directory: String, skill: String?, flow: String?, step: String?)
    case configSettings(directory: String, wave: String?, skill: String?, graph: String?, step: String?)
    case flowLs(directory: String)
    case desktopViewGet(directory: String, expression: String?)
    case sessionUsage(days: Int, wave: String?, project: String?, task: String?)
    case taskContext(task: String)
    case wavePlan(directory: String, wave: String)
    case taskList(directory: String, wave: String, after: String?)
    case machineLs
    case machineStatus(machine: String)
    case sessionHistory(since: String, limit: Int, wave: String?, project: String?, task: String?)
    case planList(directory: String, wave: String?, task: String?, all: Bool)
    case repoTracker(directory: String)
    case memoryLs(directory: String, args: MemoryListArgs)
    case workLinkResolve(directory: String, url: String)
    case repoPath(id: String)
    case waveGraph(directory: String, wave: String?)
    case sessionRetention
    case machineDoctor
    /// The discoverable commands, Skills, Flows and Waves under `path`.
    case skillLs(directory: String, path: [String])
    /// A whole-tree revision of the Task's checkout after each change there,
    /// wherever the Task runs; subscribed only.
    case taskFilesWatch(issue: String)

    /// `lf plan list --all`: every repository's Waves and Tasks.
    public static let allPlans = ServedRead.planList(directory: "/", wave: nil, task: nil, all: true)

    /// The equivalent `lf` command where one exists, `--json` included.
    public var argv: [String]? {
        switch self {
        case .sessionHistoryGet(let id): return ["session", "show", id, "--history"]
        case .sessionTranscript(let id, let task, let before, let machine):
            return (machine.map { ["--machine", $0] } ?? []) + argument("--work", task) + ["session", "transcript", id, "--json"] + argument("--before", before)
        case .sessionTranscriptChunk(let id, let task, let more, let machine):
            return (machine.map { ["--machine", $0] } ?? []) + argument("--work", task) + ["session", "transcript", id, "--json", "--more", more]
        case .creationGet(let requestID, let task, let machine):
            return ["server", "receipt", requestID] + argument("--task", task) + argument("--origin-machine", machine) + ["--json"]
        case .desktopViewList:
            return ["desktop", "view", "list", "--json"]
        case .sessionList(_, let headless, let after, let limit, let task):
            if let limit {
                var argv = ["session", "list", "--json", "--page"]
                if headless { argv.append("--headless") }
                argv += ["--limit", String(limit)]
                return argv + argument("--after", after) + argument("--task", task)
            }
            return ["session", "list"] + (headless ? ["--headless"] : [])
                + (task.map { ["--task", $0] } ?? []) + ["--json", "--limit", "0"]
        case .taskDetail(_, let issue):
            return ["task", "detail", issue, "--json"]
        case .taskGet(_, let issue):
            return ["task", "pane", issue, "--json"]
        case .workShow(let work):
            return ["work", "show", work, "--json"]
        case .workLs: return nil
        case .machinesState(nil): return ["machine", "state", "--json"]
        case .machinesState: return nil
        case .workspaceLs: return ["worktree", "ls", "--json"]
        case .runShow(let id, _, let machine): return (machine.map { ["--machine", $0] } ?? []) + ["run", "show", id.rawValue, "--json"]
        case .syncStatus: return ["work", "sync-status", "--json"]
        case .usageReport, .configExplain: return nil
        case .taskChanges(let issue, let base, let head):
            return ["work", "diff", issue, "--files", "--base", base, "--json"] + (head.map { ["--head", $0] } ?? [])
        case .taskDiff(let issue, let path, let base, let head, let draft):
            var argv = ["work", "diff", issue] + argument(nil, path)
            argv += ["--base", base, "--json"] + argument("--head", head)
            if draft != nil { argv.append("--draft") }
            return argv
        case .taskFile(let issue, let path, let at, let maxBytes):
            return ["task", "file", issue, path, "--json"] + argument("--at", at)
                + argument("--max-bytes", maxBytes.map(String.init))
        case .taskFilesSymbols(let issue, let name, let path):
            return ["task", "symbols", issue, "--json"] + argument("--path", path) + ["--", name]
        case .taskFilesGrep(let issue, let query, let wholeWord):
            return ["task", "grep", issue, "--json"] + (wholeWord ? ["--whole-word"] : []) + ["--", query]
        case .taskFilesFind(let issue, let query, let limit):
            return ["task", "find", issue, "--json"] + argument("--limit", limit.map(String.init))
                + (query.map { ["--", $0] } ?? [])
        case .taskFiles(let issue, let path, let cursor, let showIgnored):
            return ["task", "files", issue, path, "--json"] + argument("--cursor", cursor)
                + (showIgnored ? ["--show-ignored"] : [])
        case .waveList, .wavePlan, .waveGraph, .steerGet, .sessionContinuity,
             .sessionTurnDiffs, .sessionLiveTail, .sessionShow, .harnessCatalog, .workProof, .checkpointGet, .workChanges,
             .workDiff, .workspaceFileRead, .workspaceFilesFind:
            return nil
        case .machineSelf:
            return ["machine", "self", "--json"]
        case .viewSelect(let expression):
            return ["desktop", "view", "list", "--all", "--json"] + (expression.map { ["--expression", $0] } ?? [])
        case .desktopPortfolio:
            return ["desktop", "portfolio", "--json"]
        case .configShow(_, let skill, let flow, let step):
            var argv = ["config", "show", "--json"] + argument("--skill", skill)
            argv += argument("--flow", flow)
            return argv + argument("--step", step)
        case .configScope(let directory, let workId, let target):
            return argument("--work", workId?.rawValue) + ["config", "scope", "--json"] + target.arguments
                + (directory == nil ? ["--global"] : [])
        case .configSettings(_, let wave, let skill, let graph, let step):
            var argv = argument("--work", wave) + ["config", "settings", "--json"]
            argv += argument("--skill", skill) + argument("--graph", graph)
            return argv + argument("--step", step)
        case .flowLs:
            return ["flow", "ls", "--json"]
        case .desktopViewGet(_, let expression):
            return ["desktop", "view", "show"] + (expression.map { [$0] } ?? []) + ["--json"]
        case .sessionUsage(let days, let wave, let project, let task):
            // One Work names the scope; a Task is narrower than its Wave.
            let scope = Self.work(wave: nil, project: project, task: nil)
            return ["usage", "--days", String(days)] + argument("--work", task ?? wave) + scope + ["--json"]
        case .taskContext(let task):
            return ["usage", task, "--context", "--days", "0", "--json"]
        case .taskList(_, let wave, let after):
            return ["work", "closed-tasks", wave, "--json"] + (after.map { ["--after", $0] } ?? [])
        case .machineStatus(let machine): return ["machine", "status", machine, "--json"]
        case .machineLs:
            return ["machine", "list", "--json"]
        case .sessionHistory(let since, let limit, let wave, let project, let task):
            return ["session", "ls", "--finished", "--since", since, "--limit", String(limit)]
                + Self.work(wave: wave, project: project, task: task) + ["--json"]
        case .planList(_, let wave, let task, let all):
            var argv = ["plan", "list"] + argument(nil, wave) + argument("--task", task)
            if all { argv.append("--all") }
            return argv + ["--json"]
        case .memoryLs(_, let args):
            return ["memory", "list", "--json"] + args.target.flags
                + (args.local ? ["--local"] : []) + (args.retired ? ["--retired"] : [])
        case .repoTracker:
            return ["repo", "tracker", "--json"]
        case .workLinkResolve(_, let url):
            return ["open", url, "--link", "--json"]
        case .repoPath(let id):
            return ["repo", "path", id]
        case .sessionRetention:
            return ["machine", "doctor", "--retention", "--json"]
        case .machineDoctor:
            return ["machine", "doctor", "--json"]
        case .skillLs:
            return nil
        case .taskFilesWatch(let issue):
            // No command streams it; this is the read each revision repeats.
            return ["task", "files", issue, ".", "--json"]
        }
    }

    private static func work(wave: String?, project: String?, task: String?) -> [String] {
        (wave.map { ["--wave", $0] } ?? []) + (project.map { ["--project", $0] } ?? [])
            + (task.map { ["--task", $0] } ?? [])
    }

    /// The directory `argv` reads from; Rust's `--cwd`.
    public var cwd: String? {
        tagged.fields.first { $0.key == "directory" }?.value as? String
    }

    public var input: String? {
        if case .taskDiff(_, _, _, _, let draft) = self { return draft }
        return nil
    }

    private var tagged: TaggedFields {
        switch self {
        case .harnessCatalog(let task, let machine, let refresh):
            TaggedFields("harness.catalog", ["work_id": task, "machine": machine, "refresh": refresh])
        case .sessionHistoryGet(let id): TaggedFields("session.history.get", ["id": id])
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
        case .desktopViewList(let directory): TaggedFields("desktop.view.list", ["directory": directory])
        case .sessionList(let directory, let headless, let after, let limit, let task):
            TaggedFields("session.list", ["directory": directory, "headless": headless, "after": after, "limit": limit, "task": task])
        case .taskDetail(let directory, let issue):
            TaggedFields("task.detail", ["directory": directory, "issue": issue])
        case .taskGet(let directory, let issue):
            TaggedFields("task.get", ["directory": directory, "issue": issue])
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
        case .workspaceLs:
            TaggedFields("workspace.ls", ["work_id": nil as String?, "machine": nil as String?])
        case .runShow(let id, let task, let machine): TaggedFields("run.show", ["run_id": id, "work_id": task, "machine": machine])
        case .syncStatus: TaggedFields("sync.status")
        case .usageReport(let work, let from, let before):
            TaggedFields("usage.report", ["work_id": work, "from": from, "before": before])
        case .configExplain(let destination, let key):
            TaggedFields("config.explain", ["destination": destination, "key": key])
        case .taskChanges(let issue, let base, let head):
            TaggedFields("task.changes", ["issue": issue, "base": base, "head": head])
        case .taskDiff(let issue, let path, let base, let head, let draft):
            TaggedFields("task.diff", ["issue": issue, "path": path, "base": base, "head": head, "draft": draft])
        case .taskFile(let issue, let path, let at, let maxBytes):
            TaggedFields("task.file", ["issue": issue, "path": path, "at": at, "max_bytes": maxBytes])
        case .taskFilesSymbols(let issue, let name, let path):
            TaggedFields("task.files.symbols", ["issue": issue, "name": name, "path": path])
        case .taskFilesGrep(let issue, let query, let wholeWord):
            TaggedFields("task.files.grep", ["issue": issue, "query": query, "whole_word": wholeWord])
        case .taskFilesFind(let issue, let query, let limit):
            TaggedFields("task.files.find", ["issue": issue, "query": query, "limit": limit])
        case .taskFiles(let issue, let path, let cursor, let showIgnored):
            TaggedFields("task.files", ["issue": issue, "path": path, "cursor": cursor, "show_ignored": showIgnored])
        case .waveList: TaggedFields("wave.list")
        case .machineSelf: TaggedFields("machine.self")
        case .viewSelect(let expression):
            TaggedFields("view.select", ["expression": expression])
        case .desktopPortfolio: TaggedFields("desktop.portfolio")
        case .configScope(let directory, let workId, let target):
            TaggedFields("config.scope", ["directory": directory, "work_id": workId, "target": target])
        case .configShow(let directory, let skill, let flow, let step):
            TaggedFields("config.show", ["directory": directory, "skill": skill, "flow": flow, "step": step])
        case .configSettings(let directory, let wave, let skill, let graph, let step):
            TaggedFields("config.settings", ["directory": directory, "wave": wave, "skill": skill, "flow": graph, "step": step])
        case .flowLs(let directory): TaggedFields("flow.ls", ["directory": directory])
        case .desktopViewGet(let directory, let expression):
            TaggedFields("desktop.view.get", ["directory": directory, "expression": expression])
        case .sessionUsage(let days, let wave, let project, let task):
            TaggedFields("session.usage", ["days": days, "wave": wave, "project": project, "task": task])
        case .taskContext(let task): TaggedFields("task.context", ["task": task])
        case .wavePlan(let directory, let wave):
            TaggedFields("wave.plan", ["directory": directory, "wave": wave])
        case .taskList(let directory, let wave, let after):
            TaggedFields("task.list", ["directory": directory, "wave": wave, "after": after, "closed": true])
        case .machineStatus(let machine): TaggedFields("machine.status", ["machine": machine])
        case .machineLs: TaggedFields("machine.ls")
        case .sessionHistory(let since, let limit, let wave, let project, let task):
            TaggedFields("session.history", ["since": since, "limit": limit, "wave": wave, "project": project, "task": task])
        case .planList(let directory, let wave, let task, let all):
            TaggedFields("plan.list", ["directory": directory, "wave": wave, "task": task, "all": all])
        case .repoTracker(let directory): TaggedFields("repo.tracker", ["directory": directory])
        case .memoryLs(let directory, let args):
            TaggedFields("memory.ls", ["directory": directory, "args": args])
        case .workLinkResolve(let directory, let url):
            TaggedFields("work.link.resolve", ["directory": directory, "url": url])
        case .repoPath(let id): TaggedFields("repo.path", ["id": id])
        case .waveGraph(let directory, let wave):
            TaggedFields("wave.graph", ["directory": directory, "wave": wave])
        case .sessionRetention: TaggedFields("session.retention")
        case .machineDoctor: TaggedFields("machine.doctor")
        case .skillLs(let directory, let path): TaggedFields("skill.ls", ["directory": directory, "path": path])
        case .taskFilesWatch(let issue): TaggedFields("task.files.watch", ["issue": issue])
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
    case taskCreate(directory: String, requestID: String, title: String?, request: String?, wave: String?, parent: String?, graph: String?, session: String?, run: Bool)
    /// `children` nil refuses while the Task has open children.
    case taskComplete(directory: String, issue: String, children: TaskChildPolicy?)
    case taskReopen(directory: String, issue: String)
    case taskAbandon(directory: String, issue: String)
    case taskUpdate(directory: String, issue: String, notes: String?, rank: Int?)
    case taskClaim(directory: String, issue: String)
    case taskUnassign(directory: String, issue: String)
    case workComplete(work: WorkId, children: TaskChildPolicy?)
    case workReopen(work: WorkId)
    case workMove(work: WorkId, machine: String)
    /// Hold the Work behind its current Run.
    case runPause(work: WorkId, run: RunId, machine: String?)
    case runAdmit(RunAdmitRequest)
    case workAttend(work: WorkId, attended: Bool, machine: String?)
    case workAuto(work: WorkId, auto: Bool, reason: String?, machine: String?)
    case runAnswer(work: WorkId?, reply: CheckpointReplyRequest, machine: String? = nil)
    case steerRetract(steer: String, task: String?, machine: String? = nil)
    case workspaceSync(workspace: String)
    /// Start the Task run. Batch accepts breakpoint defaults for this run.
    case taskRun(directory: String, issue: String, graph: String?, from: String?, agent: String?, approve: Bool, atArrival: String?, decision: String?, reason: String?)
    case taskAutoOn(directory: String, issue: String)
    /// `lf task auto off <issue>`: turns the Task's auto setting off. `taskAutoOn` turns it on.
    case taskAutoOff(directory: String, issue: String)
    case taskPause(directory: String, issue: String)
    case taskInterrupt(directory: String, issue: String)
    case taskMove(directory: String, issue: String, wave: String?, machine: String?)
    case taskSave(directory: String, issue: String, path: String, revision: String, content: String)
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
    /// Start the Session's provider process as its own `lf` process, assigning nothing.
    /// The repository's conversation when it names no Session, Task or Wave.
    case sessionResume(directory: String, id: String?, task: String?, wave: String?, agent: String?)
    /// `task` names the Task the conversation belongs to; it is prepared where that Task runs.
    case sessionNew(directory: String, requestID: String, id: String, task: String?, agent: String?)
    case waveRename(directory: String, wave: String, name: String)
    case waveRemove(directory: String, wave: String, preview: Bool)
    case waveMachine(directory: String, wave: String, machine: String)
    case waveCreate(directory: String, wave: String, objective: String?)
    case waveSync(directory: String, wave: String)
    case flowCustomize(directory: String, name: String)
    /// Started detached and headless; the result is the Process carrying the run.
    case skillRun(directory: String, name: String, message: String?, agent: String?)
    /// Run from `/`, as the app's `lf` ran it.
    case desktopPortfolioSet(change: [String])
    case desktopDashboardQuery(directory: String, id: String, expression: String, revision: Int64?)
    case desktopDashboardPin(directory: String, id: String, revision: Int64)
    case desktopDashboardUnpin(directory: String, id: String, revision: Int64)
    case desktopDashboardRename(directory: String, id: String, name: String, revision: Int64)
    case desktopDashboardHide(directory: String, id: String, member: String)
    case desktopDashboardShow(directory: String, id: String, member: String)
    case desktopDashboardSlots(directory: String, id: String, revision: Int64, slots: String)
    case desktopDashboardMove(directory: String, board: String, member: String, destination: String, side: DropSide?)

    /// The envelope's `idempotency_key` for a change submitted under `requestID`.
    /// Creations, checkpoint answers and revision-checked saves carry their own
    /// identity or precondition, and the server refuses a key on them.
    func idempotencyKey(_ requestID: String) -> String? {
        switch self {
        case .taskCreate, .sessionNew, .taskSave, .runAnswer, .runAdmit: nil
        default: requestID
        }
    }

    /// The equivalent `lf` command where one exists, without its `--cwd`.
    public var argv: [String]? {
        switch self {
        case .workAttend, .workAuto, .runAnswer, .steerSend, .steerRetract, .workspaceSync, .sessionTurnFork:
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
        case .taskCreate(_, let requestID, let title, let request, let wave, let parent, let graph, let session, let run):
            var argv = ["task", "create", "--request-id", requestID]
            argv += argument("--title", title)
            argv += argument("--wave", wave)
            argv += argument("--parent", parent)
            argv += argument("--graph", graph)
            argv += argument("--session", session)
            if run { argv.append("--run") }
            argv.append("--json")
            if let request { argv += ["--", request] }
            return argv
        case .taskComplete(_, let issue, let children):
            return ["task", "complete", issue] + (children.map { ["--children", $0.rawValue] } ?? []) + ["--json"]
        case .taskReopen(_, let issue): return ["task", "reopen", issue, "--json"]
        case .taskAbandon(_, let issue): return ["task", "abandon", issue, "--json"]
        case .taskUpdate(_, let issue, let notes, let rank):
            return ["task", "update", issue] + (notes.map { ["--notes=\($0)"] } ?? [])
                + (rank.map { ["--rank=\($0)"] } ?? []) + ["--json"]
        case .taskClaim(_, let issue): return ["task", "claim", issue, "--json"]
        case .taskUnassign(_, let issue): return ["task", "unassign", issue, "--json"]
        case .workComplete(let work, let children):
            return ["work", "complete", work.rawValue] + (children.map { ["--children", $0.rawValue] } ?? []) + ["--json"]
        case .workReopen(let work): return ["work", "reopen", work.rawValue, "--json"]
        case .workMove(let work, let machine): return ["work", "move", work.rawValue, "--machine", machine, "--json"]
        case .runPause: return nil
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
        case .taskRun(_, let issue, let graph, let from, let agent, let approve, let arrival, let decision, let reason):
            var argv = (approve ? ["--batch"] : []) + argument("--agent", agent) + ["task", "run", issue]
            if let graph { argv.append(graph) }
            argv += argument("--from", from) + argument("--at-arrival", arrival)
            return argv + argument("--decision", decision) + argument("--reason", reason) + ["--json"]
        case .taskAutoOn(_, let issue): return ["--work", issue, "task", "auto", "on", "--json"]
        case .taskAutoOff(_, let issue): return ["task", "auto", "off", issue, "--json"]
        case .taskPause(_, let issue): return ["task", "pause", issue, "--json"]
        case .taskInterrupt(_, let issue): return ["task", "interrupt", issue, "--json"]
        case .taskMove(_, let issue, let wave, let machine):
            if let machine { return ["work", "move", issue, "--machine", machine, "--json"] }
            return ["work", "update", issue, "--parent", wave ?? "none", "--json"]
        case .taskSave(_, let issue, let path, let revision, _):
            return ["task", "save", issue, path, "--revision", revision, "--json"]
        case .sessionRename(let id, let name, _, _): return ["session", "rename", "--json", "--", id, name]
        case .sessionStatus(let id, let terminal, let agentProcess, let stream, let sequence, _):
            return ["session", "observe-status", "--json", id, "--terminal", terminal, "--stream", stream,
                    "--sequence", String(sequence)] + argument("--agent-process", agentProcess)
        case .sessionBind(let id, let task, let preview, _, _):
            return ["session", "bind", "--json", "--task", task] + (preview ? ["--dry-run"] : []) + ["--", id]
        case .sessionResume(_, let id, let task, let wave, let agent):
            var argv = argument("--agent", agent) + ["session", "resume"]
            if let id { argv.append(id) }
            argv += argument("--work", task ?? wave)
            if id == nil && task == nil && wave == nil { argv.append("--repository") }
            return argv + ["--prepare", "--json"]
        case .sessionNew(_, let requestID, let id, _, let agent):
            return argument("--agent", agent) + ["session", "restart", id, "--request-id", requestID, "--prepare", "--json"]
        case .waveRename, .waveRemove, .waveMachine, .waveCreate, .waveSync: return nil
        case .flowCustomize(_, let name): return ["flow", "customize", name, "--json"]
        case .desktopPortfolioSet(let change): return ["desktop", "portfolio"] + change + ["--json"]
        case .desktopDashboardQuery(_, let id, let expression, let revision):
            return ["desktop", "dashboard", "query"] + (revision.map { ["--revision=\($0)"] } ?? []) + ["--", id, expression]
        case .desktopDashboardPin(_, let id, let revision):
            return ["desktop", "dashboard", "pin", "--revision=\(revision)", "--", id]
        case .desktopDashboardUnpin(_, let id, let revision):
            return ["desktop", "dashboard", "unpin", "--revision=\(revision)", "--", id]
        case .desktopDashboardRename(_, let id, let name, let revision):
            return ["desktop", "dashboard", "rename", "--revision=\(revision)", "--", "query:" + id, name]
        case .desktopDashboardHide(_, let id, let member):
            return ["desktop", "dashboard", "hide", "query:\(id)/\(member)"]
        case .desktopDashboardShow(_, let id, let member):
            return ["desktop", "dashboard", "show", "query:\(id)/\(member)"]
        case .desktopDashboardSlots(_, let id, let revision, _):
            return ["desktop", "dashboard", "slots", "query:" + id, "--revision=\(revision)"]
        case .desktopDashboardMove(_, let board, let member, let destination, let side):
            return ["desktop", "dashboard", "move", "\(board)/\(member)", "--destination", destination]
                + argument("--side", side?.rawValue)
        }
    }

    /// `lf desktop portfolio <change>`'s words as Rust's `PortfolioCommand`, tagged by
    /// `action`: `folder [path]`, `manual`, `add|import <paths…>`, `remove <path>`.
    private static func portfolioChange(_ words: [String]) -> JSONValue {
        let action = words.first ?? ""
        let rest = Array(words.dropFirst())
        var fields: [String: JSONValue] = ["action": .string(action)]
        switch action {
        case "folder": fields["path"] = rest.first.map(JSONValue.string) ?? .null
        case "add", "import": fields["paths"] = .array(rest.map(JSONValue.string))
        case "remove": fields["path"] = rest.first.map(JSONValue.string) ?? .null
        default: break
        }
        return .object(fields)
    }

    /// The directory `argv` runs in; Rust's `--cwd`.
    public var cwd: String {
        tagged.fields.first { $0.key == "directory" }?.value as? String ?? "/"
    }

    public var input: String? {
        switch self {
        case .memoryAdd(_, _, let body), .memoryEdit(_, _, let body): body
        case .taskSave(_, _, _, _, let content): content
        case .sessionStatus(_, _, _, _, _, let records):
            (try? JSONEncoder().encode(records)).map { String(decoding: $0, as: UTF8.self) }
        case .desktopDashboardSlots(_, _, _, let slots): slots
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
        case .taskCreate(let directory, let requestID, let title, let request, let wave, let parent, let graph, let session, let run):
            TaggedFields("task.create", ["directory": directory, "request_id": requestID, "title": title,
                "request": request, "wave": wave, "parent": parent, "graph": graph, "session": session, "run": run])
        case .taskComplete(let directory, let issue, let children):
            TaggedFields("task.complete", ["directory": directory, "issue": issue, "children": children?.rawValue])
        case .taskReopen(let directory, let issue):
            TaggedFields("task.reopen", ["directory": directory, "issue": issue])
        case .taskAbandon(let directory, let issue):
            TaggedFields("task.abandon", ["directory": directory, "issue": issue])
        case .taskUpdate(let directory, let issue, let notes, let rank):
            TaggedFields("task.update", ["directory": directory, "issue": issue, "notes": notes, "rank": rank])
        case .taskClaim(let directory, let issue):
            TaggedFields("task.claim", ["directory": directory, "issue": issue])
        case .taskUnassign(let directory, let issue):
            TaggedFields("task.unassign", ["directory": directory, "issue": issue])
        case .workComplete(let work, let children):
            TaggedFields("work.complete", ["work_id": work, "children": children?.rawValue])
        case .workReopen(let work):
            TaggedFields("work.reopen", ["work_id": work])
        case .runPause(let work, let run, let machine):
            TaggedFields("run.pause", ["work_id": work, "run_id": run.rawValue, "stop": false, "machine": machine])
        case .workMove(let work, let machine):
            TaggedFields("work.move", ["work_id": work, "machine": machine])
        case .runAdmit(let request):
            TaggedFields("run.admit", ["creation_id": request.creationId,
                "work_id": request.workId, "machine": request.machine, "flow": request.flow, "from": request.from, "agent": request.agent,
                "approve": request.approve])
        case .taskRun(let directory, let issue, let graph, let from, let agent, let approve, let arrival, let decision, let reason):
            TaggedFields("task.run", ["directory": directory, "issue": issue, "graph": graph, "from": from, "agent": agent,
                                      "approve": approve, "at_arrival": arrival, "decision": decision, "reason": reason])
        case .taskAutoOn(let directory, let issue):
            TaggedFields("task.auto.on", ["directory": directory, "issue": issue])
        case .taskAutoOff(let directory, let issue):
            TaggedFields("task.auto.off", ["directory": directory, "issue": issue, "reason": String?.none])
        case .taskPause(let directory, let issue):
            TaggedFields("task.pause", ["directory": directory, "issue": issue])
        case .taskInterrupt(let directory, let issue):
            TaggedFields("task.interrupt", ["directory": directory, "issue": issue])
        case .taskMove(let directory, let issue, let wave, let machine):
            TaggedFields("task.move", ["directory": directory, "issue": issue, "wave": wave, "machine": machine])
        case .taskSave(let directory, let issue, let path, let revision, let content):
            TaggedFields("task.save", ["directory": directory, "issue": issue, "path": path,
                                       "revision": revision, "content": content])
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
        case .sessionResume(let directory, let id, let task, let wave, let agent):
            TaggedFields("session.resume", ["directory": directory, "id": id, "task": task, "wave": wave,
                                            "agent": agent])
        case .sessionNew(let directory, let requestID, let id, let task, let agent):
            TaggedFields("session.new", ["directory": directory, "request_id": requestID, "id": id, "task": task, "agent": agent])
        case .waveRename(let directory, let wave, let name):
            TaggedFields("wave.rename", ["directory": directory, "wave": wave, "name": name])
        case .waveRemove(let directory, let wave, let preview):
            TaggedFields("wave.remove", ["directory": directory, "wave": wave, "preview": preview])
        case .waveMachine(let directory, let wave, let machine):
            TaggedFields("wave.machine", ["directory": directory, "wave": wave, "machine": machine])
        case .waveCreate(let directory, let wave, let objective):
            TaggedFields("wave.create", ["directory": directory, "wave": wave, "objective": objective])
        case .waveSync(let directory, let wave):
            TaggedFields("wave.sync", ["directory": directory, "wave": wave])
        case .flowCustomize(let directory, let name):
            TaggedFields("flow.customize", ["directory": directory, "name": name])
        case .skillRun(let directory, let name, let message, let agent):
            TaggedFields("skill.run", ["directory": directory, "name": name, "message": message, "agent": agent])
        case .desktopPortfolioSet(let change):
            TaggedFields("desktop.portfolio.set", ["change": Self.portfolioChange(change)])
        case .desktopDashboardQuery(let directory, let id, let expression, let revision):
            TaggedFields("desktop.dashboard.query", ["directory": directory, "id": id, "expression": expression,
                                             "revision": revision])
        case .desktopDashboardPin(let directory, let id, let revision):
            TaggedFields("desktop.dashboard.pin", ["directory": directory, "id": id, "revision": revision])
        case .desktopDashboardUnpin(let directory, let id, let revision):
            TaggedFields("desktop.dashboard.unpin", ["directory": directory, "id": id, "revision": revision])
        case .desktopDashboardRename(let directory, let id, let name, let revision):
            TaggedFields("desktop.dashboard.rename", ["directory": directory, "id": id, "name": name, "revision": revision])
        case .desktopDashboardHide(let directory, let id, let member):
            TaggedFields("desktop.dashboard.hide", ["directory": directory, "id": id, "member": member])
        case .desktopDashboardShow(let directory, let id, let member):
            TaggedFields("desktop.dashboard.show", ["directory": directory, "id": id, "member": member])
        case .desktopDashboardSlots(let directory, let id, let revision, let slots):
            TaggedFields("desktop.dashboard.slots", ["directory": directory, "id": id, "revision": revision, "slots": slots])
        case .desktopDashboardMove(let directory, let board, let member, let destination, let side):
            TaggedFields("desktop.dashboard.move", ["directory": directory, "board": board, "member": member,
                                       "destination": destination, "side": side])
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
    private let observeWork: (@Sendable () async throws -> WorkObservation)?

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
        subscribeWork: (@Sendable () async throws -> WorkObservation)? = nil,
        run: @escaping RegistryRunner
    ) {
        self.runWithInput = runWithInput
        self.serve = serve ?? { query in
            guard let argv = query.argv else { throw RegistryQueryError("This read requires a Machine server") }
            if let input = query.input { return ReadOutput(try await runWithInput(argv, query.cwd, input)) }
            let output = try await run(argv, query.cwd)
            // These CLI commands print bare text. Their served reads return JSON strings.
            switch query {
            case .repoPath:
                let path = output.hasSuffix("\n") ? String(output.dropLast()) : output
                return ReadOutput(RawJSON(try JSONEncoder().encode(path)))
            case .sessionHistoryGet:
                return ReadOutput(RawJSON(try JSONEncoder().encode(output)))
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
        self.observeWork = subscribeWork
        self.observeRead = subscribeRead
    }

    public func viewPlan(expression: String?, repoPath: String) async throws -> WorkViewPlan {
        try await serve(.desktopViewGet(directory: repoPath, expression: expression)).decode(WorkViewPlan.self)
    }

    public func editDashboardQuery(id: String, expression: String, revision: Int64?, repoPath: String) async throws -> Dashboard {
        try Self.decode(Dashboard.self, from: await write(
            .desktopDashboardQuery(directory: repoPath, id: id, expression: expression, revision: revision)))
    }

    public func pinDashboard(id: String, pinned: Bool, revision: Int64, repoPath: String) async throws -> Dashboard {
        try Self.decode(Dashboard.self, from: await write(
            pinned ? .desktopDashboardPin(directory: repoPath, id: id, revision: revision)
                : .desktopDashboardUnpin(directory: repoPath, id: id, revision: revision)))
    }

    public func renameDashboard(id: String, name: String, revision: Int64, repoPath: String) async throws -> Dashboard {
        try Self.decode(Dashboard.self, from: await write(
            .desktopDashboardRename(directory: repoPath, id: id, name: name, revision: revision)))
    }

    /// Hide or show a Dashboard tile in its shared record; hiding keeps its place and mode.
    public func setDashboardTile(id: String, member: WorkWorkspaceKey, hidden: Bool, repoPath: String) async throws -> Dashboard {
        try Self.decode(Dashboard.self, from: await write(
            hidden ? .desktopDashboardHide(directory: repoPath, id: id, member: member.selector)
                : .desktopDashboardShow(directory: repoPath, id: id, member: member.selector)))
    }

    /// Nil restores the default slot layout.
    public func saveDashboardSlots(id: String, slots: DashboardSlotLayout?, revision: Int64, repoPath: String) async throws -> Dashboard {
        let input = String(decoding: try JSONEncoder().encode(slots), as: UTF8.self)
        return try Self.decode(Dashboard.self, from: await write(
            .desktopDashboardSlots(directory: repoPath, id: id, revision: revision, slots: input)))
    }

    /// Move `member`'s tile into `target`'s place in a saved Dashboard's order.
    public func reorderDashboard(id: String, member: WorkWorkspaceKey, to target: WorkWorkspaceKey, repoPath: String) async throws -> Dashboard {
        try Self.decode(Dashboard.self, from: await write(
            .desktopDashboardMove(directory: repoPath, board: "query:" + id, member: member.selector, destination: target.selector, side: nil)))
    }

    public func portfolio(_ arguments: [String] = []) async throws -> Portfolio {
        if arguments.isEmpty { return try await serve(.desktopPortfolio).decode(Portfolio.self) }
        return try Self.decode(Portfolio.self, from: await write(.desktopPortfolioSet(change: arguments)))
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

    /// Current Waves across the machine. The shared
    /// reader excludes historical registrations; callers only slice by repo.
    public func allWaves() async throws -> [Wave] {
        let stdout = try await serve(.waveList)
        let snapshots = try stdout.decode([WaveSnapshot].self)
        return snapshots.map { $0.toWave() }
    }

    /// One page of a Wave's closed Tasks, most recently closed first. The
    /// Wave's status carries only its open Tasks.
    public func closedTasks(wave: String, after: String? = nil, cwd: String) async throws -> ClosedTaskPage {
        try await serve(.taskList(directory: cwd, wave: wave, after: after)).decode(ClosedTaskPage.self)
    }

    /// One Wave's Project/Task work and recorded execution state.
    public func status(wave: String, cwd: String?) async throws
        -> WaveDetailSnapshot {
        // Without a repository the Wave resolves from `/`, where the app runs.
        try await serve(.wavePlan(directory: cwd ?? "/", wave: wave)).decode(WaveDetailSnapshot.self)
    }

    /// Refresh one Wave's planning from its tracker, or the repository's plan
    /// from its hub, retrying pending deliveries.
    public func syncPlanning(wave: String, cwd: String) async throws {
        _ = try await write(.waveSync(directory: cwd, wave: wave))
    }

    /// Register a named area and save its objective.
    public func addWave(name: String, objective: String? = nil, cwd: String) async throws -> WaveAdded {
        let objective = objective.flatMap { $0.isEmpty ? nil : $0 }
        return try Self.decode(WaveAdded.self, from: await write(.waveCreate(directory: cwd, wave: name, objective: objective)))
    }

    /// Rename a Wave while retaining its ID, Tasks and tracker links.
    /// The receipt's `summary` names anything left to finish.
    public func renameWave(wave: String, newName: String, cwd: String) async throws -> WaveRenamed {
        try Self.decode(WaveRenamed.self, from: await write(.waveRename(directory: cwd, wave: wave, name: newName)))
    }

    /// Remove a Wave, or preview the consequences.
    public func removeWave(name: String, preview: Bool, cwd: String) async throws -> WaveRemoval {
        try Self.decode(WaveRemoval.self, from: await write(.waveRemove(directory: cwd, wave: name, preview: preview)))
    }

    public func roadmap(wave: String? = nil) async throws -> RoadmapSnapshot {
        try await serve(
            .planList(directory: "/", wave: wave, task: nil, all: wave == nil)).decode(RoadmapSnapshot.self)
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

    /// Without a repository the Task resolves across every repository.
    public func taskDestination(issue: String, repo: String?) async throws -> RoadmapSnapshot {
        try await serve(
            .planList(directory: repo ?? "/", wave: nil, task: issue, all: repo == nil)).decode(RoadmapSnapshot.self)
    }

    public func repositoryPlan(cwd: String) async throws -> RepositoryPlan {
        try await serve(.repoTracker(directory: cwd)).decode(RepositoryPlan.self)
    }

    public func localMachineId() async throws -> String {
        struct MachineIdentity: Decodable { let id: String }
        return try await serve(.machineSelf).decode(MachineIdentity.self).id
    }

    /// Whether this transport keeps a workspace current by itself. Without one,
    /// a caller reads once and shows that reading until it asks again.
    public var streamsWork: Bool { observeWork != nil }

    public func subscribeWork() async throws -> WorkObservation {
        guard let observeWork else {
            throw RegistryQueryError("Work observation is unavailable on this transport")
        }
        return try await observeWork()
    }

    /// Durable Work facts across creation, Session history, PR lifecycle, and Steers.
    /// Filters are composed by `lf` before its bounded presentation window.
    public func workActivity(
        since: String = "7d",
        limit: Int = 50,
        wave: String? = nil,
        project: String? = nil,
        task: String? = nil
    ) async throws -> WorkActivitySnapshot {
        try await serve(
            .sessionHistory(since: since, limit: limit, wave: wave, project: project, task: task)).decode(WorkActivitySnapshot.self)
    }

    // Task content reads and saves address the Task by issue and run outside its
    // checkout, so a Desktop poll is never counted as the Task's execution.

    /// Files changed by one Task, classified across commits, index, worktree,
    /// and untracked state relative to the Task's recorded base.
    public func taskChanges(issue: String, base: String = "parent", head: String? = nil) async throws -> TaskChangesSnapshot {
        try await serve(.taskChanges(issue: issue, base: base, head: head)).decode(TaskChangesSnapshot.self)
    }

    /// One Task's screen, from wherever the Task runs: there its current
    /// Session is the Task's saved primary.
    public func taskDetail(issue: String) async throws -> TaskDetail {
        try await serve(.taskDetail(directory: "/", issue: issue)).decode(TaskDetail.self)
    }

    /// Planning and local spend, without the Machine's Workspace or Run.
    public func workDetail(_ work: String) async throws -> WorkDetail {
        try await serve(.workShow(work: work)).decode(WorkDetail.self)
    }

    /// The Work `selector` names in the checkout at `directory`. A name is not an
    /// ID, so `lf` resolves it there.
    public func workDetail(selector: String, directory: String) async throws -> WorkDetail {
        try Self.decode(WorkDetail.self, from: await run(["work", "show", selector, "--json"], directory))
    }

    /// After a lost reply, resubmit the exact request to the same Machine.
    /// The body identifies the admission. Its answer describes the Run now.
    public func admitRun(_ request: RunAdmitRequest) async throws -> RunAdmitResult {
        try await Self.decode(RunAdmitResult.self, from: write(.runAdmit(request)))
    }

    public func sessionHistoryText(id: String) async throws -> String {
        try await serve(.sessionHistoryGet(id: id)).decode(String.self)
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

    /// One store-driven reading keeps position, readiness and run history
    /// together, from wherever the Task runs.
    public func subscribeTask(task: String) throws -> LineSubscription {
        try subscribe(.taskGet(directory: "/", issue: task))
    }

    /// The Task's checkout revision after each change, wherever the Task runs.
    public func watchTaskFiles(issue: String) throws -> LineSubscription {
        try subscribe(.taskFilesWatch(issue: issue))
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

    /// New Task: Rust files the request in `wave` (nil files it in the
    /// repository). With `run` it also admits its conversation with the request
    /// as the first turn and returns once both are recorded; the conversation
    /// makes the checkout and starts the Graph. Without, the Task is filed
    /// unstarted and nothing runs.
    public func createTask(request: String, wave: String?, graph: String?, run: Bool, cwd: String?, requestID: String = UUID().uuidString) async throws -> TaskCreated {
        try Self.decode(TaskCreated.self, from: await write(.taskCreate(directory: cwd ?? "/", requestID: requestID,
            title: nil, request: request, wave: wave, parent: nil, graph: graph, session: nil, run: run)))
    }

    /// The graph a new Task in `wave`, or the repository when nil, would take up.
    public func waveGraph(wave: String?, cwd: String?) async throws -> WaveGraph {
        try await serve(.waveGraph(directory: cwd ?? "/", wave: wave)).decode(WaveGraph.self)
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

    /// Move a Task to `machine` through `lf task move --machine`, or set your
    /// Machine for a Wave through `lf set machine`.
    public func useMachine(_ machine: String, for target: WorkMachineTarget, cwd: String?) async throws {
        switch target {
        case .task(let issue): _ = try await write(.taskMove(directory: cwd ?? "/", issue: issue, wave: nil, machine: machine))
        case .wave(let id): _ = try await write(.waveMachine(directory: cwd ?? "/", wave: id, machine: machine))
        }
    }


    /// Complete Task-attributed Session input/provider history. Read-only; querying
    /// an unstarted Task neither prepares nor starts it.
    public func taskHistory(task: String) async throws -> [SessionHistory] {
        try await usage(days: 0, task: task)
    }

    /// What each recorded step's submitted input was made of, oldest first,
    /// with Task totals. Read-only, from retained local captures.
    public func taskContext(task: String) async throws -> ContextReport {
        try await serve(.taskContext(task: task)).decode(ContextReport.self)
    }

    public func updateTaskDirective(id: String, text: String, cwd: String) async throws {
        _ = try await write(.taskUpdate(directory: cwd, issue: id, notes: text, rank: nil))
    }

    /// `lf task update <issue> --rank=<rank>`: the Task's position in its Project,
    /// from 0; Rust renumbers its siblings and moves it in Linear.
    public func rankTask(issue: String, rank: Int, cwd: String) async throws {
        _ = try await write(.taskUpdate(directory: cwd, issue: issue, notes: nil, rank: rank))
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

    /// One Task's complete patch, or the patch for a selected changed file.
    public func taskDiff(
        issue: String,
        path: String?,
        base: String = "parent",
        head: String? = nil,
        draft: String? = nil
    ) async throws -> TaskDiffSnapshot {
        try await serve(.taskDiff(issue: issue, path: path, base: base, head: head, draft: draft)).decode(TaskDiffSnapshot.self)
    }

    public func taskSymbols(issue: String, name: String, path: String? = nil) async throws -> TaskSymbols {
        try await serve(.taskFilesSymbols(issue: issue, name: name, path: path)).decode(TaskSymbols.self)
    }

    public func taskGrep(issue: String, query: String, wholeWord: Bool) async throws -> TaskGrepResults {
        try await serve(.taskFilesGrep(issue: issue, query: query, wholeWord: wholeWord)).decode(TaskGrepResults.self)
    }

    public func taskFind(issue: String, query: String? = nil, limit: UInt? = nil) async throws -> TaskFileInventory {
        try await serve(.taskFilesFind(issue: issue, query: query, limit: limit)).decode(TaskFileInventory.self)
    }

    /// One page of a checkout directory's immediate entries, directories first;
    /// `cursor` is the previous page's `nextCursor`. The empty path is the root.
    public func taskFiles(issue: String, directory: String, cursor: String? = nil, showIgnored: Bool = false) async throws -> TaskDirectory {
        try await serve(.taskFiles(issue: issue, path: directory.isEmpty ? "." : directory,
                                   cursor: cursor, showIgnored: showIgnored)).decode(TaskDirectory.self)
    }

    /// One file of the Task worktree, or its read-only version at commit `at`
    /// (`parent`, `head` or a resolved SHA). With `maxBytes`, larger files
    /// return size and state without their content.
    public func taskFile(
        issue: String,
        path: String,
        at: String? = nil,
        maxBytes: UInt64? = nil
    ) async throws -> TaskFileSnapshot {
        try await serve(.taskFile(issue: issue, path: path, at: at, maxBytes: maxBytes)).decode(TaskFileSnapshot.self)
    }

    public func saveTaskFile(issue: String, path: String, revision: String,
                             content: String) async throws -> TaskFileSave {
        let stdout = try await write(.taskSave(directory: "/", issue: issue, path: path,
                                               revision: revision, content: content))
        return try Self.decode(TaskFileSave.self, from: stdout)
    }

    /// One bounded page, ordered by stable Session identity; naming a Task
    /// reads its Sessions wherever it runs.
    public func sessionPage(includingHeadless: Bool = false, after: String? = nil,
                            cwd: String? = nil, task: String? = nil) async throws -> SessionPage {
        try await serve(
            .sessionList(directory: cwd ?? "/", headless: includingHeadless, after: after, limit: 100, task: task)).decode(SessionPage.self)
    }

    /// The repository or Wave's retained conversation, created when missing.
    public func ensurePrimarySession(wave: String? = nil, cwd: String) async throws -> SessionRecord {
        try Self.decode(SessionRecord.self, from: await write(
            .sessionResume(directory: cwd, id: nil, task: nil, wave: wave, agent: nil)))
    }

    /// The Task's ongoing conversation, created when missing.
    public func prepareTaskSession(issue: String, cwd: String?) async throws -> SessionRecord {
        try Self.decode(SessionRecord.self, from: await write(
            .sessionResume(directory: cwd ?? "/", id: nil, task: issue, wave: nil, agent: nil)))
    }

    /// Prepare without launching; `open_argv` views a held terminal, resumes an
    /// ended Session, or takes over a native client. Naming the Session's Task or
    /// Wave as `work` makes its `open_argv` resume managed.
    public func prepareSession(
        id: String,
        work: WorkReference? = nil,
        cwd: String? = nil
    ) async throws -> SessionRecord {
        try Self.decode(SessionRecord.self, from: await write(
            .sessionResume(directory: cwd ?? "/", id: id,
                           task: work?.kind == .task ? work?.id : nil,
                           wave: work?.kind == .wave ? work?.id : nil,
                           agent: nil)))
    }

    /// Give one Session a human-assigned name and return the authoritative
    /// record. The durable Session ID selects the conversation or Graph boundary.
    public func renameSession(
        id: String,
        name: String
    ) async throws -> SessionRecord {
        let stdout = try await write(.sessionRename(id: id, name: name, work: nil, machine: nil))
        return try Self.decode(SessionRecord.self, from: stdout)
    }

    /// Restart the conversation on a fresh provider thread seeded with what the
    /// last thread knew; the same Session keeps its history. A Task as `work`
    /// restarts it where that Task runs.
    public func resetSession(
        _ session: SessionRecord,
        work: WorkReference?,
        agent: String?,
        cwd: String?,
        requestID: String = UUID().uuidString
    ) async throws -> SessionRecord {
        try Self.decode(SessionRecord.self, from: await write(
            .sessionNew(directory: cwd ?? "/", requestID: requestID, id: session.id,
                        task: work?.kind == .task ? work?.id : nil, agent: agent)))
    }

    /// Create a Task around the selected conversation without launching work.
    public func createTaskFromSession(id: String, title: String, cwd: String?, requestID: String = UUID().uuidString) async throws -> TaskCreateReceipt.CreatedTask {
        try Self.decode(TaskCreateReceipt.self, from: await write(
            .taskCreate(directory: cwd ?? "/", requestID: requestID, title: title, request: nil, wave: nil, parent: nil, graph: nil, session: id, run: false))).task
    }

    public func previewSessionBinding(id: String, task: String) async throws -> SessionBindingPreview {
        try Self.decode(SessionBindingPreview.self, from: await write(.sessionBind(id: id, task: task, preview: true, work: nil, machine: nil)))
    }

    public func forkTurn(session: String, task: String?, machine: String?, afterOID: String) async throws -> TurnFork {
        try Self.decode(TurnFork.self, from: await write(
            .sessionTurnFork(session: session, afterOID: afterOID, task: task, machine: machine)))
    }

    public func bindSession(id: String, taskId: String) async throws -> SessionRecord {
        let stdout = try await write(.sessionBind(id: id, task: taskId, preview: false, work: nil, machine: nil))
        return try Self.decode(SessionRecord.self, from: stdout)
    }


    /// Direct provider-authored usage from retained Session history, optionally
    /// drilled through the shared Wave → Project → Task attribution.
    public func usage(
        days: Int = 30,
        wave: String? = nil,
        project: String? = nil,
        task: String? = nil
    ) async throws -> [SessionHistory] {
        try await serve(
            .sessionUsage(days: days, wave: wave, project: project, task: task)).decode([SessionHistory].self)
    }

    /// How much Session history providers still keep, and what they remove next.
    /// Mirrors Rust `RetentionSummary`.
    public func retention() async throws -> RetentionSummary {
        try await serve(.sessionRetention).decode(RetentionSummary.self)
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

/// The graph a scope's new Tasks take up, resolved
/// in Rust through your, the Wave's and the repository's `graph:`, then `code`.
/// The repository scope has no Wave.
public struct WaveGraph: Decodable, Sendable, Hashable {
    public struct Default: Decodable, Sendable, Hashable {
        public let name: String
        /// `builtin`, `repository`, `personal`, `environment` or `command_line`
        public let source: String
    }
    public let waveId: String?
    public let wave: String?
    public let `default`: Default

    enum CodingKeys: String, CodingKey {
        case wave, `default`
        case waveId = "wave_id"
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

/// The Work a Machine control reads and sets: a started Task or a Wave.
public enum WorkMachineTarget: Sendable, Hashable {
    case task(issue: String)
    case wave(id: String)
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

/// `lf task list --done --json`: closed Tasks and the Task to continue after.
public struct ClosedTaskPage: Decodable, Sendable, Hashable {
    public let tasks: [RoadmapTask]
    public let next: String?
}

public struct RoadmapSnapshot: Decodable, Sendable, Hashable {
    public let generatedAt: String
    public let waves: [WaveRoadmap]
    /// Every Task once; each names its Wave.
    public let tasks: WorkEvidence<RoadmapTask>

    enum CodingKeys: String, CodingKey {
        case waves, tasks
        case generatedAt = "generated_at"
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        generatedAt = try container.decode(String.self, forKey: .generatedAt)
        let tasks = try container.decode(WorkEvidence<RoadmapTask>.self, forKey: .tasks)
        self.tasks = tasks
        var list = try container.nestedUnkeyedContainer(forKey: .waves)
        var waves: [WaveRoadmap] = []
        while !list.isAtEnd {
            waves.append(try WaveRoadmap(from: list.superDecoder(), roadmapTasks: tasks))
        }
        self.waves = waves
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

/// Desktop Wave plan. Mirrors Rust `WaveDetailSnapshot` without
/// reshaping or dropping fields, so every Wave surface starts from one reading.
public struct WaveDetailSnapshot: Decodable, Sendable {
    public let wave: WaveSnapshot
    /// The Wave's one Project; nil when the Wave has made none yet.
    public let project: WorkReading<ProjectPlanningSnapshot?>
    public let tasks: WorkEvidence<RoadmapTask>
    public let history: WorkEvidence<SessionHistory>

    public var workMap: WaveWorkMap {
        WaveWorkMap(objective: wave.goal, project: project, tasks: tasks)
    }

    enum CodingKeys: String, CodingKey {
        case wave, project, tasks, history
    }
}

public struct SessionOrigin: Decodable, Sendable, Hashable {
    public let machineId: String
    public let label: String?
    public var name: String { label ?? machineId }

    enum CodingKeys: String, CodingKey {
        case machineId = "machine_id", label
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        machineId = try c.decode(String.self, forKey: .machineId)
        label = try c.decode(String?.self, forKey: .label)
    }
}

/// Read-only history beneath a conversation's captured input; not a resumable Run.
public struct SessionHistory: Decodable, Sendable, Identifiable, Hashable {
    public var id: String {
        let source = origin.map { "\($0.machineId):" } ?? ""
        if let captured { return "\(source)\(sessionId):\(captured)" }
        if case .nativeTurn(let thread, let turn, _, _) = providers.first?.reference {
            return "\(source)\(sessionId):\(thread.rawValue):\(turn)"
        }
        return source + sessionId
    }
    public let origin: SessionOrigin?
    public let sessionId: String
    public let captured: Int?
    public let artifactKey: String?
    public let callerArtifactKey: String?
    public let taskPrId: String?
    public let repo: String?
    public let worktree: String?
    public let taskId: String?
    public let waveId: String?
    public let taskIdentifier: String?
    public let workSource: String?
    public let waveName: String?
    public let skill: String?
    /// SHA-256 of the resolved skill text the run launched with.
    public let skillVersion: String?
    public let observedAt: Int
    public let firstProviderAttemptAt: Int?
    public let recordedOutcome: String?
    public let recordedAt: Int?
    public let providers: [ProviderHistory]
    public let usage: SessionUsage
    public let evidenceGaps: Int
    public let harness: String
    public let model: String?
    public let surface: String

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        origin = try c.decode(SessionOrigin?.self, forKey: .origin)
        sessionId = try c.decode(String.self, forKey: .sessionId)
        captured = try c.decodeIfPresent(Int.self, forKey: .captured)
        artifactKey = try c.decodeIfPresent(String.self, forKey: .artifactKey)
        callerArtifactKey = try c.decodeIfPresent(String.self, forKey: .callerArtifactKey)
        taskPrId = try c.decodeIfPresent(String.self, forKey: .taskPrId)
        repo = try c.decodeIfPresent(String.self, forKey: .repo)
        worktree = try c.decodeIfPresent(String.self, forKey: .worktree)
        taskId = try c.decodeIfPresent(String.self, forKey: .taskId)
        waveId = try c.decodeIfPresent(String.self, forKey: .waveId)
        taskIdentifier = try c.decodeIfPresent(String.self, forKey: .taskIdentifier)
        workSource = try c.decodeIfPresent(String.self, forKey: .workSource)
        waveName = try c.decodeIfPresent(String.self, forKey: .waveName)
        skill = try c.decodeIfPresent(String.self, forKey: .skill)
        skillVersion = try c.decodeIfPresent(String.self, forKey: .skillVersion)
        observedAt = try c.decode(Int.self, forKey: .observedAt)
        firstProviderAttemptAt = try c.decodeIfPresent(Int.self, forKey: .firstProviderAttemptAt)
        recordedOutcome = try c.decodeIfPresent(String.self, forKey: .recordedOutcome)
        recordedAt = try c.decodeIfPresent(Int.self, forKey: .recordedAt)
        providers = try c.decode([ProviderHistory].self, forKey: .providers)
        usage = try c.decode(SessionUsage.self, forKey: .usage)
        evidenceGaps = try c.decode(Int.self, forKey: .evidenceGaps)
        harness = try c.decode(String.self, forKey: .harness)
        model = try c.decodeIfPresent(String.self, forKey: .model)
        surface = try c.decode(String.self, forKey: .surface)
    }

    public var status: String {
        if !providers.isEmpty {
            return providers.map { record in
                switch record.reference {
                case .nativeTurn: return record.outcome ?? "Unknown"
                case .recordedAttempt: return "Recorded \(record.outcome ?? "unknown")"
                }
            }.joined(separator: " → ")
        }
        return recordedOutcome.map { "Recorded \($0)" } ?? "Unknown"
    }

    public var workLabel: String {
        if providers.contains(where: { $0.taskId != taskId || $0.waveId != waveId }) {
            return "Mixed/unknown · see provider history"
        }
        if let taskId { return "task/\(taskIdentifier ?? taskId)" }
        if let waveId { return "wave/\(waveName ?? waveId)" }
        return "—"
    }

    enum CodingKeys: String, CodingKey {
        case origin, repo, worktree, skill, providers, usage, harness, model, surface
        case captured
        case sessionId = "session_id", artifactKey = "artifact_key", callerArtifactKey = "caller_artifact_key"
        case taskPrId = "task_pr_id", taskId = "task_id", waveId = "wave_id"
        case taskIdentifier = "task_identifier", waveName = "wave_name", workSource = "work_source"
        case skillVersion = "skill_version"
        case observedAt = "observed_at", firstProviderAttemptAt = "first_provider_attempt_at"
        case recordedOutcome = "recorded_outcome", recordedAt = "recorded_at", evidenceGaps = "evidence_gaps"
    }
}

public struct ProviderHistory: Decodable, Sendable, Hashable {
    public let reference: ProviderHistoryReference
    public let lfProcessId: String?
    public let taskId: String?
    public let waveId: String?
    public let startedAt: Int?
    public let completedAt: Int?
    public let outcome: String?
    public let usage: SessionUsage
    enum CodingKeys: String, CodingKey {
        case reference, outcome, usage
        case lfProcessId = "lf_process_id", taskId = "task_id", waveId = "wave_id"
        case startedAt = "started_at", completedAt = "completed_at"
    }
}

public enum ProviderHistoryReference: Decodable, Sendable, Hashable {
    case nativeTurn(thread: AgentSessionId, turn: String, startSeq: Int?, completionSeq: Int?)
    case recordedAttempt(captured: Int, attemptKey: String)
    private enum Keys: String, CodingKey {
        case kind, thread, turn
        case startSeq = "start_seq", completionSeq = "completion_seq"
        case captured, attemptKey = "attempt_key"
    }
    private enum Kind: String, Decodable { case nativeTurn = "native_turn", recordedAttempt = "recorded_attempt" }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        switch try c.decode(Kind.self, forKey: .kind) {
        case .nativeTurn:
            self = .nativeTurn(thread: try c.decode(AgentSessionId.self, forKey: .thread),
                turn: try c.decode(String.self, forKey: .turn),
                startSeq: try c.decodeIfPresent(Int.self, forKey: .startSeq),
                completionSeq: try c.decodeIfPresent(Int.self, forKey: .completionSeq))
        case .recordedAttempt:
            self = .recordedAttempt(captured: try c.decode(Int.self, forKey: .captured),
                attemptKey: try c.decode(String.self, forKey: .attemptKey))
        }
    }
}

public struct SessionUsage: Decodable, Sendable, Hashable {
    public let streams: Int
    public let finalStreams: Int
    public let gaps: Int
    public let inputTokens: Int?
    public let outputTokens: Int?
    public let totalInputTokens: Int?
    public let peakInputTokens: Int?
    public let contextWindowTokens: Int?
    public let reasoningTokens: Int?
    public let cacheReadTokens: Int?
    public let cacheWriteTokens: Int?
    public let costUsd: Double?

    enum CodingKeys: String, CodingKey {
        case streams, gaps
        case finalStreams = "final_streams"
        case inputTokens = "input_tokens"
        case outputTokens = "output_tokens"
        case totalInputTokens = "total_input_tokens"
        case peakInputTokens = "peak_input_tokens"
        case contextWindowTokens = "context_window_tokens"
        case reasoningTokens = "reasoning_tokens"
        case cacheReadTokens = "cache_read_tokens"
        case cacheWriteTokens = "cache_write_tokens"
        case costUsd = "cost_usd"
    }
}

/// One source of a step's submitted input. `tokens` is nil when the record
/// cannot measure it; that is never zero.
public struct ContextSourceUsage: Decodable, Sendable, Hashable {
    public let source: String
    public let tokens: Int?
    public let count: Int?
    public let authors: [String]
    public let budgetTokens: Int?
    public let overBudget: Bool

    enum CodingKeys: String, CodingKey {
        case source, tokens, count, authors
        case budgetTokens = "budget_tokens"
        case overBudget = "over_budget"
    }
}

public struct StepContext: Decodable, Sendable, Hashable {
    public let input: String
    public let sessionId: String
    public let skill: String?
    public let harness: String
    public let observedAt: Int
    public let sources: [ContextSourceUsage]
    public let assembledTokens: Int?
    public let firstRequestTokens: Int?
    public let peakRequestTokens: Int?
    public let gaps: [String]

    enum CodingKeys: String, CodingKey {
        case input, skill, harness, sources, gaps
        case sessionId = "session_id"
        case observedAt = "observed_at"
        case assembledTokens = "assembled_tokens"
        case firstRequestTokens = "first_request_tokens"
        case peakRequestTokens = "peak_request_tokens"
    }
}

public struct ContextReport: Decodable, Sendable, Hashable {
    public let steps: [StepContext]
    public let totals: [ContextSourceUsage]
}

/// `lf machine doctor --retention --json`. Mirrors Rust `RetentionSummary` exactly.
public struct RetentionSummary: Codable, Sendable, Equatable {
    public let generatedAt: Int64
    public let sessions: Int
    public let harnesses: [HarnessRetention]
    public let groups: [RetentionGroup]
    public let nextExpiries: [ExpiringSession]
    public let expiringWithinWeek: Int
    public let homes: [HomeRetention]

    enum CodingKeys: String, CodingKey {
        case sessions, harnesses, groups, homes
        case generatedAt = "generated_at"
        case nextExpiries = "next_expiries"
        case expiringWithinWeek = "expiring_within_week"
    }
}

public struct HarnessRetention: Codable, Sendable, Equatable, Identifiable {
    public var id: String { harness }

    public let harness: String
    public let provider: Int
    public let facts: Int
    public let unknown: Int
    public let nextExpiry: Int64?

    enum CodingKeys: String, CodingKey {
        case harness, provider, facts, unknown
        case nextExpiry = "next_expiry"
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(harness, forKey: .harness)
        try container.encode(provider, forKey: .provider)
        try container.encode(facts, forKey: .facts)
        try container.encode(unknown, forKey: .unknown)
        try container.encode(nextExpiry, forKey: .nextExpiry)
    }
}

public enum RetentionState: String, Codable, Sendable, Equatable {
    case provider, facts, unknown
}

public enum AgeBucket: String, Codable, Sendable, Equatable {
    case underWeek = "under_week"
    case underMonth = "under_month"
    case underQuarter = "under_quarter"
    case older
}

public struct RetentionGroup: Codable, Sendable, Equatable {
    public let harness: String
    public let account: String?
    public let age: AgeBucket
    public let state: RetentionState
    public let sessions: Int

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(harness, forKey: .harness)
        try container.encode(account, forKey: .account)
        try container.encode(age, forKey: .age)
        try container.encode(state, forKey: .state)
        try container.encode(sessions, forKey: .sessions)
    }

    enum CodingKeys: String, CodingKey {
        case harness, account, age, state, sessions
    }
}

public struct ExpiringSession: Codable, Sendable, Equatable, Identifiable {
    public var id: String { sessionID }

    public let sessionID: String
    public let title: String
    public let harness: String
    public let account: String?
    public let after: Int64

    enum CodingKeys: String, CodingKey {
        case title, harness, account, after
        case sessionID = "session_id"
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(sessionID, forKey: .sessionID)
        try container.encode(title, forKey: .title)
        try container.encode(harness, forKey: .harness)
        try container.encode(account, forKey: .account)
        try container.encode(after, forKey: .after)
    }
}

/// How long a provider keeps transcripts in one home. Mirrors Rust `ExpiryPolicy`.
public enum ExpiryPolicy: Codable, Sendable, Equatable {
    /// Claude removes conversations idle longer than `cleanupPeriodDays`.
    case claudeCleanup(days: Int, settings: String?)
    case kept

    enum CodingKeys: String, CodingKey {
        case kind, days, settings
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        switch try container.decode(String.self, forKey: .kind) {
        case "claude_cleanup":
            self = .claudeCleanup(
                days: try container.decode(Int.self, forKey: .days),
                settings: try container.decodeNil(forKey: .settings)
                    ? nil : try container.decode(String.self, forKey: .settings)
            )
        case "kept":
            self = .kept
        case let kind:
            throw DecodingError.dataCorruptedError(
                forKey: .kind, in: container, debugDescription: "unknown expiry policy \(kind)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case let .claudeCleanup(days, settings):
            try container.encode("claude_cleanup", forKey: .kind)
            try container.encode(days, forKey: .days)
            try container.encode(settings, forKey: .settings)
        case .kept:
            try container.encode("kept", forKey: .kind)
        }
    }
}

public struct HomeRetention: Codable, Sendable, Equatable, Identifiable {
    public var id: String { "\(harness):\(home)" }

    public let harness: String
    public let home: String
    public let policy: ExpiryPolicy
    public let transcripts: Int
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
