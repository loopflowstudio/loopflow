import Foundation
import Loopflow

/// The scenario is made from the strict contract fixtures, with a second
/// Machine and enough sibling Work to exercise the cached first paint.
actor AtlasFixtureTransport: AtlasTransport {
    private let list: WorkList
    private let works: [WorkId: Work]
    private let fixtureDetail: WorkDetail
    private let routingSeed: ConfigExplain
    private let fixtureUsage: UsageReport
    private var routeChanges: [WorkId: [String: ConfigValue]] = [:]
    private var runs: [String: [RunId: Run]]
    private var sessions: [String: [String: Session]]
    private var readings: [String: AtlasMachine]
    private var fleetFeeds: [UUID: AsyncStream<AtlasFleetUpdate>.Continuation] = [:]
    private var stateReadings: [String: Remote<MachineState>] = [:]
    private var readyReadings: [String: Remote<ReadyList>] = [:]
    private var offline: Set<String> = []
    private var openWrite: (@Sendable (WorkId, Bool, String) async throws -> Int64?)?
    private var sessionFeeds: [String: [String: [UUID: AsyncThrowingStream<Session, any Error>.Continuation]]] = [:]
    private var steers: [String: Steer] = [:]
    private var steerFeeds: [String: [UUID: AsyncThrowingStream<Steer, any Error>.Continuation]] = [:]
    private(set) var viewerLaunches: [(viewer: AtlasTerminalViewer, argv: [String], machine: String)] = []
    private(set) var callCount = 0

    init() throws {
        let directory = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("tests/fixtures/dto")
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
            sibling["id"] = String(format: "00000000-0000-4000-8000-%012d", index + 1)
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
        routingSeed = try Self.decode(object("config_explain"))
        fixtureUsage = try Self.decode(object("usage_report"))

        let overlay = try object("machine_state")
        let attention = try object("ready_list")
        var laptopFields = overlay
        var laptopUnbound: [[String: Any]] = try Self.cast(overlay["unbound_workspaces"])
        for index in laptopUnbound.indices { laptopUnbound[index]["pull_request"] = NSNull() }
        laptopFields["unbound_workspaces"] = laptopUnbound
        let laptop: MachineState = try Self.decode(laptopFields)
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
        running["work_id"] = nodes[4]["id"]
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
            "work_id": primaryWorkId, "open": false, "primary_run": NSNull(), "checkpoints": [],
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
        readings = [
            laptopId: .init(state: laptop, ready: laptopReady),
            secondId: .init(state: studio, ready: studioReady),
        ]
    }

    /// Bare fixtures for preparing a demo cache without first opening feeds.
    func snapshot() -> AtlasSnapshotCache.Snapshot {
        .init(work: list, machines: readings)
    }

    func observeWorkList() -> AsyncThrowingStream<Reading<WorkList>, any Error> {
        callCount += 1
        return AsyncThrowingStream {
            $0.yield(.available(list))
            $0.finish()
        }
    }

    func handleOpenWrites(_ write: @escaping @Sendable (WorkId, Bool, String) async throws -> Int64?) {
        openWrite = write
    }

    func setWorkOpen(_ work: WorkId, open: Bool, requestID: String) async throws -> Int64? {
        callCount += 1
        if let openWrite { return try await openWrite(work, open, requestID) }
        guard works[work] != nil else { throw FixtureError.missingWork }
        let owners = readings.compactMap { id, reading in
            reading.state?.works.first { $0.workId == work }.map { (id, $0.open) }
        }.sorted { $0.0 < $1.0 }
        guard let machine = owners.first(where: { $0.1 })?.0 ?? owners.first?.0 ?? readings.keys.sorted().first,
              !offline.contains(machine), let state = readings[machine]?.state else { throw FixtureError.offline }
        var fields = try Self.fields(state)
        var rows = try state.works.map(Self.fields)
        if let index = state.works.firstIndex(where: { $0.workId == work }) {
            rows[index]["open"] = open
        } else if open {
            rows.append(["work_id": work.rawValue, "open": true, "primary_run": NSNull(),
                         "workspaces": [], "sessions": [], "checkpoints": [], "sentence": "Open here with nothing running."])
        }
        let now = Int64(Date().timeIntervalSince1970)
        fields["works"] = rows
        fields["observed_at"] = now
        publishState(.live(value: try Self.decode(fields)), to: machine)
        return open ? now : nil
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
        guard !offline.contains(machine) else { throw FixtureError.offline }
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
        guard !offline.contains(machine), let state = readings[machine]?.state else { throw FixtureError.offline }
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
                "work_id": work.rawValue, "open": false, "primary_run": NSNull(), "checkpoints": [],
                "workspaces": [], "sessions": [], "sentence": "No Run reported.",
            ])
        }
        let attached: [[String: Any]] = try Self.cast(rows[index][collection])
        rows[index][collection] = attached + [bound]
        object["works"] = rows
        let updated: MachineState = try Self.decode(object)
        let ready = collection == "workspaces" ? try readyAfterBinding(WorkspaceId(rawValue: id), to: work, on: machine) : nil
        publishState(.live(value: updated), to: machine)
        if let ready { publishReady(.live(value: ready), to: machine) }
    }

    private func readyAfterBinding(_ workspace: WorkspaceId, to work: WorkId, on machine: String) throws -> ReadyList? {
        guard let ready = readings[machine]?.ready,
              let index = ready.items.firstIndex(where: { fixtureLanding($0, matches: workspace) }) else { return nil }
        var object = try Self.fields(ready)
        var items: [[String: Any]] = try Self.cast(object["items"])
        items[index]["work_id"] = work.rawValue
        object["items"] = items
        return try Self.decode(object)
    }

    func observeFleet() -> AsyncStream<AtlasFleetUpdate> {
        callCount += 1
        let (stream, continuation) = AsyncStream<AtlasFleetUpdate>.makeStream()
        let token = UUID()
        fleetFeeds[token] = continuation
        continuation.onTermination = { [weak self] _ in Task { await self?.removeFleetFeed(token) } }
        continuation.yield(fleetState)
        continuation.yield(fleetReady)
        return stream
    }

    func disconnect(_ id: String) {
        offline.insert(id)
        if let snapshot = readings[id], let machine = snapshot.machine {
            stateReadings[id] = .unreachable(machine: machine, lastSeenAt: snapshot.state?.observedAt,
                                             reason: FixtureError.offline.localizedDescription)
            readyReadings[id] = .unreachable(machine: machine, lastSeenAt: snapshot.ready?.observedAt,
                                             reason: FixtureError.offline.localizedDescription)
            publish(fleetState)
            publish(fleetReady)
        }
        let sessionReaders = sessionFeeds.removeValue(forKey: id) ?? [:]
        for continuations in sessionReaders.values {
            for continuation in continuations.values { continuation.finish(throwing: FixtureError.offline) }
        }
    }

    func publishState(_ row: Remote<MachineState>, to id: String) {
        if case .live(let state) = row { readings[id]?.state = state }
        stateReadings[id] = row
        publish(fleetState)
    }

    private func publishReady(_ row: Remote<ReadyList>, to id: String) {
        if case .live(let ready) = row { readings[id]?.ready = ready }
        readyReadings[id] = row
        publish(fleetReady)
    }

    private var fleetState: AtlasFleetUpdate {
        .state(.available(readings.keys.sorted().compactMap { id in
            stateReadings[id] ?? readings[id]?.state.map { .live(value: $0) }
        }))
    }

    private var fleetReady: AtlasFleetUpdate {
        .ready(.available(readings.keys.sorted().compactMap { id in
            readyReadings[id] ?? readings[id]?.ready.map { .live(value: $0) }
        }))
    }

    private func publish(_ update: AtlasFleetUpdate) {
        for feed in fleetFeeds.values { feed.yield(update) }
    }

    private func removeFleetFeed(_ token: UUID) { fleetFeeds[token] = nil }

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
        case workspaceUnavailable, moveHasExecution, workspaceAlreadyPresent, noOpenPullRequest, landingHeadChanged
        var errorDescription: String? {
            switch self {
            case .missingWork: "Work is absent from the Atlas fixture."
            case .invalidFixture: "Atlas fixture does not match the scenario."
            case .offline: "Fixture Machine is offline."
            case .notUnbound: "This resource is no longer unbound."
            case .checkpointChanged: "This Checkpoint generation is no longer available."
            case .invalidAnswer: "That answer is not offered by this Checkpoint."
            case .noRecipients: "No live Sessions match this Steer target."
            case .workspaceUnavailable: "The fixture Workspace is no longer available."
            case .moveHasExecution: "The fixture moves Workspaces without attached execution."
            case .workspaceAlreadyPresent: "The destination already has this Workspace or a checkout for its Work."
            case .noOpenPullRequest: "Landing requires an open pull request with a known head."
            case .landingHeadChanged: "The pull request head changed. Review it before requesting landing."
            }
        }
    }
}

extension AtlasFixtureTransport {
    func reply(_ request: CheckpointReplyRequest, work: WorkId, requestID: String) throws -> CheckpointReplyResult {
        callCount += 1
        guard let machine = readings.first(where: { _, snapshot in
            snapshot.state?.works.contains { row in
                row.workId == work && row.checkpoints.contains { $0.runStepId == request.runStepId }
            } == true
        })?.key else { throw FixtureError.checkpointChanged }
        guard !offline.contains(machine), let state = readings[machine]?.state else { throw FixtureError.offline }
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
            "answered_by": try Self.fields(checkpoint.answeredBy ?? .person),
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
        publishState(.live(value: updatedState), to: machine)
        if let updatedReady { publishReady(.live(value: updatedReady), to: machine) }
        return .accepted(answer: answer)
    }

    private func steerReaders(_ target: SteerTarget) -> [String] {
        let reachable = readings.compactMapValues { $0.state }.filter { !offline.contains($0.key) }
        let projection = AtlasTreeProjection(works: list.works,
            machines: reachable.mapValues { AtlasMachine(state: $0, stateReach: .live) })
        let ids: [String]
        switch target {
        case .work(let work):
            ids = Set(projection.steerReach(for: work).sessions.map(\.value.id)).sorted()
        case .session(let id):
            ids = reachable.keys.contains { projection.hasLiveSession(.init(machine: $0, id: id)) } ? [id] : []
        }
        return ids
    }

    func previewSteer(_ target: SteerTarget) throws -> SteerReaders? {
        callCount += 1
        return try Self.decode(["sessions": steerReaders(target).map { ["session": $0, "sentence": "Saved for its next turn."] },
                                "summary": NSNull()])
    }

    func sendSteer(_ body: String, to target: SteerTarget, task: WorkId?,
                   delivery: SteerDeliveryMode, requestID: String) throws -> SteerReceipt {
        callCount += 1
        let ids = steerReaders(target)
        guard !ids.isEmpty else { throw FixtureError.noRecipients }
        let id = UUID().uuidString
        let steer: Steer = try Self.decode([
            "id": id, "origin_id": "origin_\(UUID().uuidString)", "target": try Self.fields(target), "body": body,
            "retracted_at": NSNull(), "retractable": true, "sentence": "Saved \(id) · Saved for its next turn.",
            "deliveries": ids.map { ["session": $0, "sentence": "Saved for its next turn."] },
        ])
        publishSteer(steer)
        return try Self.decode(["identifier": NSNull(), "steer_id": id, "delivery": [
            "reached": "here", "runs_on": NSNull(), "sentence": steer.sentence,
            "sessions": try steer.deliveries.map(Self.fields),
        ]])
    }

    func retractSteer(_ id: String, requestID: String) throws -> SteerRetraction {
        callCount += 1
        guard let steer = steers[id] else { throw FixtureError.invalidFixture }
        if let at = steer.retractedAt { return .alreadyRetracted(at: at) }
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

    func observeSteer(_ id: String, task: String?) -> AsyncThrowingStream<Steer, any Error> {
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
        let (stream, continuation) = AsyncThrowingStream<Session, any Error>.makeStream(bufferingPolicy: .bufferingNewest(1))
        guard !offline.contains(machine), let session = sessions[machine]?[id] else {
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

    private func publishSession(_ session: Session, on machine: String) {
        let id = session.presence.id
        sessions[machine]?[id] = session
        for continuation in sessionFeeds[machine]?[id]?.values ?? [:].values { continuation.yield(session) }
    }

    func attachment(for session: String, on machine: String) throws -> AtlasTerminalAttachment? {
        callCount += 1
        guard !offline.contains(machine) else { throw FixtureError.offline }
        guard sessions[machine]?[session] != nil else { return nil }
        return AtlasTerminalAttachment(workingDirectory: FileManager.default.temporaryDirectory.path,
            executable: "/bin/sh", arguments: ["-c", "printf 'Atlas fixture terminal\\r\\n'; exec /bin/cat"])
    }

    func openViewer(_ viewer: AtlasTerminalViewer, argv: [String], on machine: String) throws {
        callCount += 1
        guard !offline.contains(machine) else { throw FixtureError.offline }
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

extension AtlasFixtureTransport {
    func routing(for work: WorkId) throws -> [ConfigExplain] {
        callCount += 1
        return try fixtureUsage.skills.map { try explainAgent("agents.\($0.skill)", in: work) }
    }

    func usage(for work: WorkId) throws -> UsageReport? {
        callCount += 1
        guard works[work] != nil else { throw FixtureError.missingWork }
        // The single aggregate sample covers these two Tasks and an unpriced
        // Task in Delivery. Don't present that population on a leaf Page.
        guard fixtureDetail.lineage.dropLast().contains(where: { $0.id == work }) else { return nil }
        return fixtureUsage
    }

    func setAgent(_ agent: String?, for key: String, in work: WorkId) throws -> ConfigExplain {
        callCount += 1
        guard works[work] != nil else { throw FixtureError.missingWork }
        routeChanges[work, default: [:]][key] = agent.map { .set(value: .string($0)) } ?? .cleared
        return try explainAgent(key, in: work)
    }

    private func explainAgent(_ key: String, in work: WorkId) throws -> ConfigExplain {
        guard let leaf = works[work] else { throw FixtureError.missingWork }
        let chain = Array(sequence(first: leaf) { $0.parentId.flatMap { self.works[$0] } })
        func declared(_ source: ConfigLayerSource) -> ConfigValue {
            routingSeed.layers.first { $0.source == source }?.value ?? .inherited
        }
        func personal(_ id: WorkId) -> ConfigValue {
            if let changed = routeChanges[id]?[key] { return changed }
            guard let saved = fixtureDetail.settings.first(where: { $0.workId == id && $0.key == key }) else {
                return .inherited
            }
            return saved.value.map { .set(value: $0) } ?? .cleared
        }
        var sources: [(ConfigLayerSource, ConfigValue)] = [(.invocation, .inherited)]
        for node in chain.dropLast() {
            let source = ConfigLayerSource.workSetting(workId: node.id)
            sources.append((source, personal(node.id)))
        }
        if let repository = chain.compactMap(\.repositoryId).first {
            let source = ConfigLayerSource.repoGitConfig(repositoryId: repository)
            // Use the wire fixture's Git example for the Implement row of the matrix.
            sources.append((source, key == "agents.implement" ? declared(source) : .inherited))
        }
        if let root = chain.last {
            let source = ConfigLayerSource.personalGlobal(workId: root.id)
            sources.append((source, personal(root.id)))
        }
        sources.append((.builtin, declared(.builtin)))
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

extension AtlasFixtureTransport {
    func perform(_ action: AtlasWorkspaceAction, workspace id: WorkspaceId, on machine: String) throws -> Workspace {
        callCount += 1
        guard !offline.contains(machine), let state = readings[machine]?.state else { throw FixtureError.offline }
        guard let workspace = workspace(id, in: state), workspace.endedAt == nil else {
            throw FixtureError.workspaceUnavailable
        }
        var fields = try Self.fields(workspace)
        var ready: ReadyList?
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
        case .land(let expectedHead):
            guard let pr = workspace.pullRequest, pr.phase == .open, let head = pr.headSha else {
                throw FixtureError.noOpenPullRequest
            }
            guard head == expectedHead else { throw FixtureError.landingHeadChanged }
            let previous = workspace.landing
            fields["landing"] = [
                "id": previous?.id.rawValue ?? "landing_\(id.rawValue)",
                "generation": (previous?.generation ?? 0) + 1,
                "state": "watching", "requested_head_sha": head,
                "sentence": "Watching required checks.",
            ]
            fields["ci_incident"] = NSNull()
            ready = try changingLandingReady(id, on: machine)
        case .move(let destination):
            return try moveWorkspace(workspace, from: state, on: machine, to: destination)
        }
        let updated: Workspace = try Self.decode(fields)
        let stateUpdate = try replacingWorkspace(id, in: state, with: updated)
        publishState(.live(value: stateUpdate), to: machine)
        if let ready { publishReady(.live(value: ready), to: machine) }
        return updated
    }

    private func workspace(_ id: WorkspaceId, in state: MachineState) -> Workspace? {
        state.unboundWorkspaces.first { $0.id == id } ??
            state.works.lazy.compactMap { $0.workspaces.first { $0.id == id } }.first
    }

    private func moveWorkspace(_ workspace: Workspace, from state: MachineState, on source: String, to destination: String) throws -> Workspace {
        guard source != destination, !offline.contains(destination), let target = readings[destination]?.state else {
            throw FixtureError.offline
        }
        guard workspace.primaryRunId == nil, sessions[source]?.values.contains(where: { $0.workspaceId == workspace.id }) != true else {
            throw FixtureError.moveHasExecution
        }
        let occupied = target.works.lazy.flatMap(\.workspaces).contains {
            workspace.workId != nil && workspace.workId == $0.workId && workspace.repositoryId == $0.repositoryId && $0.endedAt == nil
        }
        guard self.workspace(workspace.id, in: target) == nil, !occupied else { throw FixtureError.workspaceAlreadyPresent }

        var fields = try Self.fields(workspace)
        fields["path"] = "/checkout/\(destination)/\(workspace.branch)"
        let moved: Workspace = try Self.decode(fields)
        let departed = try replacingWorkspace(workspace.id, in: state, with: nil)
        let arrived = try replacingWorkspace(workspace.id, in: target, with: moved)
        let blocked = readings[source]?.ready?.items.first { fixtureLanding($0, matches: workspace.id) }
        let departure = try changingLandingReady(workspace.id, on: source)
        let arrival = try changingLandingReady(workspace.id, on: destination, adding: blocked)
        publishState(.live(value: departed), to: source)
        publishState(.live(value: arrived), to: destination)
        if let departure { publishReady(.live(value: departure), to: source) }
        if let arrival { publishReady(.live(value: arrival), to: destination) }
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
            return fields
        }
        if let workspace, let work = workspace.workId, !state.works.contains(where: { $0.workId == work }) {
            rows.append([
                "work_id": work.rawValue, "open": false, "primary_run": NSNull(), "checkpoints": [],
                "workspaces": [try Self.fields(workspace)], "sessions": [], "sentence": "No Run reported.",
            ])
        }
        fields["works"] = rows
        fields["observed_at"] = Int64(Date().timeIntervalSince1970)
        return try Self.decode(fields)
    }

    private func changingLandingReady(_ workspace: WorkspaceId, on machine: String, adding item: ReadyItem? = nil) throws -> ReadyList? {
        guard let ready = readings[machine]?.ready else { return nil }
        var items = ready.items.filter { !fixtureLanding($0, matches: workspace) }
        guard item != nil || items.count != ready.items.count else { return nil }
        if let item { items.append(item) }
        var fields = try Self.fields(ready)
        fields["items"] = try items.map(Self.fields)
        fields["observed_at"] = Int64(Date().timeIntervalSince1970)
        return try Self.decode(fields)
    }

    private func fixtureLanding(_ item: ReadyItem, matches workspace: WorkspaceId) -> Bool {
        if case .landingBlocked(let id, _) = item.kind { return id == workspace }
        return false
    }
}
