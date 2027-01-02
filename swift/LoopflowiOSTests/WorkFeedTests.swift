import Foundation
@testable import Loopflow
@testable import LoopflowDesign
import SwiftUI
import ViewInspector
import XCTest
@testable import LoopflowiOS
@testable import LoopflowMobile

extension MachineMenu {
    static var fixture: Self { Self(themeProblem: nil, changeAddress: {}, forget: {}) }
}

extension WorkFeed {
    var liveMachines: Set<String> {
        Set(machines.compactMap { $0.value.stateReach.isLive ? $0.key : nil })
    }
}

/// A Machine that speaks the server protocol from memory: it welcomes the phone,
/// reports `LOO-1`…`LOO-3` plus `LOO-4` in a set-aside repository, and holds
/// every write unanswered or refuses it.
actor HeldServer: ServerCarrier {
    private nonisolated let machineID: String
    private var works: [[String: Any]]
    private var executions: [[String: Any]]
    private enum Peer {
        case online([String: Any])
        case offline
    }
    private var peer: Peer? {
        didSet {
            for (id, kind) in listReaders where kind == "machines.state" {
                listReading(id, kind: kind, answers: nil)
            }
        }
    }
    private var peerPlanning = 4
    private var answered = false
    private(set) var checkpointWrites = 0
    private var listReaders: [String: String] = [:]
    private var transcripts: [String: SessionTranscriptPage] = [:]
    private var turnDiffs: [[String: Any]] = []
    private var theme: RawJSON?
    private var supportsContinuity = false
    private var workLinks: [String: JSONValue] = [:]
    private(set) var requestCounts: [String: Int] = [:]
    private(set) var completionReads: [JSONValue] = []
    private var completion: [String: Any]?
    private(set) var reviewReads: [JSONValue] = []
    private var retainedHTML: String?
    func showRetainedPage(_ html: String) { retainedHTML = html }
    private var briefFailure: String?
    private var waitingFailure: FailureText?
    private var archivePaths: [String] = []
    private var archiveSource: ArchiveSource = .live

    enum ArchiveSource { case live, cached, peer, unavailable }

    func failBriefAndWaiting(brief: String, waiting: FailureText) {
        briefFailure = brief
        waitingFailure = waiting
    }

    func showArchive(foundAt: [String], source: ArchiveSource) {
        archivePaths = foundAt
        archiveSource = source
    }

    func setPeerOnline(_ online: Bool, attended: Bool? = nil) {
        var execution = executions[0]
        if let attended { execution["attended"] = attended }
        peer = online ? .online(execution) : .offline
    }

    func confirmPeerUnattend() throws {
        let id = try XCTUnwrap(heldWrites.first)
        heldWrites.removeFirst()
        peerPlanning += 1
        var execution = executions[0]
        execution["attended"] = false
        deliver(["type": "response", "id": id, "trace_id": "fixture",
                 "result": ["machine_id": "mini", "execution": execution] as [String: Any],
                 "revisions": ["planning": peerPlanning]])
        peer = .online(execution)
    }

    private(set) var fileReads: [(path: String, maxBytes: Int?)] = []

    private(set) var turnDiffReads: [JSONValue] = []
    private(set) var patchReads: [JSONValue] = []
    private var terminalTicket: Bool
    private(set) var sessionOpens: [JSONValue] = []
    private var openErrors: [String] = []

    func refuseSessionOpens(_ errors: [String]) {
        terminalTicket = false
        openErrors = errors
    }
    private var transcriptReaders: [String: String] = [:]
    private var deliveryReaders: [String: String] = [:]
    private var outgoing: [Data] = []
    private var receiving: CheckedContinuation<Data?, any Error>?
    private(set) var writes: [String] = []
    private(set) var heldWrites: [String] = []
    /// Each keyed write's operation, in order.
    private(set) var commands: [JSONValue] = []
    private(set) var sessionSteers: [JSONValue] = []
    private(set) var sessionImageSaves: [JSONValue] = []
    private(set) var terminalOperations: [String] = []
    private(set) var readingHandoffs: [JSONValue] = []
    private(set) var subscriptions: [String] = []
    private(set) var transcriptSubscriptions: [JSONValue] = []
    private var refusal: (sentence: String, code: String, machine: String?)?
    private var missingCheckout: String?
    private var unconfirmed: UUID?

    func inspectCreation(_ id: UUID) { unconfirmed = id }

    private var truncatedHunk: String?
    func showTruncatedHunk(_ hunk: String) { truncatedHunk = hunk }

    static let changedPath = "src/changed.swift"
    private static let changedLines = (4...100).map { "    case step\($0)" }
    static let repository = "repo_fixture"
    static let archive = "repo_archive"
    static let run = "run_00000000000040008000000000000001"
    static func task(_ number: Int) -> String { "task_fixture_\(number)" }

    /// `openChildren[i]` open children under `LOO-<i + 1>`. `placement` is the
    /// Machine and checkout running `LOO-1`.
    init(machineID: String, paused: Bool = false, openChildren: [Int: Int] = [:],
         placement: (machine: String, path: String)? = nil, terminalTicket: Bool = false,
         run: String? = nil, attended: Bool = false, pullRequest: String? = nil,
         leadingRepository: (name: String, titles: [String])? = nil) throws {
        self.machineID = machineID
        self.terminalTicket = terminalTicket
        var works = [Self.work(Self.repository, parent: nil, title: "fixture", kind: .repository)]
        var executions: [[String: Any]] = []
        for (index, title) in ["Session input study", "Review a change", "Session unavailable"].enumerated() {
            let number = index + 1
            works.append(Self.work(Self.task(number), parent: Self.repository, title: title, identifier: "LOO-\(number)",
                                   owner: number == 1 ? placement?.machine ?? machineID : machineID))
            for child in 0..<(openChildren[index] ?? 0) {
                works.append(Self.work("task_child_\(number)_\(child)", parent: Self.task(number), title: "Child",
                                       kind: .area))
            }
            executions.append(Self.execution(
                number, status: paused ? "stopped" : number == 1 ? "working" : "idle",
                session: number < 3 ? "session_fixture_\(number)" : nil,
                workspace: (number == 1 ? placement?.path : nil) ?? "/checkout/loo-\(number)",
                sentence: number == 1 ? "review" : "Idle.", pullRequest: number == 1 ? pullRequest : nil))
            if number == 1 { executions[0]["attended"] = attended }
            if number == 1, let run {
                executions[0]["primary_run"] = ["id": Self.run, "state": run, "current_step_id": NSNull()]
            }
        }
        if run == "waiting" {
            executions[0]["status"] = "waiting"
            executions[0]["status_word"] = "Waiting"
            executions[0]["sentence"] = "Waiting for review before publishing."
            executions[0]["checkpoints"] = [Self.checkpoint]
        }
        works.append(Self.work(Self.archive, parent: nil, title: "archive", kind: .repository))
        works.append(Self.work(Self.task(4), parent: Self.archive, title: "Archived study", identifier: "LOO-4"))
        if let leadingRepository {
            let repository = "repo_leading"
            let project = "project_delivery"
            var group = [Self.work(repository, parent: nil, title: leadingRepository.name, kind: .repository),
                         Self.work(project, parent: repository, title: "Delivery", kind: .area)]
            for (index, title) in leadingRepository.titles.enumerated() {
                let number = index + 5 // Tasks 1–4 belong to fixture and archive.
                group.append(Self.work(Self.task(number), parent: project, title: title, owner: machineID))
                executions.append(Self.execution(number, status: "idle", session: "session_fixture_\(number)",
                                                 workspace: nil, sentence: "Idle."))
            }
            works.insert(contentsOf: group, at: 0)
        }
        self.works = works
        self.executions = executions
    }

    func setShortName(_ name: String, on number: Int) throws {
        let index = try XCTUnwrap(works.firstIndex { $0["id"] as? String == Self.task(number) })
        works[index]["short_name"] = name
    }

    func addTasks(_ count: Int, working: Bool = true) {
        for _ in 0..<count {
            let number = works.count + 1
            works.append(Self.work(Self.task(number), parent: Self.repository, title: "Review change \(number)",
                                   owner: machineID))
            executions.append(Self.execution(number, status: working ? "working" : "idle",
                                             session: "session_fixture_\(number)", workspace: nil,
                                             sentence: working ? "Running checks." : "Idle."))
        }
    }

    func nestWork(quiet: Bool = false) {
        let project = "project_flow"
        let parent = Self.task(5)
        works[0]["title"] = "loopflow"
        for index in 1...3 { works[index]["parent_id"] = parent }
        works.append(Self.work(project, parent: Self.repository, title: "flow", kind: .area))
        works.append(Self.work(parent, parent: project, title: "LOO-1270"))
        if quiet {
            executions[0]["status"] = "idle"
            executions[0]["status_word"] = NSNull()
            executions[0]["sentence"] = "Idle."
        } else {
            executions[2]["status"] = "stopped"
            executions[2]["failed"] = true
            executions[2]["status_word"] = "Failed"
            executions[2]["sentence"] = "Review failed."
            executions.append(Self.execution(5, status: "waiting", session: nil, workspace: nil,
                                             sentence: "Waiting for approval."))
        }
    }

    func showLocalAndRemoteAgents() {
        executions[0]["agent"] = ["session_id": "session_step_1", "harness": "codex",
                                  "model": "gpt-6.2-sol", "label": "Codex · gpt-6.2-sol"]
        works.append(Self.work(Self.task(7), parent: Self.repository, title: "Update the guide", owner: machineID))
        executions.append(Self.execution(7, status: "stopped", session: nil, workspace: nil, sentence: "Paused."))
        works.append(Self.work(Self.task(6), parent: Self.repository, title: "Check the release", owner: "mini"))
        var remote = Self.execution(6, status: "working", session: nil, workspace: "/checkout/release",
                                    sentence: "Running checks.")
        remote["agent"] = ["session_id": "session_step_6", "harness": "claude",
                           "model": NSNull(), "label": "Claude"] as [String: Any]
        peer = .online(remote)
    }

    func recordAnswer(reopenOn number: Int? = nil) {
        answered = true
        for index in executions.indices where executions[index]["status"] as? String == "waiting" {
            executions[index]["status"] = "working"
            executions[index]["status_word"] = "Working"
            executions[index]["checkpoints"] = []
        }
        if let number { showQuestion(on: number, generation: 3) }
        else { publishWaiting() }
    }

    func failCompletion(on number: Int, sentence: String) {
        var row = Self.execution(number, status: "waiting", session: nil, workspace: nil, sentence: sentence)
        row["completion"] = ["status": "failed", "word": "Completion failed", "sentence": sentence]
        executions[number - 1] = row
        publishWaiting()
    }

    func showQuestion(on number: Int, generation: Int = 2, pagePath: String? = nil) {
        let index = number - 1
        var question = Self.checkpoint
        question["work_id"] = Self.task(number)
        question["generation"] = generation
        if let pagePath { question["page_path"] = pagePath }
        if generation == 3 { question["question"] = "Publish the revised changes?" }
        if var workspaces = executions[index]["workspaces"] as? [[String: Any]], workspaces.count == 1 {
            workspaces[0]["primary_run_id"] = Self.run
            executions[index]["workspaces"] = workspaces
        }
        executions[index]["status"] = "waiting"
        executions[index]["status_word"] = "Waiting"
        executions[index]["checkpoints"] = [question]
        publishWaiting()
    }

    private func publishWaiting() {
        for (id, kind) in listReaders where kind == "waiting" { listReading(id, kind: kind, answers: nil) }
    }

    private static var checkpoint: [String: Any] {
        ["stop_id": "stop_00000000000000000000000000000001", "run_id": run, "work_id": task(1),
         "run_step_id": "step_00000000000000000000000000000001", "generation": 2,
         "question": "Publish the input changes for review?", "page_path": NSNull(), "answer": NSNull(),
         "addressee": ["kind": "person"], "options": [["value": "continue", "label": "Publish for review"],
             ["value": "hold", "label": "Keep open"]]]
    }

    private static func work(_ id: String, parent: String?, title: String, identifier: String? = nil,
                             kind: WorkKind = .task, owner: String? = nil) -> [String: Any] {
        let tracker: Any = kind == .repository ? NSNull() : [
            "provider": "linear", "kind": kind == .area ? "project" : "issue", "external_id": id,
            "identifier": identifier as Any? ?? NSNull(), "url": NSNull()
        ]
        let owned: Any = owner.map { ["person": NSNull(), "person_key": NSNull(), "person_id": NSNull(),
                                      "machine_id": $0] as [String: Any] } ?? NSNull()
        return ["id": id, "kind": kind.rawValue, "parent_id": parent as Any? ?? NSNull(), "title": title,
                "short_name": kind == .area ? title as Any : NSNull(),
                "repository": kind == .repository ? ["remote_url": NSNull()] as Any : NSNull(), "tracker": tracker,
                "doc": NSNull(), "chat": NSNull(), "ended": NSNull(), "rank": 0, "owner": owned]
    }

    static func execution(_ number: Int, status: String, session: String?, workspace: String?,
                          sentence: String, pullRequest: String? = nil) -> [String: Any] {
        let sessions: [[String: Any]] = session.map {
            [["id": $0, "title": "Chat", "state": "detached", "availability": NSNull(), "workspace_id": NSNull()]]
        } ?? []
        let pr = pullRequest.map { url in
            ["id": "pr_fixture", "phase": "open", "number": 1, "url": url, "head_sha": NSNull()] as [String: Any]
        }
        let workspaces: [[String: Any]] = workspace.map {
            [["id": "ws_0000000000000000000000000000000\(number)", "work_id": task(number), "repository": repository,
              "path": $0, "branch": "task-\(number)", "base_commit": String(repeating: "b", count: 40),
              "stack_parent_work_id": NSNull(), "stack_parent_branch": NSNull(), "pull_request": pr ?? NSNull(),
              "landing": NSNull(), "ci_incident": NSNull(), "retirement": NSNull(), "primary_run_id": NSNull(), "ended_at": NSNull()]]
        } ?? []
        return ["work_id": task(number), "attended": false, "auto": false, "status": status, "failed": false,
                "status_word": status == "idle" ? NSNull() : status.capitalized, "completion": NSNull(),
                "primary_run": NSNull(), "agent": NSNull(), "checkpoints": [Any](), "workspaces": workspaces, "sessions": sessions,
                "primary_session_id": NSNull(), "sentence": sentence]
    }

    private func listBody(_ kind: String) -> Any {
        if kind == "work.ls" { return ["works": works, "routes": [String: String](), "revisions": ["planning": 4]] }
        let rows = kind == "waiting" ? executions.filter { $0["status"] as? String == "waiting" } : executions
        var sentence = "Checkout missing at /src/archive."
        if !archivePaths.isEmpty { sentence += " Found at " + archivePaths.joined(separator: " and ") + "." }
        let state: [String: Any] = [
            "observed_at": 1_796_507_000, "read_at": ["planning": 4], "works": rows,
            "repositories": [
                ["repository_id": Self.repository, "path": "/src/fixture", "launchable": true,
                 "found_at": [String](), "standing": "temporary", "sentence": "Temporary checkout at /src/fixture."],
                ["repository_id": Self.archive, "path": "/src/archive", "launchable": false,
                 "found_at": archivePaths, "standing": "checkout_missing", "sentence": sentence],
            ],
            "unbound_workspaces": [Any](), "unbound_sessions": [Any](),
            "provider_limits": [Any](), "disk": NSNull(),
        ]
        let reading: [String: Any] = archiveSource == .cached
            ? ["kind": "cached", "at": 1_796_507_000, "value": state]
            : ["kind": "live", "value": state]
        let machine: [String: Any] = ["machine": archiveSource == .peer ? "mini" : machineID,
                                      "label": "studio", "reading": reading]
        let setAside: [String: Any] = ["state": "known", "repositories": [Self.archive]]
        var machines = [machine]
        if case .online(let peerExecution) = peer, kind == "machines.state" {
            var peer = state
            peer["read_at"] = ["planning": peerPlanning]
            peer["works"] = [peerExecution]
            peer["repositories"] = []
            machines.append(["machine": "mini", "label": "Mini",
                             "reading": ["kind": "live", "value": peer] as [String: Any]])
        }
        if case .offline = peer {
            machines.append(["machine": "mini", "label": "Mini",
                             "reading": ["kind": "unreachable", "last_seen_at": NSNull(), "reason": "Offline"] as [String: Any]])
        }
        return ["machines": machines, "set_aside": setAside] as [String: Any]
    }

    private func listReading(_ id: String, kind: String, answers: Any?) {
        let unavailable = kind == "machines.state" && archiveSource == .unavailable
        deliver(["type": "reading", "id": id, "resume": "fixture",
                 "frame": ["answers": answers ?? NSNull(), "unavailable": unavailable ? "Fleet unavailable" : NSNull() as Any,
                           "body": unavailable ? NSNull() : listBody(kind),
                           "read_at": ["planning": 4]] as [String: Any]])
    }

    func refuseNextLaunch(on machine: String) { missingCheckout = machine }

    private func refuseMissingCheckout(_ id: String?) -> Bool {
        guard let machine = missingCheckout else { return false }
        missingCheckout = nil
        deliver(["type": "error", "id": id as Any, "code": "not_found", "machine": NSNull(), "sentence": "Checkout missing at /src/archive.",
                 "data": ["reason": "checkout_missing", "repository_id": Self.archive, "machine_id": machine],
                 "revisions": NSNull()])
        return true
    }

    func refuse(_ message: String, code: String = "conflict", machine: String? = nil) {
        refusal = (message, code, machine)
    }

    // The preview can be newer than the list the phone is showing.
    func preview(_ titles: [String], merged: Bool = false, grandchild: Bool = false,
                 destination: String? = nil) throws {
        let parent = Self.task(2)
        let children = titles.enumerated().map { index, title in
            Self.work("task_new_\(index)", parent: parent, title: title)
        }
        let target: Any = destination.map { Self.work("task_target", parent: Self.repository, title: $0) } ?? NSNull()
        let entry: [String: Any] = ["work": try XCTUnwrap(works.first { $0["id"] as? String == parent }),
                                    "children": children, "destination": target]
        var descendants = children.compactMap { $0["id"] as? String }
        if grandchild { descendants.append("task_nested") }
        completion = ["parents": titles.isEmpty ? [] : [entry], "descendants": descendants,
                      "all_merged": merged, "open_grandchildren": grandchild]
    }

    func refuseOpenChildren() throws {
        let id = try XCTUnwrap(heldWrites.first)
        heldWrites.removeFirst()
        deliver(["type": "error", "id": id, "code": "conflict", "machine": NSNull(),
                 "sentence": "Children changed.", "data": ["reason": "open_children"], "revisions": NSNull()])
    }

    func queueCompletion(_ pending: String) throws {
        try acceptNextWrite(result: ["pending": pending, "children": [String]()] as [String: any Sendable])
    }

    func acceptNextWrite(result: any Sendable = NSNull()) throws {
        let id = try XCTUnwrap(heldWrites.first)
        heldWrites.removeFirst()
        answer(id, result: result)
    }
    func showTheme(_ answer: RawJSON) { theme = answer }
    func removeChatWorkspace() { executions[0]["workspaces"] = [Any]() }

    func showTranscript(_ page: SessionTranscriptPage) { transcripts[page.sessionId] = page }
    func showWorkLink(_ link: JSONValue, url: String) { workLinks[url] = link }
    func enableContinuity() { supportsContinuity = true }

    func showTurnDiffs(joining turn: TranscriptItemKey? = nil) throws -> [SessionTurnDiff] {
        turnDiffs = try XCTUnwrap(fixtureResult("session_turn_diffs_answer") as? [[String: Any]])
        if let turn {
            let index = try XCTUnwrap(turnDiffs.firstIndex { $0["turn"] is [String: Any] })
            turnDiffs[index]["turn"] = try JSONSerialization.jsonObject(with: JSONEncoder().encode(turn))
        }
        return try JSONDecoder().decode([SessionTurnDiff].self, from: JSONSerialization.data(withJSONObject: turnDiffs))
    }

    private static let checkoutPatch = """
        diff --git a/Route.swift b/Route.swift
        --- a/Route.swift
        +++ b/Route.swift
        @@ -0,0 +1,6 @@
        +enum Route {
        +    case home
        +    case chat
        +    case files
        +    case changes
        +}
        diff --git a/History.swift b/History.swift
        --- a/History.swift
        +++ b/History.swift
        @@ -0,0 +1,6 @@
        +struct History {
        +    var stack: [Route] = []
        +    var current: Route {
        +        stack.last ?? .home
        +    }
        +}
        diff --git a/Navigation.swift b/Navigation.swift
        --- a/Navigation.swift
        +++ b/Navigation.swift
        @@ -4,2 +4,6 @@
        -var route = Route.home
        -var title = "Home"
        +var history = History()
        +var route: Route {
        +    history.current
        +}
        +var title = "Workspace"
        +var showSidebar = false
        """

    func updateTranscript(_ page: SessionTranscriptPage) throws {
        showTranscript(page)
        try readTranscript(XCTUnwrap(transcriptReaders[page.sessionId]))
    }

    func updateDelivery(steer: String, session: String, sentence: String) throws {
        reading(try XCTUnwrap(deliveryReaders[steer]), body: [
            "id": steer, "origin_id": "origin_00000000000000000000000000000001",
            "target": ["kind": "session", "session_id": session],
            "body": "Keep the worker on course", "retracted_at": NSNull(), "retractable": false,
            "sentence": sentence, "deliveries": [],
        ])
    }

    @MainActor func client(
        control: (@Sendable () async throws -> any ServerCarrier)? = nil,
        openTerminal: @escaping @MainActor (URL, String) async throws -> any TerminalCarrier = MachineSocket.terminal
    ) -> RemoteMobileClient {
        let endpoint = ServerEndpoint(
            client: ServerClientIdentity(kind: "mobile", platform: "ios", name: "Loopflow", version: "test"),
            control: control ?? { self }, ticketed: { throw RegistryQueryError("No ticketed reads here") })
        return RemoteMobileClient(
            savedMachine: SavedMachine(endpoint: URL(string: "ws://fixture.invalid")!, machineID: machineID),
            endpoint: endpoint, openTerminal: openTerminal)
    }

    private(set) var messages = 0

    func send(_ message: Data) async throws {
        messages += 1
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: message) as? [String: Any])
        let id = json["id"] as? String
        let operation = json["operation"] as? [String: Any]
        let kind = operation?["kind"] as? String ?? ""
        if ["session.attach", "session.open", "workspace.shell.start", "workspace.shell.attach"].contains(kind) {
            terminalOperations.append(kind)
        }
        if json["type"] as? String == "request" {
            requestCounts[kind, default: 0] += 1
            if case .offline = peer, operation?["machine"] as? String == "mini",
               kind == "workspace.file.read" || kind == "work.review.page" {
                return notFound(id)
            }
        }
        switch json["type"] as? String {
        case "hello":
            deliver(["type": "welcome", "client_id": "phone", "revision": ServerProtocol.revision,
                     "server_revision": ServerProtocol.revision, "min_revision": ServerProtocol.minRevision,
                     "instance": "fixture", "build": "fixture", "executable_sha256": "fixture",
                     "machine": ["label": "studio", "id": machineID, "route": "local",
                                 "created_at": "2026-11-05T12:00:00Z", "observed_at": "2026-11-05T12:00:00Z"],
                     "limits": ["max_message": 1_048_576, "max_connections": 64, "max_open": 256,
                                "max_retained_bytes": 67_108_864]])
        case "subscribe":
            subscriptions.append(kind)
            switch kind {
            case "work.ls", "machines.state":
                let id = try XCTUnwrap(id)
                let filter = operation?["status"] as? [String] == ["waiting"] ? "waiting" : kind
                if filter == "waiting", let waitingFailure {
                    return deliver(["type": "error", "id": id, "code": "unavailable",
                                    "sentence": waitingFailure.sentence as Any, "machine": waitingFailure.machine as Any,
                                    "data": NSNull(), "revisions": NSNull()])
                }
                listReaders[id] = filter
                answer(id, result: NSNull())
                listReading(id, kind: filter, answers: nil)
            case "workspace.files.watch":
                let workspace = try fileWorkspace(operation)
                answer(id, result: NSNull())
                reading(try XCTUnwrap(id), body: [
                    "machine_id": machineID,
                    "checkout": try XCTUnwrap(workspace["path"]), "revision": "1", "scratch_files": [Any]()
                ] as [String: Any])
            case "session.ls":
                let sessions: [[String: Any]] = []
                answer(id, result: NSNull())
                reading(try XCTUnwrap(id), body: ["entries": sessions, "next": NSNull()])
            case "session.transcript":
                let request = try JSONDecoder().decode(JSONValue.self, from: message)
                transcriptSubscriptions.append(request["operation"])
                let id = try XCTUnwrap(id)
                transcriptReaders[try XCTUnwrap(operation?["session_id"] as? String)] = id
                answer(id, result: NSNull())
                try readTranscript(id)
            case "steer.get":
                deliveryReaders[try XCTUnwrap(operation?["steer_id"] as? String)] = try XCTUnwrap(id)
                answer(id, result: NSNull())
            case "session.continuity" where supportsContinuity:
                let id = try XCTUnwrap(id)
                answer(id, result: NSNull())
                reading(id, body: try emptyContinuity(for: operation))
            default:
                notFound(id)
            }
        case "cancel":
            transcriptReaders = transcriptReaders.filter { $0.value != id }
            deliveryReaders = deliveryReaders.filter { $0.value != id }
        case "mark":
            if let id, let kind = listReaders[id] { listReading(id, kind: kind, answers: json["mark"]) }
        case "request" where kind == "config.theme":
            guard let theme else { return notFound(id) }
            answer(id, result: try JSONSerialization.jsonObject(with: theme.bytes))
        case "request" where kind == "creation.get":
            guard let unconfirmed, operation?["creation_id"] as? String == unconfirmed.uuidString.lowercased() else {
                notFound(id)
                return
            }
            answer(id, result: [
                "creation_id": unconfirmed.uuidString.lowercased(), "kind": "work.create", "milestone": "run_requested",
                "disposition": "inspect", "explanation": "Task created; start unconfirmed", "run": true,
                "task_id": Self.task(3), "session_id": NSNull(), "artifact_key": NSNull(),
                "result": NSNull(), "launch": NSNull(), "created_at": 1, "updated_at": 1
            ] as [String: Any])
        case "request" where kind == "work.create" && operation?["follows"] is [String: Any]:
            XCTAssertTrue(json["idempotency_key"] is NSNull)
            commands.append(try JSONDecoder().decode(JSONValue.self, from: message)["operation"])
            answer(id, result: [
                "task": ["id": Self.task(3), "identifier": "LOO-3", "title": "Check offline recovery",
                         "short_name": NSNull(), "parent_id": Self.repository] as [String: Any],
                "graph": NSNull(), "session_id": NSNull(), "milestone": "created",
                "session": NSNull(), "launch_error": NSNull(),
            ] as [String: Any])
        case "request" where kind == "work.create":
            heldWrites.append(try XCTUnwrap(id))
        case "request" where kind == "run.answer":
            checkpointWrites += 1
            if refuseMissingCheckout(id) { return }
            XCTAssertTrue(json["idempotency_key"] is NSNull)
            answer(id, result: NSNull()) // The phone cannot decode the outcome.
        case "request" where kind == "checkpoint.get":
            if answered {
                XCTAssertEqual(operation?["generation"] as? Int, 2)
                answer(id, result: ["kind": "answered", "answer": [
                    "run_step_id": Self.checkpoint["run_step_id"]!, "generation": 2,
                    "answered_at": 10, "answered_value": "hold", "answered_from": machineID,
                    "answered_by": ["kind": "session", "session_id": "session_fixture_1"]
                ] as [String: Any]] as [String: Any])
            } else {
                answer(id, result: ["kind": "waiting"])
            }
        case "request" where kind == "session.reading.handoff" && supportsContinuity:
            readingHandoffs.append(try JSONDecoder().decode(JSONValue.self, from: message)["operation"])
            answer(id, result: try emptyContinuity(for: operation))
        case "request" where kind == "steer.send":
            sessionSteers.append(try JSONDecoder().decode(JSONValue.self, from: message))
            answer(id, result: try fixtureResult("steer_sent"))
        case "request" where kind == "session.image.save":
            sessionImageSaves.append(try JSONDecoder().decode(JSONValue.self, from: message)["operation"])
            let bytes = try XCTUnwrap(Data(base64Encoded: XCTUnwrap(operation?["content_base64"] as? String)))
            answer(id, result: ["path": ".lf/scratch/attachments/screenshot-a1b2c3d4.png", "byte_count": bytes.count])
        case "request" where json["idempotency_key"] is String:
            writes.append(try XCTUnwrap(json["idempotency_key"] as? String))
            commands.append(try JSONDecoder().decode(JSONValue.self, from: message)["operation"])
            if refuseMissingCheckout(id) { return }
            if let refusal {
                deliver(["type": "error", "id": id as Any, "code": refusal.code, "machine": refusal.machine as Any,
                         "sentence": refusal.sentence,
                         "data": NSNull(), "revisions": NSNull()])
            } else {
                heldWrites.append(try XCTUnwrap(id))
            }
        case "request" where kind == "session.open":
            sessionOpens.append(try JSONDecoder().decode(JSONValue.self, from: message)["operation"])
            if openErrors.isEmpty {
                terminalTicket = true
                answer(id, result: ["terminal_id": "fixture-terminal"])
            } else {
                var error = try fixtureMessage(openErrors.removeFirst())
                error["id"] = id
                if var data = error["data"] as? [String: Any] {
                    data["session_id"] = operation?["session_id"]
                    error["data"] = data
                }
                deliver(error)
            }
        case "request" where terminalTicket && ["session.attach", "workspace.shell.attach"].contains(kind):
            answer(id, result: ["ticket": "fixture-attachment", "expires_in_ms": 60_000])
        case "request" where kind == "work.link.resolve":
            let url = try XCTUnwrap(operation?["url"] as? String)
            guard let link = workLinks[url] else { notFound(id); return }
            answer(id, result: try JSONSerialization.jsonObject(with: JSONEncoder().encode([link])))
        case "request" where kind == "work.completion":
            completionReads.append(try JSONDecoder().decode(JSONValue.self, from: message)["operation"])
            guard let completion else { return notFound(id) }
            answer(id, result: completion)
        case "request" where kind == "work.proof":
            answer(id, result: ["receipts": [Any](), "availability": ["kind": "available"], "truncated": false])
        case "request" where kind == "run.ls":
            answer(id, result: ["entries": [Any](), "next": NSNull()])
        case "request" where kind == "run.show":
            var run = try XCTUnwrap(fixtureResult("run_got") as? [String: Any])
            run["work_id"] = Self.task(1)
            run["status"] = executions[0]["primary_run"]
            var steps = try XCTUnwrap(run["steps"] as? [[String: Any]])
            steps[0]["session_id"] = "session_fixture_1"
            steps[3]["stop"] = Self.checkpoint.merging(["kind": "checkpoint"]) { _, kind in kind }
            run["steps"] = steps
            answer(id, result: run)
        case "request" where kind == "work.review":
            reviewReads.append(try JSONDecoder().decode(JSONValue.self, from: message)["operation"])
            let page: [String: Any] = ["work_id": Self.task(1), "work_title": "Session input study",
                                       "workspace_id": "ws_00000000000000000000000000000001",
                                       "workspace_branch": "task-1", "path": "study.html",
                                       "title": "Draft recovery", "modified_at": 1796507100]
            let landed: [String: Any] = [
                "work_id": "merged", "repository_id": Self.repository, "parent_id": Self.repository,
                "number": 42, "url": "https://example.org/pull/42", "title": "Restore replies after reconnect",
                "brief": NSNull(), "merge_commit": "abc",
                "body": """
                    Keep drafts until the Machine confirms delivery.

                    [Retry tests](notes.txt) · [Delivery notes](https://github.com/team/repo/pull/42)
                    """,
                "open": false, "landed_at": 1796506900,
                "pages": [["path": "qa.html", "title": "Retained QA", "modified_at": 1796506800] as [String: Any]]
            ]
            var open = landed
            open["work_id"] = Self.task(2)
            open["title"] = "Review a change"
            open["number"] = 43
            open["open"] = true
            open["pages"] = []
            answer(id, result: ["pages": [page], "landed": [open, landed], "landed_next": "merged",
                                "follow_ups": [Any]()] as [String: Any])
        case "request" where kind == "work.review.page":
            reviewReads.append(try JSONDecoder().decode(JSONValue.self, from: message)["operation"])
            let assets = Bundle(for: WorkFeedTests.self).bundleURL.appendingPathComponent("page")
            answer(id, result: ["work_id": "merged", "path": "qa.html", "modified_at": 1796506800,
                                "html": try retainedHTML ?? RetainedPageFixture.compiled(assetsIn: assets)] as [String: Any])
        case "request" where kind == "work.show":
            if let briefFailure {
                return deliver(["type": "error", "id": id as Any, "code": "unavailable", "sentence": NSNull(), "machine": briefFailure,
                                "data": NSNull(), "revisions": NSNull()])
            }
            let id = try XCTUnwrap(operation?["work_id"] as? String)
            let work = try XCTUnwrap(works.first { $0["id"] as? String == id })
            answer(json["id"] as? String, result: [
                "work": work, "lineage": [work], "brief": "Keep the original draft when a connection drops.\n\n## Verify on iPhone\n\n- Disconnect during a reply.\n- Reconnect and check the draft before sending.",
                "memory": [Any](), "settings": [Any](),
                "comments": [Any](), "spend": ["machines": [Any]()], "execution": NSNull()])
        case "request" where kind == "work.ls" || kind == "machines.state":
            answer(id, result: listBody(kind))
        case "request" where kind == "repo.path":
            answer(id, result: "/src/fixture")
        case "request" where kind == "workspace.ls":
            let work = operation?["work_id"] as? String
            let workspaces = executions.filter { $0["work_id"] as? String == work }
                .flatMap { $0["workspaces"] as? [[String: Any]] ?? [] }
            answer(json["id"] as? String, result: ["workspaces": workspaces])
        case "request" where kind == "workspace.files.ls":
            _ = try fileWorkspace(operation)
            let entries = ["AGENTS.md", "Reconnect.swift", "Version.swift"].map { ["path": $0, "kind": "file"] }
            answer(id, result: ["path": "", "entries": entries, "next_cursor": NSNull()] as [String: Any])
        case "request" where kind == "workspace.file.read":
            let path = try XCTUnwrap(operation?["path"] as? String)
            let maxBytes = operation?["max_bytes"] as? Int
            fileReads.append((path, maxBytes))
            let content = switch path {
            case "Empty.swift": ""
            case "Version.swift": "let version = 2\n"
            case "Reconnect.swift":
                (1...12).map { index in
                    """
                    func step\(index)() async throws {
                        // Restore the previous session
                        let attempt = \(index)
                        try await reconnect(attempt)
                        log("Connection restored after retrying the previous request")
                    }

                    """
                }.joined(separator: "\n")
            case Self.changedPath:
                (["// Reconnect", "enum Step {", "    case start"] + Self.changedLines + ["}"]).joined(separator: "\n")
            case "AGENTS.md":
                """
                # Session input study

                ## Scope

                Keep drafts on the phone.
                Confirm delivery on the Machine.

                ## Checks

                1. Write a reply.
                2. Send it once.
                3. Reconnect the phone.
                4. Check for duplicate replies.
                """
            case "study.html":
                """
                <!doctype html><meta name="viewport" content="width=device-width,initial-scale=1">
                <style>body{font:17px/1.5 system-ui;margin:16px;color:#282422;background:#fffdfa}h1{font-size:21px}</style>
                \(ReviewPageBridge.stamp){}</script>
                <h1>Draft recovery</h1><p>A reply stays on the phone until the Machine confirms delivery.</p>
                <a href="https://github.com/team/repo/pull/42">Delivery notes</a>
                <p>Reconnect after sending a reply. Verify the transcript contains one copy.</p>
                """
            case "sibling.html": // Linked from a page, absent from work.review.
                """
                <!doctype html><meta name="viewport" content="width=device-width,initial-scale=1">
                <style>body{font:17px/1.5 system-ui;margin:16px}h1{font-size:21px}</style>
                \(ReviewPageBridge.stamp){}</script>
                <h1 id="heading">Delivery checks</h1>
                \((1...20).map { "<p id='check\($0)'>Reply \($0) arrived once after the phone reconnected.</p>" }.joined())
                """
            default: "First line\nRequested line\nThird line"
            }
            let missing = path == "swift/\(Self.changedPath)"
            let state: WorkspaceFileState = missing ? .missing : (maxBytes == 0 ? .truncated : .text)
            answer(id, result: [
                "path": path,
                "state": state.rawValue, "content": state == .text ? content as Any : NSNull(),
                "revision": "revision", "size_bytes": missing ? 0 : content.utf8.count,
                "data": NSNull(), "read_only_reason": NSNull(),
            ])
        case "request" where kind == "session.turn_diffs":
            turnDiffReads.append(try JSONDecoder().decode(JSONValue.self, from: message)["operation"])
            answer(id, result: turnDiffs)
        case "request" where kind == "session.turn_patch":
            XCTAssertTrue(operation?["path"] is NSNull)
            patchReads.append(try JSONDecoder().decode(JSONValue.self, from: message)["operation"])
            answer(id, result: [
                "patch": Self.checkoutPatch, "binary": false, "truncated": false,
            ])
        case "request" where kind == "workspace.diff" && operation?["path"] as? String == Self.changedPath:
            _ = try fileWorkspace(operation)
            let path = Self.changedPath
            let hunk = truncatedHunk ?? "@@ -3,0 +4,97 @@\n+" + Self.changedLines.joined(separator: "\n+")
            let patch = """
                diff --git a/\(path) b/\(path)
                --- a/\(path)
                +++ b/\(path)
                \(hunk)
                """
            answer(id, result: [
                "base_commit": "base", "head_commit": "head",
                "path": path, "patch": patch, "binary": false, "truncated": truncatedHunk != nil,
            ])
        case "request" where kind == "workspace.changes":
            _ = try fileWorkspace(operation)
            answer(id, result: [
                "base_commit": "base", "head_commit": "head",
                "commits": [], "files": [["path": Self.changedPath, "old_path": NSNull(), "committed": true,
                    "staged": false, "unstaged": false, "untracked": false, "changes": 1, "lines": NSNull()]],
                "scratch": [], "scratch_truncated": false,
            ])
        case "request": notFound(id)
        default:
            break
        }
    }

    func receive() async throws -> Data? {
        if !outgoing.isEmpty { return outgoing.removeFirst() }
        return try await withCheckedThrowingContinuation { receiving = $0 }
    }

    func close() async {
        receiving?.resume(returning: nil)
        receiving = nil
    }

    private func fileWorkspace(_ operation: [String: Any]?) throws -> [String: Any] {
        let machine = operation?["machine"] as? String
        XCTAssertTrue(machine == "mini" || machine == machineID)
        let workspace = try XCTUnwrap(operation?["workspace_id"] as? String)
        let rows = executions.flatMap { $0["workspaces"] as? [[String: Any]] ?? [] }
        return try XCTUnwrap(rows.first { $0["id"] as? String == workspace })
    }

    private func emptyContinuity(for operation: [String: Any]?) throws -> [String: Any] {
        ["session_id": try XCTUnwrap(operation?["session_id"] as? String),
         "draft": NSNull(), "handoff": NSNull(), "machine_id": NSNull(), "claimed_draft_id": NSNull()]
    }

    private func fixtureMessage(_ name: String) throws -> [String: Any] {
        let url = try XCTUnwrap(Bundle(for: WorkFeedTests.self)
            .url(forResource: name, withExtension: "json", subdirectory: "server"))
        return try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
    }

    private func fixtureResult(_ name: String) throws -> Any {
        try XCTUnwrap(fixtureMessage(name)["result"])
    }

    private func answer(_ id: String?, result: Any) {
        deliver(["type": "response", "id": id as Any, "trace_id": "fixture", "result": result, "revisions": NSNull()])
    }

    private func notFound(_ id: String?) {
        deliver(["type": "error", "id": id as Any, "code": "not_found", "machine": NSNull(), "sentence": "not read here",
                 "data": NSNull(), "revisions": NSNull()])
    }

    private func readTranscript(_ id: String) throws {
        let session = transcriptReaders.first { $0.value == id }?.key
        let page = try session.flatMap { transcripts[$0] }.map { try JSONSerialization.jsonObject(with: JSONEncoder().encode($0)) }
        reading(id, body: page, unavailable: page == nil ? "Machine offline" : nil)
    }

    private func reading(_ id: String, body: Any?, unavailable: String? = nil) {
        deliver(["type": "reading", "id": id, "resume": UUID().uuidString,
                 "frame": ["answers": NSNull(), "read_at": NSNull(), "body": body ?? NSNull(),
                           "unavailable": unavailable as Any? ?? NSNull()]])
    }

    private func deliver(_ message: [String: Any]) {
        guard let line = try? JSONSerialization.data(withJSONObject: message) else { return }
        if let receiving {
            self.receiving = nil
            receiving.resume(returning: line)
        } else {
            outgoing.append(line)
        }
    }
}

@MainActor
final class WorkFeedTests: XCTestCase {
    private func identifiers(_ feed: WorkFeed) -> [String] {
        feed.shown(in: WorkId(HeldServer.repository)).rows.compactMap(\.identifier)
    }

    private struct PhaseHost: View {
        let feed: WorkFeed
        let activity = SceneActivity()

        var body: some View {
            MobileDeckView(feed: feed, machineMenu: .fixture)
                .environment(\.scenePhase, activity.phase)
        }
    }

    func testDeckStopsFeedOnlyWhenLeavingActive() async throws {
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())")
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await Self.until { feed.currentReadingLink != nil }
        let initialReading = feed.reading

        let host = PhaseHost(feed: feed)
        var mounted = false
        try await ViewHosting.host(host.task { mounted = true }) {
            try await Self.until { mounted }
            XCTAssertNotNil(feed.currentReadingLink, "Mounting inactive must leave the caller's feed running")
            XCTAssertEqual(feed.reading, initialReading)

            host.activity.phase = .active
            try await Self.until { feed.reading > initialReading }

            host.activity.phase = .inactive
            try await Self.until { feed.currentReadingLink == nil }
        }
    }

    func testReplacementRetiresSuspendedWritersAndDependentUndoBeforeReadingThePairing() async throws {
        let id = "home_\(UUID().uuidString.lowercased())"
        let server = try HeldServer(machineID: id)
        let client = server.client()
        let root = MachineConnectionView()
        root.connection.connect(client)
        let feed = try root.inspect().find(MobileDeckView.self).actualView().feed
        let work = WorkId(HeldServer.task(1))
        let address = TerminalAddress.session("session")
        let replies = client.terminalReplies(for: work)
        let chat = feed.sessionChats.stream(for: "session", work: work)
        let preview = feed.sessionChats.preview(for: "preview", on: id)
        await feed.start()
        try await Self.until { feed.loaded }
        feed.end(try XCTUnwrap(feed.row(work)), .complete)
        feed.notices.current?.action?.perform()
        try await Self.until { await server.writes.count == 1 }
        chat.model.draft = "draft"
        feed.reviewQueues[work].items.append(ReviewComment(pagePath: "study.html", reference: "Check retry"))
        chat.suspend()
        XCTAssertTrue(replies.submit("unconfirmed", to: address) { _ in })
        feed.stop()
        XCTAssertEqual(feed.pendingChanges.changes.count, 2)
        XCTAssertEqual(chat.model.draft, "draft")
        XCTAssertEqual(feed.reviewQueues[work].queued(onPage: "study.html"), 1)
        replies.edit("next", for: address)

        let link = try await client.connection()
        let replacement = server.client()
        let staleMenu = try root.inspect().find(WorkListView.self).actualView()
        root.connection.connect(replacement)
        let reopened = try root.inspect().find(MobileDeckView.self).actualView().feed
        try staleMenu.inspect().find(button: "Forget Machine").tap()
        try root.connection.restore()
        XCTAssertTrue(root.connection.feed === reopened)
        XCTAssertTrue(reopened.client === replacement)
        defer { try? reopened.forget() }
        XCTAssertTrue(feed.pendingChanges.changes.isEmpty)
        XCTAssertFalse(feed.pendingChanges.acceptsChanges)
        XCTAssertTrue(chat.model.draft.isEmpty)
        XCTAssertTrue(feed.reviewQueues[work].items.isEmpty)
        XCTAssertEqual(replies.draft(for: address), "")
        let current = reopened.sessionChats.stream(for: "session", work: work)
        let restored = replacement.terminalReplies(for: work)
        XCTAssertEqual(current.model.draft, "draft")
        XCTAssertEqual(restored.uncertain.map(\.text), ["unconfirmed"])
        XCTAssertEqual(restored.draft(for: address), "next")
        current.model.draft = "new chat"
        current.persistDraft()
        restored.edit("new terminal", for: address)

        chat.model.draft = "old"
        chat.persistDraft()
        replies.edit("old", for: address)
        client.terminalReplies(for: work).edit("still old", for: address)
        preview.resume()
        XCTAssertNil(preview.model.awaitingFirstLive)
        await feed.start()
        try await Self.until { await link.isClosed }
        XCTAssertFalse(feed.loaded)
        XCTAssertThrowsError(try feed.forget(), "A retired feed no longer owns these files")
        let cache = SessionTranscriptCache(machineID: id)
        XCTAssertEqual(try cache.load(SavedChatDraft.self, file: .chat("session"))?.text, "new chat")
        XCTAssertEqual(TerminalReplies(cache: cache, work: work).draft(for: address), "new terminal")
        let writes = await server.writes
        XCTAssertEqual(writes.count, 1)
        let terminals = await server.terminalOperations
        XCTAssertTrue(terminals.isEmpty)
    }

    func testForgetRetriesDeletionWithoutRestartingObserversOrErasingAnotherMachine() async throws {
        let id = "home_\(UUID().uuidString.lowercased())"
        let server = try HeldServer(machineID: id)
        let client = server.client()
        let root = MachineConnectionView()
        root.connection.connect(client)
        let theme = RawJSON(Data(#"{"path":"/config.yaml","key":"theme","value":"light:Fig,dark:Onxy","lifecycle":"next_read","themes":[]}"#.utf8))
        root.connection.rememberTheme(theme, from: client)
        XCTAssertEqual(root.connection.theme(dark: false).name, "Fig")
        XCTAssertNotNil(root.connection.themeNotice)
        let deck = try root.inspect().find(MobileDeckView.self).actualView()
        let feed = deck.feed
        let cache = SessionTranscriptCache(machineID: id)
        let directory = cache.draftDirectory
        let other = SavedReadings(machine: id + "-other")
        let files = FileManager.default
        defer {
            try? files.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directory.path)
            try? feed.forget()
            try? other.forget()
        }
        other.save(Data("keep".utf8), .works)
        await feed.start()
        try await Self.until { feed.loaded }
        let saved = SavedReadings(machine: id)
        XCTAssertNotNil(saved.load(.works))
        let chat = feed.sessionChats.stream(for: "session", work: WorkId(HeldServer.task(1)))
        chat.model.draft = "delete this"
        chat.persistDraft()
        try files.setAttributes([.posixPermissions: 0o500], ofItemAtPath: directory.path)
        let previous = try MachineKeychain.load()
        defer {
            if let previous { try? MachineKeychain.save(previous) }
            else { try? MachineKeychain.forget() }
        }
        try MachineKeychain.save(client.savedMachine)
        try deck.inspect().find(button: "Work").tap()
        try deck.inspect().find(button: "Forget Machine").tap()
        XCTAssertTrue(root.connection.feed === feed)
        XCTAssertEqual(try MachineKeychain.load()?.machineID, id)
        XCTAssertTrue(chat.model.draft.isEmpty)
        XCTAssertFalse(feed.pendingChanges.acceptsChanges)
        XCTAssertNil(saved.load(.works))
        try files.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directory.path)
        try deck.inspect().find(button: "Forget Machine").tap()
        XCTAssertNil(try MachineKeychain.load())
        XCTAssertNil(root.connection.feed)
        root.connection.rememberTheme(theme, from: client)
        XCTAssertNil(UserDefaults.standard.object(forKey: "theme-\(id)"))
        XCTAssertEqual(root.connection.theme(dark: false).name, "Loopflow Light")
        XCTAssertNil(root.connection.themeNotice)
        XCTAssertFalse(files.fileExists(atPath: directory.path))
        XCTAssertEqual(other.load(.works), Data("keep".utf8))

        // A queued foreground transition and a disappearing pane must leave the pairing retired.
        await feed.refresh()
        do {
            _ = try await client.connection()
            XCTFail("A retired client connected again")
        } catch let error as RegistryQueryError {
            XCTAssertEqual(error.message, ServerLink.closed)
        }
        chat.model.draft = "late"
        chat.persistDraft()
        XCTAssertFalse(feed.loaded)
        XCTAssertFalse(files.fileExists(atPath: directory.path))
        XCTAssertNil(saved.load(.works))
    }

    func testStoppedFeedRestoresProtectedCheckpointUntilForget() async throws {
        let id = "HOME_\(UUID().uuidString.lowercased())"
        let server = try HeldServer(machineID: id, run: "waiting")
        let client = server.client()
        let feed = WorkFeed(client: client)
        defer { try? feed.forget() }
        let watch = Task { await feed.ready.follow(client) }
        let work = WorkId(HeldServer.task(1))
        try await Self.until { feed.ready.readyTarget(for: work) != nil }
        let target = try XCTUnwrap(feed.ready.readyTarget(for: work))
        await feed.ready.answer("continue", at: target)
        try await Self.until { feed.ready.receipt(for: target)?.canSubmit == true }
        watch.cancel()
        await watch.value
        feed.stop()
        XCTAssertEqual(feed.ready.receipt(for: target)?.state, .unconfirmed("continue"))
        XCTAssertFalse(feed.ready.canReply(to: target))

        let directory = SessionTranscriptCache(machineID: id).draftDirectory
        XCTAssertEqual(try directory.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup, true)
        #if !targetEnvironment(simulator)
        // Simulator omits the protection attribute even for explicitly protected files.
        let file = directory.appending(path: SessionTranscriptCache.File.checkpoints.name)
        let attributes = try FileManager.default.attributesOfItem(atPath: file.path)
        XCTAssertEqual(attributes[.protectionKey] as? FileProtectionType, .complete)
        #endif
        feed.invalidate()
        let returned = try HeldServer(machineID: id)
        await returned.recordAnswer()
        let reopened = WorkFeed(client: returned.client())
        let receipt = try XCTUnwrap(reopened.ready.receipt(for: target))
        XCTAssertEqual(receipt.state, .unconfirmed("continue"))
        await reopened.start()
        try await Self.until { !receipt.isPending }
        guard case .recorded(let answer) = receipt.state else { return XCTFail("Expected the recorded answer") }
        XCTAssertEqual(answer.answeredValue, "hold")
        let writes = await returned.checkpointWrites
        XCTAssertEqual(writes, 0)
        try reopened.forget()
        XCTAssertTrue(reopened.ready.receipts.isEmpty)
        XCTAssertFalse(FileManager.default.fileExists(atPath: directory.path))
    }

    func testPendingPauseReplacesTheWorkingWord() async throws {
        let server = try HeldServer(machineID: "HOME_\(UUID().uuidString.lowercased())", run: "running")
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await Self.until { feed.loaded }
        let work = WorkId(HeldServer.task(1))
        let row = try XCTUnwrap(feed.row(work))
        let run = try XCTUnwrap(row.runningRun)
        XCTAssertEqual(row.status?.word, "Working")
        feed.change(.runPause(work: work, run: run.status.id, machine: run.machine), for: row, verb: "paused")
        feed.filter = .working
        let shown = feed.shown(in: WorkId(HeldServer.repository))
        XCTAssertEqual(shown.rows.first?.status, .pending("Pausing…"))
        XCTAssertEqual(shown.agents.first?.status, .pending("Pausing…"))
        XCTAssertEqual(shown.agents.agentStatusFacts.map(\.text), ["1 working"])

        feed.change(.workUnassign(work: work), for: row, verb: "unassigned")
        XCTAssertNil(feed.row(work)?.status)
        XCTAssertTrue(feed.shown(in: nil).agents.isEmpty)
    }

    func testAHeldTaskStaysStoppedWhileRunIsPending() async throws {
        let machineID = "HOME_\(UUID().uuidString.lowercased())"
        let server = try HeldServer(machineID: machineID, paused: true)
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await Self.until { identifiers(feed).count == 3 }
        let subscribed = await server.subscriptions
        XCTAssertEqual(Set(subscribed), ["work.ls", "machines.state"])
        await server.refuse("land is still finishing")
        let work = WorkId(HeldServer.task(2))
        feed.change(.runContinue(work: work), for: try XCTUnwrap(feed.row(work)), verb: "started")
        XCTAssertTrue(feed.pendingChanges.hasPendingRunControl(for: work))
        XCTAssertEqual(identifiers(feed), ["LOO-1", "LOO-2", "LOO-3"])
        XCTAssertEqual(feed.shown(in: WorkId(HeldServer.repository)).rows[1].state, .stopped)
        let agents = feed.shown(in: nil).agents
        XCTAssertEqual(agents.map(\.identifier), ["LOO-1", "LOO-2", "LOO-3"])
        XCTAssertNil(agents.last?.primarySession)
        try await Self.until { feed.notices.current != nil }
        XCTAssertEqual(feed.shown(in: WorkId(HeldServer.repository)).rows[1].status?.word, "Stopped")
        XCTAssertEqual(identifiers(feed), ["LOO-1", "LOO-2", "LOO-3"])
    }

    func testWorkAndReviewWaitForAReadingOnTheNewLinkEvenWhenNothingChanged() async throws {
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())", run: "running")
        await server.showQuestion(on: 2, pagePath: "study.html")
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        let repo = WorkId(HeldServer.repository)
        let work = WorkId(HeldServer.task(1))
        await feed.start()
        try await Self.until { !feed.liveMachines.isEmpty }
        let firstLink = try XCTUnwrap(feed.currentReadingLink)
        let live = try XCTUnwrap(feed.tree)
        let checkpoints = live.reviewCheckpoints(in: repo)
        let checkpoint = try XCTUnwrap(checkpoints.pages.first)
        XCTAssertEqual(checkpoints.waiting, [checkpoint.id])
        XCTAssertEqual(live.reviewOwner(of: checkpoint.address, in: repo), checkpoint.work)
        XCTAssertEqual(feed.row(work)?.status?.word, "Working")
        XCTAssertFalse(feed.shown(in: repo).agents.isEmpty)

        feed.pendingChanges.linkLost()
        XCTAssertNil(feed.currentReadingLink)
        let cached = try XCTUnwrap(feed.tree)
        XCTAssertEqual(cached, live.cached)
        XCTAssertTrue(feed.liveMachines.isEmpty)
        let offline = cached.reviewCheckpoints(in: repo)
        XCTAssertTrue(offline.pages.isEmpty)
        XCTAssertTrue(offline.waiting.isEmpty)
        XCTAssertNil(cached.reviewOwner(of: checkpoint.address, in: repo))
        XCTAssertTrue(feed.shown(in: repo).agents.isEmpty)
        XCTAssertEqual(feed.row(work)?.status?.word, "Unavailable")
        for filter in [WorkStatusFilter.waiting, .working, .stopped, .idle] {
            feed.filter = filter
            XCTAssertTrue(feed.shown(in: repo).rows.isEmpty)
        }
        feed.filter = .all

        feed.pendingChanges.linkReturned()
        XCTAssertNil(feed.currentReadingLink)
        XCTAssertEqual(feed.tree, cached)
        XCTAssertTrue(feed.shown(in: repo).agents.isEmpty)
        await feed.refresh()
        XCTAssertNotEqual(try XCTUnwrap(feed.currentReadingLink), firstLink)
        XCTAssertEqual(feed.tree, live)
        XCTAssertEqual(feed.row(work)?.status?.word, "Working")
        XCTAssertFalse(feed.shown(in: repo).agents.isEmpty)
    }

    func testMachineNamesDistinguishPairedFromOtherUnnamedMachines() async throws {
        let paired = "home_\(UUID().uuidString.lowercased())"
        let server = try HeldServer(machineID: paired)
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        XCTAssertEqual(feed.machineName(paired.uppercased()), "the paired Machine")
        XCTAssertEqual(feed.machineName("unreported"), "another Machine")
        XCTAssertNil(feed.remoteMachineName(paired.uppercased()))
        XCTAssertEqual(feed.remoteMachineName("unreported"), "another Machine")

        feed.ready.apply([paired, "peer"].map {
            .init(machine: $0, label: nil, reading: .unreachable(lastSeenAt: nil, reason: "Offline"))
        })
        XCTAssertEqual(feed.machineName(paired), "the paired Machine")
        XCTAssertEqual(feed.machineName("peer"), "another Machine")
        let review = await ReviewContents.load(machines: feed.ready.reports, local: paired,
                                               checkpoints: [], parentName: { _ in nil }) { _ in
            throw RegistryQueryError("Offline")
        }
        func banner() -> String {
            ReviewUnavailableCallout(review.unavailable, machineName: feed.machineName) {}.sentence
        }
        XCTAssertEqual(banner(), "Review unavailable on " + ["the paired Machine", "another Machine"].formatted())
        feed.ready.apply([.init(machine: "peer", label: "Workshop", reading: .unreachable(lastSeenAt: nil, reason: "Offline"))])
        XCTAssertEqual(feed.remoteMachineName("peer"), "Workshop")
        XCTAssertEqual(banner(), "Review unavailable on " + ["the paired Machine", "Workshop"].formatted())

        let work = WorkId(HeldServer.task(1))
        let error = ServerError(code: "not_found", failure: .sentence("Checkout missing."), data: .object([
            "reason": .string("checkout_missing"), "repository_id": .string(HeldServer.archive),
            "machine_id": .string(paired),
        ]))
        XCTAssertTrue(feed.ready.refusals.take(error, for: work))
        let callout = try XCTUnwrap(feed.checkoutCallout(for: work))
        _ = try callout.inspect().find(text: "Checkout missing on the paired Machine")
    }

    func testReviewKeepsPagesWhenThePeerGoesAway() async throws {
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())", run: "waiting")
        await server.showQuestion(on: 1, pagePath: "study.html")
        await server.setPeerOnline(true)
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await Self.until { feed.liveMachines.contains("mini") }
        let repo = WorkId(HeldServer.repository)
        let query = feed.client.query
        func load(_ checkpoints: ReviewCheckpoints) async -> ReviewContents {
            await ReviewContents.load(machines: feed.machines, local: feed.client.machineID,
                                      checkpoints: checkpoints.pages, parentName: { _ in nil }) { machine in
                try await query.workReview(repo, after: nil, on: machine)
            }
        }

        let both = try XCTUnwrap(feed.tree).reviewCheckpoints(in: repo)
        var review = await load(both)
        let pages = review.pages.map(\.id)
        XCTAssertEqual(review.pages.map(\.address.machine), [feed.client.machineID, "mini"])
        XCTAssertEqual(both.waiting, Set(pages))

        await server.setPeerOnline(false)
        try await Self.until { feed.liveMachines == [feed.client.machineID] }
        let local = try XCTUnwrap(feed.tree).reviewCheckpoints(in: repo)
        XCTAssertEqual(local.waiting, [try XCTUnwrap(pages.first)])
        review.apply(await load(local), appending: false)
        XCTAssertEqual(review.unavailable, [.init(machine: "mini", failed: false)])
        XCTAssertEqual(review.pages.map(\.id), pages)
        XCTAssertEqual(review.pages.map(\.title), ["Draft recovery", "Draft recovery"])
    }

    func testFailedFleetReadingKeepsReportsCachedUntilTheMachineIsLive() async throws {
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())")
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        let machine = feed.client.machineID
        await feed.start()
        try await Self.until { feed.liveMachines == [machine] }
        let tree = try XCTUnwrap(feed.tree)

        await server.showArchive(foundAt: [], source: .unavailable)
        await feed.refresh()
        try await Self.until { feed.failed }
        XCTAssertTrue(feed.liveMachines.isEmpty)
        XCTAssertEqual(feed.tree, tree.cached)
        XCTAssertTrue(feed.shown(in: nil).agents.isEmpty)

        await server.showArchive(foundAt: ["/src/moved"], source: .cached)
        await feed.refresh()
        try await Self.until { !feed.failed }
        XCTAssertNotNil(feed.currentReadingLink)
        XCTAssertTrue(feed.liveMachines.isEmpty)
        XCTAssertEqual(feed.machines[machine]?.registration(WorkId(HeldServer.archive))?.foundAt, ["/src/moved"])

        await server.showArchive(foundAt: ["/src/moved"], source: .live)
        await feed.refresh()
        try await Self.until { feed.liveMachines == [machine] }
        XCTAssertFalse(feed.shown(in: nil).agents.isEmpty)
        feed.pendingChanges.linkLost()
        XCTAssertEqual(feed.machines[machine]?.registration(WorkId(HeldServer.archive))?.foundAt, ["/src/moved"])
    }

    func testInlineReconnectWaitsForFreshTasksAndPinsTheRefusingPeer() async throws {
        let server = try HeldServer(machineID: "HOME_\(UUID().uuidString.lowercased())")
        await server.showArchive(foundAt: ["/src/moved"], source: .peer)
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await Self.until { feed.loaded }
        let work = WorkId(HeldServer.task(4))
        let archived = MobileWorkRow(id: work, identifier: "LOO-4", title: "Archived study")
        await server.refuseNextLaunch(on: "mini")
        feed.change(.runContinue(work: work), for: archived, verb: "started")
        try await Self.until { !feed.pendingChanges.hasPendingRunControl(for: work) }
        XCTAssertNil(feed.notices.current)

        func callout() throws -> MissingCheckoutCallout { try XCTUnwrap(feed.checkoutCallout(for: work)) }
        let live = try callout().inspect().find(button: "Reconnect")
        XCTAssertFalse(live.isDisabled())
        let peer = try XCTUnwrap(feed.machines["mini"])
        XCTAssertEqual(feed.liveMachines, ["mini"])
        feed.pendingChanges.linkLost()
        XCTAssertTrue(feed.liveMachines.isEmpty)
        XCTAssertTrue(try callout().inspect().find(button: "Reconnect").isDisabled())
        feed.pendingChanges.linkReturned()
        XCTAssertTrue(feed.liveMachines.isEmpty)
        XCTAssertEqual(feed.machines["mini"], peer.cached)
        XCTAssertTrue(try callout().inspect().find(button: "Reconnect").isDisabled())
        let paths = ["/src/copy", "/src/renamed"]
        let archive = WorkId(HeldServer.archive)
        await server.showArchive(foundAt: paths, source: .peer)
        await feed.refresh()
        try await Self.until {
            feed.liveMachines == ["mini"] && feed.machines["mini"]?.registration(archive)?.foundAt == paths
        }
        try live.tap()
        let choices = try callout().inspect().findAll(ViewType.Button.self) { try $0.labelView().text().string() == "Reconnect" }
        XCTAssertEqual(choices.count, paths.count)
        try XCTUnwrap(choices.dropFirst().first).tap()
        try await Self.until { await server.heldWrites.count == 1 }
        try await server.acceptNextWrite()
        try await Self.until { feed.checkoutCallout(for: work) == nil }
        XCTAssertEqual(feed.notices.current?.text, "Reconnected archive")
        let commands = await server.commands
        XCTAssertEqual(commands.count, 2)
        XCTAssertEqual(commands.last, .object([
            "kind": .string("repositories.set"), "machine": .string("mini"),
            "change": .object(["action": .string("relocate"), "repository": .string(HeldServer.archive),
                               "path": .string("/src/renamed")])
        ]))
    }

    func testOpeningAPausedTaskShowsChatWithoutATerminal() async throws {
        let id = "HOME_\(UUID().uuidString.lowercased())"
        let server = try HeldServer(machineID: id, paused: true)
        let client = server.client()
        let feed = WorkFeed(client: client)
        let root = MobileDeckView(feed: feed, machineMenu: .fixture)
        try root.inspect().find(button: "Work").tap()
        defer { try? feed.forget() }
        await feed.start()
        try await Self.until { feed.loaded }
        let row = try XCTUnwrap(feed.shown(in: WorkId(HeldServer.repository)).rows.first)
        XCTAssertEqual(feed.shown(in: nil).rows.map(\.id), [WorkId(HeldServer.repository)])
        XCTAssertTrue(feed.shown(in: WorkId("other-repository")).rows.isEmpty)
        root.deck.select(MobileWork(row))
        let workspace = try root.inspect().find(WorkPanelsView.self).actualView()
        XCTAssertNoThrow(try workspace.inspect().find(SessionChatView.self))
        XCTAssertThrowsError(try workspace.inspect().find(TerminalView.self))

        try workspace.inspect().find(button: "Use terminal here").tap()
        XCTAssertThrowsError(try workspace.inspect().find(TerminalView.self))
        let confirmation = try workspace.inspect().find(ViewType.ConfirmationDialog.self)
        XCTAssertEqual(try confirmation.title().string(), "Use terminal here?")
        try confirmation.find(button: "Cancel").tap()
        XCTAssertThrowsError(try workspace.inspect().find(TerminalView.self))
        let before = await server.terminalOperations
        XCTAssertEqual(before, [])

        try workspace.inspect().find(button: "Use terminal here").tap()
        try workspace.inspect().find(ViewType.ConfirmationDialog.self).find(button: "Open terminal").tap()
        let terminal = try workspace.inspect().find(SessionTerminal.self).actualView()
        XCTAssertEqual(terminal.link.target, .session(try XCTUnwrap(row.primarySession)))
        terminal.link.fit(columns: 46, rows: 40)
        try await Self.until { terminal.link.state == .notRunning }
        let after = await server.terminalOperations
        XCTAssertEqual(after, ["session.attach"])
        terminal.link.close()

        try workspace.inspect().find(button: "Back to Chat").tap()
        XCTAssertNoThrow(try workspace.inspect().find(SessionChatView.self))
        XCTAssertThrowsError(try workspace.inspect().find(TerminalView.self))
    }

    func testSetAsideTaskIsAvailableByIDOnly() async throws {
        let server = try HeldServer(machineID: "HOME_\(UUID().uuidString.lowercased())")
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await Self.until { feed.loaded }
        XCTAssertEqual(feed.tree?.repositories, [WorkId(HeldServer.repository)])
        let archived = try await feed.client.work(id: WorkId(HeldServer.task(4)))
        XCTAssertEqual(archived.title, "Archived study")
    }

    func testEachFilterReadsTheTreeAlreadyHeld() async throws {
        let server = try HeldServer(machineID: "HOME_\(UUID().uuidString.lowercased())")
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await Self.until { identifiers(feed).count == 3 }
        let first = WorkId(HeldServer.task(1))
        XCTAssertEqual(feed.shown(in: nil).agents.map(\.id), [first])
        feed.search = " LOO-2 "
        XCTAssertEqual(feed.shown(in: nil).rows.map(\.id), [WorkId(HeldServer.task(2))])
        XCTAssertTrue(feed.shown(in: nil).agents.isEmpty)
        feed.search = ""
        feed.filter = .working
        XCTAssertEqual(identifiers(feed), ["LOO-1"], "only LOO-1 is running")
        feed.filter = .idle
        XCTAssertEqual(feed.shown(in: nil).agents.map(\.id), [first])
        XCTAssertEqual(identifiers(feed), ["LOO-2", "LOO-3"])
        feed.filter = .waiting
        XCTAssertEqual(identifiers(feed), [])
        feed.filter = .stopped
        XCTAssertEqual(identifiers(feed), [])
        feed.filter = .done
        XCTAssertEqual(identifiers(feed), [])
        let subscribed = await server.subscriptions
        XCTAssertEqual(subscribed.count, 2, "a filter asks the Machine nothing")
    }

    func testWorkListRowShowsWhatTheMachineSaysOfIt() async throws {
        let id = "HOME_\(UUID().uuidString.lowercased())"
        let server = try HeldServer(machineID: id)
        let client = server.client()
        let feed = WorkFeed(client: client)
        defer { try? feed.forget() }
        await feed.start()
        try await Self.until { feed.loaded }
        let live = try XCTUnwrap(feed.shown(in: WorkId(HeldServer.repository)).rows.first)
        let list = WorkListView(feed: feed, machineMenu: .fixture,
                                open: { _ in }, scope: nil, active: nil, agentsExpanded: .constant(false), stepIn: { _ in })
        XCTAssertEqual(try list.link(live).inspect().find(text: "review").string(), "review")
        let idle = try XCTUnwrap(feed.row(WorkId(HeldServer.task(2))))
        XCTAssertEqual(idle.state, .idle)
        XCTAssertNil(idle.status)

        feed.pendingChanges.linkLost()
        let cached = try XCTUnwrap(feed.row(live.id))
        let timestamp = try XCTUnwrap(cached.unread)
        XCTAssertTrue(timestamp.hasPrefix("as of "))
        let row = try list.link(cached).inspect()
        let condition = try row.find(text: "Unavailable")
        XCTAssertEqual(try condition.accessibilityIdentifier(), "work-row-condition-\(live.id.rawValue)")
        _ = try row.find(text: timestamp)
        XCTAssertThrowsError(try row.find(text: "review"))
    }

    func testParentRowOmitsOwnSentenceWhenRollingUpDescendantStatus() async throws {
        let server = try HeldServer(machineID: "HOME_\(UUID().uuidString.lowercased())")
        await server.nestWork()
        await server.recordAnswer(reopenOn: 1)
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await Self.until { feed.loaded }
        let parent = try XCTUnwrap(feed.shown(in: WorkId("project_flow")).rows.first)
        XCTAssertEqual(parent.context, "Waiting for approval.")
        let list = WorkListView(feed: feed, machineMenu: .fixture,
                                open: { _ in }, scope: WorkId("project_flow"), active: nil,
                                agentsExpanded: .constant(false), stepIn: { _ in })
        XCTAssertEqual(try list.link(parent).inspect().find(text: "Waiting").string(), "Waiting")
        XCTAssertThrowsError(try list.link(parent).inspect().find(text: "Waiting for approval."))
    }

    func testCompleteHidesTheRowBeforeTheMachineAnswers() async throws {
        let machineID = "HOME_\(UUID().uuidString.lowercased())"
        let server = try HeldServer(machineID: machineID)
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await Self.until { identifiers(feed) == ["LOO-1", "LOO-2", "LOO-3"] }
        let working = try XCTUnwrap(feed.shown(in: nil).agents.first)
        feed.end(working, .complete)
        XCTAssertEqual(identifiers(feed), ["LOO-2", "LOO-3"], "gone in the swipe")
        XCTAssertTrue(feed.shown(in: nil).agents.isEmpty)
        XCTAssertEqual(feed.notices.current?.text, "Completed LOO-1")
        XCTAssertEqual(feed.notices.current?.action?.title, "Undo")
        try await Self.until { await server.writes.count == 1 }
        XCTAssertEqual(identifiers(feed), ["LOO-2", "LOO-3"], "still gone while the Machine holds its answer")
        let undo = try XCTUnwrap(feed.notices.current?.action)
        feed.notices.dismiss()
        undo.perform()
        XCTAssertEqual(identifiers(feed), ["LOO-1", "LOO-2", "LOO-3"], "Undo restores the row in the tap")
        XCTAssertEqual(feed.shown(in: nil).agents, [working])
        await feed.refresh()
        let held = await server.writes
        XCTAssertEqual(held.count, 1, "Undo waits for the command answer even across a fresh reading")
        try await server.queueCompletion("Completes when PR #912 merges")
        try await Self.until { await server.writes.count == 2 }
        XCTAssertNil(feed.notices.event, "A late answer must not offer Undo a second time")
        let commands = await server.commands
        XCTAssertEqual(commands.map { $0["kind"] }, [.string("work.complete"), .string("work.reopen")])
        let keys = await server.writes
        XCTAssertNotEqual(keys[0], keys[1])
        try await server.acceptNextWrite()
        try await Self.until { feed.pendingChanges.changes.isEmpty }
        XCTAssertEqual(identifiers(feed), ["LOO-1", "LOO-2", "LOO-3"])
    }

    private func endingFixture(openChildren: Int) async throws -> (HeldServer, WorkFeed, MobileWorkRow) {
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())", openChildren: [1: openChildren])
        let feed = WorkFeed(client: server.client())
        addTeardownBlock { @MainActor in try feed.forget() }
        await feed.start()
        try await Self.until { feed.loaded }
        return (server, feed, try XCTUnwrap(feed.row(WorkId(HeldServer.task(2)))))
    }

    func testASwipedParentStaysUntilAskedWhatHappensToItsChildren() async throws {
        let (server, feed, parent) = try await endingFixture(openChildren: 3)
        try await server.preview(["Release notes", "Update clients"], grandchild: true, destination: "Release")
        feed.end(parent, .complete)
        try await Self.until { feed.asking != nil }
        XCTAssertEqual(feed.asking?.title, "Complete LOO-2? 2 children are open")
        XCTAssertEqual(feed.asking?.message, "Release notes\nUpdate clients\n\nAbandoning also ends their open children.")
        XCTAssertEqual(feed.asking?.children?.moveTitle, "Move Children to Release")
        XCTAssertEqual(identifiers(feed), ["LOO-1", "LOO-2", "LOO-3"], "the row stays while the dialog asks")
        let reads = await server.completionReads
        XCTAssertEqual(reads, [.object(["kind": .string("work.completion"), "ending": .string("complete"),
                                        "work_ids": .array([.string(parent.id.rawValue)])])])
        feed.asking = nil
        let deck = MobileDeckView(feed: feed, machineMenu: .fixture)
        deck.deck.select(MobileWork(parent))
        try deck.inspect().find(WorkPanelsView.self).find(button: "Complete Work").tap()
        try await Self.until { feed.asking != nil }
        XCTAssertNil(feed.notices.current)
        let stillUnasked = await server.writes
        XCTAssertEqual(stillUnasked, [], "Complete Work waits for the child policy")

        feed.answer(try XCTUnwrap(feed.asking), with: .rehome)
        XCTAssertNil(feed.asking)
        XCTAssertEqual(feed.notices.current?.action?.title, "Reopen")
        XCTAssertEqual(identifiers(feed), ["LOO-1", "LOO-3"])
        try await Self.until { await server.writes.count == 1 }
        let commands = await server.commands
        XCTAssertEqual(commands.first?["kind"], .string("work.complete"))
        XCTAssertEqual(commands.first?["children"], .object(["policy": .string("rehome"), "seen": .array([
            .string("task_new_0"), .string("task_new_1"), .string("task_nested")
        ])]))

        try await server.preview(["Release notes", "Update clients", "Tag release"], merged: true)
        try await server.refuseOpenChildren()
        try await Self.until { feed.asking != nil }
        XCTAssertEqual(feed.asking?.title, "Complete LOO-2? 3 children are open")
        XCTAssertNil(feed.notices.current)
        XCTAssertEqual(feed.row(parent.id)?.ended, false)
    }

    func testAbandonMenuAsksAgainForANewChildBeforeSettlingTheTree() async throws {
        let (server, feed, parent) = try await endingFixture(openChildren: 1)
        try await server.preview(["Release notes"])
        let deck = MobileDeckView(feed: feed, machineMenu: .fixture)
        deck.deck.select(MobileWork(parent))
        try deck.inspect().find(WorkPanelsView.self).find(button: "Abandon Work…").tap()
        try await Self.until { feed.asking != nil }
        let question = try XCTUnwrap(feed.asking)
        XCTAssertEqual(question.title, "Abandon LOO-2? 1 child is open")
        XCTAssertTrue(question.message.hasPrefix("Cancels the Work, closes its PRs and deletes its branches."))
        XCTAssertEqual(feed.row(parent.id)?.ended, false)
        XCTAssertTrue(feed.pendingChanges.changes.isEmpty)
        feed.answer(question, with: .abandon)
        XCTAssertNil(feed.asking)
        XCTAssertEqual(feed.row(parent.id)?.ended, true)
        try await Self.until { await server.heldWrites.count == 1 }
        try await server.preview(["Release notes", "Update clients"], grandchild: true)
        try await server.refuseOpenChildren()
        try await Self.until { feed.asking != nil }
        let updated = try XCTUnwrap(feed.asking)
        XCTAssertEqual(updated.title, "Abandon LOO-2? 2 children are open")
        XCTAssertTrue(updated.message.contains("Update clients"))
        XCTAssertNil(feed.notices.current)
        XCTAssertEqual(feed.row(parent.id)?.ended, false)
        let reads = await server.completionReads
        XCTAssertEqual(reads.map { $0["ending"] }, [.string("abandon"), .string("abandon")])
        feed.answer(updated, with: .rehome)
        try await Self.until { await server.commands.count == 2 }
        let commands = await server.commands
        XCTAssertEqual(commands.map { $0["kind"] }, [.string("work.abandon"), .string("work.abandon")])
        XCTAssertEqual(commands[0]["work_id"], .string(parent.id.rawValue))
        XCTAssertEqual(commands[0]["children"], .object(["policy": .string("abandon"),
                                                        "seen": .array([.string("task_new_0")])]))
        XCTAssertEqual(commands[1]["children"], .object(["policy": .string("rehome"), "seen": .array([
            .string("task_new_0"), .string("task_new_1"), .string("task_nested")
        ])]))
        XCTAssertNil(feed.notices.current)
    }

    func testRefusedLeafAsksAboutChildrenWithoutAPrematureNotice() async throws {
        for ending in [WorkEnding.complete, .abandon] {
            let (server, feed, row) = try await endingFixture(openChildren: 0)
            var shown = false
            feed.end(row, ending) { shown = true }
            if ending == .abandon {
                let question = try XCTUnwrap(feed.asking)
                XCTAssertEqual(question.title, "Abandon LOO-2?")
                XCTAssertNil(question.children)
                XCTAssertTrue(feed.pendingChanges.changes.isEmpty)
                feed.answer(question, with: nil)
            } else {
                XCTAssertEqual(feed.notices.current?.text, "Completed LOO-2")
            }
            try await Self.until { await server.heldWrites.count == 1 }
            let commands = await server.commands
            XCTAssertEqual(commands.first?["kind"], .string("work.\(ending.rawValue)"))
            XCTAssertEqual(commands.first?["children"], .null)
            let posted = feed.notices.posted
            try await server.preview(["Release notes"], merged: true)
            try await server.refuseOpenChildren()
            try await Self.until { feed.asking != nil }
            let reads = await server.completionReads
            XCTAssertEqual(reads.map { $0["ending"] }, [.string(ending.rawValue)])
            XCTAssertEqual(feed.asking?.ending, ending)
            XCTAssertEqual(feed.asking?.children?.allMerged, true)
            feed.asking?.show?.perform()
            XCTAssertTrue(shown)
            XCTAssertEqual(feed.notices.posted, posted)
            XCTAssertNil(feed.notices.current)
            XCTAssertEqual(feed.row(row.id)?.ended, false)
        }
    }

    func testEmptyPreviewConfirmsAbandonButNeverRetriesARefusedWrite() async throws {
        let (server, feed, row) = try await endingFixture(openChildren: 1)
        try await server.preview([])
        feed.end(row, .abandon)
        try await Self.until { feed.asking != nil }
        XCTAssertNil(feed.asking?.children)
        XCTAssertTrue(feed.pendingChanges.changes.isEmpty)
        feed.asking = nil

        var shown = false
        feed.end(row, .complete) { shown = true }
        try await Self.until { await server.heldWrites.count == 1 }
        XCTAssertEqual(feed.notices.current?.action?.title, "Undo")
        try await server.refuseOpenChildren()
        try await Self.until { feed.notices.current?.text == "LOO-2 couldn't be completed: Children changed." }
        feed.notices.current?.action?.perform()
        XCTAssertTrue(shown)
        XCTAssertNil(feed.asking)
        let writes = await server.writes
        XCTAssertEqual(writes.count, 1)
    }

    func testFailedPreviewLeavesTheParentInPlace() async throws {
        let (server, feed, row) = try await endingFixture(openChildren: 1)
        feed.end(row, .abandon)
        try await Self.until { feed.notices.current != nil }
        XCTAssertTrue(try XCTUnwrap(feed.notices.current).text.hasPrefix("Couldn’t check open children"))
        XCTAssertNil(feed.asking)
        XCTAssertEqual(feed.row(row.id)?.ended, false)
        let writes = await server.writes
        XCTAssertTrue(writes.isEmpty)
    }

    func testASwipedLeafSendsNoChildren() async throws {
        let machineID = "HOME_\(UUID().uuidString.lowercased())"
        let server = try HeldServer(machineID: machineID, openChildren: [1: 3])
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await Self.until { identifiers(feed).count == 3 }
        let row = feed.shown(in: WorkId(HeldServer.repository)).rows[0]
        let leaf = MobileWorkRow(id: row.id, title: row.title)
        feed.end(leaf, .complete)
        XCTAssertNil(feed.asking)
        XCTAssertEqual(feed.notices.current?.text, "Completed Session input study")
        try await Self.until { await server.writes.count == 1 }
        let commands = await server.commands
        XCTAssertEqual(commands.first?["work_id"], .string(leaf.id.rawValue))
        XCTAssertEqual(commands.first?["children"], .null)
    }

    func testAbandonNoticesOnlyRetainedCleanup() async throws {
        let sentence = "LOO-19 is canceled. Checkout has uncommitted changes. Discard them: lf work abandon 9c4e12 --force"
        for cleaned in [true, false] {
            let (server, feed, row) = try await endingFixture(openChildren: 0)
            var shown = false
            feed.end(row, .abandon) { shown = true }
            feed.answer(try XCTUnwrap(feed.asking), with: nil)
            try await Self.until { await server.heldWrites.count == 1 }
            XCTAssertNil(feed.notices.current)
            let retained: any Sendable = cleaned ? NSNull() : sentence
            try await server.acceptNextWrite(result: ["label": "server-label", "retained": retained] as [String: any Sendable])
            try await Self.until { feed.pendingChanges.changes.isEmpty }
            if cleaned {
                XCTAssertNil(feed.notices.current)
                continue
            }
            XCTAssertEqual(feed.notices.event?.text, sentence)
            let root = MobileDeckView(feed: feed, machineMenu: .fixture)
            root.deck.homePage = .work
            for theme in [ThemeDefinition.dark, .light, try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })] {
                try await capture(root.scene(theme), name: "notice-abandon-retained-\(theme.name)", width: 375)
            }
            feed.notices.event?.action?.perform()
            XCTAssertTrue(shown)
        }
    }

    func testMalformedAbandonResultReportsReadFailure() async throws {
        let (server, feed, row) = try await endingFixture(openChildren: 0)
        feed.end(row, .abandon)
        feed.answer(try XCTUnwrap(feed.asking), with: nil)
        try await Self.until { await server.heldWrites.count == 1 }
        try await server.acceptNextWrite()
        try await Self.until { feed.pendingChanges.changes.isEmpty }
        XCTAssertTrue(try XCTUnwrap(feed.notices.current).text.hasPrefix("Couldn’t read the abandon result"))
    }

    func testQueuedCompletionKeepsTheTitleWithoutAnIdentifier() async throws {
        let titles = ["Update the guide", "Update the guide to restoring a session after a connection drops during a code review"]
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())",
                                    leadingRepository: ("Docs", titles))
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await Self.until { feed.loaded }
        for (index, name) in ["Update the guide", "Update the guide to restoring a session…"].enumerated() {
            let leaf = try XCTUnwrap(feed.row(WorkId(HeldServer.task(5 + index))))
            feed.end(leaf, .complete)
            XCTAssertEqual(feed.notices.event?.text, "Completed \(titles[index])")
            try await Self.until { await server.heldWrites.count == 1 }
            try await server.queueCompletion("Completes when PR #912 merges")
            try await Self.until { feed.pendingChanges.changes.isEmpty }
            XCTAssertEqual(feed.notices.event?.text, "\(name): Completes when PR #912 merges")
        }

        let root = MobileDeckView(feed: feed, machineMenu: .fixture)
        root.deck.homePage = .work
        try await capture(root.scene(.light), name: "notice-leaf-waiting-long-title", width: 375)
    }

    func testQueuedCompletionReturnsOpenWithUndo() async throws {
        let (server, feed, leaf) = try await endingFixture(openChildren: 0)
        feed.end(leaf, .complete)
        let key = try XCTUnwrap(feed.notices.event?.key)
        try await Self.until { await server.heldWrites.count == 1 }
        try await server.queueCompletion("Completes when PR #912 merges")
        try await Self.until { feed.pendingChanges.changes.isEmpty }
        XCTAssertEqual(feed.row(leaf.id)?.ended, false)
        XCTAssertEqual(feed.notices.event?.key, key)
        XCTAssertEqual(feed.notices.event?.text, "LOO-2: Completes when PR #912 merges")
        let undo = try XCTUnwrap(feed.notices.event?.action)
        XCTAssertEqual(undo.title, "Undo")

        let root = MobileDeckView(feed: feed, machineMenu: .fixture)
        root.deck.homePage = .work
        for theme in [ThemeDefinition.dark, .light, try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })] {
            try await capture(root.scene(theme), name: "notice-leaf-waiting-\(theme.name)", width: 375)
        }

        undo.perform()
        try await Self.until { await server.writes.count == 2 }
        let commands = await server.commands
        XCTAssertEqual(commands.map { $0["kind"] }, [.string("work.complete"), .string("work.reopen")])
        XCTAssertEqual(commands.last?["work_id"], .string(leaf.id.rawValue))
        try await server.acceptNextWrite()
        try await Self.until { feed.pendingChanges.changes.isEmpty }
    }

    func testARefusedCompleteReturnsTheRowAndItsNoticeShowsTheTask() async throws {
        let machineID = "HOME_\(UUID().uuidString.lowercased())"
        let server = try HeldServer(machineID: machineID)
        await server.refuse("its PR #12 was closed without merging")
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await Self.until { identifiers(feed).count == 3 }
        var shown = false
        feed.end(feed.shown(in: WorkId(HeldServer.repository)).rows[1], .complete) { shown = true }
        try await Self.until { feed.notices.current?.text.contains("couldn't be completed") == true }
        XCTAssertEqual(identifiers(feed), ["LOO-1", "LOO-2", "LOO-3"])
        XCTAssertEqual(feed.notices.current?.text, "LOO-2 couldn't be completed: its PR #12 was closed without merging")
        XCTAssertEqual(feed.notices.current?.action?.title, "Show")
        feed.notices.current?.action?.perform()
        XCTAssertTrue(shown)
    }
}
