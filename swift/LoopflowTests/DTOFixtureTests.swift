import Foundation
import Testing

@testable import Loopflow

/// Wire-shape fixtures for the `lf` and per-Wave listener contracts consumed by
/// the Mac app.
@Suite("DTO Fixtures")
struct DTOFixtureTests {
    @Test func abandonOutcomeRequiresLabelAndNullableRetained() throws {
        let fixture = try loadFixture("abandon_outcome.json")
        try check(AbandonOutcome.self, [#require(fixture["cleaned"]), #require(fixture["retained"])], name: "abandon")
        let legacy = Data(#"{"label":"LOO-19","cleaned":false,"retained":null}"#.utf8)
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(AbandonOutcome.self, from: legacy) }
    }

    @Test func completionReceiptRequiresPendingEvenWhenDone() throws {
        let fixture = try loadFixture("work_completed.json")
        for key in ["waiting", "done"] {
            let fields = try #require(fixture[key] as? [String: Any])
            let keys = ["pending", "children"]
            try requireKeys(TaskCompletionReceipt.self, in: fields, keys)
            let receipt = try roundTrip(TaskCompletionReceipt.self, fields.filter { keys.contains($0.key) })
            #expect(receipt.pending == (key == "waiting" ? "INF-123 will complete when PR #912 merges" : nil))
            #expect(receipt.children.isEmpty)
        }
    }

    @Test func workflowDeliveryIsRequiredEvenWhenNull() throws {
        let data = try loadFixtureData("graph_catalog.json")
        let entries = try #require(JSONSerialization.jsonObject(with: data) as? [[String: Any]])
        let composition = try loadFixture("graph_composition.json")
        for (entry, expected) in [(entries[0], Optional(GraphDelivery.land)), (composition, nil)] {
            let workflow = try #require(entry["workflow"] as? [String: Any])
            let outline = try roundTrip(WorkflowOutline.self, workflow)
            #expect(outline.delivery == expected)
            try requireKeys(WorkflowOutline.self, in: workflow, ["delivery"])
        }
    }

    @Test func workspaceFilesRequireEveryKeyIncludingNulls() throws {
        let files = try loadFixture("task_files.json")
        func check<T: Codable>(_ key: String, _ type: T.Type) throws {
            let fields = try #require(files[key] as? [String: Any])
            _ = try roundTrip(type, fields)
            try requireKeys(type, in: fields, Array(fields.keys))
        }
        try check("file", WorkspaceFileSnapshot.self)
        try check("image", WorkspaceFileSnapshot.self)
        try check("watch", WorkspaceFilesRevision.self)
        try check("find", WorkspaceFileInventory.self)
    }

    @Test func workspaceChangesAndDiffRequireNullableKeys() throws {
        let files = try loadFixture("task_files.json")
        let changes = try #require(files["changes"] as? [String: Any])
        let diff = try #require(files["diff"] as? [String: Any])
        let listing = try roundTrip(WorkspaceChangesSnapshot.self, changes)
        let patch = try roundTrip(WorkspaceDiffSnapshot.self, diff)
        #expect(listing.baseCommit == patch.baseCommit)
        #expect(patch.headCommit == nil)
        let paths = try #require(changes["files"] as? [[String: Any]])
        try requireKeys(WorkspaceChangedFile.self, in: paths[0], ["old_path", "lines"])
        try requireKeys(WorkspaceDiffSnapshot.self, in: diff, ["head_commit", "path"])
    }

    @Test func creationReceiptsRequireNullableKeys() throws {
        let data = try loadFixtureData("creation_lookup.json")
        let objects = try #require(JSONSerialization.jsonObject(with: data) as? [[String: Any]])
        let receipts = try roundTrip([CreationLookup].self, objects)
        #expect(receipts.first?.kind == "work.create")
        #expect(receipts.first?.taskId == WorkId("task_0123456789ab40008000000000000001"))
        try requireKeys(CreationLookup.self, in: objects[0], Array(objects[0].keys))
    }

    @Test func sessionImageSavedRoundTripsAndRequiresEveryField() throws {
        try check(SessionImageSaved.self, [loadFixture("session_image_saved.json")], name: "image saved")
    }

    @Test func sessionLiveTailRoundTripsAndMatchesCanonicalTurn() throws {
        let wire = try loadFixture("session_live_tail.json")
        try check(SessionLiveTail.self, try ["active", "waiting", "inactive"].map { try #require(wire[$0]) },
                  name: "live tail")
        let fixture = try loadFixture("session_transcript.json")
        let pages = try #require(fixture["pages"] as? [Any])
        let raw = try JSONSerialization.data(withJSONObject: pages[1])
        let page = try JSONDecoder().decode(SessionTranscriptPage.self, from: raw)
        let turn = try #require(page.conversation?.readTurns.first)
        let active = try JSONSerialization.data(withJSONObject: #require(wire["active"]))
        let tail = try JSONDecoder().decode(SessionLiveTail.self, from: active)
        #expect(turn.state == .running)
        #expect(turn.liveTailAnchor == tail.transcriptAnchor)
    }

    @Test func sessionContinuityRoundTripsAndRequiresNullableKeys() throws {
        let held = try loadFixture("session_continuity.json")
        let empty: [String: Any] = ["session_id": try #require(held["session_id"]), "draft": NSNull(),
                                    "handoff": NSNull(), "machine_id": NSNull(), "claimed_draft_id": NSNull()]
        try check(SessionContinuity.self, [held, empty], name: "continuity")

        let envelope = RawJSON(try serverFixture("session_draft_claim_answer"))
        let result = try #require(envelope.fields()["result"])
        try check(SessionDraftClaim.self, [try JSONSerialization.jsonObject(with: result.bytes)], name: "claim")
    }

    @Test func sessionTranscriptRoundTripsAndRejectsEveryMissingOrUnknownKey() throws {
        let fixture = try loadFixture("session_transcript.json")
        try check(SessionTranscriptPage.self, #require(fixture["pages"] as? [Any]), name: "pages")
        try check(TranscriptItemChunk.self, #require(fixture["chunks"] as? [Any]), name: "chunks")
    }

    @Test func catalogAndSwitchRequireEveryFieldEvenWhenNull() throws {
        try check(HarnessCatalog.self, [loadFixture("harness_models.json")], name: "catalog")
        let envelope = RawJSON(try serverFixture("session_restart_answer"))
        let result = try #require(envelope.fields()["result"])
        let switched = try #require(JSONSerialization.jsonObject(with: result.bytes) as? [String: Any])
        var defaultAgent = try #require(switched["agent"] as? [String: Any])
        defaultAgent["model"] = NSNull()
        defaultAgent["label"] = defaultAgent["harness_label"]
        try check(HarnessModel.self, [defaultAgent], name: "harness default")
        var pending = switched
        pending["outcome"] = "updated_for_next_start"
        pending["agent"] = NSNull()
        pending["receipt"] = NSNull()
        try check(SessionSwitchResult.self, [switched, pending], name: "switch")
    }

    @Test func sessionTranscriptRejectsFieldsFromOtherContentKinds() throws {
        for content in [
            #"{"kind":"read","turns":[],"reason":"unexpected"}"#,
            #"{"kind":"facts_only","reason":"missing","facts":[],"turns":[]}"#,
        ] {
            #expect(throws: DecodingError.self) {
                try JSONDecoder().decode(TranscriptContent.self, from: Data(content.utf8))
            }
        }
    }

    @Test func steerRepliesRoundTripAndRejectEveryMissingOrUnknownKey() throws {
        let taskReceipt = try loadFixture("task_steer_receipt.json")
        let envelope = RawJSON(try serverFixture("steer_sent"))
        let result = try #require(envelope.fields()["result"])
        let sessionReceipt = try JSONSerialization.jsonObject(with: result.bytes)
        try check(SteerReceipt.self, [taskReceipt, sessionReceipt], name: "SteerReceipt")

        let delivery = try #require(taskReceipt["delivery"] as? [String: Any])
        let definitions = try #require(loadFixture("server_schema.json")["$defs"] as? [String: [String: Any]])
        let required = try #require(definitions["SteerDelivery"]?["required"] as? [String])
        #expect(Set(delivery.keys) == Set(required))
        let reached = try #require(definitions["SteerReached"]?["enum"] as? [String])
        #expect(Set(SteerReached.allCases.map(\.rawValue)) == Set(reached))
    }

    // Return one mutation at a time, including keys in nested items and
    // tagged cases. An explicit null is still a required field.
    private func mutations(_ value: Any, at path: String) -> [(String, Any)] {
        if let object = value as? [String: Any] {
            var extra = object
            extra["unknown_field"] = true
            return [("\(path).unknown_field", extra)] + object.flatMap { key, child -> [(String, Any)] in
                let location = "\(path).\(key)"
                var missing = object
                missing.removeValue(forKey: key)
                return [(location, missing)] + mutations(child, at: location).map { field, replacement in
                    var parent = object
                    parent[key] = replacement
                    return (field, parent)
                }
            }
        }
        if let array = value as? [Any] {
            return array.enumerated().flatMap { index, child in
                mutations(child, at: "\(path)[\(index)]").map { field, replacement in
                    var parent = array
                    parent[index] = replacement
                    return (field, parent)
                }
            }
        }
        return []
    }

    private func check<T: Codable>(_ type: T.Type, _ objects: [Any], name: String) throws {
        let decoder = JSONDecoder()
        for (index, object) in objects.enumerated() {
            _ = try roundTrip(type, object)
            for (field, broken) in mutations(object, at: "\(name)[\(index)]") {
                let data = try JSONSerialization.data(withJSONObject: broken)
                #expect(throws: DecodingError.self, "\(field)") { try decoder.decode(type, from: data) }
            }
        }
    }

    @Test func breakpointOffersContinuationForThePresentedArrival() throws {
        let data = try loadFixtureData("task_graph_breakpoint.json")
        let graph = try JSONDecoder().decode(TaskGraph.self, from: data)
        #expect(graph.position == .breakpoint(step: "after-research", arrival: "11111111-1111-4111-8111-111111111111", blocker: nil))
        #expect(graph.breakpoints == ["after-research"])
        #expect(graph.steps.map(\.kind) == [.stage, .breakpoint])
        #expect(graph.control.action == .continue)
        #expect(graph.control.label == "after-research")
        #expect(try JSONDecoder().decode(TaskGraph.self, from: JSONEncoder().encode(graph)) == graph)

        var wire = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        var position = try #require(wire["position"] as? [String: Any])
        position.removeValue(forKey: "blocker")
        wire["position"] = position
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(TaskGraph.self, from: JSONSerialization.data(withJSONObject: wire))
        }
    }

    @Test func trackerConnectRoundTrips() throws {
        struct Connection: Codable {
            let tracker: String
            let teamId: String
            let teamName: String
            let key: String?
            let repository: String
            let configured: Bool
            let configYaml: String

            enum CodingKeys: String, CodingKey {
                case tracker, key, repository, configured
                case teamId = "team_id"
                case teamName = "team_name"
                case configYaml = "config_yaml"
            }

            init(from decoder: Decoder) throws {
                let fields = try decoder.container(keyedBy: CodingKeys.self)
                tracker = try fields.decode(String.self, forKey: .tracker)
                teamId = try fields.decode(String.self, forKey: .teamId)
                teamName = try fields.decode(String.self, forKey: .teamName)
                key = try fields.decode(String?.self, forKey: .key)
                repository = try fields.decode(String.self, forKey: .repository)
                configured = try fields.decode(Bool.self, forKey: .configured)
                configYaml = try fields.decode(String.self, forKey: .configYaml)
            }

            func encode(to encoder: Encoder) throws {
                var fields = encoder.container(keyedBy: CodingKeys.self)
                try fields.encode(tracker, forKey: .tracker)
                try fields.encode(teamId, forKey: .teamId)
                try fields.encode(teamName, forKey: .teamName)
                try fields.encode(key, forKey: .key)
                try fields.encode(repository, forKey: .repository)
                try fields.encode(configured, forKey: .configured)
                try fields.encode(configYaml, forKey: .configYaml)
            }
        }
        let fixture = try loadFixture("tracker_connect.json")
        for provider in ["linear", "asana"] {
            let wire = try #require(fixture[provider] as? [String: Any])
            let result = try roundTrip(Connection.self, wire)
            #expect(result.tracker == provider)
            #expect(result.configYaml.contains(result.teamId))
            try requireKeys(Connection.self, in: wire, Array(wire.keys))
        }
    }

    @Test func providerTransitionRoundTrips() throws {
        let data = try loadFixtureData("provider_transition.json")
        let transition = try JSONDecoder().decode(ProviderTransition.self, from: data)
        #expect(transition.kind == .forked)
        let encoded = try JSONEncoder().encode(transition)
        let wire = try #require(JSONSerialization.jsonObject(with: data) as? NSDictionary)
        #expect(try JSONSerialization.jsonObject(with: encoded) as? NSDictionary == wire)
    }

    @Test func sessionEncodingKeepsRequiredNullableTurnFields() throws {
        let session = try JSONDecoder().decode(SessionRecord.self, from: loadFixtureData("session.json"))
        let encoded = try JSONEncoder().encode(session)
        let object = try #require(JSONSerialization.jsonObject(with: encoded) as? [String: Any])
        #expect(object["turn"] is NSNull)
        #expect(try JSONDecoder().decode(SessionRecord.self, from: encoded) == session)

        let turn = try JSONDecoder().decode(SessionTurn.self, from: Data(#"{"id":null,"state":"running","started_at":null,"ended_at":null,"model":null,"usage":null}"#.utf8))
        let turnData = try JSONEncoder().encode(turn)
        let turnObject = try #require(JSONSerialization.jsonObject(with: turnData) as? [String: Any])
        for field in ["id", "started_at", "ended_at", "model", "usage"] {
            #expect(turnObject[field] is NSNull)
        }
        #expect(try JSONDecoder().decode(SessionTurn.self, from: turnData) == turn)
    }

    @Test func workLinksCarryReadableLabelsRoutesAndConversationRelation() throws {
        let data = try loadFixtureData("work_links.json")
        let links = try JSONDecoder().decode([WorkLink].self, from: data)
        #expect(links[0].conversation == .otherConversation)
        #expect(links[0].target.task == "LOO-507")
        #expect(links[0].target.taskId == WorkId("task_44444444444444444444444444444444"))
        #expect(links[0].target.repositoryId == WorkId("repo_22222222222222222222222222222222"))
        #expect(links[0].target.executionMachine != nil)
        #expect(links[0].route.host == nil)
        #expect(links[1].target.kind == .wave)
        #expect(links[1].route.host == .terminal)
        #expect(links[1].target.path == "src/example.rs")
        #expect(links[1].target.line == 42)
        #expect(try JSONDecoder().decode([WorkLink].self, from: JSONEncoder().encode(links)) == links)
        let wire = try #require(JSONSerialization.jsonObject(with: data) as? [[String: Any]])
        let target = try #require(wire[0]["target"] as? [String: Any])
        let route = try #require(wire[0]["route"] as? [String: Any])
        try requireKeys(WorkLink.self, in: wire[0], ["fallback_argv"])
        try requireKeys(WorkLink.Target.self, in: target, Array(target.keys))
        try requireKeys(WorkLink.Route.self, in: route, Array(route.keys))
    }

    @Test("Session states follow process evidence")
    func sessionStatesFixture() throws {
        let states = try JSONDecoder().decode([SessionState].self, from: loadFixtureData("session_states.json"))
        #expect(states == [.unknown, .active, .detached, .closed])
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(SessionState.self, from: Data(#""interrupted""#.utf8))
        }
    }

    @Test("Session page retains complete enumeration and requires entries")
    func sessionPageFixture() throws {
        let page = try JSONDecoder().decode(SessionPage.self, from: loadFixtureData("session_page.json"))
        #expect(page.entries.count == 1)
        let session = try #require(page.entries.first)
        #expect(session.agentProcessId == AgentProcessId(rawValue: "44444444-4444-4444-8444-444444444444"))
        #expect(session.account == "work")
        let report = try #require(session.programStatus?.records.first)
        #expect(report.state == .blocked)
        #expect(report.kind == .question)
        #expect(report.msg == "Use **literal** text?")
        #expect(page.next == nil)
        #expect(throws: (any Error).self) {
            try JSONDecoder().decode(SessionPage.self, from: Data(#"{"next":null}"#.utf8))
        }
    }

    @Test func sessionActionFixturesAgreeOnTakeOver() throws {
        struct Example: Decodable {
            let state: SessionState
            let action: SessionAction
        }
        let decoder = JSONDecoder()
        let examples = try decoder.decode([Example].self, from: loadFixtureData("session_actions.json"))
        let action = try #require(examples.first { $0.state == .active }?.action)
        #expect(action.help.contains("--take-over"))
        let sessions = try decoder.decode([SessionRecord].self, from: loadFixtureData("sessions.json"))
        let page = try decoder.decode(SessionPage.self, from: loadFixtureData("session_page.json"))
        #expect(sessions.first?.action == action)
        #expect(page.entries.first?.action == action)
    }

    @Test("Metadata does not manufacture a live state or current occurrence")
    func sessionMetadataFixture() throws {
        let session = try JSONDecoder().decode(SessionRecord.self, from: loadFixtureData("session_metadata.json"))
        #expect(session.state == .unknown)
        guard case .step(_, _, _, let node, let iterations, let occurrence) = session.graphMembership else {
            Issue.record("Retain the known Graph membership")
            return
        }
        #expect(node == nil)
        #expect(iterations == nil)
        #expect(occurrence == .unknown)
        #expect(session.graphMembership.label.contains("position unavailable"))
        #expect(session.terminalIds.isEmpty)
        #expect(try JSONDecoder().decode(SessionRecord.self, from: JSONEncoder().encode(session)) == session)
    }

    @Test func movedCheckoutCarriesNotesAndAcceptsNull() throws {
        struct Move: Decodable {
            struct Checkout: Decodable {
                struct Note: Decodable {
                    var path: String
                    var content: Data
                }

                var scratch: [Note]?

                init(from decoder: Decoder) throws {
                    let container = try decoder.container(keyedBy: CodingKeys.self)
                    scratch = try container.decode([Note]?.self, forKey: .scratch)
                }

                private enum CodingKeys: String, CodingKey { case scratch }
            }

            var checkout: Checkout
        }

        let data = try loadFixtureData("move.json")
        let scratch = try #require(JSONDecoder().decode(Move.self, from: data).checkout.scratch)
        #expect(scratch.count == 1)
        #expect(scratch[0].path == "plan.md")
        #expect(scratch[0].content == Data("# Plan\n".utf8))
        var wire = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        var checkout = try #require(wire["checkout"] as? [String: Any])
        checkout["scratch"] = NSNull()
        wire["checkout"] = checkout
        #expect(try JSONDecoder().decode(Move.self, from: JSONSerialization.data(withJSONObject: wire)).checkout.scratch == nil)
        checkout.removeValue(forKey: "scratch")
        wire["checkout"] = checkout
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(Move.self, from: JSONSerialization.data(withJSONObject: wire))
        }
    }

    @Test("Sessions fixture preserves the unresolved Session projection")
    func sessionsFixtureRoundTrips() throws {
        let sessions = try JSONDecoder().decode(
            [SessionRecord].self,
            from: loadFixtureData("sessions.json")
        )
        let session = try #require(sessions.first)
        #expect(session.work == .task(
            id: "task_00000000000000000000000000000001"
        ))
        #expect(session.title == "Simplify cross-Work questions")
        #expect(session.preview?.providerTurn == "turn-fixture")
        #expect(session.preview?.observedAt == 1700000000)
        #expect(session.titleSource == .human)
        #expect(session.detail == "review-design")
        #expect(session.state == .active)
        #expect(session.workPath == "product / LOO-291")
        #expect(session.action?.label == "Take over")

        let encoded = try JSONEncoder().encode(sessions)
        let decoded = try JSONDecoder().decode([SessionRecord].self, from: encoded)
        #expect(decoded == sessions)
    }

    @Test("Session Graph membership mirrors every Rust projection and is required")
    func sessionGraphMembershipFixture() throws {
        let data = try loadFixtureData("session_memberships.json")
        let sessions = try JSONDecoder().decode([SessionRecord].self, from: data)
        #expect(sessions.map(\.graphMembership) == [
            .step(graph: "task-design", graphLfProcessId: "00000000-0000-0000-0000-00000000f10w",
                  step: "review-design", node: 1, iterations: [[]], occurrence: .current),
            .step(graph: "feature", graphLfProcessId: "00000000-0000-0000-0000-0000000000f2",
                  step: "implement", node: 6, iterations: [[2, 1], [1]], occurrence: .earlier),
            .independent,
            .unknown(reason: "Run run_00000000000000000000000000000004 predates recorded Graph membership"),
            .step(graph: "feature", graphLfProcessId: "00000000-0000-0000-0000-0000000000f1",
                  step: "implement", node: 2, iterations: [[2, 1]], occurrence: .past),
            .step(graph: "feature", graphLfProcessId: "00000000-0000-0000-0000-0000000000f0",
                  step: "implement", node: nil, iterations: nil, occurrence: .past),
            .step(graph: "feature", graphLfProcessId: "00000000-0000-0000-0000-0000000000f2",
                  step: "demo", node: 9, iterations: [[0, 0]], occurrence: .current),
        ])
        let graphs = try JSONDecoder().decode([String: CompiledGraph].self,
            from: loadFixtureData("session_membership_graphs.json"))
        for session in sessions {
            if case let .step(_, invocation, step, node?, _, _) = session.graphMembership {
                let graph = try #require(graphs[invocation])
                #expect(graph.node(node)?.label == step)
            }
        }
        #expect(sessions.last?.titleSource == .unavailable)
        #expect(sessions.map(\.provider) == ["codex", "claude", "claude", "claude", "claude", "claude", nil])
        #expect(sessions[1].graphMembership.label == "feature / implement · loop 1 pass 3, loop 2 pass 2, loop 3 pass 2 · earlier")
        #expect(sessions[4].graphMembership.label == "feature / implement · loop 1 pass 3, loop 2 pass 2 · past run")
        #expect(sessions[5].graphMembership.label == "feature / implement · pass unavailable · past run")
        let legacy: SessionGraphMembership = .step(graph: "feature", graphLfProcessId: "old", step: "demo",
                                                 node: nil, iterations: nil, occurrence: .past)
        #expect(legacy.label == "feature / demo · pass unavailable · past run")
        #expect(try JSONDecoder().decode(SessionGraphMembership.self,
                                       from: JSONEncoder().encode(legacy)) == legacy)
        let objects = try #require(JSONSerialization.jsonObject(with: data) as? [[String: Any]])
        for var value in objects {
            value.removeValue(forKey: "graph_membership")
            #expect(throws: DecodingError.self) {
                try JSONDecoder().decode(SessionRecord.self, from: JSONSerialization.data(withJSONObject: value))
            }
        }
        let decoded = try JSONDecoder().decode([SessionRecord].self, from: JSONEncoder().encode(sessions))
        #expect(decoded == sessions)
    }

    @Test("A Session carries how its agent ended, its outlook and the server's sentence; every key is required")
    func sessionEndingFixture() throws {
        let data = try loadFixtureData("session_memberships.json")
        let sessions = try JSONDecoder().decode([SessionRecord].self, from: data)
        #expect(sessions.compactMap(\.outlook?.kind) == [.quit, .comingBack, .waitingForYou, .couldNotStart, .starting])
        #expect(sessions[0].statusLine == "running")
        #expect(sessions[1].statusLine == "quit 12:01; `lf resume run_00000000000000000000000000000002` opens it")
        #expect(sessions[3].ended?.exitCode == 137)
        #expect(sessions[3].start?.attempts == 1)
        #expect(sessions[4].ended?.exitCode == nil)
        #expect(sessions[6].statusLine == "starting")
        let objects = try #require(JSONSerialization.jsonObject(with: data) as? [[String: Any]])
        for key in ["ended", "start", "outlook", "status_line"] {
            var value = objects[3]
            value.removeValue(forKey: key)
            #expect(throws: DecodingError.self) {
                try JSONDecoder().decode(SessionRecord.self, from: JSONSerialization.data(withJSONObject: value))
            }
        }
    }

    @Test("A named Work Session carries its owner without Task membership")
    func namedWorkSessionWire() throws {
        let data = try loadFixtureData("session_named_work.json")
        let record = try JSONDecoder().decode(SessionRecord.self, from: data)
        let work = WorkId("task_1407a53897ee4efa8cc2fb6d374dcdf6")
        #expect(record.workId == work)
        #expect(record.taskIds.isEmpty)
        #expect(record.waveId == nil)
        let encoded = try JSONEncoder().encode(record)
        #expect(try JSONDecoder().decode(SessionRecord.self, from: encoded) == record)
    }

    @Test("canonical_ids: structured Session IDs decode canonically; native bytes stay exact")
    func canonicalIdsSessionWire() throws {
        let session = try JSONDecoder().decode(SessionRecord.self, from: loadFixtureData("canonical_ids_session.json"))
        #expect(session.id == "session_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        #expect(session.taskIds == ["task_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"])
        #expect(session.waveId == "dddddddd-dddd-4ddd-8ddd-dddddddddddd")
        #expect(session.agentProcessId == AgentProcessId(rawValue: "ffffffff-ffff-4fff-8fff-ffffffffffff"))
        #expect(session.work?.id == "task_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
        #expect(session.workspace?.machineId == "home_eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee")
        #expect(session.workspace?.taskId == WorkId("task_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"))
        #expect(session.workspace?.worktree == "/Case/Worktree")
        guard case .step(_, let graph, _, _, _, _) = session.graphMembership else {
            Issue.record("expected a Graph step")
            return
        }
        #expect(graph == "cccccccc-cccc-4ccc-8ccc-cccccccccccc")
        #expect(session.preview?.providerThread == "AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA")
        #expect(session.preview?.providerTurn == "Turn-A")
        #expect(session.openArgv.last == "SESSION_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")
        #expect(try JSONDecoder().decode(SessionRecord.self, from: JSONEncoder().encode(session)) == session)
    }

    @Test func sessionWorkspaceRequiresNullableWorkspaceAndWorkIds() throws {
        let session = try loadFixture("session.json")
        var workspace = try #require(session["workspace"] as? [String: Any])
        let bound = try roundTrip(SessionWorkspace.self, workspace)
        #expect(bound.taskId == WorkId("task_00000000000000000000000000000001"))
        workspace["task_id"] = NSNull()
        let unbound = try roundTrip(SessionWorkspace.self, workspace)
        #expect(unbound.taskId == nil)
        #expect(unbound.id == WorkspaceId(rawValue: "ws_00000000000000000000000000000001"))
        workspace["id"] = NSNull()
        #expect(try roundTrip(SessionWorkspace.self, workspace).id == nil)
        try requireKeys(SessionWorkspace.self, in: workspace, ["id", "task_id"])
    }

    @Test("Every Session kind retains its identity without a Run field")
    func sessionIdentityHasNoRun() throws {
        let data = try loadFixtureData("session.json")
        for kind in ["conversation", "graph"] {
            var value = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
            value["kind"] = kind
            let session = try JSONDecoder().decode(SessionRecord.self, from: JSONSerialization.data(withJSONObject: value))
            let encoded = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(session)) as? [String: Any])
            #expect(encoded["run_id"] == nil)
            #expect(encoded["id"] as? String == session.id)
            value.removeValue(forKey: "title_source")
            #expect(throws: DecodingError.self) {
                try JSONDecoder().decode(SessionRecord.self, from: JSONSerialization.data(withJSONObject: value))
            }
        }
    }

    @Test("Historical Graph Session feedback survives without completion controls")
    func graphSessionFixtureRoundTrips() throws {
        let session = try JSONDecoder().decode(
            SessionRecord.self,
            from: loadFixtureData("session.json")
        )

        #expect(session.state == .unknown)
        #expect(session.availability == .available)
        #expect(session.titleSource == .generated)
        #expect(session.action?.label == "Open here")
        #expect(session.openArgv.suffix(3) == [
            "session", "resume", "task_00000000000000000000000000000001:task-design:review_kickoff:0"
        ])

        let encoded = try JSONEncoder().encode(session)
        let decoded = try JSONDecoder().decode(SessionRecord.self, from: encoded)
        #expect(decoded == session)
    }

    @Test("Work status fixture preserves every status")
    func workStatusFixtureRoundTrips() throws {
        let data = try loadFixtureData("work_statuses.json")
        let statuses = try JSONDecoder().decode([WorkStatus].self, from: data)

        #expect(statuses.count == 3)
        #expect(statuses[0] == .ready)
        #expect(statuses[1] == .done)
        #expect(statuses[2] == .abandoned)

        let encoded = try JSONEncoder().encode(statuses)
        let decoded = try JSONDecoder().decode([WorkStatus].self, from: encoded)
        #expect(decoded == statuses)
    }

    @Test("CLI creation carries one Work with its name and tree parent")
    func workCreationReceipt() throws {
        let data = try loadFixtureData("work_create_receipt.json")
        let answer = try JSONDecoder().decode(TaskCreated.self, from: data)
        #expect(answer.receipt.task.id == WorkId("00000000-0000-4000-8000-000000000002"))
        #expect(answer.receipt.task.identifier == "platform/sync")
        #expect(answer.receipt.task.shortName == "sync")
        #expect(answer.receipt.task.parentId == WorkId("00000000-0000-4000-8000-000000000001"))
        let encoded = try JSONEncoder().encode(answer.receipt)
        #expect(try JSONDecoder().decode(TaskCreateReceipt.self, from: encoded) == answer.receipt)
    }

    @Test func workCreationOpensItsConversationWithoutAPlanningRow() throws {
        let data = try loadFixtureData("task_create_receipt.json")
        let answers = try JSONDecoder().decode([TaskCreated].self, from: data)
        let admitted = try #require(answers.first)
        #expect(try #require(admitted.session).id == admitted.receipt.sessionId)
        #expect(admitted.launchError == "Server has 64 connections; retry shortly")
        #expect(answers[1].launchError == nil)
        #expect(answers[1].session == nil)
        let objects = try #require(JSONSerialization.jsonObject(with: data) as? [[String: Any]])
        #expect(objects.allSatisfy { $0["row"] == nil })
        try requireKeys(TaskCreated.self, in: objects[1], ["graph", "session_id", "session", "launch_error"])
        let task = try #require(objects[1]["task"] as? [String: Any])
        try requireKeys(TaskCreateReceipt.CreatedTask.self, in: task, ["short_name", "parent_id"])
        var fields = task.filter { ["id", "identifier", "title", "short_name"].contains($0.key) }
        fields["parent_id"] = NSNull()
        _ = try roundTrip(TaskCreateReceipt.CreatedTask.self, fields)
    }
}

func roundTrip<T: Codable>(_ type: T.Type, _ object: Any) throws -> T {
    let value = try JSONDecoder().decode(type, from: JSONSerialization.data(withJSONObject: object))
    let encoded = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(value)) as? NSObject)
    #expect(encoded.isEqual(object))
    return value
}

func requireKeys<T: Decodable>(_ type: T.Type, in object: [String: Any], _ keys: [String]) throws {
    for key in keys {
        var missing = object
        missing.removeValue(forKey: key)
        let data = try JSONSerialization.data(withJSONObject: missing)
        #expect(throws: DecodingError.self, "\(key)") { try JSONDecoder().decode(type, from: data) }
    }
}

func loadFixture(_ name: String) throws -> [String: Any] {
    let json = try JSONSerialization.jsonObject(with: loadFixtureData(name))
    return try #require(json as? [String: Any])
}

func loadFixtureData(_ name: String) throws -> Data {
    let testFile = URL(fileURLWithPath: #filePath)
    let fixtures = testFile
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .appendingPathComponent("tests/fixtures/dto")
        .appendingPathComponent(name)
    return try Data(contentsOf: fixtures)
}

private func serverFixture(_ name: String) throws -> Data {
    let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
        .deletingLastPathComponent().deletingLastPathComponent()
    return try Data(contentsOf: root.appendingPathComponent(
        "rust/loopflow-execution/tests/fixtures/dto/server/\(name).json"))
}

func workAnswerRevisions() throws -> (revisions: Revisions, planning: Int64) {
    guard case .response(_, _, _, let revisions?) = try ServerMessage(line: serverFixture("work_attended"))
    else { throw RegistryQueryError("Expected a work.attend response") }
    return (revisions, try #require(revisions.domains["planning"]))
}

func loadSteerReading() throws -> RawJSON {
    let envelope = RawJSON(try serverFixture("steer_got"))
    return try #require(envelope.fields()["result"])
}

