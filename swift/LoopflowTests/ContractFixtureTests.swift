import Foundation
import Testing

@testable import Loopflow

@Suite("Frozen wire contracts")
struct ContractFixtureTests {
    @Test func workPreservesItsTreeAndExplicitTombstones() throws {
        let work = try check(WorkFixture.self, "work", openObjects: ["/list/revisions"])
        let root = try #require(work.list.works.first)
        #expect(root.title == "My Work")
        #expect(root.parentId == nil)
        #expect(work.list.works[1].remoteUrl == "https://example.com/studio.git")
        #expect(work.list.revisions.domains["planning"] == 27)
        #expect(work.detail.memory.first?.workId == work.list.works[1].id)
        let tombstone = try #require(work.detail.settings.last)
        #expect(tombstone.workId == work.detail.work.id)
        #expect(tombstone.value == nil)
        #expect(work.detail.comments[1].author == .person(name: nil))
        guard case .asOf(let at, let spend) = work.detail.spend.machines[1] else {
            Issue.record("Expected cached spend")
            return
        }
        #expect(at == 1796506980)
        #expect(spend.completeness == .partial)
        #expect(spend.costUsd == nil)
    }

    @Test func workspaceDistinguishesAReservationFromAnOpenPR() throws {
        let response = try check(WorkspaceListResponse.self, "workspace")
        let owned = try #require(response.workspaces.first)
        #expect(owned.pullRequest?.phase == .open)
        #expect(owned.pullRequest?.number == 42)
        #expect(owned.landing?.state == .blocked)
        #expect(owned.landing?.generation == owned.ciIncident?.landingGeneration)
        #expect(owned.stackParentBranch == "delivery")
        let unowned = try #require(response.workspaces.last)
        let reservation = try #require(unowned.pullRequest)
        #expect(unowned.workId == nil)
        #expect(reservation.phase == .publishing)
        #expect(reservation.number == nil && reservation.url == nil)
    }

    @Test func contractIdsFoldOnlyStructuredUUIDs() throws {
        let decoder = JSONDecoder()
        let structured = try decoder.decode(RunId.self, from: Data(#""RUN_ABCDEF00000000000000000000000001""#.utf8))
        #expect(structured.rawValue == "run_abcdef00000000000000000000000001")
        let opaque = try decoder.decode(RunId.self, from: Data(#""RUN_Legacy""#.utf8))
        #expect(opaque.rawValue == "RUN_Legacy")
    }

    @Test func runKeepsTheWaitingGenerationAndWinningAnswer() throws {
        let fixture = try check(RunFixture.self, "run", openObjects: ["/runs/1/flow/compiled"])
        let run = try #require(fixture.runs.first)
        let stop = try #require(run.steps.last?.stop)
        #expect(run.flow == .named(name: "deliver"))
        #expect(run.isPrimary)
        #expect(run.position.state == .waiting)
        #expect(run.steps.map(\.executionOrdinal) == [1, 2])
        #expect(run.position.currentStepId == stop.runStepId)
        #expect(fixture.answerRequest.generation == stop.generation)
        #expect(stop.answeredAt == nil)
        #expect(fixture.runs[1].flow == .ephemeral(compiled: .object(["steps": .array([.string("verify")])])))
        guard case .accepted(let winner) = fixture.answerResponses[0],
              case .alreadyAnswered(let existing) = fixture.answerResponses[1] else {
            Issue.record("Expected the accepted answer followed by the CAS loser receipt")
            return
        }
        #expect(existing == winner)
        #expect(winner.answeredValue == fixture.answerRequest.value)
    }

    @Test func sessionKeepsRoutingSeparateFromActualAgentAndSpend() throws {
        let fixture = try check(SessionFixture.self, "session")
        let bound = try #require(fixture.sessions.first)
        #expect(bound.presence.state == .detached)
        #expect(bound.presence.availability == .available)
        #expect(bound.routedAgent == "claude:fable")
        #expect(bound.actualAgent == "codex:sol")
        #expect(bound.viewers?.sizeOwner == "desktop-view-8")
        #expect(bound.usage.costUsd == nil && bound.usage.inputTokens == 136)
        let unbound = try #require(fixture.sessions.last)
        #expect(unbound.workId == nil && unbound.usage.inputTokens == nil)
        #expect(fixture.steers[0].deliveries.map(\.session) == [bound.presence.id, unbound.presence.id])
        #expect(fixture.steers[1].target == .session(sessionId: unbound.presence.id))
        #expect(fixture.steers[1].retractedAt == 1796507000)
    }

    @Test func steerRejectsExtraDeliveryFields() throws {
        let fixture = try loadFixture("contract_session.json")
        let steers = try #require(fixture["steers"] as? [[String: Any]])
        var steer = try #require(steers.first)
        var deliveries = try #require(steer["deliveries"] as? [[String: Any]])
        deliveries[0]["extra"] = true
        steer["deliveries"] = deliveries
        let data = try JSONSerialization.data(withJSONObject: steer)
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(SteerRecord.self, from: data) }
    }

    @Test func executionOverlayJoinsWorkAndKeepsUnboundActivity() throws {
        let overlay = try check(ExecutionOverlay.self, "execution_overlay")
        let work = try #require(overlay.works.first)
        #expect(work.primaryRun?.state == .waiting)
        #expect(work.openStops.first?.runStepId == work.primaryRun?.currentStepId)
        #expect(work.workspaces.first?.workId == work.workId)
        #expect(work.sentence == "Waiting for review.")
        #expect(overlay.unboundWorkspaces.first?.workId == nil)
        #expect(overlay.unboundSessions.first?.state == .active)
    }

    @Test func attentionKeysIdentifyTheTargetRatherThanTheObservingMachine() throws {
        let attention = try check(AttentionList.self, "attention_read")
        #expect(Set(attention.items.map(\.key)).count == 4)
        for item in attention.items {
            let expected: String
            switch item.kind {
            case .waitingStop(let stop):
                expected = "stop:\(stop.stopId.rawValue):\(stop.generation)"
            case .availableSession(let session):
                expected = "session:\(session.id)"
            case .blockedLanding(_, let landing):
                expected = "landing:\(landing.id.rawValue):\(landing.generation)"
            case .quotaExhausted(let account, let limit, let resetsAt):
                expected = "quota:\(account):\(limit)"
                #expect(item.workId == nil && resetsAt == 1796510600)
            }
            #expect(item.key == expected)
        }
    }

    @Test func readerDistinguishesConnectedCachedAndUnknown() throws {
        let readings = try check(ReadingFixture.self, "machine_reading")
        guard case .connected(let connected) = readings.overlays[0],
              case .asOf(let at, let cached) = readings.overlays[1],
              case .unknown(let machine, let lastSeen, _) = readings.attention[2] else {
            Issue.record("Expected connected, cached, and unknown readings")
            return
        }
        #expect(connected.machine == cached.machine)
        #expect(connected.observedAt > at && at > cached.observedAt)
        #expect(machine.label == nil && lastSeen == nil)
    }

    @Test func unknownReadingsRejectABodyEvenWhenNull() throws {
        let fixture = try loadFixture("contract_machine_reading.json")
        try rejectUnknownBody(MachineReading<ExecutionOverlay>.self, readings: fixture["overlays"])
        try rejectUnknownBody(MachineReading<AttentionList>.self, readings: fixture["attention"])
    }

    @Test func machinePayloadsCannotSupplyReaderFreshnessOrRevisions() throws {
        var overlay = try loadFixture("contract_execution_overlay.json")
        overlay["revisions"] = ["planning": 27]
        let overlayData = try JSONSerialization.data(withJSONObject: overlay)
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(ExecutionOverlay.self, from: overlayData)
        }

        var attention = try loadFixture("contract_attention_read.json")
        attention["freshness"] = "connected"
        let attentionData = try JSONSerialization.data(withJSONObject: attention)
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(AttentionList.self, from: attentionData)
        }
    }

    @Test func configKeepsThePrecedenceChainAndClearingLayer() throws {
        let config = try check(ConfigExplainResponse.self, "config_explain")
        #expect(config.key == "agents.implement")
        #expect(config.value == .string("codex:sol"))
        #expect(config.layers.first?.source == .invocation)
        #expect(config.layers[1].reading == .cleared)
        #expect(config.layers[4].source == .repoGitConfig(repositoryId: "repo_00000000000000000000000000000002"))
        #expect(config.layers.last?.source == .builtin)
    }

    @Test func syncKeepsRepositoryAndPersonalRootChannelsSeparate() throws {
        let sync = try check(SyncStatusResponse.self, "sync")
        #expect(sync.channels.first?.inFlightSequence == 12)
        let personal = try #require(sync.channels.last)
        #expect(personal.scope == .personalRoot(workId: WorkId("00000000-0000-4000-8000-000000000001")))
        #expect(personal.pendingUnsent == 2)
        #expect(personal.inFlightSequence == nil)
        #expect(personal.degradedReason == "Hub is temporarily unavailable.")
    }

    @Test func releasedSharedDecodersRemainCompatible() throws {
        let decoder = JSONDecoder()
        let machine = try decoder.decode(MachineRef.self, from: Data(#"{"label":"Laptop"}"#.utf8))
        #expect(machine.id == nil)
        let author = try decoder.decode(TaskCommentAuthor.self, from: Data(#"{"kind":"integration","extra":true}"#.utf8))
        #expect(author == .integration)

        var overlay = try loadFixture("contract_execution_overlay.json")
        overlay["machine"] = ["label": "Laptop"]
        #expect(throws: DecodingError.self) {
            try decoder.decode(ExecutionOverlay.self, from: JSONSerialization.data(withJSONObject: overlay))
        }
        let work = try loadFixture("contract_work.json")
        let detail = try #require(work["detail"] as? [String: Any])
        let comments = try #require(detail["comments"] as? [[String: Any]])
        var comment = try #require(comments.first)
        comment["author"] = ["kind": "integration", "extra": true]
        let commentData = try JSONSerialization.data(withJSONObject: comment)
        #expect(throws: DecodingError.self) {
            try decoder.decode(WorkCommentItem.self, from: commentData)
        }
    }

    private func check<T: Codable>(_ type: T.Type, _ name: String, openObjects: Set<String> = []) throws -> T {
        let original = try loadFixtureData("contract_\(name).json")
        let decoder = JSONDecoder()
        let encoder = JSONEncoder()
        let decoded = try decoder.decode(type, from: original)
        let wire = try decoder.decode(JSONValue.self, from: original)
        let encoded = try decoder.decode(JSONValue.self, from: encoder.encode(decoded))
        #expect(encoded == wire, "contract_\(name).json")

        // Change one field at a time so missing nested fields are tested in the
        // context of their containing record and tagged arm.
        func omitKeys(_ value: JSONValue, at path: String, check: (JSONValue, String) throws -> Void) throws {
            guard !openObjects.contains(path) else { return }
            switch value {
            case .object(let fields):
                for (key, child) in fields {
                    let field = "\(path)/\(key)"
                    var missing = fields
                    missing.removeValue(forKey: key)
                    try check(.object(missing), field)
                    try omitKeys(child, at: field) { changed, location in
                        var copy = fields
                        copy[key] = changed
                        try check(.object(copy), location)
                    }
                }
            case .array(let elements):
                for (index, child) in elements.enumerated() {
                    try omitKeys(child, at: "\(path)/\(index)") { changed, location in
                        var copy = elements
                        copy[index] = changed
                        try check(.array(copy), location)
                    }
                }
            default:
                break
            }
        }

        try omitKeys(wire, at: "") { missing, location in
            let data = try encoder.encode(missing)
            #expect(throws: DecodingError.self, "contract_\(name).json accepted missing \(location)") {
                try decoder.decode(type, from: data)
            }
        }
        return decoded
    }

    private func rejectUnknownBody<T: Decodable>(_ type: T.Type, readings: Any?) throws {
        let entries = try #require(readings as? [[String: Any]])
        var unknown = try #require(entries.first { $0["kind"] as? String == "unknown" })
        let connectedBody = try #require(entries.first { $0["kind"] as? String == "connected" }?["value"])
        for body in [NSNull(), connectedBody] {
            unknown["value"] = body
            let data = try JSONSerialization.data(withJSONObject: unknown)
            #expect(throws: DecodingError.self) { try JSONDecoder().decode(type, from: data) }
        }
    }

    private struct WorkFixture: Codable {
        let list: WorkListResponse
        let detail: WorkDetailResponse
    }

    private struct RunFixture: Codable {
        let runs: [RunRecord]
        let answerRequest: RunAnswerRequest
        let answerResponses: [RunAnswerResponse]

        enum CodingKeys: String, CodingKey {
            case runs
            case answerRequest = "answer_request"
            case answerResponses = "answer_responses"
        }
    }

    private struct SessionFixture: Codable {
        let sessions: [SessionSnapshot]
        let steers: [SteerRecord]
    }

    private struct ReadingFixture: Codable {
        let overlays: [MachineReading<ExecutionOverlay>]
        let attention: [MachineReading<AttentionList>]
    }
}
