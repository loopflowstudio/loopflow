import Foundation
import Testing

@testable import Loopflow

/// Wire-shape fixtures for the `lf` and per-Wave listener contracts consumed by
/// the Mac app.
@Suite("DTO Fixtures")
struct DTOFixtureTests {
    @Test func workChangesAndDiffShareIdentityAndRequireNullableKeys() throws {
        let files = try loadFixture("task_files.json")
        let changes = try #require(files["changes"] as? [String: Any])
        let diff = try #require(files["diff"] as? [String: Any])
        let listing = try roundTrip(TaskChangesSnapshot.self, changes)
        let patch = try roundTrip(TaskDiffSnapshot.self, diff)
        #expect(listing.workId == patch.workId)
        #expect(listing.identifier == "TEST-1")
        #expect(patch.headCommit == nil)
        let paths = try #require(changes["files"] as? [[String: Any]])
        try requireKeys(TaskChangedFile.self, in: paths[0], ["old_path"])
        try requireKeys(TaskDiffSnapshot.self, in: diff, ["head_commit", "path"])
    }

    private func roundTrip<T: Codable>(_ type: T.Type, _ object: [String: Any]) throws -> T {
        let value = try JSONDecoder().decode(type, from: JSONSerialization.data(withJSONObject: object))
        let encoded = try JSONSerialization.jsonObject(with: JSONEncoder().encode(value)) as? NSDictionary
        #expect(encoded == object as NSDictionary)
        return value
    }

    @Test func creationReceiptsRequireNullableKeys() throws {
        let data = try loadFixtureData("creation_lookup.json")
        let receipts = try JSONDecoder().decode([CreationLookup].self, from: data)
        #expect(receipts.first?.kind == "work.create")
        #expect(try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(receipts))
                == JSONDecoder().decode(JSONValue.self, from: data))
        let objects = try #require(JSONSerialization.jsonObject(with: data) as? [[String: Any]])
        try requireKeys(CreationLookup.self, in: objects[0], ["task_id", "session_id", "artifact_key", "result", "launch"])
    }

    private func requireKeys<T: Decodable>(_ type: T.Type, in object: [String: Any], _ keys: [String]) throws {
        for key in keys {
            var missing = object
            missing.removeValue(forKey: key)
            let data = try JSONSerialization.data(withJSONObject: missing)
            #expect(throws: DecodingError.self, "\(key)") { try JSONDecoder().decode(type, from: data) }
        }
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
                                    "handoff": NSNull(), "machine_id": NSNull(), "claimed_draft_revision": NSNull()]
        try check(SessionContinuity.self, [held, empty], name: "continuity")

        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        let envelope = RawJSON(try Data(contentsOf: root.appendingPathComponent(
            "rust/loopflow-execution/tests/fixtures/dto/server/session_draft_claim_answer.json")))
        let result = try #require(envelope.fields()["result"])
        try check(SessionDraftClaim.self, [try JSONSerialization.jsonObject(with: result.bytes)], name: "claim")
    }

    @Test func sessionTranscriptRoundTripsAndRejectsEveryMissingOrUnknownKey() throws {
        let fixture = try loadFixture("session_transcript.json")
        try check(SessionTranscriptPage.self, #require(fixture["pages"] as? [Any]), name: "pages")
        try check(TranscriptItemChunk.self, #require(fixture["chunks"] as? [Any]), name: "chunks")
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
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        let envelope = RawJSON(try Data(contentsOf: root.appendingPathComponent(
            "rust/loopflow-execution/tests/fixtures/dto/server/steer_sent.json")))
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
            let decoded = try decoder.decode(type, from: JSONSerialization.data(withJSONObject: object))
            let roundTrip = try JSONSerialization.jsonObject(with: JSONEncoder().encode(decoded)) as? NSDictionary
            #expect(roundTrip == object as? NSDictionary)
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
        #expect(links[0].target.executionMachine != nil)
        #expect(links[0].route.host == nil)
        #expect(links[1].target.kind == .wave)
        #expect(links[1].route.host == .terminal)
        #expect(links[1].target.path == "src/example.rs")
        #expect(links[1].target.line == 42)
        #expect(try JSONDecoder().decode([WorkLink].self, from: JSONEncoder().encode(links)) == links)
        var wire = try #require(JSONSerialization.jsonObject(with: data) as? [[String: Any]])
        wire[0].removeValue(forKey: "fallback_argv")
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode([WorkLink].self, from: JSONSerialization.data(withJSONObject: wire))
        }
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(WorkLink.Route.self, from: Data(#"{"reason":"missing host"}"#.utf8))
        }
        for key in ["path", "line"] {
            var incomplete = try #require(JSONSerialization.jsonObject(with: data) as? [[String: Any]])
            var target = try #require(incomplete[0]["target"] as? [String: Any])
            target.removeValue(forKey: key)
            incomplete[0]["target"] = target
            #expect(throws: DecodingError.self) {
                try JSONDecoder().decode([WorkLink].self, from: JSONSerialization.data(withJSONObject: incomplete))
            }
        }
    }

    @Test("Task completion preserves execution and dated unstarted Tasks")
    func taskDeliveryFixture() throws {
        let rows = try JSONDecoder().decode([String: RoadmapTask].self, from: loadFixtureData("task_delivery_rows.json"))
        let pending = try #require(rows["pending"])
        #expect(pending.runtime?.completionPending?.contains("lf task complete") == true)
        #expect(rows["completed_running"]?.runtime?.status == .done)
        #expect(rows["completed_running"]?.execution == pending.execution)
        let due = try #require(rows["due"])
        #expect(due.runtime == nil)
        #expect(due.task.dueDate == "2026-10-08")
    }

    @Test("Tracker sync retains sent actions, errors and retirement notices")
    func trackerSyncFixture() throws {
        let sync = try JSONDecoder().decode(TrackerSync.self, from: loadFixtureData("tracker_sync.json"))
        #expect(sync.actions[0].phase == .queued)
        #expect(sync.actions[1].phase == .sent)
        #expect(sync.actions[1].error == "Reply lost; awaiting readback")
        #expect(sync.actions[2].change == "title")
        #expect(sync.actions[2].localValue == .string("Local title"))
        #expect(sync.actions[2].phase == .retired)
        #expect(sync.actions[2].text == "title · retired · the tracker kept a different value")
        #expect(sync.actions[1].ownerKind == .project)
        #expect(sync.actions.allSatisfy { $0.tracker == .linear })
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(TrackerSync.self, from: Data("{}".utf8))
        }
    }

    @Test("A Graph process keeps its launched graph and every step, and requires each field")
    func graphDetailFixture() throws {
        let data = try loadFixtureData("graph_detail.json")
        let detail = try JSONDecoder().decode(GraphProcessDetail.self, from: data)
        #expect(detail.entry.state == .current)
        #expect(detail.steps.map(\.label) == ["implement", "compress", "sync", "realign", "loop-or-next", "implement"])
        #expect(detail.steps.last?.completedAt == nil)
        var wire = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        wire.removeValue(forKey: "steps")
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(GraphProcessDetail.self, from: JSONSerialization.data(withJSONObject: wire))
        }
    }

    @Test("A Graph that exited early reads as stopped and requires its continuation key")
    func graphInventoryFixture() throws {
        struct Page: Decodable { let entries: [GraphProcessInventoryEntry] }
        let data = try loadFixtureData("graph_page.json")
        let graph = try #require(try JSONDecoder().decode(Page.self, from: data).entries.first)
        #expect(graph.state == .stopped)
        #expect(graph.endedAt == 18)
        #expect(graph.continuedBy == nil)
        #expect(try JSONDecoder().decode(GraphProcessInventoryEntry.self, from: JSONEncoder().encode(graph)) == graph)
        var wire = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        var entry = try #require((wire["entries"] as? [[String: Any]])?.first)
        entry.removeValue(forKey: "continued_by")
        wire["entries"] = [entry]
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(Page.self, from: JSONSerialization.data(withJSONObject: wire))
        }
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
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("tests/fixtures/dto/session_page.json")
        let data = try Data(contentsOf: url)
        let page = try JSONDecoder().decode(SessionPage.self, from: data)
        #expect(page.entries.count == 1)
        #expect(page.entries[0].agentProcessId == AgentProcessId(rawValue: "44444444-4444-4444-8444-444444444444"))
        #expect(page.entries[0].account == "work")
        #expect(page.entries[0].programStatus?.summary?.state == .blocked)
        #expect(page.entries[0].programStatus?.summary?.kind == .question)
        #expect(page.entries[0].programStatus?.summary?.msg == "Use **literal** text?")
        #expect(page.next == nil)
        #expect(throws: (any Error).self) {
            try JSONDecoder().decode(SessionPage.self, from: Data(#"{"next":null}"#.utf8))
        }
    }

    @Test func workListAreaSectionRoundTrips() throws {
        let fixture = try loadFixtureData("work_list_area_section.json")
        let section = try JSONDecoder().decode(TaskSection.self, from: fixture)
        #expect(section == .area)
        let encoded = try JSONEncoder().encode(section)
        #expect(String(decoding: encoded, as: UTF8.self) == String(decoding: fixture, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines))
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
        #expect(session.workspace?.taskId == "task_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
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
        #expect(session.statusLabel == "Available")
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
        #expect(answer.receipt.task.identifier == "platform/sync")
        #expect(answer.receipt.task.shortName == "sync")
        #expect(answer.receipt.task.parentId == "00000000-0000-4000-8000-000000000001")
        #expect(answer.row == nil)
        let encoded = try JSONEncoder().encode(answer.receipt)
        #expect(try JSONDecoder().decode(TaskCreateReceipt.self, from: encoded) == answer.receipt)
    }

    @Test("Naming Work preserves its tree parent")
    func namedWorkPlanningRow() throws {
        let root = try loadFixture("local_task.json")
        let detail = try #require(root["task"] as? [String: Any])
        var task = try #require(detail["task"] as? [String: Any])
        let parent = "repo_44444444444444444444444444444444"
        task["parent_id"] = parent
        task["short_name"] = "billing"
        task["area_id"] = task["id"]
        task["pinned"] = true
        task["links"] = [[
            "work_id": parent, "domain": "tracker", "provider": "linear", "kind": "project",
            "external_id": "project-billing", "identifier": "billing",
            "url": "https://linear.app/loopflow/project/billing",
        ]]
        let decoded = try JSONDecoder().decode(TaskPlanningSnapshot.self,
            from: JSONSerialization.data(withJSONObject: task))
        #expect(decoded.shortName == "billing")
        #expect(decoded.parentId == parent)
        #expect(decoded.area?.rawValue == decoded.id)
        #expect(decoded.pinned)
        let link = try #require(decoded.links.first)
        #expect(link.workId == WorkId(parent))
        #expect(try JSONDecoder().decode(WorkTrackerLink.self, from: JSONEncoder().encode(link)) == link)
        #expect(decoded.id == task["id"] as? String)
    }

    @Test
    func cachedPlanningRowReadsAsTheCurrentWorkRecord() throws {
        let page = try loadFixture("closed_task_page.json")
        let rows = try #require(page["tasks"] as? [[String: Any]])
        var row = try #require(rows.first)
        let current = try JSONDecoder().decode(RoadmapTask.self, from: JSONSerialization.data(withJSONObject: row))
        var record = try #require(row["task"] as? [String: Any])
        record["name"] = record.removeValue(forKey: "title")
        record["state"] = record.removeValue(forKey: "status")
        record["completed_at"] = "2026-07-14T18:30:00Z"
        record.removeValue(forKey: "ended_at")
        record.removeValue(forKey: "end_reason")
        row["task"] = record
        var nextMove = try #require(row["next_move"] as? [String: Any])
        nextMove["owner"] = "wave"
        row["next_move"] = nextMove
        let cached = try JSONDecoder().decode(RoadmapTask.self, from: JSONSerialization.data(withJSONObject: row))
        #expect(cached.task == current.task)
        #expect(cached.nextMove.owner == .work)
    }

    @Test("Task tracker state is required independently of delivery")
    func taskTrackerState() throws {
        let root = try loadFixture("local_task.json")
        let detail = try #require(root["task"] as? [String: Any])
        var task = try #require(detail["task"] as? [String: Any])
        for state in ["available", "absent", "invalid", "removed", "unavailable"] {
            task["tracker_state"] = ["state": state, "synced_at": 17]
            let decoded = try JSONDecoder().decode(TaskPlanningSnapshot.self,
                from: JSONSerialization.data(withJSONObject: task))
            #expect(decoded.trackerState.state.rawValue == state)
            #expect(decoded.trackerState.syncedAt == 17)
            #expect(decoded.id == task["id"] as? String)
        }
        task["tracker_state"] = ["state": "available"]
        #expect(throws: (any Error).self) {
            try JSONDecoder().decode(TaskPlanningSnapshot.self,
                from: JSONSerialization.data(withJSONObject: task))
        }
        task.removeValue(forKey: "tracker_state")
        #expect(throws: (any Error).self) {
            try JSONDecoder().decode(TaskPlanningSnapshot.self,
                from: JSONSerialization.data(withJSONObject: task))
        }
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

func loadSteerReading() throws -> RawJSON {
    let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
        .deletingLastPathComponent().deletingLastPathComponent()
    let envelope = RawJSON(try Data(contentsOf: root.appendingPathComponent(
        "rust/loopflow-execution/tests/fixtures/dto/server/steer_got.json")))
    return try #require(envelope.fields()["result"])
}

