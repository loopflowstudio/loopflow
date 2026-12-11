// Exercise registry decoding through injected requests and CLI calls.

import Foundation
import Testing
@testable import Loopflow

@Suite("RegistryQuery")
struct RegistryQueryTests {
    @Test func repositoryPathPreservesCheckoutWhitespace() async throws {
        let path = "/src/checkout "
        let cli = RegistryQuery { _, _ in path + "\n" }
        let server = RegistryQuery(serve: { _ in
            ReadOutput(RawJSON(try JSONEncoder().encode(path)))
        }) { _, _ in throw RegistryQueryError("Unexpected CLI invocation") }

        #expect(try await cli.repositoryPath(id: "repo") == path)
        #expect(try await server.repositoryPath(id: "repo") == path)
    }

    @Test func sessionLiveTailSubscriptionCarriesAnExplicitMachinePin() throws {
        let session = "session_00000000000000000000000000000001"
        let task = "LOO-12"
        let machine = "home_studio"
        let query = RegistryQuery(subscribeRead: { read in
            #expect(read == .sessionLiveTail(session: session, task: task, machine: machine))
            return LineSubscription(lines: AsyncThrowingStream { $0.finish() }, checkpoint: { _ in },
                                    cancel: {}, unreadable: { nil })
        }) { _, _ in throw RegistryQueryError("Unexpected CLI invocation") }

        _ = try query.subscribeSessionLiveTail(session: session, task: task, machine: machine)
    }

    @Test func sessionTranscriptUsesTypedReadsAndSubscribesOnlyToTheTail() async throws {
        let id = "session_00000000000000000000000000000001"
        let task = "task_00000000000000000000000000000001"
        let fixture = try loadFixture("session_transcript.json")
        let pageData = try JSONSerialization.data(withJSONObject: #require((fixture["pages"] as? [Any])?[1]))
        let chunkData = try JSONSerialization.data(withJSONObject: #require((fixture["chunks"] as? [Any])?.last))
        let tail = ServedRead.sessionTranscript(id: id, task: task, before: nil)
        let pinned = ServedRead.sessionTranscript(id: id, task: task, before: nil, machine: "home_studio")
        let wire = try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(pinned))
        #expect(wire == .object(["kind": .string("session.transcript"), "session_id": .string(id),
                                 "work_id": .string(task), "before": .null, "machine": .string("home_studio")]))
        #expect(pinned.argv == ["--machine", "home_studio", "--work", task, "session", "transcript", id, "--json"])
        let earlier = ServedRead.sessionTranscript(id: id, task: task, before: "v1:older")
        let more = ServedRead.sessionTranscriptChunk(id: id, task: task, more: "v1:next")
        #expect(tail.argv == ["--work", task, "session", "transcript", id, "--json"])
        #expect(earlier.argv == ["--work", task, "session", "transcript", id, "--json", "--before", "v1:older"])
        #expect(more.argv == ["--work", task, "session", "transcript", id, "--json", "--more", "v1:next"])
        let query = RegistryQuery(serve: { read in
            if read == earlier { return ReadOutput(RawJSON(pageData)) }
            if read == more { return ReadOutput(RawJSON(chunkData)) }
            throw RegistryQueryError("Unexpected one-shot read")
        }, subscribeRead: { read in
            #expect(read == tail)
            let lines = AsyncThrowingStream<Data, any Error> { continuation in
                let body = String(decoding: pageData, as: UTF8.self)
                continuation.yield(Data("{\"answers\":null,\"unavailable\":null,\"body\":\(body),\"read_at\":null}".utf8))
                continuation.yield(Data(#"{"answers":null,"unavailable":"store unavailable","body":null,"read_at":null}"#.utf8))
                continuation.finish()
            }
            return LineSubscription(lines: lines, checkpoint: { _ in }, cancel: {}, unreadable: { nil })
        }) { _, _ in throw RegistryQueryError("Unexpected CLI invocation") }
        let page = try await query.sessionTranscript(id: id, task: task, before: "v1:older")
        #expect(page.conversation?.agentSessionId.rawValue == "0199a213")
        let chunk = try await query.sessionTranscriptChunk(id: id, task: task, more: "v1:next")
        #expect(chunk.text == "🦊")
        #expect(chunk.more == nil)

        let subscription = try query.subscribeSessionTranscript(id: id, task: task)
        var lines = subscription.lines.makeAsyncIterator()
        let live = try JSONDecoder().decode(SubscriptionFrame<SessionTranscriptPage>.self, from: #require(await lines.next()))
        #expect(live.body == page)
        let unavailable = try JSONDecoder().decode(SubscriptionFrame<SessionTranscriptPage>.self, from: #require(await lines.next()))
        #expect(unavailable.body == nil)
        #expect(unavailable.unavailable == "store unavailable")
    }

    @Test func steerUsesTheIdempotentWriteAndReadsDeliverySeparately() async throws {
        let receipt = RawJSON(try loadFixtureData("task_steer_receipt.json"))
        let reading = try loadSteerReading()
        let expected = try reading.decode(Steer.self)
        let revisions = Revisions(["planning": 12])
        let task = "MTG-419"
        let write = ServedWrite.steerSend(target: .session(sessionId: "session_1"), body: "Check", delivery: .afterTurn, work: task)
        let steerID = "11111111-1111-4111-8111-111111111111"
        let query = RegistryQuery(serve: { read in
            if read == .steerGet(steer: steerID, task: nil) {
                return ReadOutput(RawJSON(Data("null".utf8)))
            }
            #expect(read == .steerGet(steer: steerID, task: task))
            return ReadOutput(reading)
        }, change: { change, requestID in
            #expect(change == write)
            #expect(requestID == "request-1")
            return ServerAnswer(result: receipt, revisions: revisions)
        }, subscribeRead: { read in
            #expect(read == .steerGet(steer: steerID, task: nil))
            let (lines, output) = AsyncThrowingStream<Data, any Error>.makeStream()
            output.finish()
            return LineSubscription(lines: lines, checkpoint: { _ in }, cancel: {}, unreadable: { nil })
        }) { _, _ in
            Issue.record("Steering should never fall back to the CLI")
            throw RegistryQueryError("Unexpected CLI invocation")
        }

        let saved = try await query.steerSession(session: "session_1", task: task, message: "Check",
                                                 delivery: .afterTurn, requestID: "request-1")
        #expect(saved.identifier == "MTG-419")
        #expect(saved.delivery.runsOn?.label == "mini")
        #expect(try await query.change(write, requestID: "request-1") == revisions)
        #expect(try await query.steer(steerID: saved.steerID, task: task) == expected)
        #expect(try await query.steer(steerID: saved.steerID, task: nil) == nil)
        let subscription = try query.subscribeSteer(steerID: saved.steerID, task: nil)
        await subscription.cancel()
    }

    @Test func steerDoesNotChooseAnotherRouteWithoutAServer() async {
        let cli = RegistryQuery { _, _ in
            Issue.record("Steering should never run the CLI")
            return ""
        }
        await #expect(throws: RegistryQueryError.self) {
            try await cli.steerSession(session: "session_1", task: nil, message: "Check",
                                       delivery: .immediate, requestID: "request-1")
        }
        await #expect(throws: RegistryQueryError.self) { try await cli.steer(steerID: "steer-1", task: nil) }
        #expect(throws: RegistryQueryError.self) { try cli.subscribeSteer(steerID: "steer-1", task: nil) }
    }

    @Test("Settings reads keep their skill selector")
    func settingsInspection() throws {
        let scope = ServedRead.configScope(directory: "/r", workId: WorkId("product"), target: .skill("review"))
        #expect(scope.argv == ["--work", "product", "config", "scope", "--json", "--skill", "review"])
    }

    @Test("Skill fallbacks use the explicit run verb and preserve literal input")
    func skillRunFallback() {
        let run = ServedWrite.skillRun(directory: "/r", name: "review", message: "--json", agent: "codex")
        #expect(run.argv == ["--batch", "--agent", "codex", "skill", "run", "review", "--", "--json"])
        let named = ServedWrite.skillRun(directory: "/r", name: "-review", message: nil, agent: nil)
        #expect(named.argv == ["--batch", "skill", "run", "--", "-review"])
    }

    @Test("The Workspace list falls back to the local worktree listing")
    func workspaceListFallback() {
        #expect(ServedRead.workspaceLs().argv == ["worktree", "ls", "--json"])
    }

    /// The JSON `read::tests::desktop_encodings_name_their_reads` decodes in Rust.
    @Test("Served reads encode as Rust's Read")
    func servedReadEncodings() throws {
        func object(_ value: some Encodable) throws -> NSDictionary {
            try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(value)) as? NSDictionary)
        }
        func object(_ json: String) throws -> NSDictionary {
            try #require(JSONSerialization.jsonObject(with: Data(json.utf8)) as? NSDictionary)
        }
        let receipt = ServedRead.creationGet(requestID: "reset", task: "LOO-1")
        #expect(try object(receipt) == object(#"{"kind":"creation.get","creation_id":"reset","work_id":"LOO-1","machine":null}"#))
        #expect(receipt.argv == ["server", "receipt", "reset", "--task", "LOO-1", "--json"])
        let pinned = ServedRead.creationGet(requestID: "reset", task: nil, machine: "home_origin")
        #expect(try object(pinned) == object(#"{"kind":"creation.get","creation_id":"reset","work_id":null,"machine":"home_origin"}"#))
        #expect(pinned.argv == ["server", "receipt", "reset", "--origin-machine", "home_origin", "--json"])
        #expect(try object(ServedRead.creationGet(requestID: "new", task: nil))
            == object(#"{"kind":"creation.get","creation_id":"new","work_id":null,"machine":null}"#))
    }

    /// The JSON `write::tests::desktop_encodings_name_their_writes` decodes in Rust.

    @Test("lf doctor decodes every check")
    func doctorDecodes() async throws {
        let json = """
        {
          "checks": [
            {
              "name": "store",
              "status": "ok",
              "detail": "selected database is compatible with this build"
            }
          ]
        }
        """
        let query = RegistryQuery { args, _ in
            #expect(args == ["machine", "doctor", "--json"])
            return json
        }

        let report = try await query.doctor()
        #expect(report.checks[0].name == "store")
        #expect(report.checks[0].status == "ok")
    }

    @Test("A failed Wave inventory request surfaces its error")
    func failedQueryThrows() async {
        let query = RegistryQuery(serve: { read in
            #expect(read == .workLs(includeEnded: true))
            throw RegistryQueryError("Work list unavailable")
        }) { _, _ in throw RegistryQueryError("Unexpected CLI invocation") }
        await #expect {
            _ = try await query.works()
        } throws: { error in
            error.localizedDescription == "Work list unavailable"
        }
    }
}

private func workActivityFixtureURL(sourceFile: String = #filePath) -> URL {
    URL(fileURLWithPath: sourceFile)
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .appendingPathComponent("tests/fixtures/dto/work_activity_snapshot.json")
}

private func sessionsFixtureURL(sourceFile: String = #filePath) -> URL {
    URL(fileURLWithPath: sourceFile)
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .appendingPathComponent("tests/fixtures/dto/sessions.json")
}

private func sessionFixtureURL(sourceFile: String = #filePath) -> URL {
    URL(fileURLWithPath: sourceFile)
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .appendingPathComponent("tests/fixtures/dto/session.json")
}

private actor CallCounter {
    private var count = 0

    var value: Int { count }

    func increment() {
        count += 1
    }
}
