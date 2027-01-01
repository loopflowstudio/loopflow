import Foundation
import Loopflow
@testable import LoopflowMac

/// The scenario is made from the strict contract fixtures, with a second
/// Machine and enough sibling Work to exercise the cached first paint.
actor WorkFixtureTransport: WorkTransport {
    enum Read { case completion, routing, usage, run, shell }
    private var failures: [Read: RegistryQueryError] = [:]

    func fail(_ read: Read, with error: RegistryQueryError?) { failures[read] = error }

    private var workListFailure: String?
    private let workOrder: [WorkId]
    private var works: [WorkId: Work]
    private var routes: [WorkId: String]
    private var workRevisions: Revisions
    private typealias WorkFeed = AsyncThrowingStream<Reading<WorkList>, any Error>
    private var workFeeds: [UUID: (includeEnded: Bool, stream: WorkFeed.Continuation)] = [:]
    private let fixtureDetail: WorkDetail
    private let emptyProof: WorkProof
    private var workProofs: [WorkId: WorkProof]
    private let routingSeed: [String: SkillRoute]
    private let layerSeed: ConfigExplain
    private let fixtureUsage: UsageReport
    private var usageRead: (@Sendable () async throws -> RepositoryUsageSeries)?
    private(set) var usageReadCount = 0
    private var membership: Repositories?
    private(set) var repositoryChanges: [(change: RepositoryChange, machine: String?)] = []
    private var repositoryWrite: (@Sendable () throws -> Repositories)?
    private var continueFailure: ServerError?
    private(set) var continuedRuns: [(WorkId, String)] = []
    private var routeChanges: [WorkId: [String: ConfigValue]] = [:]
    private let localMachineId: String
    private var runs: [String: [RunId: Run]]
    private var sessions: [String: [String: Session]]
    private var readings: [String: MachineReport]
    private var stateReadings: [String: MachineReadingValue<MachineState>] = [:]
    private var setAside: SetAside = .known(repositories: [])
    private var feeds: [UUID: AsyncThrowingStream<Reading<FleetState>, any Error>.Continuation] = [:]
    struct AttendWrite: Sendable {
        let work: WorkId
        let attended: Bool
        let machine: String
        let requestID: String
    }
    private(set) var attendWrites: [AttendWrite] = []
    private var attendWrite: (@Sendable (AttendWrite) async throws -> AttendReceipt)?

    enum TriageAction: Equatable, Sendable {
        case pause(run: RunId, on: String)
        case complete, abandon, reopen
    }
    private var retainedAbandons: [WorkId: String] = [:]
    private var triageWrite: (@Sendable (TriageAction, WorkId) async throws -> Void)?
    private(set) var triageWrites: [(action: TriageAction, work: WorkId, children: TaskChildChoice?)] = []
    private(set) var sessionFeedOpens: [WorkTreeProjection.SessionAddress: Int] = [:]
    private var sessionFeeds: [String: [String: [UUID: AsyncThrowingStream<Session, any Error>.Continuation]]] = [:]
    private(set) var closedShells: [String] = []
    private var sessionScript = "printf 'Work fixture terminal\\r\\n'; exec /bin/cat"
    private var shellScript = echoingRelayScript
    private(set) var shellStarts: [String] = []
    var closeFailure: ServerError?
    private(set) var attachmentCalls = 0
    private var attachmentFailures: [ServerError] = []
    private(set) var previewCalls: [SteerTarget] = []
    private var onCheckpointReply: (@MainActor @Sendable () async -> Void)?
    private var onSteerSaved: (@MainActor @Sendable () async throws -> Void)?
    private var steers: [String: Steer] = [:]
    private var steerFeeds: [String: [UUID: AsyncThrowingStream<Steer, any Error>.Continuation]] = [:]
    private var viewerFailure: ServerError?
    private(set) var viewerLaunches: [(viewer: WorkTerminalViewer, session: String, machine: String)] = []
    private var loseCheckpointResponse = false
    private(set) var checkpointReads: [WaitingStop.ID] = []
    private(set) var checkpointWrites: [CheckpointReplyRequest] = []
    private(set) var callCount = 0
    private(set) var runReadCount = 0
    private(set) var workTreeScopes: [Bool] = []

    init(
        lowDisk: Bool = true,
        workListFailure: String? = nil,
        providerLimited: Bool = true,
        secondLabel: String = "Studio Mac",
        workCount: Int = 250,
        nestedTail: Bool = false,
        branchSize: Int = 0,
        studioPullRequestURL: String = "https://example.com/studio/pull/43"
    ) throws {
        self.workListFailure = workListFailure
        let work = try loadFixture("contract_work.json")
        var listObject: [String: Any] = try Self.cast(work["list"])
        var nodes: [[String: Any]] = try Self.cast(listObject["works"])
        let task: [String: Any] = try Self.cast(nodes.last)
        let total = max(workCount, nodes.count + 1) // The second Machine runs the first sibling.
        for index in nodes.count..<total {
            var sibling = task
            sibling["owner"] = NSNull()
            sibling["id"] = String(format: "00000000-0000-4000-8000-%012d", index + 1)
            sibling["short_name"] = "fixture-\(index)"
            sibling["title"] = "Fixture Work \(index)"
            if (5..<(5 + branchSize)).contains(index) {
                sibling["parent_id"] = nodes[4]["id"]
            } else if nestedTail && index >= total - 3 && index > 0 {
                sibling["parent_id"] = nodes[index - 1]["id"]
            }
            nodes.append(sibling)
        }
        var ended = task
        ended["id"] = String(format: "00000000-0000-4000-8000-%012d", total + 1)
        ended["short_name"] = "retired-fixture"
        ended["title"] = "Retired fixture"
        ended["ended"] = ["at": 1_796_000_000, "reason": "completed"]
        listObject["works"] = nodes + [ended]
        let archived: WorkList = try Self.decode(listObject)
        workOrder = archived.works.map(\.id)
        workRevisions = archived.revisions
        works = Dictionary(uniqueKeysWithValues: archived.works.map { ($0.id, $0) })
        let detail: [String: Any] = try Self.cast(work["detail"])
        fixtureDetail = try Self.decode(detail)
        emptyProof = try Self.decode([
            "receipts": [], "availability": ["kind": "available"], "truncated": false,
        ])
        workProofs = [fixtureDetail.work.id: try Self.decode([
            "receipts": [[
                "command": "swift test --filter WorkDesktopTests", "outcome": "passed", "duration_ms": 420,
                "at": "2026-12-08T06:15:00Z", "session_id": "session_00000000000000000000000000000001",
                "stale_after_edits": false,
            ]],
            "availability": ["kind": "available"], "truncated": false,
        ])]
        routingSeed = try Self.decode(loadFixture("contract_config_routes.json"))
        layerSeed = try Self.decode(loadFixture("contract_config_explain.json"))
        fixtureUsage = try Self.decode(loadFixture("contract_usage_report.json"))

        let readingData = try loadFixtureData("contract_machine_reading.json")
        let machineReadings = try JSONDecoder().decode(FleetState.self, from: readingData).machines
        let laptopReading = try Self.cast(machineReadings.first) as MachineReading<MachineState>
        let overlay = try loadFixture("contract_machine_state.json")
        let laptopSeed: MachineState = try Self.decode(overlay)
        var laptopFields = overlay
        if !providerLimited { laptopFields["provider_limits"] = [] }
        var laptopUnbound: [[String: Any]] = try Self.cast(overlay["unbound_workspaces"])
        for index in laptopUnbound.indices { laptopUnbound[index]["pull_request"] = NSNull() }
        laptopFields["unbound_workspaces"] = laptopUnbound
        let rows: [[String: Any]] = try Self.cast(overlay["works"])
        var first: [String: Any] = try Self.cast(rows.first)
        var checkpoints: [[String: Any]] = try Self.cast(first["checkpoints"])
        for index in checkpoints.indices { checkpoints[index]["addressee"] = ["kind": "person"] }
        first["checkpoints"] = checkpoints
        var bound: [[String: Any]] = try Self.cast(first["workspaces"])
        for index in bound.indices {
            bound[index]["landing"] = NSNull()
            bound[index]["ci_incident"] = NSNull()
        }
        first["workspaces"] = bound
        laptopFields["works"] = [first] + rows.dropFirst()
        if !lowDisk { laptopFields["disk"] = NSNull() }
        let laptop: MachineState = try Self.decode(laptopFields)
        let laptopId = laptopReading.machine

        let secondId = "home_00000000000000000000000000000001"
        var second = overlay
        if !providerLimited { second["provider_limits"] = [] }
        if !lowDisk { second["disk"] = NSNull() }
        second["repositories"] = []
        second["unbound_sessions"] = []
        let primaryWorkId: String = try Self.cast(first["work_id"])
        var running = first
        running["work_id"] = nodes[4]["id"]
        running["primary_run"] = [
            "id": "run_work_fixture",
            "state": "running",
            "current_step_id": "step_work_fixture",
        ]
        running.setExecutionStatus(.working)
        running["checkpoints"] = []
        running["workspaces"] = []
        let studioPresence: [String: Any] = [
            "id": "session_work_fixture", "title": "Fixture Work 4", "state": "active", "availability": NSNull(), "workspace_id": NSNull(),
        ]
        running["sessions"] = [studioPresence]
        running["agent"] = [
            "session_id": "session_work_fixture", "harness": "codex",
            "model": "gpt-6.2-sol", "label": "Codex · gpt-6.2-sol",
        ]
        running["sentence"] = "Implement is running."
        let companionId = "session_work_companion"
        let companionPresence: [String: Any] = [
            "id": companionId, "title": "Inspect the checked head", "state": "active", "availability": "available", "workspace_id": NSNull(),
        ]
        second["works"] = [running, [
            "work_id": primaryWorkId, "attended": false, "auto": false, "status": "idle", "status_word": NSNull(), "failed": false,
            "completion": NSNull(), "primary_run": NSNull(), "agent": NSNull(), "checkpoints": [],
            "workspaces": [], "sessions": [companionPresence], "primary_session_id": NSNull(), "sentence": "A Session is attached.",
        ]]

        let seedWork = try Self.cast(laptopSeed.works.first) as WorkExecution
        var landing = try Self.fields(Self.cast(seedWork.workspaces.first?.landing) as Landing)
        let unbound: [[String: Any]] = try Self.cast(overlay["unbound_workspaces"])
        var workspace: [String: Any] = try Self.cast(unbound.first)
        let workspaceId = "ws_work_fixture"
        let landingId = "landing_work_fixture"
        landing["id"] = landingId
        workspace["id"] = workspaceId
        workspace["landing"] = landing
        let head: String = try Self.cast(landing["requested_head_sha"])
        workspace["pull_request"] = [
            "id": "pr_work_fixture", "phase": "open", "number": 43,
            "url": studioPullRequestURL, "head_sha": head,
        ]
        second["unbound_workspaces"] = [workspace]
        let studio: MachineState = try Self.decode(second)
        let runObjects: [[String: Any]] = try Self.cast(loadFixture("contract_run.json")["runs"])
        let laptopRun: Run = try Self.decode(Self.cast(runObjects.first))
        var studioRunObject: [String: Any] = try Self.cast(runObjects.first)
        studioRunObject["status"] = running["primary_run"]
        studioRunObject["work_id"] = running["work_id"]
        studioRunObject["workspace_id"] = NSNull()
        studioRunObject["flow"] = ["kind": "named", "name": "build"]
        studioRunObject["steps"] = [[
            "id": "step_work_fixture", "execution_ordinal": 1, "name": "implement",
            "state": "running", "session_id": "session_work_fixture", "stop": NSNull(),
            "exit_code": NSNull(), "error": NSNull(),
        ]]
        studioRunObject["sentence"] = running["sentence"]
        let studioRun: Run = try Self.decode(studioRunObject)
        runs = [laptopId: [laptopRun.status.id: laptopRun], secondId: [studioRun.status.id: studioRun]]

        let sessionObjects: [[String: Any]] = try Self.cast(loadFixture("contract_session.json")["sessions"])
        let laptopSessions: [Session] = try sessionObjects.map(Self.decode)
        var studioSession = try Self.cast(sessionObjects.first) as [String: Any]
        studioSession["status"] = studioPresence
        studioSession["work_id"] = running["work_id"]
        studioSession["viewers"] = NSNull()
        studioSession["run_id"] = studioRun.status.id.rawValue
        studioSession["run_step_id"] = studioRun.status.currentStepId?.rawValue
        studioSession["ended_at"] = NSNull()
        var companion = studioSession
        companion["status"] = companionPresence
        companion["work_id"] = primaryWorkId
        companion["run_id"] = NSNull()
        companion["run_step_id"] = NSNull()
        sessions = [
            laptopId: Dictionary(uniqueKeysWithValues: laptopSessions.map { ($0.status.id, $0) }),
            secondId: ["session_work_fixture": try Self.decode(studioSession), companionId: try Self.decode(companion)],
        ]
        localMachineId = laptopId
        routes = Dictionary(uniqueKeysWithValues: workOrder.map { ($0, laptopId) })
        readings = [
            laptopId: .init(name: laptopReading.label, state: laptop),
            secondId: .init(name: secondLabel, state: studio),
        ]
    }

    init(stage: WorkflowStage) throws {
        typealias Fields = WorkflowStage.Fields
        let work = try loadFixture("contract_work.json")
        var tree: Fields = try Self.cast(work["list"])
        var nodes: [Fields] = try Self.cast(tree["works"])
        stage.populate(&nodes)
        tree["works"] = nodes
        let all: WorkList = try Self.decode(tree)
        workOrder = all.works.map(\.id)
        workRevisions = all.revisions
        works = Dictionary(uniqueKeysWithValues: all.works.map { ($0.id, $0) })
        let lineage = nodes.prefix(4)
        var detail: Fields = try Self.cast(work["detail"])
        detail["work"] = lineage.last
        detail["lineage"] = Array(lineage)
        detail["brief"] = stage.brief
        detail["spend"] = ["machines": []]
        detail["execution"] = NSNull()
        detail["comments"] = []
        detail["memory"] = []
        detail["settings"] = []
        fixtureDetail = try Self.decode(detail)
        emptyProof = try Self.decode([
            "receipts": [], "availability": ["kind": "available"], "truncated": false,
        ])
        workProofs = [:]
        if stage.waiting {
            workProofs[fixtureDetail.work.id] = try Self.decode([
                "receipts": [[
                    "command": "swift test --filter TransportTests", "outcome": "passed", "duration_ms": 1730,
                    "at": "2026-12-08T06:15:00Z", "session_id": "session_00000000000000000000000000000001",
                    "stale_after_edits": false,
                ]],
                "availability": ["kind": "available"], "truncated": false,
            ])
        }
        routingSeed = try Self.decode(loadFixture("contract_config_routes.json"))
        layerSeed = try Self.decode(loadFixture("contract_config_explain.json"))
        fixtureUsage = try Self.decode(loadFixture("contract_usage_report.json"))
        var machine = try loadFixture("contract_machine_state.json")
        machine["repositories"] = []
        machine["provider_limits"] = []
        machine["disk"] = NSNull()
        machine["unbound_sessions"] = []
        machine["unbound_workspaces"] = []
        let rows: [Fields] = try Self.cast(machine["works"])
        var primary: Fields = try Self.cast(rows.first)
        var executions: [Fields] = []
        for node in all.works.dropFirst() {
            let index = Self.executionIndex(for: node.id, in: &executions)
            executions[index]["attended"] = true
        }
        let laptop = "home_00000000000000000000000000000002"
        localMachineId = laptop
        routes = Dictionary(uniqueKeysWithValues: workOrder.map { ($0, laptop) })
        runs = [:]
        sessions = [:]
        if stage != .fresh {
            let workspaces: [Fields] = try Self.cast(primary["workspaces"])
            var workspace: Fields = try Self.cast(workspaces.first)
            workspace["landing"] = NSNull()
            workspace["ci_incident"] = NSNull()
            let checkpoints: [Fields] = try Self.cast(primary["checkpoints"])
            var checkpoint: Fields = try Self.cast(checkpoints.first)
            checkpoint["addressee"] = ["kind": "person"]
            let runObjects: [Fields] = try Self.cast(loadFixture("contract_run.json")["runs"])
            var run: Fields = try Self.cast(runObjects.first)
            try stage.configure(&primary, workspace: &workspace, checkpoint: &checkpoint, run: &run)
            primary["attended"] = true
            let index = Self.executionIndex(for: fixtureDetail.work.id, in: &executions)
            executions[index] = primary
            let workflow: Run = try Self.decode(run)
            runs[laptop] = [workflow.status.id: workflow]
            let sessionObjects: [Fields] = try Self.cast(loadFixture("contract_session.json")["sessions"])
            var session: Fields = try Self.cast(sessionObjects.first)
            let presence: [Fields] = try Self.cast(primary["sessions"])
            session["status"] = presence.first
            let thread: Session = try Self.decode(session)
            sessions[laptop] = [thread.status.id: thread]
        }
        machine["works"] = executions
        let state: MachineState = try Self.decode(machine)
        readings = [laptop: .init(name: "MacBook", state: state)]
    }

    private func workList(includeEnded: Bool) -> WorkList {
        let rows = workOrder.compactMap { works[$0] }.filter { includeEnded || $0.ended == nil }
        let listed = includeEnded ? routes : routes.filter { works[$0.key]?.ended == nil }
        return WorkList(works: rows, routes: listed, revisions: workRevisions)
    }

    /// Bare fixtures for preparing a demo cache without first opening feeds.
    func snapshot() -> DesktopSnapshotCache.Snapshot {
        .init(work: workList(includeEnded: false), machines: readings, setAside: setAside)
    }

    func observeWorkTree(includeEnded: Bool) -> AsyncThrowingStream<Reading<WorkList>, any Error> {
        callCount += 1
        workTreeScopes.append(includeEnded)
        let (stream, continuation) = WorkFeed.makeStream(bufferingPolicy: .bufferingNewest(1))
        if let workListFailure {
            continuation.finish(throwing: RegistryQueryError(workListFailure))
            return stream
        }
        let token = UUID()
        workFeeds[token] = (includeEnded, continuation)
        continuation.yield(.available(workList(includeEnded: includeEnded)))
        continuation.onTermination = { [weak self] _ in
            Task { await self?.removeWorkFeed(token) }
        }
        return stream
    }

    private func removeWorkFeed(_ token: UUID) { workFeeds[token] = nil }

    func localMachine() -> String { localMachineId }

    func handleAttendWrites(_ write: @escaping @Sendable (AttendWrite) async throws -> AttendReceipt) {
        attendWrite = write
    }

    func handleTriageWrites(_ write: @escaping @Sendable (TriageAction, WorkId) async throws -> Void) {
        triageWrite = write
    }

    func pauseWork(_ work: WorkId, run: RunId, on machine: String) async throws {
        try await recordTriage(.pause(run: run, on: machine), work)
    }

    private var prPhases: [WorkId: PrPhase] = [:]

    func setRetainedAbandon(for ids: [WorkId], sentence: String? = nil) {
        for id in ids {
            if let node = works[id] { retainedAbandons[id] = sentence ?? "Server retained \(node.displayName)" }
        }
    }

    func setPR(_ phase: PrPhase, for ids: [WorkId]) {
        for id in ids { prPhases[id] = phase }
    }

    private func hasUnmergedPR(_ work: WorkId) -> Bool {
        guard let phase = prPhases[work] else { return false }
        return phase != .working && phase != .merged
    }

    func completionPreview(_ selection: [WorkId], ending: WorkEnding) throws -> CompletionPreview {
        if let error = failures[.completion] { throw error }
        let tree = WorkScopes(works: workList(includeEnded: true).works)
        let selected = Set(selection)
        var descendants: [WorkId] = []
        func children(_ id: WorkId) -> [Work] {
            tree.children[id, default: []].compactMap { tree.works[$0] }
                .filter { $0.isOpen && !selected.contains($0.id) }
        }
        func visit(_ work: Work) {
            descendants.append(work.id)
            children(work.id).forEach(visit)
        }
        var parents: [CompletionParent] = []
        for id in selection where ending == .abandon || !hasUnmergedPR(id) {
            let direct = children(id)
            guard let parent = tree.works[id], parent.isOpen, !direct.isEmpty else { continue }
            direct.forEach(visit)
            let destination = tree.ancestors(of: id).first { !$0.isRepository && $0.isOpen && !selected.contains($0.id) }
            parents.append(CompletionParent(work: parent, children: direct, destination: destination))
        }
        return CompletionPreview(parents: parents, descendants: descendants,
                                 allMerged: !descendants.isEmpty && descendants.allSatisfy { prPhases[$0] == .merged },
                                 openGrandchildren: descendants.count > parents.flatMap(\.children).count)
    }

    func completeWork(_ work: WorkId, children: TaskChildChoice?) async throws
        -> (revisions: Revisions?, receipt: TaskCompletionReceipt) {
        let open = works.values.filter { $0.parentId == work && $0.isOpen }
        try await triageWrite?(.complete, work)
        guard let node = works[work] else { throw FixtureError.missingWork }
        if hasUnmergedPR(work) {
            guard open.isEmpty, prPhases[work] != .abandoned else {
                let sentence = "PR #1979 has not merged; merge it or abandon the Task"
                throw ServerError(code: "conflict", failure: .sentence(sentence), data: .null)
            }
            triageWrites.append((.complete, work, children))
            let wait = prPhases[work] == .publishing ? "its pull request opens and merges" : "PR #1979 merges"
            return (workRevisions, TaskCompletionReceipt(pending: "\(node.displayName) will complete when \(wait)", children: []))
        }
        triageWrites.append((.complete, work, children))
        return (try setWorkEnded(work, reason: .completed), TaskCompletionReceipt(pending: nil, children: open.map { .string($0.id.rawValue) }))
    }

    func abandonWork(_ work: WorkId, children: TaskChildChoice?) async throws
        -> (revisions: Revisions?, receipt: AbandonOutcome) {
        try await recordTriage(.abandon, work, children: children)
        guard let node = works[work] else { throw FixtureError.missingWork }
        let receipt = AbandonOutcome(label: node.displayName, retained: retainedAbandons[work])
        return (try setWorkEnded(work, reason: .abandoned), receipt)
    }

    func reopenWork(_ work: WorkId) async throws -> Revisions? {
        try await recordTriage(.reopen, work)
        return try setWorkEnded(work, reason: nil)
    }

    func moveWork(_ work: WorkId, to parent: WorkId) throws {
        guard let node = works[work] else { throw FixtureError.missingWork }
        var fields = try Self.fields(node)
        fields["parent_id"] = parent.rawValue
        works[work] = try Self.decode(fields) as Work
        workRevisions.domains["planning", default: 0] += 1
        publishWorkList()
    }

    @discardableResult
    func setWorkEnded(_ work: WorkId, reason: WorkEndReason?) throws -> Revisions {
        guard let node = works[work] else { throw FixtureError.missingWork }
        var fields = try Self.fields(node)
        fields["ended"] = reason.map { ["at": 1_796_000_000, "reason": $0.rawValue] as [String: Any] } ?? NSNull()
        works[work] = try Self.decode(fields) as Work
        workRevisions.domains["planning", default: 0] += 1
        publishWorkList()
        return workRevisions
    }

    func publishRoute(_ machine: String?, for work: WorkId) {
        routes[work] = machine
        publishWorkList()
    }

    private func publishWorkList() {
        for feed in workFeeds.values {
            feed.stream.yield(.available(workList(includeEnded: feed.includeEnded)))
        }
    }

    private func recordTriage(_ action: TriageAction, _ work: WorkId, children: TaskChildChoice? = nil) async throws {
        try await triageWrite?(action, work)
        triageWrites.append((action, work, children))
    }

    func attendWork(_ work: WorkId, attended: Bool, on machine: String, requestID: String) async throws -> AttendReceipt {
        callCount += 1
        let write = AttendWrite(work: work, attended: attended, machine: machine, requestID: requestID)
        attendWrites.append(write)
        if let attendWrite { return try await attendWrite(write) }
        guard works[work] != nil else { throw FixtureError.missingWork }
        guard isAvailable(machine), let state = readings[machine]?.state else { throw FixtureError.offline }
        var body = try Self.fields(state)
        var rows: [[String: Any]] = try Self.cast(body["works"])
        let index = Self.executionIndex(for: work, in: &rows)
        rows[index]["attended"] = attended
        body["works"] = rows
        let revisions = Revisions(["planning": (state.readAt.domains["planning"] ?? 0) + 1])
        body["read_at"] = revisions.domains
        let updated: MachineState = try Self.decode(body)
        publish(updated, on: machine)
        return try Self.receipt(updated.works[index], on: machine, revisions: revisions)
    }

    static func receipt(_ execution: WorkExecution, on machine: String, revisions: Revisions) throws -> AttendReceipt {
        let attendance: WorkAttendance = try decode([
            "machine_id": machine,
            "execution": JSONSerialization.jsonObject(with: JSONEncoder().encode(execution)),
        ])
        return AttendReceipt(attendance: attendance, revisions: revisions)
    }

    func seedDetails(for list: WorkList) {
        for node in list.works { works[node.id] = node }
    }

    func workDetail(_ work: WorkId) throws -> WorkDetail {
        callCount += 1
        if fixtureDetail.work.id == work { return fixtureDetail }
        guard let node = works[work] else { throw FixtureError.missingWork }
        let lineage = sequence(first: node) { $0.parentId.flatMap { self.works[$0] } }.reversed()
        let encoder = JSONEncoder()
        return try Self.decode([
            "work": JSONSerialization.jsonObject(with: encoder.encode(node)),
            "lineage": JSONSerialization.jsonObject(with: encoder.encode(Array(lineage))),
            "brief": "",
            "memory": [], "settings": [], "comments": [],
            "spend": ["machines": []], "execution": NSNull(),
        ])
    }

    private var reviewRead: (@Sendable (WorkId, WorkId?, String) throws -> WorkReview)?

    func onReview(_ read: @escaping @Sendable (WorkId, WorkId?, String) throws -> WorkReview) {
        reviewRead = read
    }

    static func openMerge(from row: [String: Any]) -> [String: Any] {
        row.merging([
            "work_id": "00000000-0000-4000-8000-000000000006", "title": "Pair a second Mac",
            "number": 44, "url": "https://example.com/studio/pull/44", "open": true,
            "body": "Both Macs can now share a Work list.", "landed_at": 1796507200, "pages": [],
        ]) { _, value in value }
    }

    static func reviewWindow(_ edit: (inout [String: Any]) throws -> Void = { _ in }) throws -> WorkReview {
        var fields = try loadFixture("contract_work_review.json")
        // The contract's closed Work 5 collides with an open sibling in both generated trees.
        let closed = "00000000-0000-4000-8000-999999999999"
        var rows: [[String: Any]] = try cast(fields["landed"])
        var links: [[String: Any]] = try cast(fields["follow_ups"])
        rows[0]["work_id"] = closed
        for index in links.indices { links[index]["follows"] = closed }
        fields["landed"] = rows
        fields["landed_next"] = closed
        fields["follow_ups"] = links
        try edit(&fields)
        return try decode(fields)
    }

    private(set) var reviewReads: [ServedRead] = []
    private var reviewPr: LandedPr?
    private var retainedHTML: String?

    func showRetainedPage(_ html: String) { retainedHTML = html }

    func setReviewPr(_ pr: LandedPr) {
        reviewPr = pr
    }

    func workReviewPage(_ work: WorkId, path: String, on machine: String) throws -> RetainedReviewPage {
        reviewReads.append(.workReviewPage(work: work, path: path, machine: machine))
        guard isAvailable(machine) else { throw FixtureError.offline }
        var fields = try loadFixture("contract_work_review_page.json")
        if let retainedHTML { fields["html"] = retainedHTML }
        return try Self.decode(fields)
    }

    func workReviewPr(_ work: WorkId, on machine: String?) throws -> LandedPr {
        reviewReads.append(.workReviewPr(work: work, machine: machine))
        guard let reviewPr else { throw RegistryQueryError("Offline") }
        return reviewPr
    }

    func workReview(_ work: WorkId, after: WorkId?, on machine: String) throws -> WorkReview {
        if let reviewRead { return try reviewRead(work, after, machine) }
        return try Self.reviewWindow()
    }

    private(set) var submissions: [FollowUpSubmission] = []
    private(set) var proofReads: [(work: WorkId, machine: String?)] = []

    private var followUpWrite: (@Sendable (FollowUpSubmission) throws -> TaskCreateReceipt)?

    func onFollowUp(_ write: @escaping @Sendable (FollowUpSubmission) throws -> TaskCreateReceipt) {
        followUpWrite = write
    }

    func fileFollowUp(_ submission: FollowUpSubmission) throws -> TaskCreateReceipt {
        submissions.append(submission)
        guard let followUpWrite else { throw FixtureError.missingWork }
        return try followUpWrite(submission)
    }

    func workProof(_ work: WorkId, on machine: String?) throws -> WorkProof {
        proofReads.append((work, machine))
        callCount += 1
        if let proof = workProofs[work] { return proof }
        guard works[work] != nil else { throw FixtureError.missingWork }
        return emptyProof
    }

    func setWorkProof(_ proof: WorkProof?, for work: WorkId) {
        workProofs[work] = proof
    }

    private(set) var fileWatches: [WorkspaceId] = []

    func observeFiles(_ workspace: WorkspaceId, on machine: String)
        -> AsyncThrowingStream<Reading<WorkspaceFilesRevision>, any Error> {
        fileWatches.append(workspace)
        return AsyncThrowingStream { $0.finish() }
    }

    func run(_ id: RunId, on machine: String) throws -> Run {
        callCount += 1
        runReadCount += 1
        if let error = failures[.run] { throw error }
        guard isAvailable(machine) else { throw FixtureError.offline }
        guard let run = runs[machine]?[id] else { throw FixtureError.invalidFixture }
        return run
    }

    func bindSession(_ id: String, on machine: String, to work: WorkId) throws {
        callCount += 1
        let state = try stateForBinding(on: machine, to: work)
        guard let session = sessions[machine]?[id],
              state.unboundSessions.contains(where: { $0.id == id }) else { throw FixtureError.notUnbound }
        var resource = try Self.fields(session)
        resource["work_id"] = work.rawValue
        let bound: Session = try Self.decode(resource)
        try publishBinding(state, collection: "sessions", id: id, bound: Self.fields(bound.status), work: work, on: machine)
        publishSession(bound, on: machine)
    }

    func reportWorkspace(_ workspace: Workspace, on machine: String, for work: WorkId) throws {
        let state = try stateForBinding(on: machine, to: work)
        var fields = try Self.fields(workspace)
        fields["work_id"] = work.rawValue
        try publishBinding(state, collection: "workspaces", id: workspace.id.rawValue, bound: fields, work: work, on: machine)
    }

    @discardableResult
    func reportRetirement(for work: WorkId, on machine: String, needsPerson: Bool) throws -> Workspace {
        let state = try stateForBinding(on: machine, to: work)
        let list = try JSONDecoder().decode(WorkspaceList.self, from: loadFixtureData("contract_workspace.json"))
        guard let checkout = list.workspaces.first(where: { $0.retirement?.needsPerson == needsPerson }) else {
            throw FixtureError.invalidFixture
        }
        var fields = try Self.fields(checkout)
        fields["work_id"] = work.rawValue
        let bound: Workspace = try Self.decode(fields)
        publish(try replacingWorkspace(bound.id, in: state, with: bound), on: machine)
        return bound
    }

    private func stateForBinding(on machine: String, to work: WorkId) throws -> MachineState {
        guard isAvailable(machine), let state = readings[machine]?.state else { throw FixtureError.offline }
        guard works[work] != nil else { throw FixtureError.missingWork }
        return state
    }

    private func publishBinding(
        _ state: MachineState, collection: String, id: String, bound: [String: Any], work: WorkId, on machine: String
    ) throws {
        var object = try Self.fields(state)
        let unboundKey = "unbound_\(collection)"
        let unbound: [[String: Any]] = try Self.cast(object[unboundKey])
        object[unboundKey] = unbound.filter { $0["id"] as? String != id }
        var rows: [[String: Any]] = try Self.cast(object["works"])
        let index = Self.executionIndex(for: work, in: &rows)
        let attached: [[String: Any]] = try Self.cast(rows[index][collection])
        rows[index][collection] = attached + [bound]
        try Self.refreshExecutionStatus(&rows[index])
        object["works"] = rows
        let updated: MachineState = try Self.decode(object)
        publish(updated, on: machine)
    }

    private static func executionIndex(for work: WorkId, in rows: inout [[String: Any]]) -> Int {
        if let index = rows.firstIndex(where: { $0["work_id"] as? String == work.rawValue }) { return index }
        rows.append([
            "work_id": work.rawValue, "attended": false, "auto": false, "status": "idle", "status_word": NSNull(), "failed": false,
            "completion": NSNull(), "primary_run": NSNull(),
            "agent": NSNull(), "checkpoints": [], "workspaces": [], "sessions": [], "primary_session_id": NSNull(),
            "sentence": "No Run reported.",
        ])
        return rows.count - 1
    }

    func observeFleet() -> AsyncThrowingStream<Reading<FleetState>, any Error> {
        callCount += 1
        let (stream, continuation) = AsyncThrowingStream<Reading<FleetState>, any Error>
            .makeStream(bufferingPolicy: .bufferingNewest(1))
        let token = UUID()
        feeds[token] = continuation
        continuation.yield(fleetState)
        continuation.onTermination = { [weak self] _ in
            Task { await self?.removeFeed(token) }
        }
        return stream
    }

    func restoreWorkList() { workListFailure = nil }

    func closeFleet() {
        for continuation in feeds.values { continuation.finish(throwing: FixtureError.offline) }
        feeds.removeAll()
    }

    func disconnect(_ id: String) {
        publishState(.unreachable(lastSeenAt: readings[id]?.state?.observedAt,
                                  reason: FixtureError.offline.localizedDescription), to: id)
        let sessionReaders = sessionFeeds.removeValue(forKey: id) ?? [:]
        for continuations in sessionReaders.values {
            for continuation in continuations.values { continuation.finish(throwing: FixtureError.offline) }
        }
    }

    func publishState(_ reading: MachineReadingValue<MachineState>, to id: String) {
        if case .live(let state) = reading { readings[id]?.state = state }
        stateReadings[id] = reading
        for continuation in feeds.values { continuation.yield(fleetState) }
    }

    private func publish(_ state: MachineState, on machine: String) {
        publishState(.live(value: state), to: machine)
    }

    func publishSetAside(_ value: SetAside) {
        setAside = value
        for continuation in feeds.values { continuation.yield(fleetState) }
    }

    private var fleetState: Reading<FleetState> {
        let machines: [MachineReading<MachineState>] = readings.keys.sorted().compactMap { id in
            guard let snapshot = readings[id], let state = snapshot.state else { return nil }
            return .init(machine: id, label: snapshot.name, reading: stateReadings[id] ?? .live(value: state))
        }
        return .available(FleetState(machines: machines, setAside: setAside))
    }

    private func isAvailable(_ id: String) -> Bool {
        guard readings[id] != nil else { return false }
        switch stateReadings[id] {
        case .none, .live: return true
        case .cached, .unreachable: return false
        }
    }

    private func removeFeed(_ token: UUID) { feeds[token] = nil }

    private static func cast<T>(_ value: Any?) throws -> T {
        guard let value = value as? T else { throw FixtureError.invalidFixture }
        return value
    }

    private static func decode<T: Decodable>(_ object: [String: Any]) throws -> T {
        try JSONDecoder().decode(T.self, from: JSONSerialization.data(withJSONObject: object))
    }

    static func editing(_ execution: WorkExecution, _ edit: (inout [String: Any]) -> Void) throws -> WorkExecution {
        var copy = try fields(execution)
        edit(&copy)
        return try decode(copy)
    }

    private static func fields(_ value: some Encodable) throws -> [String: Any] {
        try cast(JSONSerialization.jsonObject(with: JSONEncoder().encode(value)))
    }

    private enum FixtureError: LocalizedError {
        case missingWork, invalidFixture, offline, notUnbound, checkpointChanged, invalidAnswer
        case workspaceUnavailable, moveHasExecution, workspaceAlreadyPresent
        var errorDescription: String? {
            switch self {
            case .missingWork: "Work is absent from the Work fixture."
            case .invalidFixture: "Work fixture does not match the scenario."
            case .offline: "Fixture Machine is offline."
            case .notUnbound: "This resource is no longer unbound."
            case .checkpointChanged: "This Checkpoint generation is no longer available."
            case .invalidAnswer: "That answer is not offered by this Checkpoint."
            case .workspaceUnavailable: "The fixture Workspace is no longer available."
            case .moveHasExecution: "The fixture moves Workspaces without attached execution."
            case .workspaceAlreadyPresent: "The destination already has this Workspace or a checkout for its Work."
            }
        }
    }
}

extension WorkFixtureTransport {
    func removeSessions(from work: WorkId) throws {
        for (machine, report) in readings {
            guard let state = report.state, let index = state.works.firstIndex(where: { $0.workId == work }) else { continue }
            var fields = try Self.fields(state)
            var rows: [[String: Any]] = try Self.cast(fields["works"])
            rows[index]["sessions"] = []
            rows[index]["agent"] = NSNull()
            rows[index]["primary_session_id"] = NSNull()
            fields["works"] = rows
            publish(try Self.decode(fields), on: machine)
        }
    }

    func loseNextCheckpointResponse() { loseCheckpointResponse = true }

    func checkpointOutcome(_ stop: WaitingStop) throws -> CheckpointOutcome {
        checkpointReads.append(stop.id)
        guard isAvailable(stop.machine) else { throw FixtureError.offline }
        let checkpoints = readings[stop.machine]?.state?.works.first { $0.workId == stop.work }?.checkpoints ?? []
        guard let checkpoint = checkpoints.first(where: { $0.runStepId == stop.id.runStepId }) else { return .notFound }
        guard checkpoint.generation == stop.id.generation else { return .stale }
        return checkpoint.answer.map { .answered(answer: $0) } ?? .waiting
    }

    func beforeCheckpointReply(_ action: @escaping @MainActor @Sendable () async -> Void) {
        onCheckpointReply = action
    }

    func reply(_ value: String, to target: WaitingStop, requestID: String) async throws -> CheckpointReplyResult {
        let check = onCheckpointReply
        onCheckpointReply = nil
        await check?()
        callCount += 1
        let request = target.answerRequest(value)
        let machine = target.machine
        let work = target.work
        checkpointWrites.append(request)
        guard isAvailable(machine), let state = readings[machine]?.state else { throw FixtureError.offline }
        guard let index = state.works.firstIndex(where: { row in
            row.workId == work && row.checkpoints.contains { $0.runStepId == request.runStepId && $0.generation == request.generation }
        }), let checkpoint = state.works[index].checkpoints.first(where: {
            $0.runStepId == request.runStepId && $0.generation == request.generation
        }) else { throw FixtureError.checkpointChanged }

        if let answer = checkpoint.answer { return .alreadyAnswered(answer: answer) }
        let answerFields: [String: Any] = [
            "run_step_id": request.runStepId.rawValue, "generation": request.generation,
            "answered_at": Int64(Date().timeIntervalSince1970),
            "answered_value": request.value,
            "answered_from": machine,
            "answered_by": try Self.fields(CheckpointParty.person),
        ]
        let answer: CheckpointAnswer = try Self.decode(answerFields)
        guard checkpoint.options.isEmpty || checkpoint.options.contains(where: { $0.value == request.value }) else {
            throw FixtureError.invalidAnswer
        }

        let row = state.works[index]
        guard let runId = row.primaryRun?.id, let run = runs[machine]?[runId] else { throw FixtureError.checkpointChanged }
        var stop = try Self.fields(checkpoint)
        stop["answer"] = answerFields
        var runFields = try Self.fields(run)
        var steps: [[String: Any]] = try Self.cast(runFields["steps"])
        guard let stepIndex = run.steps.firstIndex(where: { $0.id == request.runStepId }) else {
            throw FixtureError.checkpointChanged
        }
        var taggedStop = stop
        taggedStop["kind"] = "checkpoint"
        steps[stepIndex]["stop"] = taggedStop
        steps[stepIndex]["state"] = "succeeded"
        runFields["steps"] = steps
        runFields["status"] = ["id": runId.rawValue, "state": "ended", "current_step_id": NSNull()]
        runFields["sentence"] = "Review finished."
        let updatedRun: Run = try Self.decode(runFields)

        var fields = try Self.fields(state)
        var rows: [[String: Any]] = try Self.cast(fields["works"])
        rows[index]["primary_run"] = runFields["status"]
        rows[index]["sentence"] = runFields["sentence"]
        rows[index]["checkpoints"] = try row.checkpoints.map {
            $0.stopId == checkpoint.stopId ? stop : try Self.fields($0)
        }
        try Self.refreshExecutionStatus(&rows[index])
        fields["works"] = rows
        fields["observed_at"] = answer.answeredAt.rawValue
        let updatedState: MachineState = try Self.decode(fields)
        runs[machine]?[runId] = updatedRun
        publish(updatedState, on: machine)
        if loseCheckpointResponse {
            loseCheckpointResponse = false
            throw ServerError(code: "outcome_unknown", failure: .sentence("Reply lost."), data: .null)
        }
        return .accepted(answer: answer)
    }

    private func steerReaders(_ target: SteerTarget, on machine: String?) -> [String] {
        let reachable = readings.filter { isAvailable($0.key) && (machine == nil || $0.key == machine) }.mapValues { reading in
            var machine = reading
            machine.stateReach = .live
            return machine
        }
        let projection = WorkTreeProjection(list: workList(includeEnded: false),
            machines: reachable)
        let ids: [String]
        switch target {
        case .work(let work):
            ids = Set(projection.steerReach(for: work).sessions.map(\.value.id)).sorted()
        case .session(let id):
            ids = reachable.keys.contains { projection.hasLiveSession(.init(machine: $0, id: id)) } ? [id] : []
        }
        return ids
    }

    func previewSteer(_ target: SteerTarget, on machine: String?) throws -> SteerReaders? {
        previewCalls.append(target)
        callCount += 1
        return try Self.decode(["sessions": steerReaders(target, on: machine).map { ["session": $0, "sentence": "Saved for its next turn."] },
                                "summary": NSNull()])
    }

    func beforeSteerReply(_ action: @escaping @MainActor @Sendable () async throws -> Void) {
        onSteerSaved = action
    }

    func sendSteer(_ body: String, to target: SteerTarget, task: WorkId?, on machine: String?,
                   delivery: SteerDeliveryMode, requestID: String) async throws -> SteerReceipt {
        callCount += 1
        let ids = steerReaders(target, on: machine)
        guard !ids.isEmpty else {
            throw ServerError(code: "unavailable", failure: .sentence("No live Sessions match this Steer target."), data: .null)
        }
        let id = UUID().uuidString
        let steer: Steer = try Self.decode([
            "id": id, "origin_id": "origin_\(UUID().uuidString)", "target": try Self.fields(target), "body": body,
            "retracted_at": NSNull(), "retractable": true, "sentence": "Saved \(id) · Saved for its next turn.",
            "deliveries": ids.map { ["session": $0, "sentence": "Saved for its next turn."] },
        ])
        publishSteer(steer)
        let reply = onSteerSaved
        onSteerSaved = nil
        try await reply?()
        return try Self.decode(["identifier": NSNull(), "steer_id": id, "delivery": [
            "reached": "here", "runs_on": NSNull(), "sentence": steer.sentence,
            "sessions": try steer.deliveries.map(Self.fields),
        ]])
    }

    func retractSteer(_ id: String, on machine: String?, requestID: String) throws -> SteerRetraction {
        callCount += 1
        guard let steer = steers[id] else { throw FixtureError.invalidFixture }
        if let at = steer.retractedAt { return .alreadyRetracted(at: at.rawValue) }
        guard steer.retractable else { return .claimed }
        let at = Int64(Date().timeIntervalSince1970)
        var fields = try Self.fields(steer)
        fields["retractable"] = false
        fields["sentence"] = "Retracted \(id)."
        fields["retracted_at"] = at
        fields["deliveries"] = steer.deliveries.map { ["session": $0.session, "sentence": "Taken back before its next turn."] }
        let updated: Steer = try Self.decode(fields)
        publishSteer(updated)
        return .retracted(at: at)
    }

    func observeSteer(_ id: String, on machine: String?) -> AsyncThrowingStream<Steer, any Error> {
        callCount += 1
        let (stream, continuation) = AsyncThrowingStream<Steer, any Error>.makeStream(bufferingPolicy: .bufferingNewest(1))
        guard let steer = steers[id] else { continuation.finish(); return stream }
        let token = UUID()
        steerFeeds[id, default: [:]][token] = continuation
        continuation.yield(steer)
        continuation.onTermination = { [weak self] _ in
            Task { await self?.removeSteerFeed(id, token: token) }
        }
        return stream
    }

    private func publishSteer(_ steer: Steer) {
        steers[steer.id] = steer
        for continuation in steerFeeds[steer.id]?.values ?? [:].values { continuation.yield(steer) }
    }

    private func removeSteerFeed(_ id: String, token: UUID) {
        steerFeeds[id]?.removeValue(forKey: token)
        if steerFeeds[id]?.isEmpty == true { steerFeeds.removeValue(forKey: id) }
    }

    func observeSession(_ id: String, on machine: String) -> AsyncThrowingStream<Session, any Error> {
        callCount += 1
        sessionFeedOpens[.init(machine: machine, id: id), default: 0] += 1
        let (stream, continuation) = AsyncThrowingStream<Session, any Error>.makeStream(bufferingPolicy: .bufferingNewest(1))
        guard isAvailable(machine), let session = sessions[machine]?[id] else {
            continuation.finish(throwing: FixtureError.offline)
            return stream
        }
        let token = UUID()
        sessionFeeds[machine, default: [:]][id, default: [:]][token] = continuation
        continuation.yield(session)
        continuation.onTermination = { [weak self] _ in
            Task { await self?.removeSessionFeed(id, on: machine, token: token) }
        }
        return stream
    }

    private func removeSessionFeed(_ id: String, on machine: String, token: UUID) {
        sessionFeeds[machine]?[id]?.removeValue(forKey: token)
        if sessionFeeds[machine]?[id]?.isEmpty == true { sessionFeeds[machine]?.removeValue(forKey: id) }
    }

    func hasSessionFeed(_ id: String, on machine: String) -> Bool {
        !(sessionFeeds[machine]?[id]?.isEmpty ?? true)
    }

    func finishSessionFeed(_ id: String, on machine: String, throwing error: (any Error)?) {
        for feed in sessionFeeds[machine]?[id]?.values ?? [:].values {
            feed.finish(throwing: error)
        }
    }

    private func publishSession(_ session: Session, on machine: String) {
        let id = session.status.id
        sessions[machine]?[id] = session
        for continuation in sessionFeeds[machine]?[id]?.values ?? [:].values { continuation.yield(session) }
    }

    func attachment(for session: String, on machine: String) throws -> WorkTerminalAttachment? {
        attachmentCalls += 1
        callCount += 1
        if !attachmentFailures.isEmpty { throw attachmentFailures.removeFirst() }
        guard isAvailable(machine) else { throw FixtureError.offline }
        guard sessions[machine]?[session] != nil else { return nil }
        return WorkTerminalAttachment(workingDirectory: terminalTemporaryDirectory().path,
            executable: "/bin/sh", arguments: ["-c", sessionScript])
    }

    func failAttachments(_ failures: [ServerError]) { attachmentFailures = failures }

    func setSessionScript(_ script: String) { sessionScript = script }
    func setShellScript(_ script: String) { shellScript = script }

    func shellAttachment(_ id: String, in workspace: WorkspaceId, on machine: String, create: Bool) throws -> WorkTerminalAttachment {
        if let error = failures[.shell] { throw error }
        if create { shellStarts.append(id) }
        return WorkTerminalAttachment(workingDirectory: NSTemporaryDirectory(), executable: "/bin/sh", arguments: ["-c", shellScript])
    }

    func failShellClose(_ error: ServerError?) { closeFailure = error }
    func closeShell(_ id: String, in workspace: WorkspaceId, on machine: String) throws {
        if let closeFailure { throw closeFailure }
        closedShells.append(id)
    }

    func failViewerLaunch(_ error: ServerError) { viewerFailure = error }

    func openViewer(_ viewer: WorkTerminalViewer, session: String, on machine: String) throws {
        callCount += 1
        if let viewerFailure { throw viewerFailure }
        guard isAvailable(machine) else { throw FixtureError.offline }
        guard let reading = sessions[machine]?[session] else { throw FixtureError.invalidFixture }
        viewerLaunches.append((viewer, session, machine))
        if let viewers = reading.viewers {
            try setViewerCount(viewers.viewerCount + 1, for: session, on: machine)
        }
    }

    func setSessionWorkspace(_ workspace: WorkspaceId, for id: String, on machine: String) throws {
        guard let session = sessions[machine]?[id], let state = readings[machine]?.state else {
            throw FixtureError.invalidFixture
        }
        var fields = try Self.fields(session)
        var status: [String: Any] = try Self.cast(fields["status"])
        status["workspace_id"] = workspace.rawValue
        fields["status"] = status
        let moved: Session = try Self.decode(fields)

        func updated(_ rows: Any?) throws -> [[String: Any]] {
            let rows: [[String: Any]] = try Self.cast(rows)
            return rows.map { $0["id"] as? String == id ? status : $0 }
        }
        var body = try Self.fields(state)
        body["unbound_sessions"] = try updated(body["unbound_sessions"])
        var works: [[String: Any]] = try Self.cast(body["works"])
        for index in works.indices {
            works[index]["sessions"] = try updated(works[index]["sessions"])
        }
        body["works"] = works
        publish(try Self.decode(body), on: machine)
        publishSession(moved, on: machine)
    }

    func setViewerCount(_ count: UInt32, for id: String, on machine: String) throws {
        guard let session = sessions[machine]?[id], let viewers = session.viewers else { throw FixtureError.invalidFixture }
        var fields = try Self.fields(session)
        var viewerFields = try Self.fields(viewers)
        viewerFields["viewer_count"] = count
        fields["viewers"] = viewerFields
        publishSession(try Self.decode(fields), on: machine)
    }
}

extension WorkFixtureTransport {
    func routing(for work: WorkId) throws -> [String: SkillRoute] {
        callCount += 1
        if let error = failures[.routing] { throw error }
        guard let node = works[work] else { throw FixtureError.missingWork }
        let personal = node.kind == .personalRoot
        var routes = personal ? routingSeed.mapValues { _ in SkillRoute.unselected } : routingSeed
        let source: ConfigLayerSource = personal ? .personalRoot : .workSetting(workId: work)
        for skill in routingSeed.keys {
            guard case .set(.string(let name)) = routeChanges[work]?["skill.\(skill).agent"] else { continue }
            routes[skill] = .resolved(agentOrder: AgentOrder(order: [name], pinned: false), source: source)
        }
        return routes
    }

    func preferAgent(_ agent: String?, for skill: String, in work: WorkId) throws {
        _ = try setSetting(agent, for: "skill.\(skill).agent", in: work)
    }

    func usage(for work: WorkId) throws -> UsageReport? {
        callCount += 1
        if let error = failures[.usage] { throw error }
        guard works[work] != nil else { throw FixtureError.missingWork }
        // The single aggregate sample covers these two Tasks and an unpriced
        // Task in Delivery. Don't present that population on a leaf Page.
        guard fixtureDetail.lineage.dropLast().contains(where: { $0.id == work }) else { return nil }
        return fixtureUsage
    }

    func reportUsage(_ series: RepositoryUsageSeries, repositories: Repositories? = nil) {
        usageRead = { series }
        membership = repositories
    }

    func handleUsageReads(_ read: @escaping @Sendable () async throws -> RepositoryUsageSeries) {
        usageRead = read
    }

    func repositoryUsage(asOf: UnixSeconds) async throws -> RepositoryUsageSeries {
        callCount += 1
        usageReadCount += 1
        if let usageRead { return try await usageRead() }
        return try Self.decode(loadFixture("contract_repository_usage.json"))
    }

    func repositories() throws -> Repositories {
        callCount += 1
        if let membership { return membership }
        return try Self.decode(loadFixture("repositories.json"))
    }

    func onRepositoryWrite(_ write: @escaping @Sendable () throws -> Repositories) {
        repositoryWrite = write
    }

    func changeRepositories(_ change: RepositoryChange, on machine: String?) throws -> Repositories {
        repositoryChanges.append((change, machine))
        if let repositoryWrite { return try repositoryWrite() }
        return try repositories()
    }

    func failNextContinue(_ error: ServerError) { continueFailure = error }

    func continueRun(_ work: WorkId, on machine: String) throws {
        continuedRuns.append((work, machine))
        if let failure = continueFailure {
            continueFailure = nil
            throw failure
        }
    }

    func harnessCatalog() throws -> HarnessCatalog {
        try Self.decode(loadFixture("harness_models.json"))
    }

    func trackerStatus(at directory: String) throws -> RepoTrackerStatus {
        try Self.decode(["tracker": "linear", "hub": NSNull(), "actions": []])
    }

    func setSetting(_ value: String?, for key: String, in work: WorkId) throws -> ConfigExplain {
        callCount += 1
        guard works[work] != nil else { throw FixtureError.missingWork }
        routeChanges[work, default: [:]][key] = value.map { .set(value: .string($0)) } ?? .cleared
        return try setting(key, in: work)
    }

    func setting(_ key: String, in work: WorkId) throws -> ConfigExplain {
        guard let leaf = works[work] else { throw FixtureError.missingWork }
        let chain = Array(sequence(first: leaf) { $0.parentId.flatMap { self.works[$0] } })
        func declared(_ source: ConfigLayerSource) -> ConfigValue {
            layerSeed.layers.first { $0.source == source }?.value ?? .inherited
        }
        func personal(_ id: WorkId) -> ConfigValue {
            if let changed = routeChanges[id]?[key] { return changed }
            if key == "repo.tracker", works[id]?.isRepository == true {
                return .set(value: .object(["provider": .string("asana"), "team": .string("Design")]))
            }
            guard let saved = fixtureDetail.settings.first(where: { $0.workId == id && $0.key == key }) else {
                return .inherited
            }
            return saved.value
        }
        var sources: [(ConfigLayerSource, ConfigValue)] = [(.invocation, .inherited)]
        for node in chain.dropLast() {
            let source = ConfigLayerSource.workSetting(workId: node.id)
            sources.append((source, personal(node.id)))
        }
        if let repository = chain.first(where: \.isRepository)?.id {
            let source = ConfigLayerSource.repoFile(workId: repository)
            let shared: ConfigValue = switch key {
            case "skill.implement.agent": declared(source)
            case "skill.concept-review.agent": .set(value: .string("claude"))
            case "skill.design.agent": .set(value: .string("claude:opus"))
            default: .inherited
            }
            sources.append((source, shared))
        }
        if let root = chain.last {
            let source = ConfigLayerSource.personalRoot
            sources.append((source, personal(root.id)))
        }
        let builtin: ConfigValue = switch key {
        case "machine.tasks": .set(value: .string(localMachineId))
        case "repo.tracker": .inherited
        default: declared(.builtin)
        }
        sources.append((.builtin, builtin))
        let values = sources.compactMap { _, declaration -> JSONValue? in
            if case .set(let value) = declaration { return value }
            return nil
        }
        return try Self.decode([
            "key": key,
            "value": try values.first.map { try JSONSerialization.jsonObject(with: JSONEncoder().encode($0), options: .fragmentsAllowed) } ?? NSNull(),
            "layers": try sources.map { source, value in ["source": try Self.fields(source), "value": try Self.fields(value)] },
        ])
    }
}

extension WorkFixtureTransport {
    func perform(_ action: WorkspaceAction, workspace id: WorkspaceId, on machine: String) throws -> Workspace {
        callCount += 1
        guard isAvailable(machine), let state = readings[machine]?.state else { throw FixtureError.offline }
        guard let workspace = workspace(id, in: state), workspace.endedAt == nil else {
            throw FixtureError.workspaceUnavailable
        }
        var fields = try Self.fields(workspace)
        switch action {
        case .sync:
            fields["base_commit"] = String(repeating: "c", count: 40)
        case .publish:
            let existing = workspace.pullRequest
            let number = existing?.number ?? 44
            fields["pull_request"] = [
                "id": existing?.id.rawValue ?? "pr_\(id.rawValue)",
                "phase": "open", "number": number,
                "url": existing?.url ?? "https://example.com/studio/pull/\(number)",
                "head_sha": existing?.headSha ?? String(repeating: "a", count: 40),
            ]
        case .move(let destination):
            return try moveWorkspace(workspace, from: state, on: machine, to: destination)
        }
        let updated: Workspace = try Self.decode(fields)
        let stateUpdate = try replacingWorkspace(id, in: state, with: updated)
        publish(stateUpdate, on: machine)
        return updated
    }

    private func workspace(_ id: WorkspaceId, in state: MachineState) -> Workspace? {
        state.unboundWorkspaces.first { $0.id == id } ??
            state.works.lazy.compactMap { $0.workspaces.first { $0.id == id } }.first
    }

    private func moveWorkspace(_ workspace: Workspace, from state: MachineState, on source: String, to destination: String) throws -> Workspace {
        guard source != destination, isAvailable(destination), let target = readings[destination]?.state else {
            throw FixtureError.offline
        }
        guard workspace.primaryRunId == nil, sessions[source]?.values.contains(where: { $0.status.workspaceId == workspace.id }) != true else {
            throw FixtureError.moveHasExecution
        }
        let occupied = target.works.lazy.flatMap(\.workspaces).contains {
            workspace.workId != nil && workspace.workId == $0.workId && workspace.repository == $0.repository && $0.endedAt == nil
        }
        guard self.workspace(workspace.id, in: target) == nil, !occupied else { throw FixtureError.workspaceAlreadyPresent }

        var fields = try Self.fields(workspace)
        fields["path"] = "/checkout/\(destination)/\(workspace.branch)"
        let moved: Workspace = try Self.decode(fields)
        let departed = try replacingWorkspace(workspace.id, in: state, with: nil)
        let arrived = try replacingWorkspace(workspace.id, in: target, with: moved)
        publish(departed, on: source)
        publish(arrived, on: destination)
        return moved
    }

    private func replacingWorkspace(_ id: WorkspaceId, in state: MachineState, with workspace: Workspace?) throws -> MachineState {
        var fields = try Self.fields(state)
        var unbound = state.unboundWorkspaces.filter { $0.id != id }
        if let workspace, workspace.workId == nil { unbound.append(workspace) }
        fields["unbound_workspaces"] = try unbound.map(Self.fields)
        var rows = try state.works.map { row in
            var fields = try Self.fields(row)
            var workspaces = row.workspaces.filter { $0.id != id }
            if let workspace, workspace.workId == row.workId { workspaces.append(workspace) }
            fields["workspaces"] = try workspaces.map(Self.fields)
            try Self.refreshExecutionStatus(&fields)
            return fields
        }
        if let workspace, let work = workspace.workId, !state.works.contains(where: { $0.workId == work }) {
            let index = Self.executionIndex(for: work, in: &rows)
            rows[index]["workspaces"] = [try Self.fields(workspace)]
            try Self.refreshExecutionStatus(&rows[index])
        }
        fields["works"] = rows
        fields["observed_at"] = Int64(Date().timeIntervalSince1970)
        return try Self.decode(fields)
    }

    private static func refreshExecutionStatus(_ fields: inout [String: Any]) throws {
        let row: WorkExecution = try decode(fields)
        let workspaces = row.workspaces.filter { $0.endedAt == nil }
        if row.status == .stopped, row.sentence == "Held here." {
            fields.setExecutionStatus(.stopped)
        } else if row.checkpoints.contains(where: { $0.answer == nil && $0.addressee == .person })
                    || workspaces.contains(where: { $0.landing?.state == .blocked }) {
            fields.setExecutionStatus(.waiting)
        } else if row.primaryRun?.state == .running || row.primaryRun?.state == .waiting {
            fields.setExecutionStatus(.working)
        } else if row.primaryRun?.state == .failed || workspaces.contains(where: { $0.ciIncident != nil }) {
            fields.setExecutionStatus(.stopped, failed: true)
        } else if row.primaryRun?.state == .interrupted {
            fields.setExecutionStatus(.stopped)
        } else {
            fields.setExecutionStatus(.idle)
        }
    }
}

extension Dictionary where Key == String, Value == Any {
    mutating func setExecutionStatus(_ status: WorkExecutionStatus, failed: Bool = false) {
        self["status"] = status.rawValue
        self["failed"] = failed
        let word = failed ? "Failed" : status.rawValue.capitalized
        self["status_word"] = status == .idle ? NSNull() : word
    }
}
