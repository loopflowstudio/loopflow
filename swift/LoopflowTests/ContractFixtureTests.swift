import Foundation
import Testing

@testable import Loopflow

@Suite("Frozen wire contracts")
struct ContractFixtureTests {
    @Test func workPreservesItsTreeAndExplicitTombstones() throws {
        let work = try check(WorkFixture.self, "work", openObjects: ["/list/routes", "/list/revisions"])
        let root = try #require(work.list.works.first)
        #expect(work.list.works.map(\.kind) == [.personalRoot, .repository, .area, .task])
        #expect(work.list.routes[root.id] == "home_00000000000000000000000000000001")
        #expect(work.list.routes[work.list.works[2].id] == nil)
        #expect(work.list.routes[work.detail.work.id] == "home_00000000000000000000000000000002")
        #expect(root.title == "My Work")
        #expect(root.parentId == nil)
        #expect(work.list.works[1].repository?.remoteUrl == "https://example.com/studio.git")
        #expect(work.list.revisions.domains["planning"] == 27)
        #expect(work.detail.execution == nil)
        #expect(work.detail.lineage == work.list.works)
        #expect(work.detail.lineage.last == work.detail.work)
        #expect(work.detail.work.tracker?.identifier == "LOO-12")
        #expect(work.detail.work.chat?.kind == "thread")
        #expect(work.detail.work.owner?.person == "Maya")
        #expect(work.detail.memory.first?.workId == work.list.works[1].id)
        let tombstone = try #require(work.detail.settings.last)
        #expect(tombstone.workId == work.detail.work.id)
        #expect(tombstone.value == .cleared)
        #expect(work.detail.comments[1].author == .person(name: nil))
        let spend = work.detail.spend.machines[1]
        #expect(spend.syncedAt?.rawValue == 1796506980)
        #expect(spend.completeness == .partial)
        #expect(spend.usage.costUsd == nil)
    }

    @Test func workRejectsUnknownKind() throws {
        let fixture = try loadFixture("contract_work.json")
        let detail = try #require(fixture["detail"] as? [String: Any])
        var work = try #require(detail["work"] as? [String: Any])
        work["kind"] = "project"
        let data = try JSONSerialization.data(withJSONObject: work)
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(Work.self, from: data) }
    }

    @Test func repositoryWorkDoesNotNeedARemote() throws {
        let work = try JSONDecoder().decode(Work.self, from: Data("""
        {
          "id": "repo_00000000000000000000000000000002",
          "kind": "repository",
          "parent_id": "6a270ff8-8482-5c54-9ba6-23d2786d9769",
          "short_name": null,
          "title": "local-only",
          "repository": { "remote_url": null },
          "tracker": null,
          "doc": null,
          "chat": null,
          "ended": null,
          "rank": 0,
          "owner": null
        }
        """.utf8))
        #expect(work.isRepository)
        #expect(work.repository?.remoteUrl == nil)
    }

    @Test func workReviewKeepsLandingsWithoutLocalDetail() throws {
        let review = try check(WorkReview.self, "work_review")
        let page = try check(RetainedReviewPage.self, "work_review_page")
        #expect(page.path == review.landed.first?.pages.first?.path)
        let prs = try check([LandedPr].self, "work_review_pr")
        #expect(prs.map(\.body) == [.available(text: "Summary"), .empty, .unavailable(reason: "Offline")])
        #expect(review.landedNext == review.landed.first?.workId)
        #expect(review.landed.first?.open == false)
        #expect(review.landed.first?.body == nil)
        #expect(review.followUps.last?.pullRequest?.phase == .merged)
        #expect(review.followUps.last?.pullRequest?.mergedAt?.rawValue == 1796507200)
    }

    @Test func publishedPRPreservesUnknownMergeTime() throws {
        let data = Data(#"{"number":42,"url":"https://example.com/pull/42","phase":"merged","merged_at":null}"#.utf8)
        let pr = try JSONDecoder().decode(PublishedPullRequest.self, from: data)
        #expect(pr.mergedAt == nil)
        let encoded = try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(pr))
        let original = try JSONDecoder().decode(JSONValue.self, from: data)
        #expect(encoded == original)
    }

    @Test func workspaceDistinguishesAReservationFromAnOpenPR() throws {
        let response = try check(WorkspaceList.self, "workspace")
        let owned = try #require(response.workspaces.first)
        #expect(owned.repository == WorkId("repo_00000000000000000000000000000002"))
        #expect(owned.pullRequest?.phase == .open)
        #expect(owned.pullRequest?.number == 42)
        #expect(owned.landing?.state == .blocked)
        #expect(owned.landing?.generation == owned.ciIncident?.landingGeneration)
        #expect(owned.stackParentBranch == "delivery")
        #expect(owned.retirement == nil)
        let pending = response.workspaces.compactMap(\.retirement)
        #expect(pending.map(\.cause) == [.uncommittedChanges, nil])
        #expect(pending.map(\.needsPerson) == [true, false])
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

    @Test func runAdmissionPreservesRequestAndPrimaryRunIdentity() throws {
        let admission = try check(AdmissionFixture.self, "run_admit")
        #expect(admission.request.machine == "home_00000000000000000000000000000002")
        #expect(admission.result.creationId == admission.request.creationId)
        #expect(admission.request.workId == admission.result.workId)
        #expect(admission.result.workId == admission.result.workspace.workId)
        #expect(admission.result.runId == admission.result.workspace.primaryRunId)
    }

    @Test func runKeepsTheWaitingGenerationAndWinningAnswer() throws {
        let fixture = try check(RunFixture.self, "run", openObjects: ["/runs/1/flow/compiled"])
        #expect(fixture.page.entries.first?.runId == fixture.runs.first?.status.id)
        let run = try #require(fixture.runs.first)
        guard case .checkpoint(let stop) = run.steps.last?.stop,
              case .externalWait(let wait) = fixture.runs[1].steps.last?.stop else {
            Issue.record("Expected a checkpoint and an external wait")
            return
        }
        #expect(stop.runId == run.status.id && stop.workId == run.workId)
        #expect(wait.runId == fixture.runs[1].status.id && wait.workId == nil)
        #expect(wait.runStepId == fixture.runs[1].steps.last?.id)
        if case .checkpoint(let answered) = run.steps[1].stop {
            #expect(answered.answer?.answeredValue == "land")
        } else {
            Issue.record("Expected an answered checkpoint")
        }
        #expect(run.flow == .named(name: "deliver"))
        #expect(run.isPrimary)
        #expect(run.status.state == .waiting)
        #expect(run.steps.first?.exitCode == 0)
        #expect(fixture.runs[1].steps.first?.exitCode == nil)
        #expect(fixture.runs[1].steps.first?.error == "provider stopped before returning an exit code")
        #expect(run.steps.map(\.executionOrdinal) == [1, 2, 3])
        #expect(run.status.currentStepId == stop.runStepId)
        #expect(fixture.answerRequest.generation == stop.generation)
        #expect(fixture.answerRequest.reason == "f1: File Task")
        #expect(stop.answer == nil)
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
        #expect(bound.status.state == .detached)
        #expect(bound.status.availability == .available)
        #expect(bound.status.workspaceId?.rawValue == "ws_00000000000000000000000000000001")
        #expect(bound.routedAgent == "claude:fable")
        #expect(bound.actualAgent == "codex:sol")
        #expect(bound.viewers?.sizeOwner == "desktop-view-8")
        #expect(bound.usage.costUsd == nil && bound.usage.inputTokens == 136)
        #expect(bound.runId?.rawValue == "run_00000000000000000000000000000001")
        #expect(bound.runStepId?.rawValue == "step_00000000000000000000000000000002")
        #expect(bound.endedAt?.rawValue == 1796507000)
        #expect(bound.usage.cachedInputTokens == 48)
        let unbound = try #require(fixture.sessions.last)
        #expect(unbound.status.workspaceId == nil)
        #expect(unbound.runId == nil && unbound.runStepId == nil && unbound.endedAt == nil)
        #expect(unbound.workId == nil && unbound.usage.inputTokens == nil)
        #expect(fixture.steers[0].deliveries.map(\.session) == [bound.status.id, unbound.status.id])
        #expect(fixture.steers[1].target == .session(sessionId: unbound.status.id))
        #expect(fixture.steers[1].retractedAt?.rawValue == 1796507000)
        #expect(fixture.steers[1].sentence == "Retracted \(fixture.steers[1].id).")
        #expect(fixture.steers[2].target == nil)
    }

    @Test func steerRejectsExtraDeliveryFields() throws {
        let fixture = try loadFixture("contract_session.json")
        let steers = try #require(fixture["steers"] as? [[String: Any]])
        var steer = try #require(steers.first)
        var deliveries = try #require(steer["deliveries"] as? [[String: Any]])
        deliveries[0]["extra"] = true
        steer["deliveries"] = deliveries
        let data = try JSONSerialization.data(withJSONObject: steer)
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(Steer.self, from: data) }
    }

    @Test func fileAccessPreservesSubjectsAndExplicitlyAbsentLinks() throws {
        let readings = try check([FileAccess].self, "file_access")
        #expect(readings.map(\.fullDisk) == [.notGranted, .granted, .notGranted, .unknown, .unknown])
        #expect(readings[0].subject == .app(name: "Loopflow", bundlePath: "/Applications/Loopflow.app"))
        #expect(readings[2].subject == .binary(path: "/tmp/target/debug/lf"))
        #expect(readings[3].subject == .unknown)
    }

    @Test func failedCompletionWaitsWithoutMarkingTheRunFailed() throws {
        let rows = try check([WorkExecution].self, "work_executions")
        #expect(rows.map(\.statusWord) == ["Failed", nil, nil, "Waiting"])
        #expect(rows.map(\.completion?.status) == [nil, nil, .waiting, .failed])
        #expect(rows[2].status == .idle && rows[2].failedCompletion == nil)
        #expect(rows[3].status == .waiting && rows[3].failedCompletion == rows[3].completion)
        for row in rows where row.completion != nil {
            #expect(!row.failed)
            #expect(row.sentence == row.completion?.sentence)
        }
    }

    @Test func machineStateJoinsWorkAndKeepsUnboundActivity() throws {
        let overlay = try check(MachineState.self, "machine_state", openObjects: ["/read_at"])
        let work = try #require(overlay.works.first)
        #expect(work.status == .waiting && !work.attended && !work.failed)
        #expect(work.primaryRun?.state == .waiting)
        #expect(work.agent == nil)
        #expect(work.checkpoints.first?.runStepId == work.primaryRun?.currentStepId)
        #expect(work.workspaces.first?.workId == work.workId)
        #expect(work.sentence == "Waiting for review.")
        #expect(overlay.unboundWorkspaces.first?.workId == nil)
        #expect(overlay.unboundSessions.first?.state == .active)
        #expect(overlay.providerLimits.first?.provider == "claude")
        #expect(overlay.repositories.map(\.standing) == [.current, .earlierId, .notSelected, .checkoutMissing, .temporary])
        #expect(overlay.repositories.map(\.launchable) == [true, true, true, false, true])
        #expect(overlay.repositories.map(\.foundAt) == [[], [], [], ["/src/new"], []])
        let current = try #require(overlay.repositories.first)
        #expect(current.repositoryId == WorkId("repo_00000000000000000000000000000002"))
        #expect(current.path == "/src/app" && current.sentence == "Checkout at /src/app.")
        #expect(overlay.disk?.condition == .warning)
        #expect(overlay.disk?.sentence == "Disk is low: 1.7 GB free.")
    }

    @Test func readerDistinguishesLiveCachedAndUnreachable() throws {
        let fleet = try check(FleetState.self, "machine_reading", openObjects: [
            "/machines/0/reading/value/read_at", "/machines/1/reading/value/read_at"
        ])
        let readings = fleet.machines
        guard case .live(let live) = readings[0].reading,
              case .cached(let at, let cached) = readings[1].reading,
              case .unreachable(let lastSeen, _) = readings[2].reading,
              case .unreachable(let unknownLastSeen, _) = readings[3].reading else {
            Issue.record("Expected live, cached, and unreachable readings")
            return
        }
        #expect(Set(readings.map(\.machine)).count == readings.count)
        #expect(readings[0].label == "Laptop" && readings[2].label == "Mini")
        #expect(readings[3].label == nil)
        #expect(live.observedAt.rawValue > at.rawValue && at == cached.observedAt)
        #expect(lastSeen?.rawValue == 1796506970 && unknownLastSeen == nil)
    }

    @Test func fleetRequiresAnExplicitSetAsideConclusion() throws {
        let fleet = try check(FleetState.self, "fleet_known", openObjects: ["/machines/0/reading/value/read_at"])
        #expect(fleet.setAside == .known(repositories: [WorkId("repo_00000000000000000000000000000005")]))
        let invalid = Data(#"{"state":"pending","repositories":[]}"#.utf8)
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(SetAside.self, from: invalid) }
    }

    @Test func unreachableReadingsRejectBodiesAndRequireIdentity() throws {
        let fleet = try loadFixture("contract_machine_reading.json")
        let entries = try #require(fleet["machines"] as? [[String: Any]])
        var unreachable = entries[2]
        var reading = try #require(unreachable["reading"] as? [String: Any])
        let live = try #require(entries[0]["reading"] as? [String: Any])
        let liveBody = try #require(live["value"])
        for body in [NSNull(), liveBody] {
            reading["value"] = body
            unreachable["reading"] = reading
            let changed = try JSONSerialization.data(withJSONObject: unreachable)
            #expect(throws: DecodingError.self) {
                try JSONDecoder().decode(MachineReading<MachineState>.self, from: changed)
            }
        }
        var missingIdentity = entries[2]
        missingIdentity["machine"] = NSNull()
        let changed = try JSONSerialization.data(withJSONObject: missingIdentity)
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(MachineReading<MachineState>.self, from: changed)
        }
    }

    @Test func machinePayloadsCannotSupplyIdentityFreshnessOrRevisions() throws {
        let overlay = try loadFixture("contract_machine_state.json")
        for key in ["machine", "freshness", "revisions"] {
            var extra = overlay
            extra[key] = NSNull()
            let data = try JSONSerialization.data(withJSONObject: extra)
            #expect(throws: DecodingError.self) {
                try JSONDecoder().decode(MachineState.self, from: data)
            }
        }
    }

    @Test func attendanceNamesTheMachineItChanged() throws {
        let attendance = try check(WorkAttendance.self, "work_attendance")
        #expect(attendance.machineId == "00000000-0000-4000-8000-000000000009")
        let agent = try #require(attendance.execution.agent)
        #expect(attendance.execution.sessions.contains { $0.id == agent.sessionId })
        #expect(agent.harness == "codex")
        #expect(agent.model == "gpt-6.2-sol")
        #expect(agent.label == "Codex · gpt-6.2-sol")
    }

    @Test func skillRoutesPreserveOrdersPinsAndMissingSources() throws {
        let order = try check(AgentOrder.self, "agent_order")
        #expect(order.order == ["claude:fable", "claude:opus", "claude:sonnet", "claude:haiku"])
        #expect(!order.pinned)
        let routes = try check([String: SkillRoute].self, "config_routes", openObjects: [""])
        let repo = WorkId("repo_00000000000000000000000000000002")
        #expect(routes["implement"] == .resolved(
            agentOrder: AgentOrder(order: ["codex:sol", "pi"], pinned: false), source: .workSetting(workId: repo)))
        #expect(routes["concept-review"] == .resolved(
            agentOrder: AgentOrder(order: ["claude", "claude:opus", "claude:sonnet", "claude:haiku"], pinned: true),
            source: .repoFile(workId: repo)))
        #expect(routes["design"] == .resolved(
            agentOrder: AgentOrder(order: ["claude:opus"], pinned: true), source: .repoFile(workId: repo)))
        #expect(routes["polish"] == .resolved(agentOrder: AgentOrder(order: ["pi"], pinned: false), source: nil))
        #expect(routes["review"] == .unselected)
        #expect(routes["broken-skill"] == .invalid(error: "invalid agent: unknown"))
    }

    @Test func skillRoutesRejectEmptyOrdersAndFieldsFromOtherCases() throws {
        for json in [
            #"{"kind":"resolved","agent_order":{"order":[],"pinned":true},"source":null}"#,
            #"{"kind":"unselected","source":null}"#,
            #"{"kind":"invalid","error":"broken","source":null}"#,
        ] {
            #expect(throws: DecodingError.self) { try JSONDecoder().decode(SkillRoute.self, from: Data(json.utf8)) }
        }
    }

    @Test func configKeepsThePrecedenceChainAndClearingLayer() throws {
        let config = try check(ConfigExplain.self, "config_explain")
        #expect(config.key == "agent")
        #expect(config.value == .string("codex:sol"))
        #expect(config.layers.first?.source == .invocation)
        #expect(config.layers[2].value == .cleared)
        #expect(config.layers[5].source == .repoFile(workId: WorkId("repo_00000000000000000000000000000002")))
        #expect(config.layers[6].source == .workSetting(workId: WorkId("00000000-0000-4000-8000-000000000002")))
        #expect(config.layers[1].source == .localWorkSetting(workId: WorkId("00000000-0000-4000-8000-000000000004")))
        #expect(config.layers[7].source == .personalRoot)
        #expect(config.layers.last?.source == .builtin)
    }

    @Test func repositoryUsagePreservesGapsAndMachineCoverage() throws {
        let usage = try check(RepositoryUsageSeries.self, "repository_usage")
        let bucket = try #require(usage.repositories.first?.series.hours24.buckets.first)
        #expect(bucket.totals.turns == 1)
        #expect(bucket.totals.cachedInputTokens == nil)
        #expect(usage.machines.first?.status == .hourlyMissing)
        var fields = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(bucket)) as? [String: Any])
        fields["unexpected"] = true
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(UsageBucket.self, from: JSONSerialization.data(withJSONObject: fields))
        }
    }

    @Test func repositorySelectionPreservesExplicitMembershipAndErrors() throws {
        let repositories = try check(Repositories.self, "repositories", prefix: "")
        #expect(repositories.mode == .manual)
        #expect(repositories.repos.first?.explicitlyAdded == true)
        #expect(repositories.repos.last?.error == "Repository unavailable")
    }

    @Test func repositoryTrackerIncludesQueuedActionsAndHubDelivery() throws {
        var fields = try loadFixture("tracker_sync.json")
        fields["tracker"] = "linear"
        fields["hub"] = [
            "machine": "mini", "machine_id": "home_1", "line": "Hub mini, 2 unsent.",
            "unsent": 2, "records": ["Build"], "error": NSNull(),
            "failing_since": NSNull(), "not_taken": NSNull(),
        ] as [String: Any]
        let data = try JSONSerialization.data(withJSONObject: fields)
        let tracker = try JSONDecoder().decode(RepoTrackerStatus.self, from: data)
        #expect(tracker.hub?.line == "Hub mini, 2 unsent.")
        #expect(tracker.actions.first?.phase == "queued")
        #expect(try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(tracker))
                == JSONDecoder().decode(JSONValue.self, from: data))
    }

    @Test func usageReportKeepsRankingsAndMissingPrices() throws {
        let report = try check(UsageReport.self, "usage_report")
        #expect(report.skills[0].fallbacks == 2)
        #expect(report.skills[1].fallbacks == 0)
        #expect(report.skills[2].fallbacks == nil)
        #expect(report.skills[2].usage.costUsd == nil && report.skills[2].costShare == nil)
        #expect(report.topWorks.map(\.usage.costUsd) == [8, 4])
        #expect(report.averageWorkCostUsd == 6)
        #expect(report.pricedWorkCount == 2 && report.workCount == 3)
    }

    @Test func syncKeepsRepositoryAndPersonalRootChannelsSeparate() throws {
        let sync = try check(SyncStatus.self, "sync")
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

        var overlay = try loadFixture("contract_machine_state.json")
        overlay["machine"] = ["label": "Laptop"]
        #expect(throws: DecodingError.self) {
            try decoder.decode(MachineState.self, from: JSONSerialization.data(withJSONObject: overlay))
        }
        let work = try loadFixture("contract_work.json")
        let detail = try #require(work["detail"] as? [String: Any])
        let comments = try #require(detail["comments"] as? [[String: Any]])
        var comment = try #require(comments.first)
        comment["author"] = ["kind": "integration", "extra": true]
        let commentData = try JSONSerialization.data(withJSONObject: comment)
        #expect(throws: DecodingError.self) {
            try decoder.decode(Loopflow.Comment.self, from: commentData)
        }
    }

    private func check<T: Codable>(_ type: T.Type, _ name: String, prefix: String = "contract_", openObjects: Set<String> = []) throws -> T {
        let original = try loadFixtureData("\(prefix)\(name).json")
        let decoder = JSONDecoder()
        let encoder = JSONEncoder()
        let decoded = try decoder.decode(type, from: original)
        let wire = try decoder.decode(JSONValue.self, from: original)
        let encoded = try decoder.decode(JSONValue.self, from: encoder.encode(decoded))
        #expect(encoded == wire, "\(prefix)\(name).json")

        // Change one field at a time so missing nested fields are tested in the
        // context of their containing record and tagged arm.
        func omitKeys(_ value: JSONValue, at path: String, check: (JSONValue, String) throws -> Void) throws {
            switch value {
            case .object(let fields):
                for (key, child) in fields {
                    let field = "\(path)/\(key)"
                    // A map can omit an entry, but its values still have required fields.
                    if !openObjects.contains(path) {
                        var missing = fields
                        missing.removeValue(forKey: key)
                        try check(.object(missing), field)
                    }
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
            #expect(throws: DecodingError.self, "\(prefix)\(name).json accepted missing \(location)") {
                try decoder.decode(type, from: data)
            }
        }
        return decoded
    }

    private struct WorkFixture: Codable {
        let list: WorkList
        let detail: WorkDetail
    }

    private struct RunFixture: Codable {
        let page: RunList
        let runs: [Run]
        let answerRequest: CheckpointReplyRequest
        let answerResponses: [CheckpointReplyResult]

        enum CodingKeys: String, CodingKey {
            case page, runs
            case answerRequest = "answer_request"
            case answerResponses = "answer_responses"
        }
    }

    private struct SessionFixture: Codable {
        let sessions: [Session]
        let steers: [Steer]
    }

    private struct AdmissionFixture: Codable {
        let request: RunAdmitRequest
        let result: RunAdmitResult
    }
}
