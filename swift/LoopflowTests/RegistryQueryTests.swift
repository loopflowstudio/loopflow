import Foundation
import Synchronization
import Testing
@testable import Loopflow

@Suite("RegistryQuery")
struct RegistryQueryTests {
    @Test func answersUseTheFullUnsignedCheckpointRange() throws {
        let frame = try SubscriptionFrame<String>(.reading(ReadOutput("""
            {"answers":\(UInt64.max),"unavailable":null,"body":"confirmed","read_at":null}
            """)))
        #expect(frame.answers == UInt64.max)
        #expect {
            try SubscriptionFrame<String>(.reading(ReadOutput(#"{"answers":-1,"unavailable":null,"body":"bad","read_at":null}"#)))
        } throws: { error in
            error is RegistryQueryError && error.localizedDescription.hasPrefix("lf query JSON did not decode:")
        }
    }

    @Test func unreadableQueuedFrameNamesItsOwnBuildAndCancelsTheWatch() async throws {
        let (updates, output) = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>.makeStream()
        let cancelled = Mutex(false)
        let watch = ServerWatch(updates: updates, checkpoint: { _ in }, cancel: { cancelled.withLock { $0 = true } })
        let invalid = RawJSON(Data("{}".utf8))
        output.yield(.reading(ReadOutput(invalid, unreadable: "Cannot read build A")))
        output.yield(.unavailable(.sentence("Lost connection")))
        output.yield(.reading(ReadOutput(invalid, unreadable: "Cannot read build B")))
        var frames = watch.frames(String.self).updates.makeAsyncIterator()
        await #expect { try await frames.next() } throws: { $0.localizedDescription == "Cannot read build A (missing answers at root)" }
        #expect(cancelled.withLock { $0 })
        #expect(try await frames.next() == nil)
    }

    @Test func repositoryPathPreservesCheckoutWhitespace() async throws {
        let path = "/src/checkout "
        let server = RegistryQuery(serve: { _ in
            ReadOutput(try JSONEncoder().encode(path))
        })

        #expect(try await server.repositoryPath(WorkId("repo")) == path)
    }

    @Test func sessionLiveTailSubscriptionCarriesAnExplicitMachinePin() throws {
        let session = "session_00000000000000000000000000000001"
        let task = WorkId("LOO-12")
        let machine = "home_studio"
        let query = RegistryQuery(subscribeRead: { read in
            #expect(read == .sessionLiveTail(session: session, task: task, machine: machine))
            return ServerWatch(updates: AsyncThrowingStream { $0.finish() }, checkpoint: { _ in }, cancel: {})
        })

        _ = try query.subscribeSessionLiveTail(session: session, task: task, machine: machine)
    }

    @Test func sessionTranscriptUsesTypedReadsAndSubscribesOnlyToTheTail() async throws {
        let id = "session_00000000000000000000000000000001"
        let task = WorkId("task_00000000000000000000000000000001")
        let fixture = try loadFixture("session_transcript.json")
        let pageData = try JSONSerialization.data(withJSONObject: #require((fixture["pages"] as? [Any])?[1]))
        let chunkData = try JSONSerialization.data(withJSONObject: #require((fixture["chunks"] as? [Any])?.last))
        let tail = ServedRead.sessionTranscript(id: id, task: task, before: nil)
        let pinned = ServedRead.sessionTranscript(id: id, task: task, before: nil, machine: "home_studio")
        let wire = try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(pinned))
        #expect(wire == .object(["kind": .string("session.transcript"), "session_id": .string(id),
                                 "work_id": .string(task.rawValue), "before": .null, "machine": .string("home_studio")]))
        let earlier = ServedRead.sessionTranscript(id: id, task: task, before: "v1:older")
        let more = ServedRead.sessionTranscriptChunk(id: id, task: task, more: "v1:next")
        let query = RegistryQuery(serve: { read in
            if read == earlier { return ReadOutput(pageData) }
            if read == more { return ReadOutput(chunkData) }
            throw RegistryQueryError("Unexpected one-shot read")
        }, subscribeRead: { read in
            #expect(read == tail)
            let lines = AsyncThrowingStream<ServerSubscriptionUpdate, any Error> { continuation in
                let body = String(decoding: pageData, as: UTF8.self)
                continuation.yield(.reading(ReadOutput("{\"answers\":null,\"unavailable\":null,\"body\":\(body),\"read_at\":null}")))
                continuation.yield(.reading(ReadOutput(#"{"answers":null,"unavailable":"store unavailable","body":null,"read_at":null}"#)))
                continuation.finish()
            }
            return ServerWatch(updates: lines, checkpoint: { _ in }, cancel: {})
        })
        let page = try await query.sessionTranscript(id: id, task: task, before: "v1:older")
        #expect(page.conversation?.agentSessionId.rawValue == "0199a213")
        let chunk = try await query.sessionTranscriptChunk(id: id, task: task, more: "v1:next")
        #expect(chunk.text == "🦊")
        #expect(chunk.more == nil)

        let subscription = try query.subscribeSessionTranscript(id: id, task: task)
        var frames = subscription.updates.makeAsyncIterator()
        let live = try #require(try await frames.next())
        #expect(live.body == page)
        let unavailable = try #require(try await frames.next())
        #expect(unavailable.body == nil)
        #expect(unavailable.unavailable == .machine("store unavailable"))
    }

    @Test func steerUsesTheIdempotentWriteAndReadsDeliverySeparately() async throws {
        let receipt = RawJSON(try loadFixtureData("task_steer_receipt.json"))
        let reading = try loadSteerReading()
        let expected = try reading.decode(Steer.self)
        let revisions = Revisions(["planning": 12])
        let task = WorkId("MTG-419")
        let write = ServedWrite.steerSend(target: .session(sessionId: "session_1"), body: "Check", delivery: .afterTurn, work: task)
        let steerID = "11111111-1111-4111-8111-111111111111"
        let query = RegistryQuery(serve: { read in
            if read == .steerGet(steer: steerID, task: nil) {
                return ReadOutput("null")
            }
            #expect(read == .steerGet(steer: steerID, task: task))
            return ReadOutput(reading)
        }, change: { change, requestID in
            #expect(change == write)
            #expect(requestID == "request-1")
            return ServerAnswer(result: receipt, revisions: revisions)
        }, subscribeRead: { read in
            #expect(read == .steerGet(steer: steerID, task: nil))
            return ServerWatch(updates: AsyncThrowingStream { $0.finish() }, checkpoint: { _ in }, cancel: {})
        })

        let saved = try await query.steerSession(session: "session_1", task: task, message: "Check",
                                                 delivery: .afterTurn, requestID: "request-1")
        #expect(saved.identifier == "MTG-419")
        #expect(saved.delivery.runsOn?.label == "mini")
        #expect(try await query.change(write, requestID: "request-1") == revisions)
        #expect(try await query.steer(steerID: saved.steerID, task: task) == expected)
        #expect(try await query.steer(steerID: saved.steerID, task: nil) == nil)
        let subscription = try query.subscribeSteer(steerID: saved.steerID, task: nil)
        subscription.cancel()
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
        let run = ServedRead.runShow(RunId(rawValue: "run_1"), work: WorkId("task_1"), machine: "home")
        #expect(try object(run) == object(#"{"kind":"run.show","run_id":"run_1","work_id":"task_1","machine":"home"}"#))
        let receipt = ServedRead.creationGet(requestID: "reset", task: WorkId("LOO-1"))
        #expect(try object(receipt) == object(#"{"kind":"creation.get","creation_id":"reset","work_id":"LOO-1","machine":null}"#))
        let pinned = ServedRead.creationGet(requestID: "reset", task: nil, machine: "home_origin")
        #expect(try object(pinned) == object(#"{"kind":"creation.get","creation_id":"reset","work_id":null,"machine":"home_origin"}"#))
        #expect(try object(ServedRead.creationGet(requestID: "new", task: nil))
            == object(#"{"kind":"creation.get","creation_id":"new","work_id":null,"machine":null}"#))
    }

    @Test("A failed Work list request surfaces its error")
    func failedQueryThrows() async {
        let query = RegistryQuery(serve: { read in
            #expect(read == .workLs(includeEnded: true))
            throw RegistryQueryError("Work list unavailable")
        })
        await #expect {
            _ = try await query.works()
        } throws: { error in
            error.localizedDescription == "Work list unavailable"
        }
    }
}
