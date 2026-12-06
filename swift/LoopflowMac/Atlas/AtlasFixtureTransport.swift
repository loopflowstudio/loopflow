import Foundation
import Loopflow

/// The scenario is made from the strict contract fixtures, with a second
/// Machine and enough sibling Work to exercise the cached first paint.
actor AtlasFixtureTransport: AtlasTransport {
    static let fixturesDirectory = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .deletingLastPathComponent().appendingPathComponent("tests/fixtures/dto")

    private let list: WorkList
    private let works: [WorkId: Work]
    private let fixtureDetail: WorkDetail
    private let machineRefs: [MachineRef]
    private var runs: [String: [RunId: Run]]
    private var sessions: [String: [String: Session]]
    private var readings: [String: AtlasSnapshotCache.MachineSnapshot]
    private var feeds: [String: (UUID, AsyncThrowingStream<AtlasMachineUpdate, any Error>.Continuation)] = [:]
    private var sessionsFeeds: [String: [String: [UUID: AsyncThrowingStream<Session, any Error>.Continuation]]] = [:]
    private var steers: [String: Steer] = [:]
    private var steerFeeds: [String: [UUID: AsyncStream<Steer>.Continuation]] = [:]
    private(set) var viewerLaunches: [(viewer: AtlasTerminalViewer, argv: [String], machine: String)] = []
    private(set) var callCount = 0

    init(fixturesAt directory: URL) throws {
        func object(_ name: String) throws -> [String: Any] {
            let data = try Data(contentsOf: directory.appendingPathComponent("contract_\(name).json"))
            return try Self.cast(JSONSerialization.jsonObject(with: data))
        }

        let work = try object("work")
        var listObject: [String: Any] = try Self.cast(work["list"])
        var nodes: [[String: Any]] = try Self.cast(listObject["works"])
        let task: [String: Any] = try Self.cast(nodes.last)
        for index in nodes.count..<250 {
            var sibling = task
            sibling["id"] = "atlas-fixture-\(index)"
            sibling["short_name"] = "fixture-\(index)"
            sibling["title"] = "Fixture Work \(index)"
            nodes.append(sibling)
        }
        listObject["works"] = nodes
        let workList: WorkList = try Self.decode(listObject)
        list = workList
        works = Dictionary(uniqueKeysWithValues: workList.works.map { ($0.id, $0) })
        let detail: [String: Any] = try Self.cast(work["detail"])
        fixtureDetail = try Self.decode(detail)

        let overlay = try object("machine_state")
        let attention = try object("ready_list")
        let laptop: MachineState = try Self.decode(overlay)
        let laptopReady: ReadyList = try Self.decode(attention)
        let laptopId: String = try Self.cast(laptop.machine.id)

        let secondId = "home_00000000000000000000000000000001"
        let secondMachine = ["id": secondId, "label": "Studio Mac"]
        var second = overlay
        second["machine"] = secondMachine
        second["unbound_sessions"] = []
        let rows: [[String: Any]] = try Self.cast(overlay["works"])
        let first: [String: Any] = try Self.cast(rows.first)
        let primaryWorkId: String = try Self.cast(first["work_id"])
        var running = first
        running["work_id"] = "atlas-fixture-4"
        running["primary_run"] = [
            "id": "run_atlas_fixture",
            "state": "running",
            "current_step_id": "step_atlas_fixture",
        ]
        running["checkpoints"] = []
        running["workspaces"] = []
        let studioPresence: [String: Any] = [
            "id": "session_atlas_fixture", "title": "Fixture Work 4", "state": "active", "availability": NSNull(),
        ]
        running["sessions"] = [studioPresence]
        running["sentence"] = "Implement is running."
        let companionId = "session_atlas_companion"
        let companionPresence: [String: Any] = [
            "id": companionId, "title": "Inspect the checked head", "state": "active", "availability": NSNull(),
        ]
        second["works"] = [running, [
            "work_id": primaryWorkId, "primary_run": NSNull(), "checkpoints": [],
            "workspaces": [], "sessions": [companionPresence], "sentence": "A Session is attached.",
        ]]

        var secondAttention = attention
        secondAttention["machine"] = secondMachine
        let items: [[String: Any]] = try Self.cast(attention["items"])
        var blocked: [String: Any] = try Self.cast(items.first { item in
            (item["kind"] as? [String: Any])?["kind"] as? String == "landing_blocked"
        })
        blocked["work_id"] = NSNull()
        var blockedKind: [String: Any] = try Self.cast(blocked["kind"])
        var landing: [String: Any] = try Self.cast(blockedKind["landing"])
        let unbound: [[String: Any]] = try Self.cast(overlay["unbound_workspaces"])
        var workspace: [String: Any] = try Self.cast(unbound.first)
        let workspaceId = "ws_atlas_fixture"
        let landingId = "landing_atlas_fixture"
        landing["id"] = landingId
        workspace["id"] = workspaceId
        workspace["landing"] = landing
        let head: String = try Self.cast(landing["requested_head_sha"])
        workspace["pull_request"] = [
            "id": "pr_atlas_fixture", "phase": "open", "number": 43,
            "url": "https://example.com/studio/pull/43", "head_sha": head,
        ]
        second["unbound_workspaces"] = [workspace]
        blockedKind["workspace_id"] = workspaceId
        blockedKind["landing"] = landing
        blocked["kind"] = blockedKind
        let generation: Int = try Self.cast(landing["generation"])
        blocked["key"] = "landing:\(landingId):\(generation)"
        secondAttention["items"] = items.filter { item in
            (item["kind"] as? [String: Any])?["kind"] as? String == "quota_limit"
        } + [blocked]

        let studio: MachineState = try Self.decode(second)
        let studioReady: ReadyList = try Self.decode(secondAttention)
        let runObjects: [[String: Any]] = try Self.cast(object("run")["runs"])
        let laptopRun: Run = try Self.decode(Self.cast(runObjects.first))
        var studioRunObject: [String: Any] = try Self.cast(runObjects.first)
        studioRunObject["position"] = running["primary_run"]
        studioRunObject["work_id"] = running["work_id"]
        studioRunObject["workspace_id"] = NSNull()
        studioRunObject["flow"] = ["kind": "named", "name": "build"]
        studioRunObject["steps"] = [[
            "id": "step_atlas_fixture", "execution_ordinal": 1, "name": "implement",
            "state": "running", "session_id": "session_atlas_fixture", "stop": NSNull(),
        ]]
        studioRunObject["sentence"] = running["sentence"]
        let studioRun: Run = try Self.decode(studioRunObject)
        runs = [laptopId: [laptopRun.position.id: laptopRun], secondId: [studioRun.position.id: studioRun]]

        let sessionObjects: [[String: Any]] = try Self.cast(object("session")["sessions"])
        let laptopSessions: [Session] = try sessionObjects.map(Self.decode)
        var studioSession = try Self.cast(sessionObjects.first) as [String: Any]
        studioSession["presence"] = studioPresence
        studioSession["work_id"] = running["work_id"]
        studioSession["workspace_id"] = NSNull()
        studioSession["viewers"] = NSNull()
        var companion = studioSession
        companion["presence"] = companionPresence
        companion["work_id"] = primaryWorkId
        sessions = [
            laptopId: Dictionary(uniqueKeysWithValues: laptopSessions.map { ($0.presence.id, $0) }),
            secondId: ["session_atlas_fixture": try Self.decode(studioSession), companionId: try Self.decode(companion)],
        ]
        machineRefs = [laptop.machine, studio.machine]
        readings = [
            laptopId: .init(state: laptop, ready: laptopReady),
            secondId: .init(state: studio, ready: studioReady),
        ]
    }

    /// Bare fixtures for preparing a demo cache without first opening feeds.
    func snapshot() -> AtlasSnapshotCache.Snapshot {
        .init(work: list, machines: readings)
    }

    func workList() -> WorkList {
        callCount += 1
        return list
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
            "spend": ["machines": []],
        ])
    }

    func run(_ id: RunId, on machine: String) throws -> Run {
        callCount += 1
        guard feeds[machine] != nil else { throw FixtureError.offline }
        guard let run = runs[machine]?[id] else { throw FixtureError.invalidFixture }
        return run
    }

    func bindSession(_ id: String, on machine: String, to work: WorkId) throws -> Session {
        callCount += 1
        let state = try stateForBinding(on: machine, to: work)
        guard let session = sessions[machine]?[id],
              state.unboundSessions.contains(where: { $0.id == id }) else { throw FixtureError.notUnbound }
        var resource = try Self.fields(session)
        resource["work_id"] = work.rawValue
        let bound: Session = try Self.decode(resource)
        try publishBinding(state, collection: "sessions", id: id, bound: Self.fields(bound.presence), work: work, on: machine)
        publishSession(bound, on: machine)
        return bound
    }

    func bindWorkspace(_ id: WorkspaceId, on machine: String, to work: WorkId) throws -> Workspace {
        callCount += 1
        let state = try stateForBinding(on: machine, to: work)
        guard let workspace = state.unboundWorkspaces.first(where: { $0.id == id }) else { throw FixtureError.notUnbound }
        var resource = try Self.fields(workspace)
        resource["work_id"] = work.rawValue
        let bound: Workspace = try Self.decode(resource)
        try publishBinding(state, collection: "workspaces", id: id.rawValue, bound: resource, work: work, on: machine)
        return bound
    }

    private func stateForBinding(on machine: String, to work: WorkId) throws -> MachineState {
        guard feeds[machine] != nil, let state = readings[machine]?.state else { throw FixtureError.offline }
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
        let index = rows.firstIndex { $0["work_id"] as? String == work.rawValue } ?? rows.endIndex
        if index == rows.endIndex {
            rows.append([
                "work_id": work.rawValue, "primary_run": NSNull(), "checkpoints": [],
                "workspaces": [], "sessions": [], "sentence": "No Run reported.",
            ])
        }
        let attached: [[String: Any]] = try Self.cast(rows[index][collection])
        rows[index][collection] = attached + [bound]
        object["works"] = rows
        let updated: MachineState = try Self.decode(object)
        let ready = collection == "workspaces" ? try readyAfterBinding(WorkspaceId(rawValue: id), to: work, on: machine) : nil
        publish(.state(.live(value: updated)), to: machine)
        if let ready { publish(.ready(.live(value: ready)), to: machine) }
    }

    private func readyAfterBinding(_ workspace: WorkspaceId, to work: WorkId, on machine: String) throws -> ReadyList? {
        guard let ready = readings[machine]?.ready,
              let index = ready.items.firstIndex(where: {
                  if case .landingBlocked(let id, _) = $0.kind { return id == workspace }
                  return false
              }) else { return nil }
        var object = try Self.fields(ready)
        var items: [[String: Any]] = try Self.cast(object["items"])
        items[index]["work_id"] = work.rawValue
        object["items"] = items
        return try Self.decode(object)
    }

    func machines() -> [MachineRef] {
        callCount += 1
        return machineRefs
    }

    func observeMachine(_ id: String) -> AsyncThrowingStream<AtlasMachineUpdate, any Error> {
        callCount += 1
        let (stream, continuation) = AsyncThrowingStream<AtlasMachineUpdate, any Error>.makeStream()
        guard let reading = readings[id] else {
            continuation.finish(throwing: FixtureError.offline)
            return stream
        }
        let token = UUID()
        feeds[id]?.1.finish()
        feeds[id] = (token, continuation)
        continuation.onTermination = { [weak self] _ in
            Task { await self?.removeFeed(id, token: token) }
        }
        if let state = reading.state { continuation.yield(.state(.live(value: state))) }
        if let ready = reading.ready { continuation.yield(.ready(.live(value: ready))) }
        return stream
    }

    func disconnect(_ id: String) {
        feeds.removeValue(forKey: id)?.1.finish(throwing: FixtureError.offline)
        let sessionReaders = sessionsFeeds.removeValue(forKey: id) ?? [:]
        for continuations in sessionReaders.values {
            for continuation in continuations.values { continuation.finish(throwing: FixtureError.offline) }
        }
    }

    func publish(_ update: AtlasMachineUpdate, to id: String) {
        switch update {
        case .state(.live(let state)): readings[id]?.state = state
        case .ready(.live(let ready)): readings[id]?.ready = ready
        default: break
        }
        feeds[id]?.1.yield(update)
    }

    private func removeFeed(_ id: String, token: UUID) {
        if feeds[id]?.0 == token { feeds.removeValue(forKey: id) }
    }

    private static func cast<T>(_ value: Any?) throws -> T {
        guard let value = value as? T else { throw FixtureError.invalidFixture }
        return value
    }

    private static func decode<T: Decodable>(_ object: [String: Any]) throws -> T {
        try JSONDecoder().decode(T.self, from: JSONSerialization.data(withJSONObject: object))
    }

    private static func fields(_ value: some Encodable) throws -> [String: Any] {
        try cast(JSONSerialization.jsonObject(with: JSONEncoder().encode(value)))
    }

    private enum FixtureError: LocalizedError {
        case missingWork, invalidFixture, offline, notUnbound, checkpointChanged, invalidAnswer, noRecipients
        var errorDescription: String? {
            switch self {
            case .missingWork: "Work is absent from the Atlas fixture."
            case .invalidFixture: "Atlas fixture does not match the scenario."
            case .offline: "Fixture Machine is offline."
            case .notUnbound: "This resource is no longer unbound."
            case .checkpointChanged: "This Checkpoint generation is no longer available."
            case .invalidAnswer: "That answer is not offered by this Checkpoint."
            case .noRecipients: "No live Sessions match this Steer target."
            }
        }
    }
}

extension AtlasFixtureTransport {
    func reply(_ request: CheckpointReplyRequest, on machine: String) throws -> CheckpointReplyResult {
        callCount += 1
        guard feeds[machine] != nil, let state = readings[machine]?.state else { throw FixtureError.offline }
        guard let index = state.works.firstIndex(where: { row in
            row.checkpoints.contains { $0.runStepId == request.runStepId && $0.generation == request.generation }
        }), let checkpoint = state.works[index].checkpoints.first(where: {
            $0.runStepId == request.runStepId && $0.generation == request.generation
        }) else { throw FixtureError.checkpointChanged }

        let existing = checkpoint.answeredAt
        let answerFields: [String: Any] = [
            "run_step_id": request.runStepId.rawValue, "generation": request.generation,
            "answered_at": existing ?? Int64(Date().timeIntervalSince1970),
            "answered_value": checkpoint.answeredValue ?? request.value,
            "answered_from": checkpoint.answeredFrom ?? machine,
        ]
        let answer: CheckpointAnswer = try Self.decode(answerFields)
        if existing != nil { return .alreadyAnswered(answer: answer) }
        guard checkpoint.options.isEmpty || checkpoint.options.contains(where: { $0.value == request.value }) else {
            throw FixtureError.invalidAnswer
        }

        let row = state.works[index]
        guard let runId = row.primaryRun?.id, let run = runs[machine]?[runId] else { throw FixtureError.checkpointChanged }
        var stop = try Self.fields(checkpoint)
        stop.merge(answerFields, uniquingKeysWith: { _, answer in answer })
        var runFields = try Self.fields(run)
        var steps: [[String: Any]] = try Self.cast(runFields["steps"])
        guard let stepIndex = run.steps.firstIndex(where: { $0.id == request.runStepId }) else {
            throw FixtureError.checkpointChanged
        }
        steps[stepIndex]["stop"] = stop
        steps[stepIndex]["state"] = "succeeded"
        runFields["steps"] = steps
        runFields["position"] = ["id": runId.rawValue, "state": "ended", "current_step_id": NSNull()]
        runFields["sentence"] = "Review finished."
        let updatedRun: Run = try Self.decode(runFields)

        var fields = try Self.fields(state)
        var rows: [[String: Any]] = try Self.cast(fields["works"])
        rows[index]["primary_run"] = runFields["position"]
        rows[index]["sentence"] = runFields["sentence"]
        rows[index]["checkpoints"] = try row.checkpoints.map {
            $0.stopId == checkpoint.stopId ? stop : try Self.fields($0)
        }
        fields["works"] = rows
        fields["observed_at"] = answer.answeredAt
        let updatedState: MachineState = try Self.decode(fields)
        let updatedReady: ReadyList? = try readings[machine]?.ready.map { ready in
            var fields = try Self.fields(ready)
            fields["observed_at"] = answer.answeredAt
            fields["items"] = try ready.items.filter {
                guard case .checkpoint(let stop) = $0.kind else { return true }
                return stop.stopId != checkpoint.stopId || stop.generation != checkpoint.generation
            }.map(Self.fields)
            return try Self.decode(fields)
        }
        runs[machine]?[runId] = updatedRun
        publish(.state(.live(value: updatedState)), to: machine)
        if let updatedReady { publish(.ready(.live(value: updatedReady)), to: machine) }
        return .accepted(answer: answer)
    }

    func sendSteer(_ body: String, to target: SteerTarget) throws -> Steer {
        callCount += 1
        let reachable = readings.compactMapValues { $0.state }.filter { feeds[$0.key] != nil }
        let projection = AtlasTreeProjection(works: list.works,
            machines: reachable.mapValues(\.machine), states: reachable.mapValues { .live(value: $0) }, ready: [:])
        let ids: [String]
        switch target {
        case .work(let work):
            ids = Set(projection.steerReach(for: work).sessions.map(\.value.id)).sorted()
        case .session(let id):
            ids = reachable.keys.contains { projection.hasLiveSession(.init(machine: $0, id: id)) } ? [id] : []
        }
        guard !ids.isEmpty else { throw FixtureError.noRecipients }
        let id = UUID().uuidString
        let steer: Steer = try Self.decode([
            "id": id, "origin_id": "origin_\(UUID().uuidString)", "target": try Self.fields(target), "body": body,
            "retracted_at": NSNull(), "retractable": true,
            "deliveries": ids.map { ["session": $0, "sentence": "Saved for its next turn."] },
        ])
        publishSteer(steer)
        return steer
    }

    func retractSteer(_ id: String) throws -> Steer {
        callCount += 1
        guard let steer = steers[id] else { throw FixtureError.invalidFixture }
        guard steer.retractable, steer.retractedAt == nil else { return steer }
        var fields = try Self.fields(steer)
        fields["retractable"] = false
        fields["retracted_at"] = Int64(Date().timeIntervalSince1970)
        fields["deliveries"] = steer.deliveries.map { ["session": $0.session, "sentence": "Taken back before its next turn."] }
        let updated: Steer = try Self.decode(fields)
        publishSteer(updated)
        return updated
    }

    func observeSteer(_ id: String) -> AsyncStream<Steer> {
        callCount += 1
        let (stream, continuation) = AsyncStream<Steer>.makeStream(bufferingPolicy: .bufferingNewest(1))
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
        let (stream, continuation) = AsyncThrowingStream<Session, any Error>.makeStream(bufferingPolicy: .bufferingNewest(1))
        guard feeds[machine] != nil, let session = sessions[machine]?[id] else {
            continuation.finish(throwing: FixtureError.offline)
            return stream
        }
        let token = UUID()
        sessionsFeeds[machine, default: [:]][id, default: [:]][token] = continuation
        continuation.yield(session)
        continuation.onTermination = { [weak self] _ in
            Task { await self?.removeSessionFeed(id, on: machine, token: token) }
        }
        return stream
    }

    private func removeSessionFeed(_ id: String, on machine: String, token: UUID) {
        sessionsFeeds[machine]?[id]?.removeValue(forKey: token)
        if sessionsFeeds[machine]?[id]?.isEmpty == true { sessionsFeeds[machine]?.removeValue(forKey: id) }
    }

    private func publishSession(_ session: Session, on machine: String) {
        let id = session.presence.id
        sessions[machine]?[id] = session
        for continuation in sessionsFeeds[machine]?[id]?.values ?? [:].values { continuation.yield(session) }
    }

    func attachment(for session: String, on machine: String) throws -> AtlasTerminalAttachment? {
        callCount += 1
        guard feeds[machine] != nil else { throw FixtureError.offline }
        guard sessions[machine]?[session] != nil else { return nil }
        return AtlasTerminalAttachment(workingDirectory: FileManager.default.temporaryDirectory.path,
            executable: "/bin/sh", arguments: ["-c", "printf 'Atlas fixture terminal\\r\\n'; exec /bin/cat"])
    }

    func openViewer(_ viewer: AtlasTerminalViewer, argv: [String], on machine: String) throws {
        callCount += 1
        guard feeds[machine] != nil else { throw FixtureError.offline }
        guard let id = argv.last, let session = sessions[machine]?[id] else { throw FixtureError.invalidFixture }
        viewerLaunches.append((viewer, argv, machine))
        if let viewers = session.viewers {
            try setViewerCount(viewers.viewerCount + 1, for: id, on: machine)
        }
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
