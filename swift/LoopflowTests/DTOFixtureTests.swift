import Foundation
import Testing

@testable import Loopflow

/// Wire-shape fixtures for the `lf` and per-Wave listener contracts consumed by
/// the Mac app.
@Suite("DTO Fixtures")
struct DTOFixtureTests {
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
            "rust/loopflow-execution/tests/fixtures/dto/server/session_steered.json")))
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
        #expect(graph.waitingStep == "after-research")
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

    @Test func taskDetailDecodesItsCompletePayload() throws {
        let detail = try JSONDecoder().decode(TaskDetail.self, from: loadFixtureData("task_screen_detail.json"))
        #expect(detail.state == .idle && detail.section == .working)
        #expect(detail.checks?.failingChecks.first?.name == "rust-test")
        #expect(detail.currentSession?.state == .unknown)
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

    @Test func taskDetailRejectsSelectedAnswers() throws {
        var detail = try #require(JSONSerialization.jsonObject(with: loadFixtureData("task_screen_detail.json")) as? [String: Any])
        detail.removeValue(forKey: "pr")
        let selectedDetail = try JSONSerialization.data(withJSONObject: detail)
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(TaskDetail.self, from: selectedDetail)
        }
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(TaskDetail.self, from: Data(#"{"task":{"identifier":"LOO-1"}}"#.utf8))
        }
    }

    @Test func taskDetailKeepsItsCliAndWireNames() throws {
        let read = ServedRead.taskDetail(directory: "/repo", issue: "LOO-1")
        let data = try JSONEncoder().encode(read)
        let object = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        #expect(object["kind"] as? String == "task.detail")
        #expect(read.argv == ["task", "detail", "LOO-1", "--json"])
    }

    @Test func waveRemovalPreviewDecodesEveryField() throws {
        let removal = try RegistryQuery.decode(
            WaveRemoval.self, from: String(decoding: loadFixtureData("wave_removal.json"), as: UTF8.self))
        #expect(removal.name == "desktop")
        #expect(removal.destination == nil)
        #expect(removal.completedTasks == 1)
        #expect(removal.moved.filter(\.started).count == 1)
        #expect(removal.files == nil)
        #expect(removal.summary.first?.hasPrefix("2 open Tasks move to the repository") == true)
    }

    @Test func waveAddedReceiptDecodesItsLeftover() throws {
        let added = try RegistryQuery.decode(
            WaveAdded.self, from: String(decoding: loadFixtureData("wave_added.json"), as: UTF8.self))
        #expect(added.created)
        #expect(added.name == "research")
        #expect(added.files == .uncommitted(reason: "HEAD is detached"))
        #expect(added.summary.count == 1)
    }

    @Test func waveRenamedReceiptDecodesItsLeftovers() throws {
        let renamed = try RegistryQuery.decode(
            WaveRenamed.self, from: String(decoding: loadFixtureData("wave_renamed.json"), as: UTF8.self))
        #expect(renamed.to == "prod")
        #expect(renamed.files == .uncommitted(reason: "the main checkout has unrelated staged changes"))
        #expect(renamed.summary.count == 1)
    }


    @Test func repositoryIdentityPreservesExplicitLocalLocators() throws {
        let data = try loadFixtureData("repository_identity.json")
        let identity = try JSONDecoder().decode(RepositoryIdentity.self, from: data)
        #expect(identity.locators.count == 2)
        #expect(identity.id == identity.locators[1])
        #expect(try JSONDecoder().decode(RepositoryIdentity.self, from: JSONEncoder().encode(identity)) == identity)
        var wire = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        wire.removeValue(forKey: "locators")
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(RepositoryIdentity.self, from: JSONSerialization.data(withJSONObject: wire))
        }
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

    @Test func desktopOpeningDoesNotConfuseLaunchWithUsability() throws {
        let data = try loadFixtureData("desktop_openings.json")
        let readings = try JSONDecoder().decode([DesktopOpening].self, from: data)
        #expect(readings.map(\.status) == [.opening, .usable, .failed])
        #expect(readings[0].reason == nil)
        #expect(readings[2].reason != nil)
        #expect(try JSONDecoder().decode([DesktopOpening].self, from: JSONEncoder().encode(readings)) == readings)
    }

    @Test func desktopTextDistinguishesEmptyAndUnavailable() throws {
        let data = try loadFixtureData("desktop_text_readings.json")
        let readings = try JSONDecoder().decode([DesktopTextReading].self, from: data)
        #expect(readings[0].result == .available(text: "", truncated: false))
        #expect(readings[1].result == .available(text: "héλ🙂", truncated: true))
        #expect(readings[2].result == .unavailable(reason: .missingSurface))
        let original = try #require(JSONSerialization.jsonObject(with: data) as? NSArray)
        let encoded = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(readings)) as? NSArray)
        #expect(original == encoded)
        for reading in readings {
            let wire = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(reading)) as? [String: Any])
            for owner in ["request", "result"] {
                let payload = try #require(wire[owner] as? [String: Any])
                for field in payload.keys {
                    var missing = wire, value = payload
                    value.removeValue(forKey: field)
                    missing[owner] = value
                    #expect(throws: DecodingError.self) {
                        try JSONDecoder().decode(DesktopTextReading.self, from: JSONSerialization.data(withJSONObject: missing))
                    }
                }
            }
        }
    }

    @Test func desktopActionRequestsAndReceiptRoundTrip() throws {
        let data = try loadFixtureData("desktop_action.json")
        let wire = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let requestsData = try JSONSerialization.data(withJSONObject: try #require(wire["requests"]))
        let requests = try JSONDecoder().decode([DesktopActionRequest].self, from: requestsData)
        #expect(requests[0].action == "goto")
        #expect(requests[0].pane == nil)
        #expect(requests[2].pane?.tab == "shell-tab")
        let encoded = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(requests)) as? NSArray)
        #expect(encoded == (wire["requests"] as? NSArray))
        let request = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(requests[2])) as? [String: Any])
        for field in ["repository", "window", "action", "args"] {
            var missing = request
            missing.removeValue(forKey: field)
            #expect(throws: DecodingError.self) {
                try JSONDecoder().decode(DesktopActionRequest.self, from: JSONSerialization.data(withJSONObject: missing))
            }
        }
        let receiptData = try JSONSerialization.data(withJSONObject: try #require(wire["receipt"]))
        let receipt = try JSONDecoder().decode(DesktopActionReceipt.self, from: receiptData)
        #expect(receipt.workspace?.layout.children.last?.children.last?.tabs.last?.url == "http://localhost:5173")
        #expect(receipt.appliesTo == .window)
        #expect(try JSONDecoder().decode(DesktopActionReceipt.self, from: JSONEncoder().encode(receipt)) == receipt)
        var missingScope = try #require(wire["receipt"] as? [String: Any])
        missingScope.removeValue(forKey: "applies_to")
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(DesktopActionReceipt.self, from: JSONSerialization.data(withJSONObject: missingScope))
        }
    }

    @Test func desktopInspectionRetainsUnavailableWorkAndExactPanes() throws {
        let data = try loadFixtureData("desktop_inspection.json")
        let report = try JSONDecoder().decode(DesktopInspection.self, from: data)
        #expect(report.openings.first?.status == .failed)
        #expect(report.openings.first?.reason == "Repository path is unavailable")
        var missingOpenings = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        missingOpenings.removeValue(forKey: "openings")
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(DesktopInspection.self, from: JSONSerialization.data(withJSONObject: missingOpenings))
        }
        let window = try #require(report.windows.first)
        #expect(window.destination == .entered(from: .dashboard("attention"), work: try #require(window.workspaces.first).work))
        #expect(window.history == DesktopHistory(back: 1, forward: 0))
        #expect(report.windows[1].destination == .workingTasks)
        #expect(window.reading == "unavailable")
        #expect(window.openWork == [try #require(window.workspaces.first).work])
        #expect(window.task?.actions == nil)
        #expect(window.task?.roadmapGeneratedAt == "2026-10-08T19:00:00Z")
        #expect(window.task?.conditionObservedAt == "2026-10-08T18:59:58Z")
        #expect(window.session?.id == "session-one")
        #expect(window.session?.action?.label == "Take over")
        #expect(window.session?.observedAt == nil)
        #expect(report.windows[1].task?.actions?.recommended == .run)
        #expect(report.windows[1].task?.runControl?.pausing == false)
        #expect(report.windows[1].task?.runControl?.unavailable == "Task checkout is on another Machine")
        #expect(window.workspaces.first?.hiddenPanes == ["files-pane"])
        #expect(window.viewParts.isEmpty)
        #expect(report.windows[1].viewParts.map(\.name) == ["backlog", "session", "tiles"])
        #expect(report.windows[1].viewParts[0].text?.contains("All 0 · Mine 0") == true)
        #expect(report.windows[1].viewParts[2].ratio == 0.382)
        #expect(report.windows[1].viewParts.map(\.zoomed) == [false, false, true])
        #expect(report.windows[1].viewParts[2].page == 2 && report.windows[1].viewParts[2].pages == 3)
        #expect(report.windows[1].viewParts.map(\.hidden) == [false, true, false])
        #expect(window.workspaces.first?.layout.children.first?.subject == "session-one")
        #expect(window.workspaces.first?.layout.children.first?.surface == "native-surface-incarnation")
        #expect(window.workspaces.first?.layout.children.first?.attachment == .usable)
        #expect(window.workspaces.first?.layout.children.last?.surface == nil)
        #expect(window.list.first?.identifier == "LOO-519")
        #expect(window.actions.map(\.name) == ["back", "forward"])
        #expect(try JSONDecoder().decode(DesktopInspection.self, from: JSONEncoder().encode(report)) == report)
        var wire = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        var windows = try #require(wire["windows"] as? [[String: Any]])
        var session = try #require(windows[0]["session"] as? [String: Any])
        session.removeValue(forKey: "action")
        windows[0]["session"] = session
        wire["windows"] = windows
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(DesktopInspection.self, from: JSONSerialization.data(withJSONObject: wire))
        }
        let originalWire = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let originalWindows = try #require(originalWire["windows"] as? [[String: Any]])
        windows[0]["session"] = originalWindows[0]["session"]
        windows[0].removeValue(forKey: "reading")
        wire["windows"] = windows
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(DesktopInspection.self, from: JSONSerialization.data(withJSONObject: wire))
        }
    }

    @Test("Direction preserves named and historical authors")
    func workAuthors() throws {
        let authors = try JSONDecoder().decode([WorkAuthor].self, from: loadFixtureData("work_authors.json"))
        #expect(authors == [.user, .named(id: "Fixture author"), .captured(id: 3), .imported(id: "historical")])
        #expect(try JSONDecoder().decode([WorkAuthor].self, from: JSONEncoder().encode(authors)) == authors)
    }

    @Test("Composed delivery ends the standing Run and retains carrier history")
    func composedTaskLifecycle() throws {
        let snapshots = try TaskLifecycleCapture.load(loadFixtureData("task_lifecycle.json"))
        let merged = try #require(snapshots["merged"])
        let completed = try #require(snapshots["completed"])
        let arrived = try #require(snapshots["arrived"])
        #expect(merged.row.runtime?.status != .done)
        #expect(completed.row.runtime?.status == .done)
        #expect(arrived.row.runtime?.status == .done)
        let before = try merged.taskPart()
        let during = try completed.taskPart()
        let after = try arrived.taskPart()
        guard case .run(_, _, _, true) = before.work.graph?.position else {
            Issue.record("Expected a running Graph before completion")
            return
        }
        #expect(during.work.graph == nil)
        #expect(after.work.graph == nil)
        let carrier = try #require(before.graphProcesses.first)
        #expect(during.graphProcesses.map(\.entry.id) == [carrier.entry.id])
        #expect(after.graphProcesses.map(\.entry.id) == [carrier.entry.id])
        #expect(during.graphProcesses.first?.entry.state == .current)
        let finished = try #require(after.graphProcesses.first)
        #expect(finished.entry.state == .completed)
        #expect(finished.steps.allSatisfy { $0.outcome == "succeeded" })
        for capture in [merged, completed, arrived] {
            #expect(capture.row.pr?.id == merged.row.pr?.id)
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
        #expect(!due.task.isSuccessful)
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

    @Test("Task overview reads its graph without diagnostic history")
    func taskOverviewFixture() throws {
        let overview = try JSONDecoder().decode(TaskOverview.self, from: loadFixtureData("task_overview.json"))
        #expect(overview.graph?.control == WorkflowControl(action: .wait, label: "Waiting: land"))
        #expect(overview.sessions.count == 2)
        #expect(overview.graphProcesses.count == 1)
        let pausing = try JSONDecoder().decode(
            WorkflowControl.self,
            from: Data(#"{"action":"pausing","label":"Pausing: deliver · land"}"#.utf8))
        #expect(pausing == WorkflowControl(action: .pausing, label: "Pausing: deliver · land"))
    }

    @Test("Task work retains conversations and Graphs")
    func taskWorkFixture() throws {
        let data = try loadFixtureData("task_work.json")
        let work = try JSONDecoder().decode(TaskWork.self, from: data)
        #expect(work.sessions.count == 2)
        #expect(work.sessions[0].graphLfProcessId == nil)
        #expect(work.sessions[1].graphLfProcessId == work.graphProcesses[0].id)
        #expect(work.graphProcesses[0].name == "pursue")
        #expect(work.graphProcesses[0].state == .current)
        let graph = try #require(work.graph)
        #expect(graph.name == "feature")
        #expect(graph.breakpoints == ["review-design", "demo"])
        #expect(graph.position == .run(step: "review-design", at: "implement", lfProcessId: work.graphProcesses[0].id, running: true))
        #expect(graph.waitingStep == nil)
        #expect(graph.steps.map(\.name) == ["plan", "review-design", "build", "demo"])
        #expect(graph.steps.map(\.kind) == [.stage, .stageWithBreakpoint, .stage, .breakpoint])
        #expect(graph.currentStep == 2)
        #expect(graph.control == WorkflowControl(action: .pause, label: "build · implement"))
        #expect(graph.sentence == "build is running implement. You are next needed at demo.")
        #expect(try JSONDecoder().decode(TaskWork.self, from: JSONEncoder().encode(work)) == work)
        // `current_step` is required even when null.
        var absent = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        var absentGraph = try #require(absent["graph"] as? [String: Any])
        absentGraph.removeValue(forKey: "current_step")
        absent["graph"] = absentGraph
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(TaskWork.self, from: JSONSerialization.data(withJSONObject: absent))
        }
        // Every position field is required.
        var wire = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        var wireGraph = try #require(wire["graph"] as? [String: Any])
        wireGraph["position"] = ["kind": "run", "step": "review-design", "lf_process_id": "p"]
        wire["graph"] = wireGraph
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(TaskWork.self, from: JSONSerialization.data(withJSONObject: wire))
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

    @Test("Context report keeps unknown sources distinct from zero")
    func contextReportFixture() throws {
        let report = try JSONDecoder().decode(ContextReport.self, from: loadFixtureData("context_report.json"))
        let steers = report.steps[0].sources[4]
        #expect(steers.source == "steers")
        #expect(steers.count == 384)
        #expect(!steers.overBudget)
        #expect(steers.authors == ["user"])
        #expect(report.steps[1].sources.allSatisfy { $0.tokens == nil })
        #expect(report.steps[1].gaps == ["this input has no retained capture"])
        #expect(report.totals.count == 9)
    }

    @Test("Task comments keep the complete thread and require every field")
    func taskCommentsFixture() throws {
        let data = try loadFixtureData("task_comments.json")
        let thread = try JSONDecoder().decode(TaskComments.self, from: data)
        #expect(thread.identifier == "LOO-291")
        #expect(thread.comments.map(\.id) == ["c-bot", "c-1", "c-2", "c-3"])
        #expect(thread.comments.map(\.author) == [
            .integration, .person(name: "Maya"), .person(name: nil),
            .session(id: "session_05214bdabd2e4f66b4a8951aac87e9e7", requester: "Maya"),
        ])
        #expect(thread.comments[0].createdAt == nil)
        #expect(thread.comments[1].body == "- first\n  - nested\n\n[spec](https://example.com)")
        var root = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        var comments = try #require(root["comments"] as? [[String: Any]])
        comments[0].removeValue(forKey: "created_at")
        root["comments"] = comments
        let incomplete = try JSONSerialization.data(withJSONObject: root)
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(TaskComments.self, from: incomplete)
        }
    }

    @Test("Task execution names who started its Graph, who set auto and its stack parent, requiring every mark")
    func taskExecutionAttributionFixture() throws {
        let data = try loadFixtureData("task_checkout.json")
        let execution = try JSONDecoder().decode(TaskExecution.self, from: data)
        #expect(execution.startedBy?.label == "Session \"LOO-291 task\" for Maya")
        #expect(execution.auto == Auto(state: .off, at: 1793266380, by: .person(name: "Maya")))
        #expect(execution.stackParent?.identifier == "LOO-290")
        #expect(execution.stackParent?.branch == "maya/loo-290-parent")
        #expect(execution.stackParent != nil && execution.stackParent?.prNumber == nil)
        #expect(Starter.person(name: nil).label == "attribution unresolved")
        let configured = try JSONDecoder().decode(Starter.self, from: Data(#"{"kind":"config","layer":"wave"}"#.utf8))
        #expect(configured.label == "wave config")
        var root = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        root.removeValue(forKey: "auto")
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(TaskExecution.self, from: JSONSerialization.data(withJSONObject: root))
        }
        var unstacked = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        var parent = try #require(unstacked["stack_parent"] as? [String: Any])
        parent.removeValue(forKey: "pr_number")
        unstacked["stack_parent"] = parent
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(TaskExecution.self, from: JSONSerialization.data(withJSONObject: unstacked))
        }
        unstacked.removeValue(forKey: "stack_parent")
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(TaskExecution.self, from: JSONSerialization.data(withJSONObject: unstacked))
        }
        let lifecycle = try #require(JSONSerialization.jsonObject(with: loadFixtureData("task_lifecycle.json")) as? [String: [String: Any]])
        for (phase, capture) in lifecycle {
            let status = try #require(capture["status"] as? [String: Any], "\(phase)")
            let recorded = try JSONDecoder().decode(
                TaskExecution.self, from: JSONSerialization.data(withJSONObject: try #require(status["execution"])))
            #expect(recorded.startedBy == nil && recorded.auto == nil && recorded.stackParent == nil, "\(phase)")
        }
    }

    @Test("Work Activity fixture carries Session records tagged with Work")
    func workActivityFixtureCarriesSessionRecords() throws {
        let data = try loadFixtureData("work_activity_snapshot.json")
        let snapshot = try JSONDecoder().decode(WorkActivitySnapshot.self, from: data)

        #expect(snapshot.truncated == false)
        #expect(snapshot.items.map(\.subject) == ["W2-144", "W2-144", "product"])
        if case .inputCompletionRecorded(_, let captured, let status) = snapshot.items[0].fact {
            #expect(captured == 12)
            #expect(status == "ok")
        } else {
            Issue.record("expected a recorded Session outcome")
        }
        if case .providerHistoryRecorded(_, _, _, let process, let status) = snapshot.items[1].fact {
            #expect(process == "00000001-0000-4000-8000-000000000000")
            #expect(status == "completed")
        } else {
            Issue.record("expected a provider turn")
        }
        let area = snapshot.items[2].work
        #expect(area == WorkId("00000000-0000-4000-8000-000000000001"))
        #expect(try JSONDecoder().decode(WorkId.self, from: JSONEncoder().encode(area)) == area)
        #expect(snapshot.items[2].fact == .inputCaptured(sessionId: "run_00000000000000000000000000000002", captured: 4))
    }

    @Test("unplaced Wave fixture retains planning without a Machine")
    func unplacedWaveFixture() throws {
        let wave = try JSONDecoder().decode(WaveSnapshot.self, from: loadFixtureData("unplaced_wave.json"))
        #expect(wave.machine == nil)
        #expect(wave.toWave().id == wave.id)
        #expect(wave.toWave().name == "shared")
        #expect(wave.activeTasks == 1)
    }

    @Test("wave detail fixture preserves Project and Task identity")
    func waveDetailFixturePreservesHierarchy() throws {
        let data = try loadFixtureData("wave_detail.json")
        let detail = try JSONDecoder().decode(WaveDetailSnapshot.self, from: data)

        #expect(detail.wave.machine?.id == "home_00000000000000000000000000000001")
        #expect(detail.wave.machine?.route == "ssh://jack@mini-heart")
        #expect(detail.wave.machine?.label == "mini")

        // The Machine runtime evidence carries the state and the one contextual action.


        #expect(detail.project.present?.sync.actions[1].kind == "order")
        #expect(detail.tasks.items.map(\.task.identifier) == ["INF-123", "INF-124"])
        #expect(detail.tasks.items[0].task.status == "unstarted")
        #expect(detail.tasks.items[0].runtime?.provider == nil)
        #expect(detail.tasks.items[0].task.sync.actions[0].kind == "create")
        #expect(detail.tasks.items[0].task.id == detail.tasks.items[0].runtime?.workId)
        #expect(detail.tasks.items[0].task.trackerId == "issue-1")
        // Both the area and the parent Task are direct Work parents.
        #expect(detail.tasks.items.map(\.task.parentId) == [detail.wave.id, detail.tasks.items[0].task.id])
        #expect(detail.tasks.items[0].task.endedAt == nil)
        #expect(detail.tasks.items[0].pr?.publication?.github?.number == 912)
        #expect(detail.tasks.items[0].pr?.id == "pr_33333333333333333333333333333333")
        #expect(detail.tasks.items[0].pr?.publication?.merge?.mode == .user)
        #expect(detail.tasks.items.map(\.section) == [.backlog, .backlog])
        #expect(detail.tasks.items[0].reference.workspace?.slug == "infrastructure-task")
        #expect(detail.tasks.items[0].reference.workspace?.worktree == "/src/loopflow.infrastructure.task")
        #expect(detail.tasks.items[0].reference.issueUrl?.host == "linear.app")
        // Ready is durable Work status. Historical failure evidence stays
        // visible without replacing that present-tense state.
        #expect(detail.tasks.items[0].runtime?.status == .unstarted)
        #expect(detail.tasks.items[0].runtime?.reason == "ready")
        #expect(detail.tasks.items[1].runtime == nil)
        #expect(detail.tasks.items[1].reference.issueUrl == nil)
        #expect(detail.tasks.items[1].reference.workspace == nil)
        #expect(detail.history.items[0].id == "run_00000000000000000000000000000001:12")
        #expect(detail.history.items[0].skill == "task/pursue")
        #expect(detail.history.items[0].taskPrId == "pr_33333333333333333333333333333333")
        #expect(detail.history.items[0].firstProviderAttemptAt == 1784052010)
        #expect(detail.history.items[0].usage.inputTokens == 12000)
        #expect(detail.history.items[0].recordedOutcome == "completed")
        #expect(detail.tasks.items[0].condition.state == .waiting)
        #expect(detail.tasks.items[0].condition.reason == "merge pull request head 333333333333 on GitHub")
        #expect(detail.tasks.items[0].actions.recommended == .openPr)
    }

    @Test("roadmap fixture preserves sections and durable Task references")
    func roadmapFixturePreservesTaskReferences() throws {
        let data = try loadFixtureData("roadmap_snapshot.json")
        let roadmap = try JSONDecoder().decode(RoadmapSnapshot.self, from: data)

        #expect(roadmap.generatedAt == "2026-07-15T00:00:00Z")
        #expect(roadmap.waves.count == 2)
        let product = try #require(roadmap.waves.first)
        #expect(product.wave.name == "product")

        let tasks = product.tasks.items
        #expect(tasks.map(\.section) == [.backlog, .backlog, .backlog, .done])
        #expect(tasks.map(\.condition.state) == [.clear, .waiting, .clear, .clear])
        #expect(tasks[0].reference.workspace?.slug == "make-lf-work-the-machine")
        #expect(tasks[0].reference.workspace?.machineLabel == "build-server")
        let pullRequest = try #require(tasks[1].reference.pullRequest)
        #expect(pullRequest.number == 899)
        #expect(pullRequest.phase == .open)
        #expect(pullRequest.url.host == "github.com")
        #expect(tasks[2].reference.workspace == nil)
        #expect(tasks[2].reference.issueUrl == nil)
        #expect(tasks[3].reference.workspace?.branch == "jack-heart/now-available-research")
        // Start evidence is required: a prepared checkout is not started work.
        #expect(tasks.map { $0.runtime.map { $0.owner != nil } } == [false, true, nil, true])
        // An owner is a person by id; the Git email only labels one without a name.
        #expect(tasks.compactMap { $0.runtime?.owner }.map(\.personId) == ["linear:5c1d9e2a-viewer", nil])
        // The wire carries each Task once; Waves share them by the Task's Wave.
        #expect(roadmap.tasks.items.count == 4)
        #expect(roadmap.waves[1].tasks.items.isEmpty)

    }

    @Test func workListAreaSectionRoundTrips() throws {
        let fixture = try loadFixtureData("work_list_area_section.json")
        let section = try JSONDecoder().decode(TaskSection.self, from: fixture)
        #expect(section == .area)
        let encoded = try JSONEncoder().encode(section)
        #expect(String(decoding: encoded, as: UTF8.self) == String(decoding: fixture, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines))
    }

    @Test("closed Task page carries Wave status rows and their continuation")
    func closedTaskPageCarriesRowsAndContinuation() throws {
        let page = try JSONDecoder().decode(ClosedTaskPage.self, from: loadFixtureData("closed_task_page.json"))
        let task = try #require(page.tasks.first)
        #expect(task.task.isSuccessful)
        #expect(task.task.endedAt == 1_784_053_800)
        #expect(page.next == task.id)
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
        #expect(record.namedWorkId == work)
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
        #expect(!session.taskPrimary)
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

    @Test("A repository plan names its tracker or the Machine that holds it")
    func repositoryPlan() throws {
        let entries = try #require(JSONSerialization.jsonObject(with: loadFixtureData("subscribe_frames.json"))
            as? [[String: Any]])
        let frame = try #require(entries.first { $0["part"] as? String == "plan_home" }?["frame"] as? [String: Any])
        let body = try #require(frame["body"] as? [String: Any])
        let plan = try JSONDecoder().decode(RepositoryPlan.self, from: JSONSerialization.data(withJSONObject: body))
        #expect(plan.tracker == nil)
        #expect(plan.hub?.machine == "mini")
        #expect(plan.hub?.machineID == "home_11111111111111111111111111111111")
        #expect(plan.hub?.records == ["3e1c9a07"])
        #expect(plan.line.hasPrefix("Hub mini, failing since "))
        #expect(plan.line.hasSuffix(", 1 unsent, 3 not taken."))
        #expect(plan.hub?.notTaken?.reason == "Task task_11111111111111111111111111111111 could not be written: invalid data: Work belongs to another repository")
        let linear = #"{"tracker":"linear","hub":null,"actions":[]}"#
        #expect(try JSONDecoder().decode(RepositoryPlan.self, from: Data(linear.utf8)).line == "Tracker: linear.")
        let here = #"{"tracker":null,"hub":{"machine":"this Machine","machine_id":"home_22222222222222222222222222222222","line":"Hub this Machine.","unsent":0,"records":[],"error":null,"failing_since":null,"not_taken":null},"actions":[]}"#
        #expect(try JSONDecoder().decode(RepositoryPlan.self, from: Data(here.utf8)).line == "Hub this Machine.")
        for key in ["tracker", "hub"] {
            var object = body
            object.removeValue(forKey: key)
            #expect(throws: (any Error).self) {
                try JSONDecoder().decode(RepositoryPlan.self, from: JSONSerialization.data(withJSONObject: object))
            }
        }
    }

    @Test("Watch frames decode through their part and keep the wire text a saved workspace needs")
    func subscribeFramesDecode() throws {
        let entries = try #require(JSONSerialization.jsonObject(with: loadFixtureData("subscribe_frames.json"))
            as? [[String: Any]])
        let scope = WorkScope(repo: "/src/loopflow", headless: false, task: "LOO-1",
                              activity: WorkActivityScope(wave: nil, project: nil, task: "LOO-1"), taskListWave: nil)
        let lines = try entries.map { try JSONSerialization.data(withJSONObject: try #require($0["frame"])) }
        let parts = try entries.map { try #require(WorkPart(rawValue: $0["part"] as? String ?? "")) }
        let frames = try zip(parts, lines).enumerated().map { index, entry in
            try WorkFrame.decode(part: entry.0, scope: scope, sequence: index + 1, line: entry.1)
        }
        #expect(frames.map(\.content.part) == ["planning", "selections", "sessions", "task", "work_activity",
                                                "task", "plan_home"])
        #expect(frames[0].answers == nil)
        #expect(frames[2].answers == 7)
        guard case .planning(let planning?) = frames[0].content,
              case .selections(let plans?) = frames[1].content,
              case .sessions(let sessions?) = frames[2].content,
              case .workActivity(let activity?) = frames[4].content,
              case .planHome(let reading?) = frames[6].content else {
            Issue.record("fixture parts changed shape")
            return
        }
        #expect(planning.waves.isEmpty)
        #expect(plans.first?.dashboardID == "picked")
        #expect(sessions.repo == "/src/loopflow")
        #expect(!sessions.includesHeadless)
        #expect(activity.scope.task == "LOO-1")
        #expect(reading.repo == "/src/loopflow")
        #expect(reading.plan.hub?.machine == "mini")
        guard case .task(nil) = frames[3].content else {
            Issue.record("a failed reading has no body")
            return
        }
        #expect(frames[3].unavailable == "Task LOO-1 is not registered")
        guard case .task(let read?) = frames[5].content else {
            Issue.record("a read Task part carries its work and Graph processes")
            return
        }
        #expect(read.task == "LOO-1")
        #expect(read.graphProcesses.count == read.work.graphProcesses.count)
        #expect(read.execution == nil)

        // Saved text restores through the decoders one-shot reads use.
        let roadmap = try #require(frames[0].wire?.roadmap)
        #expect(try RegistryQuery.decode(RoadmapSnapshot.self, from: roadmap).waves.isEmpty)
        let page = try #require(frames[2].wire?.sessionPage)
        #expect(try RegistryQuery.decode(SessionPage.self, from: page).next == nil)

        for field in ["answers", "unavailable", "body"] {
            var missing = try #require(entries[0]["frame"] as? [String: Any])
            missing.removeValue(forKey: field)
            #expect(throws: (any Error).self) {
                try WorkFrame.decode(part: .planning, scope: scope, sequence: 1,
                                     line: JSONSerialization.data(withJSONObject: missing))
            }
        }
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
        #expect(decoded.rankScope == (WorkId(parent), "linear"))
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

@Test("Session input history retains distinct native results and unknown Process")
func sessionInputHistoryFixture() throws {
    let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
        .deletingLastPathComponent().deletingLastPathComponent()
        .appendingPathComponent("tests/fixtures/dto/session_history_summary.json")
    let value = try JSONDecoder().decode(SessionHistory.self, from: Data(contentsOf: url))
    #expect(value.origin?.name == "mini")
    #expect(value.id.hasPrefix("home_11111111111111111111111111111111:"))
    #expect(value.providers.count == 2)
    #expect(value.providers[0].outcome == "failed")
    #expect(value.providers[0].lfProcessId == nil)
    #expect(value.providers[0].usage.inputTokens == nil)
    #expect(value.providers[1].outcome == "completed")
    #expect(value.providers[1].usage.inputTokens == 0)
    #expect(value.status == "failed → completed")
    var local = try loadFixture("session_history_summary.json")
    local["origin"] = NSNull()
    let localHistory = try JSONDecoder().decode(SessionHistory.self, from: JSONSerialization.data(withJSONObject: local))
    #expect(localHistory.origin == nil)
    #expect(localHistory.id != value.id)
    local.removeValue(forKey: "origin")
    #expect(throws: DecodingError.self) {
        try JSONDecoder().decode(SessionHistory.self, from: JSONSerialization.data(withJSONObject: local))
    }
}

// Written by the Rust composed lifecycle test from one disposable Home.
struct TaskLifecycleCapture {
    let row: RoadmapTask
    /// `lf task status FIX-1 --json` as its subscription would carry it.
    let status: [String: Any]

    static func load(_ data: Data) throws -> [String: TaskLifecycleCapture] {
        let phases = try #require(JSONSerialization.jsonObject(with: data) as? [String: [String: Any]])
        return try phases.mapValues { capture in
            TaskLifecycleCapture(
                row: try JSONDecoder().decode(RoadmapTask.self,
                                              from: JSONSerialization.data(withJSONObject: try #require(capture["row"]))),
                status: try #require(capture["status"] as? [String: Any]))
        }
    }

    func taskPart() throws -> WorkFrame.TaskPart {
        let line: [String: Any] = ["answers": NSNull(), "unavailable": NSNull(), "body": status, "read_at": NSNull()]
        let frame = try WorkFrame.decode(
            part: .task, scope: WorkScope(repo: nil, headless: false, task: "FIX-1", activity: nil, taskListWave: nil),
            sequence: 1, line: JSONSerialization.data(withJSONObject: line))
        guard case .task(let part?) = frame.content else {
            throw CocoaError(.coderReadCorrupt)
        }
        return part
    }
}
