import Foundation
import Testing
@testable import Loopflow

struct ServerProtocolTests {
    private let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
        .deletingLastPathComponent().deletingLastPathComponent()

    private var fixtures: URL { root.appendingPathComponent("rust/loopflow-execution/tests/fixtures/dto/server") }

    private func fixture(_ name: String) throws -> Data {
        try Data(contentsOf: fixtures.appendingPathComponent("\(name).json"))
    }

    @Test func sessionImageSaveMatchesTheWire() throws {
        let wire = try value("session_image_save")
        guard case .string(let content) = wire["operation"]["content_base64"] else {
            Issue.record("Missing image save payload")
            return
        }
        let operation = ServerOperation.sessionImageSave(
            session: "session_00000000000000000000000000000001", task: nil, machine: nil,
            name: "Screenshot", contentBase64: content)
        #expect(try encoded(.request(id: "session-image-save-1", operation: operation, idempotencyKey: nil))
                == wire)
        guard case .response(_, _, let body, _) = try message("session_image_save_answer") else {
            Issue.record("Missing image save answer")
            return
        }
        let saved = try body.decode(SessionImageSaved.self)
        #expect(saved.path == ".lf/scratch/attachments/Screenshot-a1b2c3d4.png")
        #expect(saved.byteCount == Data(base64Encoded: content)?.count)
        #expect(try arms("ServerOperation", tag: "kind", of: schema())["session.image.save"]
                == ["session_id", "work_id", "machine", "name", "content_base64"])
    }

    @Test func sessionImageSaveFitsABulkFrameAtTheByteLimit() throws {
        let bytes = Data(repeating: 0xff, count: 20 * 1024 * 1024)
        let operation = ServerOperation.sessionImageSave(
            session: "session_00000000000000000000000000000001", task: nil, machine: nil,
            name: "Screenshot", contentBase64: bytes.base64EncodedString())
        let line = try ServerLink.line(.request(id: "image", operation: operation, idempotencyKey: nil))
        #expect(line.count > ServerProtocol.maxMessage)
        #expect(line.count <= ServerProtocol.maxBulk)
    }

    @Test func workAndWorkspaceReadsMatchTheWire() throws {
        let work = WorkId("task_00000000000040008000000000000001")
        let workspace = WorkspaceId(rawValue: "ws_00000000000000000000000000000001")
        let reads: [(String, ServedRead)] = [
            ("workspace_diff", .workspaceDiff(workspace, machine: nil, path: nil, base: "parent", head: nil, draft: nil)),
            ("workspace_changes", .workspaceChanges(workspace, machine: nil, base: "parent", head: nil)),
            ("workspace_file_read", .workspaceFileRead(workspace, machine: nil, path: "src/lib.rs", at: nil, maxBytes: nil)),
            ("workspace_files_find", .workspaceFilesFind(workspace, machine: nil, query: nil, limit: nil)),
        ]
        for (name, read) in reads {
            #expect(try encoded(.request(id: name, operation: .read(read), idempotencyKey: nil)) == value(name))
        }
        let pause = ServedWrite.runPause(work: work, run: RunId(rawValue: "run_00000000000040008000000000000001"), machine: nil)
        #expect(try encoded(.request(id: "run_pause", operation: .command(pause), idempotencyKey: nil)) == value("run_pause"))
    }

    @Test func repositoryReadsAndChangesMatchTheWire() throws {
        let asOf = UnixSeconds(rawValue: 1_796_428_800)
        let change = ServedWrite.repositoriesSet(.add(paths: ["/Volumes/work/payments"]), machine: nil)
        let key = change.idempotencyKey("019a0000-0000-7000-8000-000000000003")
        #expect(try encoded(.request(id: "usage-2", operation: .read(.usageRepositories(asOf: asOf)), idempotencyKey: nil))
                == value("usage_repositories"))
        #expect(try encoded(.request(id: "pf-0", operation: .read(.repositoriesGet), idempotencyKey: nil))
                == value("repositories_get"))
        #expect(try encoded(.request(id: "pf-1", operation: .command(change), idempotencyKey: key))
                == value("repositories_set"))
        let relocate = ServedWrite.repositoriesSet(
            .relocate(repository: WorkId("repo_30115cfb3a8ecb51494082029703a1fa"), path: "/Users/you/work/payments"),
            machine: "home_00000000000000000000000000000002")
        let moveKey = relocate.idempotencyKey("019a0000-0000-7000-8000-000000000004")
        #expect(try encoded(.request(id: "pf-2", operation: .command(relocate), idempotencyKey: moveKey))
                == value("repositories_set_relocate"))
        guard case .response(_, _, let usage, _) = try message("usage_repositories_answer"),
              case .response(_, _, let before, _) = try message("repositories_get_answer"),
              case .response(_, _, let after, _) = try message("repositories_set_answer") else {
            Issue.record("Missing repository answers")
            return
        }
        #expect(try usage.decode(RepositoryUsageSeries.self).asOf == asOf)
        #expect(try before.decode(Repositories.self).repos.map(\.explicitlyAdded) == [false])
        #expect(try after.decode(Repositories.self).repos.map(\.explicitlyAdded) == [false, true])
        let cases: [(RepositoryChange, JSONValue)] = [
            (.folder(path: nil), .object(["action": .string("folder"), "path": .null])),
            (.manual, .object(["action": .string("manual")])),
            (.remove(path: "/src/a"), .object(["action": .string("remove"), "path": .string("/src/a")])),
        ]
        for (command, expected) in cases {
            let data = try JSONEncoder().encode(command)
            #expect(try JSONDecoder().decode(JSONValue.self, from: data) == expected)
        }
    }

    @Test func harnessCatalogAndSessionSwitchMatchTheWire() throws {
        let read = ServedRead.harnessCatalog(task: nil, machine: nil, refresh: false)
        let change = ServerOperation.sessionRestart(
            session: "session_00000000000040008000000000000000", work: nil, machine: nil, agent: nil,
            confirmRestart: false, creationID: "creation-1")
        #expect(try encoded(.request(id: "harness-catalog-1", operation: .read(read), idempotencyKey: nil))
                == value("harness_catalog"))
        #expect(try encoded(.request(id: "session_restart", operation: change, idempotencyKey: nil))
                == value("session_restart"))
        guard case .response(_, _, let catalogBody, _) = try message("harness_catalog_answer"),
              case .response(_, _, let switchBody, _) = try message("session_restart_answer") else {
            Issue.record("Missing switcher answers")
            return
        }
        let catalog = try catalogBody.decode(HarnessCatalog.self)
        let result = try switchBody.decode(SessionSwitchResult.self)
        #expect(catalog.harnesses.map(\.harness) == ["claude", "codex", "agy", "opencode", "pi"])
        #expect(catalog.harnesses.last?.modelSwitch == .liveModelSwitch)
        #expect(result.outcome == .restarted)
        #expect(result.agent?.label == "Claude · sonnet")
        #expect(try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(catalog))
                == JSONDecoder().decode(JSONValue.self, from: loadFixtureData("harness_models.json")))
        #expect(try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(result))
                == value("session_restart_answer")["result"])
    }

    @Test func sessionLiveTailRequestsAndAnswersMatchTheWire() throws {
        let id = "live-tail-1"
        let read = ServedRead.sessionLiveTail(
            session: "session_00000000000000000000000000000001",
            task: WorkId("task_00000000000000000000000000000001"),
            machine: "home_00000000000000000000000000000001"
        )
        let request = try value("session_live_tail")
        #expect(try encoded(.request(id: id, operation: .read(read), idempotencyKey: nil)) == request)
        #expect(try encoded(.subscribe(id: id, operation: read, resume: nil)) == .object([
            "type": .string("subscribe"), "id": .string(id), "resume": .null,
            "operation": request["operation"],
        ]))
        guard case .response(let responseID, _, let result, _) = try message("session_live_tail_answer") else {
            Issue.record("Missing live-tail response")
            return
        }
        let fixtures = try JSONDecoder().decode([String: SessionLiveTail].self, from: loadFixtureData("session_live_tail.json"))
        let active = try #require(fixtures["active"])
        #expect(responseID == id)
        #expect(try result.decode(SessionLiveTail.self) == active)
    }

    @Test func sessionTurnDiffRequestsAndAnswersMatchTheWire() throws {
        let read = ServedRead.sessionTurnDiffs(
            session: "session_00000000000000000000000000000001",
            task: WorkId("task_00000000000000000000000000000001"),
            machine: "home_00000000000000000000000000000001"
        )
        #expect(try encoded(.request(id: "turn-diffs-1", operation: .read(read), idempotencyKey: nil))
            == value("session_turn_diffs"))
        guard case .response(let id, _, let result, _) = try message("session_turn_diffs_answer") else {
            Issue.record("Missing turn diff response")
            return
        }
        let intervals = try result.decode([SessionTurnDiff].self)
        #expect(id == "turn-diffs-1")
        #expect(intervals.first?.turn?.recordLocator == "line:18")
        #expect(intervals.last?.afterOID == nil)
        #expect(intervals.last?.missedReason == "An untracked file exceeds 2 MiB")
        #expect(try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(intervals))
                == value("session_turn_diffs_answer")["result"])
    }

    @Test func sessionTurnChangesMatchTheWire() throws {
        let read = ServedRead.sessionTurnChanges(
            session: "session_00000000000000000000000000000001",
            task: WorkId("task_00000000000040008000000000000015"), machine: nil,
            before: "0123456789012345678901234567890123456789", after: "9876543210987654321098765432109876543210")
        #expect(try encoded(.request(id: "tc-1", operation: .read(read), idempotencyKey: nil))
            == value("session_turn_changes"))
        guard case .response(let id, _, let result, _) = try message("session_turn_changes_answer") else {
            Issue.record("Missing turn changes response")
            return
        }
        let files = try result.decode([SessionTurnFile].self)
        #expect(id == "tc-1")
        #expect(files.first?.lines?.added == 14)
        #expect(files[1].lines == nil)
        #expect(files.last?.oldPath == "src/delay.rs")
        #expect(try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(files))
                == value("session_turn_changes_answer")["result"])
        for incomplete in [#"{"path":"a","old_path":null}"#, #"{"path":"a","lines":null}"#] {
            #expect(throws: DecodingError.self) {
                try JSONDecoder().decode(SessionTurnFile.self, from: Data(incomplete.utf8))
            }
        }
    }

    @Test func sessionTurnPatchRequestMatchesTheWire() throws {
        func request(_ path: String?) throws -> JSONValue {
            let read = ServedRead.sessionTurnPatch(
                session: "session_00000000000000000000000000000001",
                task: WorkId("task_00000000000040008000000000000015"), machine: nil,
                before: "0123456789012345678901234567890123456789",
                after: "9876543210987654321098765432109876543210", path: path)
            return try encoded(.request(id: "tp-1", operation: .read(read), idempotencyKey: nil))
        }
        #expect(try request(nil) == value("session_turn_patch"))
        #expect(try request("src/retry.rs")["operation"]["path"] == .string("src/retry.rs"))
    }

    @Test func sessionTurnPatchAnswerMatchesTheWire() throws {
        guard case .response(let id, _, let result, _) = try message("session_turn_patch_answer") else {
            Issue.record("Missing turn patch response")
            return
        }
        let patch = try result.decode(SessionTurnPatch.self)
        #expect(id == "tp-1")
        #expect(patch.patch.contains("src/retry.rs"))
        let fields = try result.decode([String: JSONValue].self)
        #expect(try JSONDecoder().decode([String: JSONValue].self, from: JSONEncoder().encode(patch)) == fields)
        for field in ["patch", "binary", "truncated", "base_commit"] {
            var invalid = fields
            invalid[field] = field == "base_commit" ? .string("before") : nil
            let data = try JSONEncoder().encode(invalid)
            #expect(throws: DecodingError.self) {
                try JSONDecoder().decode(SessionTurnPatch.self, from: data)
            }
        }
    }

    @Test func sessionTurnFileRequestMatchesTheWire() throws {
        func request(_ side: ReviewSelection.Side, maxBytes: UInt64?) throws -> JSONValue {
            let read = ServedRead.sessionTurnFile(
                session: "session_00000000000000000000000000000001",
                task: WorkId("task_00000000000040008000000000000015"), machine: nil,
                before: "0123456789012345678901234567890123456789",
                after: "9876543210987654321098765432109876543210", side: side, path: "src/retry.rs", maxBytes: maxBytes)
            return try encoded(.request(id: "tf-1", operation: .read(read), idempotencyKey: nil))
        }
        #expect(try request(.new, maxBytes: 1_048_576) == value("session_turn_file"))
        guard case .object(let before) = try request(.old, maxBytes: nil)["operation"] else {
            Issue.record("Missing turn file operation")
            return
        }
        #expect(before["side"] == .string("before"))
        #expect(before["max_bytes"] == .null)
    }

    @Test func sessionTurnForkRequestAndAnswerMatchTheWire() throws {
        let write = ServedWrite.sessionTurnFork(
            session: "session_00000000000000000000000000000001",
            afterOID: "9876543210987654321098765432109876543210", task: nil, machine: nil)
        #expect(try encoded(.request(id: "turn-fork-1", operation: .command(write), idempotencyKey: nil))
            == value("session_turn_fork"))
        guard case .response(let id, _, let result, _) = try message("session_turn_forked") else {
            Issue.record("Missing turn fork response")
            return
        }
        let fork = try result.decode(TurnFork.self)
        #expect(id == "turn-fork-1")
        #expect(fork.work == WorkId("task_00000000000000000000000000000002"))
        #expect(fork.identifier == "LOO-13")
        #expect(try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(fork))
            == value("session_turn_forked")["result"])
    }


    @Test func workReviewRequestsMatchTheWire() throws {
        let read = ServedRead.workReview(work: WorkId("task_00000000000040008000000000000001"),
                                         limit: 50, after: nil, machine: nil)
        #expect(try encoded(.request(id: "review-1", operation: .read(read), idempotencyKey: nil))
                == value("work_review"))
        let work = WorkId("00000000-0000-4000-8000-000000000005")
        let page = ServedRead.workReviewPage(work: work, path: ".lf/scratch/qa.html", machine: nil)
        let pr = ServedRead.workReviewPr(work: work, machine: nil)
        #expect(try encoded(.request(id: "review-page", operation: .read(page), idempotencyKey: nil))
                == value("work_review_page"))
        #expect(try encoded(.request(id: "review-pr", operation: .read(pr), idempotencyKey: nil))
                == value("work_review_pr"))
    }

    @Test func completionEchoesThePreviewedDescendantsAndRecognizesOnlyTypedRefusals() throws {
        let parent = WorkId("task_00000000000040008000000000000012")
        let read = ServedRead.workCompletion(works: [parent], ending: .complete)
        #expect(try encoded(.request(id: "wc-1", operation: .read(read), idempotencyKey: nil))
                == value("work_completion"))
        guard case .response("wc-1", _, let body, _) = try message("work_completion_answer"),
              case .error("wcmp-1", let refusal) = try message("error_open_children") else {
            Issue.record("Missing completion preview or refusal")
            return
        }
        let preview = try body.decode(CompletionPreview.self)
        #expect(try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(preview))
                == value("work_completion_answer")["result"])
        #expect(preview.parents.map(\.work.id) == [parent])
        #expect(preview.openGrandchildren && !preview.allMerged)
        let choice = TaskChildChoice(policy: .abandon, seen: preview.descendants)
        let write = ServedWrite.workComplete(work: parent, children: choice)
        #expect(try encoded(.request(id: "wcmp-1", operation: .command(write),
                                     idempotencyKey: "019a0000-0000-7000-8000-000000000003"))
                == value("work_complete_children"))
        let abandon = ServedWrite.workAbandon(work: parent, children: .init(policy: .rehome, seen: preview.descendants))
        #expect(try encoded(.request(id: "wa-1", operation: .command(abandon),
                                     idempotencyKey: "019a0000-0000-7000-8000-000000000004"))
                == value("work_abandon_children"))
        #expect(refusal.openChildren)
        #expect(!ServerError(code: "invalid", failure: refusal.failure, data: refusal.data).openChildren)
        #expect(!ServerError(code: "conflict", failure: refusal.failure, data: .null).openChildren)
    }

    @Test func workProofRequestsAndPartialReceiptsMatchTheWire() throws {
        let read = ServedRead.workProof(work: WorkId("task_00000000000040008000000000000001"), machine: nil)
        #expect(try encoded(.request(id: "proof-1", operation: .read(read), idempotencyKey: nil))
                == value("work_proof"))
        let remote = ServedRead.workProof(work: WorkId("merged"), machine: "other")
        let routed = try encoded(.request(id: "proof-2", operation: .read(remote), idempotencyKey: nil))
        #expect(routed["operation"]["machine"] == .string("other"))
        guard case .response("proof-1", _, let result, _) = try message("work_proof_answer") else {
            Issue.record("Missing proof response")
            return
        }
        let proof = try result.decode(WorkProof.self)
        #expect(proof.availability == .unavailable(reason: "Session session_02: missing at claude"))
        #expect(proof.receipts.map(\.outcome) == [.passed, .unknown])
        #expect(proof.receipts.map(\.staleAfterEdits) == [true, false])
        #expect(try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(proof))
                == value("work_proof_answer")["result"])
    }

    @Test func sessionContinuityRequestsAndAnswersMatchTheWire() throws {
        let session = "session_00000000000000000000000000000001"
        let machine = "home_00000000000000000000000000000002"
        let mac = ContinuitySeat(id: "seat_mac_1", device: "Mac")
        let phone = ContinuitySeat(id: "seat_iphone_1", device: "iPhone")
        let key = TranscriptItemKey(sourceGen: "gen_1", recordLocator: "line:18", partOrdinal: 0)
        let draftID = "019a0000-0000-7000-8000-000000000001"
        let read = ServedRead.sessionContinuity(session: session, task: nil)
        let requests: [(String, String, ServerOperation)] = [
            ("session_continuity", "session-continuity-1", .read(read)),
            ("session_draft_set", "session-draft-set-1", .sessionDraftSet(
                session: session, task: nil, seat: mac, text: "Check the retry budget before landing.", draftID: draftID)),
            ("session_draft_claim", "session-draft-claim-1", .sessionDraftClaim(session: session, task: nil, seat: phone)),
            ("session_reading_handoff", "session-reading-handoff-1", .sessionReadingHandoff(
                session: session, task: nil, seat: mac, lastReadKey: key, machine: machine,
                draft: "Check the retry budget before landing.", draftID: draftID, expectedDraftRevision: "7f47e8ef-13de-4e13-9abe-82bee15b7d19")),
        ]
        for (name, id, operation) in requests {
            #expect(try encoded(.request(id: id, operation: operation, idempotencyKey: nil)) == value(name))
        }
        #expect(try encoded(.subscribe(id: "continuity", operation: read, resume: nil)) == .object([
            "type": .string("subscribe"), "id": .string("continuity"), "resume": .null,
            "operation": try value("session_continuity")["operation"],
        ]))
        guard case .response(_, _, let body, _) = try message("session_continuity_answer"),
              case .response(_, _, let claimed, _) = try message("session_draft_claim_answer") else {
            Issue.record("Missing continuity answers")
            return
        }
        let state = try body.decode(SessionContinuity.self)
        #expect(state.machineId == machine)
        #expect(state == (try JSONDecoder().decode(SessionContinuity.self, from: loadFixtureData("session_continuity.json"))))
        let handoff = try #require(state.handoff)
        #expect(handoff.lastReadKey == key)
        #expect(handoff.recordedAt == Date(timeIntervalSince1970: 1_796_507_004))
        let claim = try claimed.decode(SessionDraftClaim.self)
        #expect(state.claimedDraftId == nil && claim.continuity.claimedDraftId == draftID)
        #expect(claim.text == "Check the retry budget before landing.")
        #expect(claim.continuity.draft?.holder == phone)
        #expect(state.draft?.id == draftID && claim.continuity.draft?.id == draftID)
        let clear = ServerOperation.sessionDraftSet(session: session, task: nil, seat: mac, text: "", draftID: nil)
        let request = try encoded(.request(id: "clear", operation: clear, idempotencyKey: nil))
        #expect(request["operation"]["draft_id"] == .null)
    }

    @Test func checkpointOutcomesRoundTripAllFourStates() throws {
        let fixture = try loadFixtureData("checkpoint_outcomes.json")
        let decoder = JSONDecoder()
        let outcomes = try decoder.decode([CheckpointOutcome].self, from: fixture)
        #expect(outcomes[0] == .waiting && outcomes[2] == .stale && outcomes[3] == .notFound)
        guard case .answered(let answer) = outcomes[1] else {
            Issue.record("Missing the recorded answer")
            return
        }
        #expect(answer.answeredValue == "continue")
        let encoded = try JSONEncoder().encode(outcomes)
        #expect(try decoder.decode(JSONValue.self, from: encoded) == decoder.decode(JSONValue.self, from: fixture))
    }

    @Test func sessionTranscriptRequestsAndAnswersMatchTheWire() throws {
        let id = "session_00000000000000000000000000000001"
        #expect(try encoded(.request(id: "session-transcript-1", operation: .read(.sessionTranscript(
            id: id, task: nil, before: nil)), idempotencyKey: nil)) == value("session_transcript"))
        #expect(try encoded(.request(id: "session-transcript-chunk-1", operation: .read(.sessionTranscriptChunk(
            id: id, task: WorkId("task_00000000000000000000000000000001"), more: "v1:next")), idempotencyKey: nil))
                == value("session_transcript_chunk"))
        guard case .response(_, _, let page, _) = try message("session_transcript_answer"),
              case .response(_, _, let chunk, _) = try message("session_transcript_chunk_answer") else {
            Issue.record("Missing transcript responses")
            return
        }
        let transcript = try page.decode(SessionTranscriptPage.self)
        #expect(transcript.sessionId == id)
        #expect(transcript.session == TranscriptSession(
            interactive: true, title: "Retained", skill: nil, endedAt: nil,
            agent: .claudeOpus, modelSwitch: .restartRequired
        ))
        #expect(try chunk.decode(TranscriptItemChunk.self).text == "🦊")
    }

    @Test func steerSendAndSteerGetMatchTheWire() throws {
        let task = WorkId("task_00000000000040008000000000000001")
        let write = ServedWrite.steerSend(target: .work(workId: task), body: "Ship the smallest slice first",
                                          delivery: .afterTurn, work: nil)
        #expect(try encoded(.request(id: "steer-2", operation: .command(write), idempotencyKey: nil))
                == value("steer_send"))
        guard case .response(_, _, let result, _) = try message("steer_sent") else {
            Issue.record("Missing steer response")
            return
        }
        let receipt = try result.decode(SteerReceipt.self)
        #expect(receipt.identifier == nil)
        #expect(receipt.delivery.reached == .owner)
        #expect(receipt.delivery.runsOn == nil)
        #expect(receipt.delivery.sessions.first?.session == "session_11111111111111111111111111111111")

        let described = try schema()
        #expect(try arms("Write", tag: "kind", of: described)["steer.send"] == ["target", "body", "delivery", "sender_session_id", "work_id", "machine"])
        #expect(try arms("Read", tag: "kind", of: described)["steer.get"] == ["steer_id", "work_id", "machine"])
        #expect(try arms("ServerOperation", tag: "kind", of: described)["steer.get"] == nil)
        let read = ServedRead.steerGet(steer: "11111111-1111-4111-8111-111111111111", task: WorkId("task_00000000000000000000000000000001"))
        #expect(try encoded(.request(id: "steer-get-1", operation: .read(read), idempotencyKey: nil))
                == value("steer_get"))
        #expect(try encoded(.subscribe(id: "steer-get-1", operation: read, resume: nil)) == .object([
            "type": .string("subscribe"), "id": .string("steer-get-1"), "resume": .null,
            "operation": try value("steer_get")["operation"],
        ]))
        guard case .response(_, _, let steerResult, _) = try message("steer_got") else {
            Issue.record("Missing saved steer response")
            return
        }
        let saved = try steerResult.decode(Steer.self)
        let delivery = try #require(saved.deliveries.first)
        #expect(saved.id == "11111111-1111-4111-8111-111111111111")
        #expect(saved.sentence == "Saved \(saved.id) · \(delivery.sentence)")
    }

    @Test func graphDeliveryMatchesServerSchema() throws {
        let definitions = try #require(schema()["$defs"] as? [String: [String: Any]])
        let values = try #require(definitions["GraphDelivery"]?["enum"] as? [String])
        #expect(Set(values) == Set(GraphDelivery.allCases.map(\.rawValue)))
    }

    /// What `lf server describe --json` prints; a Rust test holds it to the wire types.
    private func schema() throws -> [String: Any] {
        let data = try Data(contentsOf: root.appendingPathComponent("tests/fixtures/dto/server_schema.json"))
        return try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
    }

    /// The arms of a tagged definition, by the value of their `tag`: the fields each carries.
    private func arms(_ definition: String, tag: String, of schema: [String: Any]) throws -> [String: Set<String>] {
        let definitions = try #require(schema["$defs"] as? [String: Any])
        let arms = try #require((definitions[definition] as? [String: Any])?["oneOf"] as? [[String: Any]])
        return try Dictionary(uniqueKeysWithValues: arms.map { arm in
            let properties = try #require(arm["properties"] as? [String: [String: Any]])
            return (try #require(properties[tag]?["const"] as? String), Set(properties.keys).subtracting([tag]))
        })
    }

    private func source(_ path: String) throws -> String {
        try String(contentsOf: root.appendingPathComponent(path), encoding: .utf8)
    }

    private func matches(_ pattern: String, in text: String) throws -> [[String?]] {
        let whole = NSRange(text.startIndex..., in: text)
        return try NSRegularExpression(pattern: pattern).matches(in: text, range: whole).map { match in
            (0..<match.numberOfRanges).map { Range(match.range(at: $0), in: text).map { String(text[$0]) } }
        }
    }

    private func encodedOperations(in protocolSource: String) throws
        -> (tagged: [(name: String, kind: String, fields: Set<String>)], direct: Set<String>) {
        let operations = try source("swift/Loopflow/Services/RegistryQuery.swift") + protocolSource
        let call = #"case \.(\w+)(?:\([^)]*\))?:\s*(?://[^\n]*\n\s*)*(?:try\s+)?TaggedFields\("([a-z_.]+)"(?:,\s*\[((?:[^\[\]]|\[[^\]]*\])*)\])?\s*\)"#
        let calls = try matches(call, in: operations)
        #expect(calls.count == operations.components(separatedBy: "TaggedFields(").count - 1, "A TaggedFields call has a shape this test cannot read")
        let tagged = try calls.map { groups in
            let name = try #require(groups[1])
            let kind = try #require(groups[2])
            let fields = try Set(matches(#""(\w+)":"#, in: groups[3] ?? "").compactMap { $0[1] })
            return (name, kind, fields)
        }
        let encodeKind = #"box\.encode\(\s*"([a-z_.]+)"\s*,\s*forKey:\s*\.kind\s*\)"#
        let direct = try Set(matches(encodeKind, in: protocolSource).compactMap { $0[1] })
        return (tagged, direct)
    }

    private func encoded(_ message: ServerClientMessage) throws -> JSONValue {
        try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(message))
    }

    private func value(_ name: String) throws -> JSONValue {
        try JSONDecoder().decode(JSONValue.self, from: fixture(name))
    }

    private func message(_ name: String) throws -> ServerMessage {
        try ServerMessage(line: fixture(name))
    }

    /// An answer with its payload decoded, as the caller who asked would.
    private enum Answer { case response(String, String, JSONValue), reading(String, String, JSONValue) }
    private func answer(_ name: String) throws -> Answer? {
        switch try message(name) {
        case .response(let id, let trace, let result, _): .response(id, trace, try result.decode(JSONValue.self))
        case .reading(let id, let checkpoint, let frame): .reading(id, checkpoint, try frame.decode(JSONValue.self))
        default: nil
        }
    }

    @Test func workMemoryReadsAndWritesUseTheSharedFixtures() throws {
        let repository = WorkId("repo_33333333333333333333333333333333")
        let id = "mem_11111111111111111111111111111111"
        let task = WorkId("task_11111111111111111111111111111111")
        let operations: [(String, ServerOperation)] = [
            ("memory_list", .read(.memoryLs(repository: repository, workId: task, local: false, retired: false))),
            ("memory_add", .command(.memoryAdd(repository: repository, workId: task, body: "Keep the receipt."))),
            ("memory_edit", .command(.memoryEdit(repository: repository, id: id, body: "Keep the immutable receipt."))),
            ("memory_promote", .command(.memoryPromote(repository: repository, id: id, target: nil))),
            ("memory_retire", .command(.memoryRetire(repository: repository, id: id))),
        ]
        for (name, operation) in operations {
            #expect(try encoded(.request(id: name, operation: operation, idempotencyKey: nil)) == value(name))
        }
        guard case .response("memory_list", _, let result, _) = try message("memory_reading"),
              case .response("memory_add", _, let saved, _) = try message("memory_saved") else {
            Issue.record("Missing memory answers")
            return
        }
        let notes = try result.decode(WorkMemoryReading.self)
        #expect(notes.selected == task)
        #expect(notes.entries.last?.owner == repository)
        #expect(notes.entries.map(notes.isLocal) == [true, false])
        #expect(notes.entries.map(\.ownerName) == ["LOO-1", "repository"])
        #expect(notes.entries.first?.id == id)
        #expect(notes.hub?.unsent == 1)
        #expect(notes.hub?.machineID == "home_11111111111111111111111111111111")
        #expect(try saved.decode([String: String].self) == ["id": id])
    }

    @Test func memoryReadingRequiresHubEvenWhenNull() throws {
        let absent = #"{"selected":null,"entries":[],"hub":null,"plan_error":null}"#
        #expect(try JSONDecoder().decode(WorkMemoryReading.self, from: Data(absent.utf8)).hub == nil)
        let incomplete = #"{"selected":null,"entries":[],"plan_error":null}"#
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(WorkMemoryReading.self, from: Data(incomplete.utf8))
        }
    }

    @Test func helloAndWelcomeNegotiateTheRevision() throws {
        let hello = ServerClientMessage.hello(ServerHello(revision: ServerProtocol.revision, minRevision: ServerProtocol.minRevision, client: ServerClientIdentity(
            kind: "desktop", platform: "macos", name: "Loopflow", version: "0.15.1")))
        #expect(try encoded(hello) == value("hello"))
        guard case .welcome(let welcome) = try message("welcome") else { Issue.record("Missing welcome"); return }
        #expect(welcome.clientID == "6f1c2d3e-4b5a-4c6d-8e7f-0a1b2c3d4e5f")
        #expect(welcome.revision == ServerProtocol.revision)
        #expect(welcome.serverRevision == ServerProtocol.revision)
        #expect(welcome.minRevision == ServerProtocol.minRevision)
        #expect(welcome.instance == "service-incarnation")
        #expect(welcome.executableSHA256.count == 64)
        #expect(welcome.limits.maxMessage == 1_048_576)
        #expect(welcome.limits.maxConnections == 64)
        guard case .object(let machine) = welcome.machine else { Issue.record("Missing Machine"); return }
        #expect(machine["label"] == .string("studio"))
    }

    @Test func negotiatesWithAServerAtTheMinimumRevision() throws {
        var greeting = try #require(JSONSerialization.jsonObject(with: fixture("welcome")) as? [String: Any])
        greeting["revision"] = ServerProtocol.minRevision
        greeting["server_revision"] = ServerProtocol.minRevision
        let line = try JSONSerialization.data(withJSONObject: greeting)
        guard case .welcome(let welcome) = try ServerMessage(line: line) else {
            Issue.record("Missing welcome")
            return
        }
        #expect(welcome.revision == ServerProtocol.minRevision)
    }

    @Test(arguments: ["status", "welcome"], [ServerProtocol.minRevision - 1])
    func rejectsEarlierGreetings(_ name: String, revision: Int) throws {
        var greeting = try #require(JSONSerialization.jsonObject(with: fixture(name)) as? [String: Any])
        greeting["revision"] = revision
        greeting["min_revision"] = revision
        if name == "welcome" { greeting["server_revision"] = revision }
        let line = try JSONSerialization.data(withJSONObject: greeting)
        do {
            _ = try ServerMessage(line: line)
            Issue.record("The earlier greeting must be refused")
        } catch let error as ServerError {
            #expect(error.code == .incompatible)
            #expect(error.failure.sentence?.contains("Update the selected Loopflow installation.") == true)
            #expect(error.failure.machine == nil)
        }
    }

    @Test func measuredReadsShareTheRustReceiptContract() throws {
        #expect(try encoded(.request(id: "measured", operation: .measuredRead(.machineLs), idempotencyKey: nil)) == value("performance_read"))
    }

    @Test func measuredWritesShareTheRustReceiptContract() throws {
        #expect(try encoded(.request(id: "measured-write", operation: .measuredWrite(.sessionRename(id: "session_5e55105e000040008000000000000001", name: "Focused work", work: nil, machine: nil)), idempotencyKey: nil)) == value("performance_write"))
    }

    @Test func readinessProbesWithoutHello() throws {
        #expect(try encoded(.status) == value("status_request"))
        #expect(try encoded(.readiness) == value("readiness_request"))
        guard case .readiness(let responder, let work) = try message("readiness") else {
            Issue.record("Missing readiness")
            return
        }
        #expect(responder.instance == "server-1")
        #expect(work.state == .ready)
        #expect(work.error == nil)
        guard case .status(let status) = try message("status") else { Issue.record("Missing status"); return }
        #expect(status.revision == ServerProtocol.revision)
        #expect(status.minRevision == ServerProtocol.minRevision)
        #expect(status.instance == "server-1")
        #expect(status.executableSHA256 == String(repeating: "a", count: 64))
        #expect(status.clients.map(\.id) == ["6f1c2d3e-4b5a-4c6d-8e7f-0a1b2c3d4e5f"])
        #expect(status.clients.first?.client == ServerClientIdentity(kind: "desktop", platform: "macos", name: "Loopflow", version: "0.15.1"))
        #expect(status.clients.first?.requests == 12)
    }

    @Test func errorsBranchOnTheirCode() {
        let unknown = ServerError(code: "outcome_unknown", failure: .machine("launch ended without a result"), data: .null)
        #expect(unknown.code == .outcomeUnknown)
        #expect(unknown.mayHaveHappened && !unknown.isDefiniteRefusal)
        #expect(FailureText(unknown) == .machine("launch ended without a result"))
        #expect(unknown.localizedDescription == FailureText(unknown).line)
        let busy = ServerError(code: "busy", failure: .sentence("too many connections"), data: .null)
        #expect(busy.code == .busy && busy.isDefiniteRefusal)
        let unfamiliar = ServerError(code: "throttled", failure: .sentence("later"), data: .null)
        #expect(unfamiliar.code == nil && !unfamiliar.isDefiniteRefusal)
    }

    @Test func uncertainAnswerKeepsTheServersGuidanceAndDiagnostic() throws {
        guard case .error("wu-1", let error) = try message("error_outcome_unknown") else {
            Issue.record("Missing uncertain answer")
            return
        }
        #expect(error.mayHaveHappened)
        #expect(FailureText(error) == .sentence("The request may have gone through. Inspect the affected work before retrying.",
                                               machine: "database is locked"))
        #expect(error.localizedDescription == "The request may have gone through. Inspect the affected work before retrying. database is locked")
    }

    @Test func checkoutMissingPreservesRepositoryAndGuidance() throws {
        guard case .error(let id, let error) = try message("error_checkout_missing") else {
            Issue.record("Missing checkout refusal")
            return
        }
        #expect(id == "run-1")
        let failure = error.failure
        #expect(failure.sentence?.contains("lf repo --relocate repo_30115cfb3a8ecb51494082029703a1fa") == true)
        #expect(failure.machine == nil)
        #expect(error.code == .notFound)
        #expect(!error.notStarted)
        #expect(!error.mayHaveHappened)
        #expect(error.localizedDescription == failure.sentence)
        #expect(error.revisions == nil)
        let repository = WorkId("repo_30115cfb3a8ecb51494082029703a1fa")
        let encoded = try JSONEncoder().encode(error.data)
        #expect(try JSONDecoder().decode(JSONValue.self, from: encoded) == .object([
            "reason": .string("checkout_missing"),
            "repository_id": .string(repository.rawValue),
            "machine_id": .null
        ]))
        #expect(error.checkoutRefusal == CheckoutRefusal(machine: nil, repository: repository, failure: failure))
    }

    @Test func checkoutRefusalTargetsOnlyTheMachineNamedInTheError() {
        let repository = WorkId("repo_30115cfb3a8ecb51494082029703a1fa")
        let machine = "home_00000000000000000000000000000002"
        var fields: [String: JSONValue] = [
            "reason": .string("checkout_missing"),
            "repository_id": .string(repository.rawValue)
        ]
        let older = ServerError(code: "not_found", failure: .sentence("Moved"), data: .object(fields))
        #expect(older.checkoutRefusal == CheckoutRefusal(machine: nil, repository: repository, failure: .sentence("Moved")))
        fields["machine_id"] = .string(machine)
        let peer = ServerError(code: "not_found", failure: .sentence("Moved"), data: .object(fields))
        #expect(peer.checkoutRefusal == CheckoutRefusal(machine: machine, repository: repository, failure: .sentence("Moved")))
        let unknown = ServerError(code: "outcome_unknown", failure: .sentence("Moved"), data: .object(fields))
        #expect(unknown.checkoutRefusal == nil)
    }

    @Test func onlyTheAgentSelectionRefusalOffersAChoice() throws {
        guard case .error(let id, let error) = try message("error_agent_selection") else {
            Issue.record("Missing agent selection error")
            return
        }
        #expect(id == "wc-1")
        #expect(error.needsAgentChoice)
        #expect(!error.mayHaveHappened)
        #expect(error.localizedDescription == error.failure.sentence)
        #expect(error.revisions == nil)
        #expect(!ServerError(code: "unavailable", failure: error.failure, data: .null).needsAgentChoice)
        #expect(!ServerError(code: "outcome_unknown", failure: error.failure, data: error.data).needsAgentChoice)
    }

    @Test func subscriptionsCarryTheirRequestId() throws {
        let request = ServerClientMessage.subscribe(id: "tasks-1", operation:
            .workLs(includeEnded: true), resume: "fixture-checkpoint")
        #expect(try encoded(request) == value("subscribe"))
        guard case .reading(let id, let checkpoint, let frame) = try answer("reading") else { Issue.record("Missing reading"); return }
        #expect(id == "tasks-1")
        #expect(checkpoint == "fixture-checkpoint")
        guard case .object(let fields) = frame else { Issue.record("Missing subscription frame"); return }
        #expect(fields["body"] == .null)
        #expect(fields["unavailable"] == .string("repository is unavailable"))
        #expect(try encoded(.mark(id: "tasks-1", mark: 3)) == value("mark"))
        #expect(try encoded(.cancel(id: "tasks-1")) == value("cancel"))
    }

    @Test func writesAnswerWithTheRevisionsTheyAdvanced() throws {
        guard case .response(_, _, _, let revisions) = try message("response") else { Issue.record("Missing response"); return }
        #expect(revisions == Revisions(["sessions": 41]))
        guard case .error(_, let partly) = try message("error_written") else { Issue.record("Missing error"); return }
        #expect(partly.revisions == Revisions(["planning": 13]))
        guard case .error(_, let refused) = try message("not_found") else { Issue.record("Missing error"); return }
        #expect(refused.revisions == nil)
        guard case .reading(_, _, let frame) = try message("reading") else { Issue.record("Missing reading"); return }
        struct Frame: Decodable { let read_at: Revisions? }
        #expect(try frame.decode(Frame.self).read_at?.domains["task_updates"] == 5)
    }

    @Test func commandTraceAndHeldTerminalShareRustFixtures() throws {
        guard case .response(let id, let trace, .object(let renamed)) = try answer("response") else {
            Issue.record("Missing response"); return
        }
        #expect(id == "rename-1")
        #expect(trace == "85c31c1e-850c-4821-878d-55527b6dba46")
        #expect(renamed["title"] == .string("Served name"))
        let terminal = "7c1d9a40-e5b2-4f6a-8d3e-2b1c0f9a8e7d"
        guard case .response(_, _, .object(let issued)) = try answer("attached"),
              case .string(let attached)? = issued["terminal_id"], case .string(let ticket)? = issued["ticket"] else {
            Issue.record("Missing ticket"); return
        }
        #expect(attached == terminal)
        #expect(issued["expires_in_ms"] == .integer(60000))
        let attach = ServerClientMessage.request(id: "terminal-1", operation: .sessionAttach(
            session: "session_5e55105e000040008000000000000001", task: nil), idempotencyKey: nil)
        #expect(try encoded(attach) == value("attach"))
        // The bridge presents the ticket on a connection of its own.
        #expect(try encoded(.attach(ticket: ticket)) == value("attach_ticket"))
        // A held terminal outlives server restarts and is named by its terminal.
        guard case .bridged(let held) = try message("bridged") else { Issue.record("Missing bridge"); return }
        #expect(held == terminal)
    }

    @Test func ticketsAdmitTerminalAndBulkConnections() throws {
        guard case .response("terminal-1", _, let result) = try answer("ticket_reply"),
              case .string(let ticket) = result["ticket"] else {
            Issue.record("Missing ticket"); return
        }
        #expect(ticket == "f06b5872-b113-47e5-be82-4320e33d7a3d")
        #expect(try encoded(.attach(ticket: ticket)) == value("ticket"))
        #expect(try encoded(.request(id: "save-1", operation: .requestUpload(bytes: 2_097_152), idempotencyKey: nil)) == value("upload"))
        guard case .bulk(let id, let bulkTicket, let bytes) = try message("bulk") else { Issue.record("Missing bulk"); return }
        #expect(id == "file-1")
        #expect(bulkTicket == ticket)
        #expect(bytes == 2_097_152)
        guard case .admitted = try message("admitted") else { Issue.record("Missing admitted"); return }
    }

    @Test func sessionStartupProgressUsesTheSharedFixture() throws {
        guard case .progress(let id, let step) = try message("session_progress") else {
            Issue.record("Missing startup progress"); return
        }
        #expect(id == "open-1")
        #expect(step == "Preparing claude")
    }

    @Test func takeOverNeedsACompleteRefusalForTheRequestedSession() throws {
        guard case .error("open-1", let error) = try message("error_take_over_required"),
              case .object(let data) = error.data,
              case .string(let session) = try value("session_open")["operation"]["session_id"] else {
            Issue.record("Missing Session refusal")
            return
        }
        let offer = try #require(error.takeOverRefusal(for: session))
        #expect(offer.summary == "This Session is running in another terminal.")
        #expect(offer.cost == "Taking over stops the client there. Unsent text there will be lost.")
        #expect(error.takeOverRefusal(for: "another-session") == nil)
        let unknown = ServerError(code: "outcome_unknown", failure: error.failure, data: error.data)
        #expect(unknown.takeOverRefusal(for: session) == nil)
        for key in ["reason", "session_id", "summary", "cost"] {
            var partial = data
            partial.removeValue(forKey: key)
            let incomplete = ServerError(code: "conflict", failure: error.failure, data: .object(partial))
            #expect(incomplete.takeOverRefusal(for: session) == nil)
        }
    }

    @Test func mobileOperationsUseTheSharedFixtures() throws {
        func open(_ work: WorkId?) throws -> JSONValue {
            try encoded(.request(id: "open-1", operation: .sessionOpen(
                session: "session_5e55105e000040008000000000000001", request: "3f2a7c1e-9b4d-4e8a-a1c6-5d0e7f9b2c34",
                rows: 40, cols: 60, task: work, machine: nil, takeOver: false), idempotencyKey: nil))
        }
        #expect(try open(WorkId("task_00000000000000000000000000000001")) == value("session_open"))
        guard case .object(let operation) = try open(nil)["operation"] else {
            Issue.record("Missing session.open operation")
            return
        }
        #expect(operation["work_id"] == .null)
    }

    @Test func plainRequestsMatchTheSharedFixtures() throws {
        let personal = JSONValue.object(["kind": .string("personal_global")])
        let wave = JSONValue.object(["kind": .string("personal_wave"), "repo": .string("/project"), "wave": .string("product")])
        let session = "session_00000000000040008000000000000000"
        let directory = "/Users/test/code/loopflow"
        let operations: [(String, ServerOperation)] = [
            ("config_catalog", .config(.configCatalog)),
            ("config_unset", .config(.configUnset(destination: personal, key: "key"))),
            ("config_edit", .config(.configEdit(destination: personal, key: "key", expected: [], change: .set("value")))),
            ("config_theme", .config(.configTheme(value: nil))),
            ("config_scope", .read(.configScope(directory: directory, workId: nil, target: .general))),
            ("config_preview", .config(.configPreview(destination: personal, key: "key", expected: [], change: .set("value")))),
            ("config_promote", .config(.configPromote(destination: wave, key: "context.diff", work: nil, action: .preview))),
            ("creation_get", .read(.creationGet(requestID: "creation-1", task: nil, machine: nil))),
            ("machine_doctor", .read(.machineDoctor)),
            ("machine_file_access", .read(.machineFileAccess)),
            ("machine_ls", .read(.machineLs)),
            ("repo_path", .read(.repoPath(id: WorkId("repo_00000000000040008000000000000001")))),
            ("repo_tracker", .read(.repoTracker(directory: directory))),
            ("work_link_resolve", .read(.workLinkResolve(directory: directory, url: "url"))),
            ("workspace_ls", .read(.workspaceLs())),
            ("workspace_files_ls", .read(.workspaceFilesLs(WorkspaceId(rawValue: "ws_00000000000000000000000000000001"),
                                                             machine: nil, path: "src/lib.rs", cursor: nil, showIgnored: false))),
            ("workspace_files_watch", .read(.workspaceFilesWatch(WorkspaceId(rawValue: "ws_00000000000000000000000000000001"), machine: nil))),
            ("workspace_shell_start", .workspaceShellStart(WorkspaceId(rawValue: "ws_00000000000000000000000000000001"),
                                                           machine: nil, shellID: "one", rows: 1, cols: 1)),
            ("workspace_shell_close", .workspaceShellClose(WorkspaceId(rawValue: "ws_00000000000000000000000000000001"),
                                                           machine: nil, shellID: "one")),
            ("workspace_shell_attach", .workspaceShellAttach(WorkspaceId(rawValue: "ws_00000000000000000000000000000001"),
                                                             machine: nil, shellID: "one")),
            ("workspace_shell_close", .workspaceShellClose(WorkspaceId(rawValue: "ws_00000000000000000000000000000001"),
                                                            machine: nil, shellID: "one")),
            ("session_bind", .command(.sessionBind(id: session, target: WorkId("task"), preview: false, work: nil, machine: nil))),
            ("session_rename", .command(.sessionRename(id: session, name: "name", work: nil, machine: nil))),
        ]
        #expect(try encoded(.request(id: "config-show-1", operation: .read(
            .configShow(directory: "/repo", skill: nil, flow: "code", step: nil)), idempotencyKey: nil)) == value("config_show"))
        for (name, operation) in operations {
            let request = ServerClientMessage.request(id: name, operation: operation, idempotencyKey: nil)
            #expect(try encoded(request) == value(name), "\(name)")
        }
    }


    @Test func configurationUsesTheSharedDestinationContract() throws {
        let set = ConfigOperation.configSet(destination: .object(["kind": .string("personal_global")]), key: "theme", value: "Hearth")
        #expect(try encoded(.request(id: "config-1", operation: .config(set), idempotencyKey: nil)) == value("configuration"))
    }

    @Test func configurationEncodingsKeepTheirKindsAndFields() throws {
        let destination = JSONValue.object(["kind": .string("personal_global")])
        let operations: [(ConfigOperation, String)] = [
            (.configCatalog, #"{"kind":"config.catalog"}"#),
            (.configUnset(destination: destination, key: "theme"),
             #"{"kind":"config.unset","destination":{"kind":"personal_global"},"key":"theme"}"#),
            (.configPrefer(destination: destination, skill: "implement", agent: nil),
             #"{"kind":"config.prefer","destination":{"kind":"personal_global"},"skill":"implement","agent":null}"#),
            (.configTheme(value: nil), #"{"kind":"config.theme","value":null}"#),
            (.configTheme(value: "Hearth"), #"{"kind":"config.theme","value":"Hearth"}"#),
        ]
        for (operation, json) in operations {
            let encoded = try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(operation))
            #expect(try encoded == JSONDecoder().decode(JSONValue.self, from: Data(json.utf8)))
        }
    }


    @Test func workReadAndRunAdmissionMatchTheRustRequests() throws {
        let work = WorkId("task_00000000000040008000000000000001")
        let read = ServerClientMessage.request(id: "wg-1", operation: .read(
            .workShow(work: work)), idempotencyKey: nil)
        let request = RunAdmitRequest(creationId: "req-1", workId: work, machine: nil,
                                      flow: .named(name: "deliver"), from: nil, agent: nil, approve: false)
        let write = ServerClientMessage.request(id: "run-1", operation: .command(.runAdmit(request)),
                                                idempotencyKey: nil)
        #expect(try encoded(read) == value("work_show"))
        #expect(try encoded(write) == value("run_admit"))
        let flow = "- cmd: help task\n- checkpoint: review\n"
        let ephemeral = ServedWrite.runAdmit(RunAdmitRequest(creationId: "req-2", workId: work, machine: nil,
            flow: .inline(yaml: flow), from: nil, agent: nil, approve: false))
        var inline = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(ephemeral)) as? [String: Any])
        inline.removeValue(forKey: "kind")
        let decoded = try JSONDecoder().decode(RunAdmitRequest.self, from: JSONSerialization.data(withJSONObject: inline))
        #expect(decoded.flow == .inline(yaml: flow))
    }


    @Test func workCreationCarriesItsIdentityInTheBody() throws {
        let write = ServedWrite.workCreate(creationID: "00000000-0000-4000-8000-000000000002",
            parent: WorkId("repo_00000000000040008000000000000003"), title: nil, request: "Fix the retry test",
            flow: nil, session: nil, run: false, follows: nil)
        #expect(try encoded(.request(id: "create-2", operation: .command(write), idempotencyKey: nil))
            == value("work_create"))
    }

    @Test func workWritesNameTheWorkAlone() throws {
        let work = WorkId("task_00000000000040008000000000000001")
        let writes: [(String, ServedWrite)] = [
            ("work_complete", .workComplete(work: work, children: nil)),
            ("work_reopen", .workReopen(work: work)),
            ("work_move", .workMove(work: work, machine: "home_00000000000000000000000000000002")),
            ("work_abandon", .workAbandon(work: work, children: nil)),
            ("work_claim", .workClaim(work: work)),
            ("work_unassign", .workUnassign(work: work)),
        ]
        for (name, write) in writes {
            #expect(try encoded(.request(id: name, operation: .command(write), idempotencyKey: name)) == value(name), "\(name)")
        }
    }

    @Test func localWritesShareTheRustWriteContract() throws {
        let writes: [(String, String, ServedWrite)] = [
            ("session_status", "status-1", .sessionStatus(
                id: "session_5e55105e000040008000000000000001", terminal: "pane-1",
                agentProcess: "5e55105e-0000-4000-8000-000000000007", stream: "5e55105e-0000-4000-8000-000000000008",
                sequence: 1, records: ProgramStatusRecords(seen: true, records: [
                    ProgramStatusReport(state: .blocked, id: nil, kind: .question, progress: nil, app: nil,
                                        title: nil, msg: "Proceed?")]))),
            ("skill_run", "skill-1", .skillRun(directory: "/repo", name: "debug", message: nil, agent: nil)),
        ]
        for (name, id, write) in writes {
            do {
                #expect(try encoded(.request(id: id, operation: .command(write), idempotencyKey: nil)) == value(name), "\(name)")
            } catch { Issue.record("\(name): \(error)") }
        }
        let list = ServerClientMessage.request(id: "list-1", operation: .read(.skillLs(directory: "/repo", path: [])), idempotencyKey: nil)
        #expect(try encoded(list) == value("skill_list"))
        guard case .response(_, _, .array(let entries)) = try answer("skill_entries") else {
            Issue.record("Missing skill.list result"); return
        }
        #expect(entries.count == 4)
        // Repository skills report their builtin relation and any `extends:` target.
        let marks = entries.map { entry -> JSONValue? in
            if case .object(let fields) = entry { return fields["builtin"] }
            return nil
        }
        #expect(marks == [.null, .string("extends"), .null, .null])
        let parents = entries.map { entry -> JSONValue? in
            if case .object(let fields) = entry { return fields["extends"] }
            return nil
        }
        #expect(parents == [.null, .string("lf:qa"), .string("implement"), .null])
    }

    @Test func subscriptionEndedDecodesItsID() throws {
        guard case .ended(let id) = try message("ended") else { Issue.record("Missing ended"); return }
        #expect(id == "wait-1")
    }

    @Test func connectionErrorsHaveNoRequestId() throws {
        guard case .error(nil, let error) = try message("error") else { Issue.record("Missing error"); return }
        #expect(error.code == .incompatible)
        #expect(error.failure.sentence?.contains("update the selected installation") == true)
        #expect(error.failure.machine == nil)
        #expect(error.data["update"] == .string("server"))
        guard case .error("view-1", let missing) = try message("not_found") else {
            Issue.record("Missing not_found"); return
        }
        #expect(missing.code == .notFound)
        #expect(missing.data["expression"] == .string("task:INF-404"))
    }

    @Test func theMirrorSpeaksTheDescribedRevision() throws {
        let schema = try schema()
        #expect(schema["x-revision"] as? Int == ServerProtocol.revision)
        #expect(schema["x-min-revision"] as? Int == ServerProtocol.minRevision)
    }

    @Test func carriesPlanningAndExecutionAnswers() throws {
        guard case .response("work-tree-1", _, let tree, _) = try message("work_tree_result"),
              case .response("attend-1", _, let attended, let revisions) = try message("work_attended"),
              case .response("machines-state-1", _, let machines, _) = try message("machines_stated") else {
            Issue.record("Missing Work tree, watch, or Machine answer")
            return
        }
        let works = try tree.decode(WorkList.self)
        #expect(works.works.last?.parentId == works.works.first?.id)
        let attendance = try attended.decode(WorkAttendance.self)
        #expect(attendance.execution.attended && attendance.execution.status == .idle)
        #expect(revisions == Revisions(["planning": 4]))
        let fleet = try machines.decode(FleetState.self)
        #expect(fleet.setAside == .unknown(sentence: "No reading from Mini (unreachable: Machine did not answer)"))
        let first = try #require(fleet.machines.first)
        #expect(first.machine == "home_00000000000000000000000000000002")
        guard case .live(let state) = first.reading else {
            Issue.record("Missing live Machine reading")
            return
        }
        #expect(state.observedAt.rawValue == 1796507000)
    }

    @Test func runStepsKeepEachKindOfEvidenceApart() throws {
        guard case .response("run-1", _, let answer, _) = try message("run_got") else {
            Issue.record("Missing Run answer")
            return
        }
        let steps = try answer.decode(Run.self).steps
        #expect(steps.map(\.exitCode) == [0, 2, nil, nil])
        #expect(steps.map(\.error) == [nil, nil, "The harness did not start.", nil])
    }

    @Test func workOperationsMatchTheWire() throws {
        let work = WorkId("task_00000000000040008000000000000001")
        let machine = "home_00000000000000000000000000000002"
        let reply = CheckpointReplyRequest(runStepId: RunStepId(rawValue: "step_00000000000000000000000000000001"),
                                           generation: 2, value: "continue", reason: nil)
        let samples: [(String, String, ServerOperation)] = [
            ("machines_state_request", "machines-state-1", .read(.machinesState())),
            ("work_ls", "work-tree-1", .read(.workLs(root: WorkId("repo_00000000000000000000000000000002"), depth: 1))),
            ("run_ls", "run_ls", .read(.runLs(work: nil, machine: nil, after: nil, limit: 1))),
            ("run_show", "run-1", .read(.runShow(RunId(rawValue: "run_00000000000000000000000000000001"), work: nil))),
            ("usage_report", "usage-1", .read(.usageReport(work: nil, from: "2026-12-01", before: "2026-12-08"))),
            ("session_ls", "session_ls", .read(.sessionLs(work: nil, headless: false, machine: nil, limit: 1))),
            ("run_continue", "run-continue-1", .command(.runContinue(
                work: WorkId("00000000-0000-4000-8000-000000000004"), from: "implement"))),
            ("session_show", "session-get-1", .read(.sessionShow(session: "session_5e55105e000040008000000000000001", task: nil))),
            ("steer_preview", "steer-preview-1", .steerPreview(target: .work(workId: work))),
            ("steer_retract", "retract-1", .command(.steerRetract(steer: "9d2b7c3e-5a41-4f0e-8c6d-1b2a3c4d5e6f", task: nil))),
            ("run_answer", "reply-1", .command(.runAnswer(work: work, reply: reply, machine: machine))),
            ("checkpoint_get", "checkpoint-get-1", .read(.checkpointGet(runStepId: reply.runStepId, generation: reply.generation, work: work, machine: machine))),
        ]
        for (name, id, operation) in samples {
            #expect(try encoded(.request(id: id, operation: operation, idempotencyKey: nil)) == value(name))
        }
        #expect(try encoded(.request(id: "attend-1", operation: .command(.workAttend(work: work, attended: true, machine: nil)),
                                     idempotencyKey: "attend-6f1c")) == value("work_attend"))
        #expect(try encoded(.request(id: "auto-1", operation: .command(.workAuto(
            work: work, auto: false, reason: "Taking the merge back.", machine: nil)),
                                     idempotencyKey: "auto-6f1c")) == value("work_auto"))
        guard case .response("auto-1", _, let automated, _) = try message("work_auto_answered") else {
            Issue.record("Missing work.auto answer")
            return
        }
        let change = try automated.decode(WorkAutoChange.self)
        #expect(change.wasOn && !change.execution.auto)

        let schema = try schema()
        let reads = try arms("Read", tag: "kind", of: schema)
        let writes = try arms("Write", tag: "kind", of: schema)
        for read in [ServedRead.workLs(), .workspaceLs(), .sessionShow(session: "session_fixture", task: nil),
                     .configExplain(destination: .object(["kind": .string("personal_global")]), key: "skill.implement.agent")] {
            let request = try encoded(.request(id: "read", operation: .read(read), idempotencyKey: nil))
            guard case .object(let operation) = request["operation"], case .string(let kind) = operation["kind"] else {
                Issue.record("Missing read kind")
                continue
            }
            #expect(reads[kind] == Set(operation.keys).subtracting(["kind"]))
        }
        let settings = JSONValue.object(["kind": .string("work"),
                                         "work_id": .string("task_00000000000040008000000000000001")])
        for (read, fixture) in [(ServedRead.configExplain(destination: settings, key: "skill.debug.agent"), "config_explain"),
                                (.configRoutes(destination: settings), "config_routes"),
                                (.flowLs(directory: "/repo"), "flow_ls")] {
            #expect(try encoded(.request(id: "\(fixture.replacingOccurrences(of: "_", with: "-"))-1",
                                         operation: .read(read), idempotencyKey: nil)) == value(fixture))
        }
        let prefer = ConfigOperation.configPrefer(destination: settings, skill: "implement", agent: "codex")
        #expect(try encoded(.request(id: "config-prefer-1", operation: .config(prefer), idempotencyKey: nil))
                == value("config_prefer"))
        #expect(try encoded(.request(id: "flow-customize-1",
                                     operation: .command(.flowCustomize(directory: "/repo", name: "code")),
                                     idempotencyKey: nil)) == value("flow_customize"))

        // The shared workspace_sync fixture previews, while Desktop starts the sync.
        let sync = try encoded(.request(id: "sync-1", operation: .command(.workspaceSync(workspace: "ws_00000000000040008000000000000001")),
                                        idempotencyKey: nil))
        let preview = try value("workspace_sync")
        guard case .object(let operation) = sync["operation"], case .object(var previewFields) = preview["operation"] else {
            Issue.record("Missing sync operation")
            return
        }
        #expect(writes["workspace.sync"] == Set(operation.keys).subtracting(["kind"]))
        previewFields["preview"] = .bool(false)
        #expect(operation == previewFields)

        guard case .response(_, _, let readers, _) = try message("steer_previewed"),
              case .response(_, _, let retraction, _) = try message("steer_retracted") else {
            Issue.record("Missing steer responses")
            return
        }
        let previewed = try readers.decode(SteerReaders.self)
        #expect(previewed.sessions.count == 1)
        #expect(try RawJSON(JSONEncoder().encode(previewed)).decode(JSONValue.self) == readers.decode(JSONValue.self))
        let retracted = try retraction.decode(SteerRetraction.self)
        #expect(retracted == .retracted(at: 1796515200))
        #expect(try RawJSON(JSONEncoder().encode(retracted)).decode(JSONValue.self) == retraction.decode(JSONValue.self))
    }

    /// Operation kinds Swift encodes must appear in the Rust schema.
    /// Tagged cases also match the described name and fields.
    @Test func everyEncodedOperationIsTheDescribedOperation() throws {
        let schema = try schema()
        let described = try ["ServerOperation", "Read", "Write", "MeasuredOperation"].reduce(into: [String: Set<String>]()) { all, definition in
            all.merge(try arms(definition, tag: "kind", of: schema)) { first, _ in first }
        }
        let protocolSource = try source("swift/Loopflow/Services/ServerProtocol.swift")
        let (tagged, direct) = try encodedOperations(in: protocolSource)
        for (caseName, kind, fields) in tagged {
            let words = kind.split { $0 == "." || $0 == "_" }
            let name = String(try #require(words.first)) + words.dropFirst().map { $0.capitalized }.joined()
            #expect(caseName == name, "\(kind) must be named \(name) in Swift")
            #expect(described[kind] == fields, "\(kind): `lf server describe --json` has \(described[kind].map { $0.sorted() } ?? []), Swift encodes \(fields.sorted())")
        }
        for kind in direct {
            #expect(described[kind] != nil, "\(kind) is not an operation in `lf server describe --json`")
        }
        for groups in try matches(#""([a-z]+(?:\.[a-z_]+)+)""#, in: protocolSource) {
            let kind = try #require(groups[1])
            #expect(described[kind] != nil, "\(kind) is not in `lf server describe --json`")
        }
    }

    /// Check the client fixtures Swift can send and decode every server envelope.
    @Test func everyFixtureSwiftSendsIsEncodedHere() throws {
        let client = try arms("ClientMessage", tag: "type", of: schema())
        let protocolSource = try source("swift/Loopflow/Services/ServerProtocol.swift")
        let (tagged, direct) = try encodedOperations(in: protocolSource)
        let encodedKinds = direct.union(tagged.map(\.kind))
        let tests = try source("swift/LoopflowTests/ServerProtocolTests.swift")
        for url in try FileManager.default.contentsOfDirectory(at: fixtures, includingPropertiesForKeys: nil) {
            let name = url.deletingPathExtension().lastPathComponent
            let data = try Data(contentsOf: url)
            let object = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
            let type = try #require(object["type"] as? String)
            if client[type] == Set(object.keys).subtracting(["type"]) {
                // Only another Machine's lf sends `peer_*` frames.
                if type.hasPrefix("peer_") { continue }
                if let operation = object["operation"] as? [String: Any],
                   let kind = operation["kind"] as? String, !encodedKinds.contains(kind) { continue }
                let encodedHere = tests.contains("\"\(name)\"")
                #expect(encodedHere, "No test here encodes the client fixture \(name)")
            } else {
                #expect(throws: Never.self, "\(name)") { try ServerMessage(line: data) }
            }
        }
    }

    @Test func missingRequiredFieldsDoNotBecomeDefaults() {
        #expect {
            try ServerMessage(line: Data(#"{"type":"reading","id":"x","frame":{}}"#.utf8))
        } throws: { error in
            FailureText(error) == .sentence("Update the client. The server omitted this field", machine: "resume")
        }
        #expect(throws: (any Error).self) {
            try ServerMessage(line: Data(#"{"type":"welcome","revision":5}"#.utf8))
        }
        #expect(throws: (any Error).self) {
            try ServerMessage(line: Data(#"{"type":"response","id":"x","result":{"kind":"bootstrap"}}"#.utf8))
        }
        #expect(throws: (any Error).self) {
            try ServerMessage(line: Data(#"{"type":"bridged"}"#.utf8))
        }
    }

    @Test(arguments: ["sentence", "machine", "id"])
    func errorFieldsAreRequiredNullableStrings(_ key: String) throws {
        var frame = try #require(JSONSerialization.jsonObject(with: fixture("error_outcome_unknown")) as? [String: Any])
        frame[key] = nil
        #expect {
            try ServerMessage(line: JSONSerialization.data(withJSONObject: frame))
        } throws: { error in
            FailureText(error) == .sentence("Update the client. The server omitted this field", machine: key)
        }
        frame[key] = 42
        #expect {
            try ServerMessage(line: JSONSerialization.data(withJSONObject: frame))
        } throws: { error in
            FailureText(error) == .sentence("Update the client. This server field must be a string", machine: key)
        }
    }

    @Test func errorsRequireAtLeastOneTextField() {
        #expect {
            try ServerMessage(line: Data(#"{"type":"error","id":null,"code":"invalid","sentence":null,"machine":null,"data":null,"revisions":null}"#.utf8))
        } throws: { error in
            FailureText(error) == .sentence("Update the client. The server omitted this field", machine: "sentence")
        }
    }
}
