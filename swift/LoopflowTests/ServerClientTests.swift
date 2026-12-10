#if os(macOS)
import Darwin
import Foundation
import Testing
@testable import Loopflow
@testable import LoopflowMac

@Suite(.serialized)
struct ServerClientTests {
    @Test(.timeLimit(.minutes(1)))
    func atlasRecoversBeforeBaselineAndConfirmsAnUnchangedReadingAfterReopen() async throws {
        let first = try ServerPeer()
        let recovered = try ServerPeer()
        let unchanged = try ServerPeer()
        let attempt = Mutex(0)
        let location = ServerLocation(startsServer: false) { _ in
            switch attempt.increment() {
            case 1: return #"{"socket":"/unused","ready":false,"error":"Offline at launch"}"#
            default: return #"{"socket":"\#(first.path)","ready":true}"#
            }
        }
        first.serve { message, _ in
            #expect(message["type"] as? String == "subscribe")
            #expect(message["resume"] is NSNull)
            return false
        }
        let atlas = LiveAtlasTransport(location: location)
        var fleet = atlas.observeFleet().makeAsyncIterator()
        #expect(try await fleet.next()?.failure?.contains("Offline at launch") == true)
        #expect(try await fleet.next()?.failure == ServerLink.disconnected)
        first.serve { message, respond in
            if message["type"] as? String == "mark" {
                respond(["type": "reading", "id": message["id"]!, "resume": "atlas",
                         "frame": ["answers": 0, "unavailable": NSNull(), "body": [], "read_at": NSNull()]])
            }
            return true
        }
        #expect(try await fleet.next()?.current == [])

        let opens = Mutex(0)
        let dropped = try ServerPeer()
        dropped.serve { _, _ in false }
        recovered.serve { message, respond in
            guard message["type"] as? String == "mark" else {
                #expect(message["resume"] is NSNull)
                return true
            }
            #expect(message["mark"] as? Int == 0)
            respond(["type": "reading", "id": message["id"]!, "resume": "baseline",
                     "frame": ["answers": 0, "unavailable": NSNull(), "body": "current", "read_at": NSNull()]])
            return false
        }
        unchanged.serve { message, respond in
            if message["type"] as? String == "subscribe" {
                #expect(message["resume"] as? String == "baseline")
            } else if message["type"] as? String == "mark" {
                #expect(message["mark"] as? Int == 0)
                respond(["type": "reading", "id": message["id"]!, "resume": "baseline",
                         "frame": ["answers": 0, "unavailable": NSNull(), "body": "current", "read_at": NSNull()]])
            }
            return true
        }
        let watch = ServerLink.watchReadings(.machinesState(), as: String.self, retry: .persistent()) {
            let peer: ServerPeer
            switch opens.increment() {
            case 1: peer = dropped
            case 2: throw POSIXError(.ECONNREFUSED)
            case 3: peer = recovered
            case 4: peer = unchanged
            default: throw RegistryQueryError("Unexpected reopen")
            }
            return try await ServerLink.open(.unix(path: peer.path))
        }
        defer { watch.cancel() }
        var frames = watch.updates.makeAsyncIterator()
        #expect(try await frames.next()?.unavailable == ServerLink.disconnected)
        #expect(try await frames.next()?.unavailable == POSIXError(.ECONNREFUSED).localizedDescription)
        #expect(try await frames.next()?.body == "current")
        #expect(try await frames.next()?.unavailable == ServerLink.disconnected)
        #expect(try await frames.next()?.body == "current")
        #expect(opens.get() == 4)
    }

    @Test(.timeLimit(.minutes(1)))
    func persistentWatchRecyclesAStallAndStopsOnTypedRefusal() async throws {
        let stalled = try ServerPeer()
        let refused = try ServerPeer()
        let receivedSubscribe = Mutex(false)
        stalled.serve { message, _ in
            if message["type"] as? String == "subscribe" { receivedSubscribe.set(true) }
            return true
        }
        refused.serve { message, respond in
            if message["type"] as? String == "subscribe" {
                respond(["type": "error", "id": message["id"]!, "code": "unavailable",
                         "message": "Refused by the owner", "data": NSNull(), "revisions": NSNull()])
            }
            return true
        }
        let opens = Mutex(0)
        let watch = ServerLink.watchReadings(.workTree(), as: WorkList.self,
                                             retry: .persistent(baselineDeadline: .milliseconds(200))) {
            switch opens.increment() {
            case 1: return try await ServerLink.open(.unix(path: stalled.path))
            case 2: return try await ServerLink.open(.unix(path: refused.path))
            default: throw RegistryQueryError("Unexpected reopen")
            }
        }
        defer { watch.cancel() }
        var frames = watch.updates.makeAsyncIterator()
        #expect(try await frames.next()?.unavailable == ServerLink.unanswered)
        #expect(receivedSubscribe.get())
        do {
            _ = try await frames.next()
            Issue.record("Typed refusal did not end the watch")
        } catch let error as ServerError {
            #expect(error.code == .unavailable && error.message == "Refused by the owner")
        }
        #expect(opens.get() == 2)
    }

    @Test(.timeLimit(.minutes(1)), arguments: ["incompatible", "bad DTO", "close"])
    func persistentWatchFinishesOnTerminalFailure(reason: String) async throws {
        let peer = try ServerPeer()
        let opens = Mutex(0)
        peer.serve { message, respond in
            guard message["type"] as? String == "subscribe" else { return true }
            if reason == "incompatible" {
                respond(["type": "error", "id": NSNull(), "code": "incompatible",
                         "message": "Upgrade needed", "data": NSNull(), "revisions": NSNull()])
            } else if reason == "bad DTO" {
                respond(["type": "reading", "id": message["id"]!, "resume": "bad",
                         "frame": ["answers": NSNull(), "unavailable": NSNull(), "body": "not Work", "read_at": NSNull()]])
            }
            return true
        }
        let link = try await ServerLink.open(.unix(path: peer.path))
        let watch = ServerLink.watchReadings(.workTree(), as: WorkList.self, retry: .persistent()) {
            _ = opens.increment()
            return link
        }
        defer { watch.cancel(); Task { await link.close() } }
        if reason == "close" {
            peer.waitForMessage { $0["type"] as? String == "subscribe" }
            await link.close()
        }
        var frames = watch.updates.makeAsyncIterator()
        await #expect { try await frames.next() } throws: { error in
            switch reason {
            case "incompatible": (error as? ServerError)?.code == .incompatible
            case "bad DTO": error.localizedDescription == link.unreadable
            default: error.localizedDescription == ServerLink.closed
            }
        }
        #expect(opens.get() == 1)
    }

    @Test(.timeLimit(.minutes(1))) @MainActor
    func sixAtlasPanesUseOneFleetSubscription() async throws {
        let peer = try ServerPeer()
        let fleet = try loadFixtureData("contract_machine_reading.json")
        let machine = try #require(try JSONDecoder().decode([MachineReading<MachineState>].self, from: fleet).first?.machine)
        let work = try JSONSerialization.data(withJSONObject: #require(loadFixture("contract_work.json")["list"]))
        let sessions = try loadFixture("contract_session.json")["sessions"] as? [[String: Any]]
        let session = try JSONSerialization.data(withJSONObject: #require(sessions?.first))
        let fleetReads = Mutex(0)
        let sessionReads = Mutex(0)
        let cancellations = Mutex(0)
        peer.serve { message, respond in
            switch message["type"] as? String {
            case "cancel":
                return cancellations.increment() < 8
            case "subscribe":
                let id = message["id"]!
                let operation = message["operation"] as? [String: Any]
                let body: Any
                switch operation?["kind"] as? String {
                case "machines.state":
                    _ = fleetReads.increment()
                    body = try! JSONSerialization.jsonObject(with: fleet)
                case "session.get":
                    _ = sessionReads.increment()
                    var detail = try! JSONSerialization.jsonObject(with: session) as! [String: Any]
                    var status = detail["status"] as! [String: Any]
                    status["id"] = operation?["session"]
                    detail["status"] = status
                    body = detail
                case "work.tree":
                    body = try! JSONSerialization.jsonObject(with: work)
                default:
                    Issue.record("Unexpected Atlas subscription")
                    return false
                }
                respond(["type": "response", "revisions": NSNull(), "id": id, "trace_id": "trace", "result": NSNull()])
                respond(["type": "reading", "id": id, "resume": "baseline",
                         "frame": ["answers": NSNull(), "unavailable": NSNull(), "body": body, "read_at": NSNull()]])
            case "request":
                let operation = message["operation"] as? [String: Any]
                guard operation?["kind"] as? String == "machine.self" else {
                    Issue.record("A mounted Atlas pane issued a one-shot read")
                    return false
                }
                respond(["type": "response", "revisions": NSNull(), "id": message["id"]!,
                         "trace_id": "trace", "result": ["id": machine]])
            default: break
            }
            return true
        }
        let directory = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = AtlasStore(transport: LiveAtlasTransport(location: peer.location), directory: directory)
        let ids = (1...6).map { "session_atlas_\($0)" }
        let (read, received) = AsyncStream<String>.makeStream()
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            for id in ids {
                group.addTask {
                    do {
                        for try await session in await store.observeSession(.init(machine: machine, id: id)) {
                            received.yield(session.status.id)
                        }
                    } catch {
                        received.finish()
                        throw error
                    }
                }
            }
            defer { group.cancelAll() }
            try await awaitAtlasChange { store.isLive(machine) && store.localMachineId == machine }
            var responses = read.makeAsyncIterator()
            var mounted: Set<String> = []
            for _ in ids { mounted.insert(try #require(await responses.next())) }
            #expect(mounted == Set(ids))
            #expect(fleetReads.get() == 1)
            #expect(sessionReads.get() == 6)
        }
    }

    @Test(arguments: ["read", "write", "creation"]) @MainActor
    func interactionReceivesItsReadResultAndSQLReceiptTogether(operation: String) async throws {
        let peer = try ServerPeer()
        peer.serve { message, respond in
            guard message["type"] as? String == "request" else { return true }
            respond(["type": "response", "revisions": NSNull(), "id": message["id"]!, "trace_id": "trace",
                     "result": ["result": ["id": "home_fixture"], "work": ["id": "evaluation-one", "statements": 13, "rows": 4]]])
            return true
        }
        let interaction = Interaction(name: "start_task", scenario: "new_task_to_typing", input: nil,
            context: Interaction.Context(thermalState: 0, liveSessions: nil), sink: { _ in })
        let value = try await InteractionTrace.$current.withValue(interaction) {
            switch operation {
            case "write":
                try await ServerClient.write(.sessionRename(directory: "/repo", id: "session_fixture", name: "Focused"), location: peer.location)
            case "creation":
                try await Self.submission(peer: peer)
            default:
                try await ServerClient.read(.machineSelf, location: peer.location).text
            }
        }
        #expect(try JSONDecoder().decode(JSONValue.self, from: Data(value.utf8)) == .object(["id": .string("home_fixture")]))
        #expect(interaction.work.snapshot.servedReads == (operation == "read" ? 1 : 0))
        #expect(interaction.work.snapshot.servedWrites == (operation == "read" ? 0 : 1))
        #expect(interaction.work.snapshot.sqlStatements == 13)
        #expect(interaction.work.snapshot.sqlRows == 4)
        #expect(interaction.work.snapshot.sqlComplete)
    }

    private static func submission(peer: ServerPeer) async throws -> String {
        let link = try await ServerLink.open(.unix(path: peer.path))
        let change = ServedWrite.taskCreate(directory: "/repo", requestID: "creation-one", title: nil,
            request: "A bounded request", wave: nil, parent: nil, graph: nil, session: nil, run: true)
        let payload = try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(change))
        let result = try await link.request(.submittedCreation(payload))
        await link.close()
        return String(decoding: result.bytes, as: UTF8.self)
    }

    @Test func admissionBusyWaitsThenCompletesTheWriteOnce() async throws {
        let peer = try ServerPeer()
        let requests = Mutex<Int>(0)
        let effects = Mutex<Int>(0)
        peer.serve { message, respond in
            guard message["type"] as? String == "request" else { return true }
            if requests.increment() < 7 {
                respond(["type": "error", "revisions": NSNull(), "id": message["id"]!, "code": "busy",
                         "message": "server capacity reached; retry shortly",
                         "data": ["limit": "retained_bytes", "max": 67108864]])
            } else {
                _ = effects.increment()
                respond(["type": "response", "revisions": NSNull(), "id": message["id"]!, "trace_id": "trace", "result": "created"])
            }
            return true
        }
        let value = try await ServerClient.write(.graphCustomize(directory: "/", name: "code"), location: peer.location)
        #expect(value == "\"created\"")
        #expect(effects.get() == 1)
    }

    @Test(arguments: ["busy", "outcome_unknown"])
    func aDispatchedFailureIsNeverRetried(code: String) async throws {
        let peer = try ServerPeer()
        let effects = Mutex<Int>(0)
        peer.serve { message, respond in
            guard message["type"] as? String == "request" else { return true }
            _ = effects.increment()
            respond(["type": "error", "revisions": NSNull(), "id": message["id"]!, "code": code,
                     "message": "reply could not be delivered", "data": ["limit": "retained_bytes"]])
            return true
        }
        do {
            _ = try await ServerClient.write(.graphCustomize(directory: "/", name: "code"), location: peer.location)
            Issue.record("A failed request succeeded")
        } catch { #expect((error as? ServerError)?.code?.rawValue == code) }
        #expect(effects.get() == 1)
    }

    @Test(arguments: [true, false])
    func aRequestTheServerCannotParseNamesBothBuilds(parse: Bool) async throws {
        let peer = try ServerPeer()
        // What a 0.16.0 server answers for `config.theme` without `path`, or for an operation it lacks.
        let refusal = parse ? "config.theme: missing field `path`" : "this server has no operation `config.theme`; update the selected installation"
        peer.serve { message, respond in
            guard message["type"] as? String == "request" else { return true }
            respond(["type": "error", "revisions": NSNull(), "id": message["id"]!, "code": "invalid",
                     "message": refusal, "data": ["kind": "config.theme"]])
            return true
        }
        do {
            _ = try await ServerClient.configuration(.configTheme(value: nil), location: peer.location)
            Issue.record("A refused request succeeded")
        } catch {
            let client = "\(LaunchJournal.appVersion)+\(DesktopLog.sourceRevision)"
            #expect(error.localizedDescription == (parse
                ? "The server (test) can't read what this Loopflow (\(client)) asked. Update the older one."
                : refusal))
        }
    }

    @Test func cancelledReadSendsCancelDropsLateAnswerAndKeepsTheConnection() async throws {
        let peer = try ServerPeer()
        let firstId = Mutex<String?>(nil)
        let sawCancel = Mutex<Bool>(false)
        peer.serve { message, respond in
            switch message["type"] as? String {
            case "request":
                let id = message["id"] as! String
                if sawCancel.get() {
                    respond(["type": "response", "revisions": NSNull(), "id": id, "trace_id": "trace", "result": ["id": "home_fixture"]])
                } else {
                    firstId.set(id) // The cancelled read: answer it late, after the cancel.
                }
            case "cancel":
                sawCancel.set(true)
                if let late = firstId.get() {
                    respond(["type": "response", "revisions": NSNull(), "id": late, "trace_id": "trace", "result": ["id": "late"]])
                }
            default: break
            }
            return true
        }
        let request = Task { try await ServerClient.read(.machineSelf, location: peer.location) }
        peer.waitForMessage { $0["type"] as? String == "request" }
        request.cancel()
        do {
            _ = try await request.value
            Issue.record("A cancelled read returned a reading")
        } catch { #expect(error is CancellationError) }
        // The connection stays open; the dropped late answer does not corrupt it.
        let reading = try await ServerClient.read(.machineSelf, location: peer.location)
        #expect(reading.text.contains("home_fixture"))
        #expect(!reading.text.contains("late"))
    }

    @Test func unansweredReadsExpireThenEndAStalledConnection() async throws {
        let peer = try ServerPeer()
        peer.serve { message, respond in
            if message["type"] as? String == "subscribe" {
                respond(["type": "response", "revisions": NSNull(), "id": message["id"]!, "trace_id": "trace", "result": NSNull()])
            }
            return true // Reads are never answered.
        }
        let subscription = ServerClient.subscribe(.allPlans, location: peer.location)
        var frames = subscription.lines.makeAsyncIterator()
        peer.waitForMessage { $0["type"] as? String == "subscribe" }
        for _ in 0..<ServerLink.stalledReads {
            do {
                _ = try await ServerClient.read(.machineSelf, location: peer.location, deadline: .milliseconds(20))
                Issue.record("An unanswered read returned")
            } catch {
                #expect(error.localizedDescription.contains("did not answer in time"))
            }
        }
        do {
            _ = try await frames.next()
            Issue.record("A stalled connection kept its subscription")
        } catch {
            #expect(!(error is CancellationError))
        }
    }

    @Test func refusedWriteThrowsItsCodeAndWritesReturnTheirValue() async throws {
        let peer = try ServerPeer()
        let refused = Mutex<Bool>(false)
        peer.serve { message, respond in
            guard message["type"] as? String == "request" else { return true }
            if refused.get() {
                respond(["type": "response", "revisions": NSNull(), "id": message["id"]!, "trace_id": "trace", "result": ["path": "/r/.lf/graphs/code.yaml"]])
            } else {
                refused.set(true)
                respond(["type": "error", "revisions": NSNull(), "id": message["id"]!, "code": "conflict",
                         "message": "Dashboard changed; read it again before editing", "data": NSNull()])
            }
            return true
        }
        do {
            _ = try await ServerClient.write(.graphCustomize(directory: "/", name: "code"), location: peer.location)
            Issue.record("A refused write succeeded")
        } catch {
            #expect((error as? ServerError)?.code == .conflict)
            #expect((error as? ServerError)?.mayHaveHappened == false)
            #expect(error.localizedDescription == "Dashboard changed; read it again before editing")
        }
        let written = try await ServerClient.write(.graphCustomize(directory: "/", name: "code"), location: peer.location)
        #expect(try JSONDecoder().decode([String: String].self, from: Data(written.utf8)) == ["path": "/r/.lf/graphs/code.yaml"])
    }

    @Test func servedReadDeadlineDoesNotExpireWrites() async throws {
        let peer = try ServerPeer()
        peer.serve { message, respond in
            guard let operation = message["operation"] as? [String: Any],
                  operation["kind"] as? String == "graph.customize" else { return true }
            // The write takes longer than the read deadline, then answers normally.
            Thread.sleep(forTimeInterval: 0.1)
            respond(["type": "response", "revisions": NSNull(), "id": message["id"]!, "trace_id": "trace",
                     "result": ["path": "/r/.lf/graphs/code.yaml"]])
            return true
        }
        let link = try await ServerLink.open(.unix(path: peer.path))
        let query = RegistryQuery.served(readDeadline: .milliseconds(20)) { link }
        do {
            _ = try await query.localMachineId()
            Issue.record("An unanswered read returned")
        } catch {
            #expect(error.localizedDescription == ServerLink.unanswered)
        }
        #expect(try await query.customizeGraph("code", cwd: "/r") == "/r/.lf/graphs/code.yaml")
        await link.close()
    }

    @Test func disconnectFailsEveryPendingRequestAndTheNextReopens() async throws {
        let peer = try ServerPeer()
        let seen = Mutex<Int>(0)
        // The first connection reads two requests, then closes, answering neither.
        peer.serve { message, _ in
            message["type"] as? String != "request" || seen.increment() < 2
        }
        let first = Task { try await ServerClient.read(.machineSelf, location: peer.location) }
        let second = Task { try await ServerClient.read(.desktopPortfolio, location: peer.location) }
        for pending in [first, second] {
            do {
                _ = try await pending.value
                Issue.record("A request outlived its connection")
            } catch {
                #expect(error.localizedDescription.contains("Server disconnected"))
            }
        }
        peer.serve { message, respond in
            if message["type"] as? String == "request" {
                respond(["type": "response", "revisions": NSNull(), "id": message["id"]!, "trace_id": "trace", "result": "/src/again"])
            }
            return true
        }
        #expect(try await ServerClient.read(.repoPath(id: "repo_1"), location: peer.location).decode(String.self) == "/src/again")
    }

    @Test func disconnectedWatchResumesItsBaselineAndNewestConfirmation() async throws {
        let peer = try ServerPeer()
        peer.serve { message, respond in
            guard message["type"] as? String == "subscribe" else {
                // Lose the socket with a burst of confirmations still unanswered.
                return message["mark"] as? Int != 100
            }
            #expect(message["resume"] is NSNull)
            let id = message["id"]!
            respond(["type": "response", "revisions": NSNull(), "id": id, "trace_id": "trace", "result": NSNull()])
            respond(["type": "reading", "id": id, "resume": "received-baseline",
                     "frame": ["answers": NSNull(), "unavailable": NSNull(), "body": "baseline"]])
            return true
        }
        let subscription = ServerClient.subscribe(.allPlans, location: peer.location)
        var frames = subscription.lines.makeAsyncIterator()
        defer { Task { await subscription.cancel() } }
        let baseline = try #require(try await frames.next())
        #expect(String(decoding: baseline, as: UTF8.self).contains("baseline"))
        let resumed = Mutex(false)
        peer.serve { message, respond in
            switch message["type"] as? String {
            case "subscribe":
                #expect(message["resume"] as? String == "received-baseline")
                resumed.set(true)
                respond(["type": "response", "revisions": NSNull(), "id": message["id"]!, "trace_id": "trace", "result": NSNull()])
                // An unchanged reading sends no payload.
            case "mark":
                #expect(resumed.get())
                #expect(message["mark"] as? Int == 100)
                respond(["type": "reading", "id": message["id"]!, "resume": "confirmed-baseline",
                         "frame": ["answers": message["mark"]!, "unavailable": NSNull(), "body": "confirmed"]])
            case "cancel": return false
            default: break
            }
            return true
        }
        // Only the newest confirmation needs replay; it answers every earlier request.
        for id in 1...100 { subscription.checkpoint(id) }
        let confirmed = try #require(try await frames.next())
        let value = try JSONSerialization.jsonObject(with: confirmed) as! [String: Any]
        #expect(value["body"] as? String == "confirmed")
        #expect(value["answers"] as? Int == 100)
        await subscription.cancel()
    }

    @Test func disconnectedWatchKeepsItsQueuedBaselineUntilTheConsumerReadsIt() async throws {
        let peer = try ServerPeer()
        peer.serve { message, respond in
            guard message["type"] as? String == "subscribe" else { return true }
            let id = message["id"]!
            respond(["type": "response", "revisions": NSNull(), "id": id, "trace_id": "trace", "result": NSNull()])
            respond(["type": "reading", "id": id, "resume": "queued-baseline",
                     "frame": ["answers": NSNull(), "unavailable": NSNull(), "body": "baseline"]])
            return false
        }
        let subscription = ServerClient.subscribe(.allPlans, location: peer.location)
        defer { Task { await subscription.cancel() } }
        peer.waitForMessage { $0["type"] as? String == "subscribe" }
        let resumed = Mutex(false)
        peer.serve { message, respond in
            switch message["type"] as? String {
            case "subscribe":
                #expect(message["resume"] as? String == "queued-baseline")
                respond(["type": "response", "revisions": NSNull(), "id": message["id"]!, "trace_id": "trace", "result": NSNull()])
                resumed.set(true) // The unchanged baseline is omitted on this connection.
            case "mark":
                respond(["type": "reading", "id": message["id"]!, "resume": "queued-baseline",
                         "frame": ["answers": message["mark"]!, "unavailable": NSNull(), "body": "baseline"]])
            case "cancel": return false
            default: break
            }
            return true
        }
        // Do not consume the original stream until the replacement watch is live.
        let deadline = Date().addingTimeInterval(10)
        while !resumed.get(), Date() < deadline { try await Task.sleep(for: .milliseconds(5)) }
        try #require(resumed.get())
        var frames = subscription.lines.makeAsyncIterator()
        let baseline = try #require(try await frames.next())
        let value = try JSONSerialization.jsonObject(with: baseline) as! [String: Any]
        #expect(value["body"] as? String == "baseline")
        #expect(value["answers"] is NSNull)
        subscription.checkpoint(1)
        let confirmed = try #require(try await frames.next())
        let confirmation = try JSONSerialization.jsonObject(with: confirmed) as! [String: Any]
        #expect(confirmation["body"] as? String == "baseline")
        #expect(confirmation["answers"] as? Int == 1)
        await subscription.cancel()
        #expect(try await frames.next() == nil)
    }

    @Test func stalledHandshakeFailsWithinTheBoundAndTheNextRequestReopens() async throws {
        let peer = try ServerPeer()
        peer.stall()
        let started = Date()
        do {
            _ = try await ServerClient.read(.machineSelf, location: peer.location)
            Issue.record("A stalled handshake produced a reading")
        } catch {
            #expect(error.localizedDescription == "Loopflow server did not answer within 10s; check `lf server status`")
        }
        let elapsed = Date().timeIntervalSince(started)
        #expect(elapsed >= 9 && elapsed < 20, "waited \(elapsed)s")
        peer.serve { message, respond in
            if message["type"] as? String == "request" {
                respond(["type": "response", "revisions": NSNull(), "id": message["id"]!, "trace_id": "trace", "result": "/src/after-stall"])
            }
            return true
        }
        #expect(try await ServerClient.read(.repoPath(id: "repo_1"), location: peer.location).decode(String.self) == "/src/after-stall")
    }

    @Test func delayedBulkReadingKeepsItsPlaceWithoutBlockingOtherRequests() async throws {
        let peer = try ServerPeer()
        let release = DispatchSemaphore(value: 0)
        defer { release.signal() }
        peer.serve { message, respond in
            let id = message["id"] as? String ?? ""
            switch message["type"] as? String {
            case "subscribe":
                respond(["type": "bulk", "id": id, "ticket": "baseline", "bytes": 100])
                Thread.detachNewThread {
                    try? peer.admit("baseline") { connection in
                        guard release.wait(timeout: .now() + 10) == .success else { return }
                        try connection.write(["type": "reading", "id": id, "resume": "first",
                                              "frame": "first"])
                    }
                }
                respond(["type": "reading", "id": id, "resume": "second", "frame": "second"])
                respond(["type": "ended", "id": id])
            case "request":
                respond(["type": "response", "revisions": NSNull(), "id": id, "trace_id": "trace", "result": "independent"])
            default: break
            }
            return true
        }
        let subscription = ServerClient.subscribe(.allPlans, location: peer.location)
        defer { Task { await subscription.cancel() } }
        peer.waitForMessage { $0["type"] as? String == "subscribe" }
        #expect(try await ServerClient.read(.machineSelf, location: peer.location).decode(String.self) == "independent")
        release.signal()
        var frames = subscription.lines.makeAsyncIterator()
        let first = try await frames.next()
        let second = try await frames.next()
        #expect(first.map { String(decoding: $0, as: UTF8.self) } == "\"first\"")
        #expect(second.map { String(decoding: $0, as: UTF8.self) } == "\"second\"")
        #expect(try await frames.next() == nil)
    }

    @Test func bulkAnswersAndOversizeRequestsTravelByTicket() async throws {
        let peer = try ServerPeer()
        let big = String(repeating: "x", count: ServerProtocol.maxMessage)
        peer.serve { message, respond in
            guard message["type"] as? String == "request", let id = message["id"] as? String,
                  let operation = message["operation"] as? [String: Any] else { return true }
            switch operation["kind"] as? String {
            case "repo.path":
                respond(["type": "bulk", "id": id, "ticket": "download", "bytes": big.utf8.count])
                try? peer.admit("download", initial: ["type": "response", "revisions": NSNull(), "id": id, "trace_id": "trace", "result": big]) { _ in }
            case "request.upload":
                respond(["type": "response", "revisions": NSNull(), "id": id, "trace_id": "trace", "result": ["ticket": "upload"]])
                try? peer.admit("upload") { connection in
                    let request = try connection.read()
                    let uploaded = ((request?["operation"] as? [String: Any])?["value"] as? String)?.utf8.count ?? 0
                    respond(["type": "response", "revisions": NSNull(), "id": request?["id"] ?? "", "trace_id": "trace", "result": uploaded])
                }
            default: break
            }
            return true
        }
        #expect(try await ServerClient.read(.repoPath(id: "repo_1"), location: peer.location).decode(String.self) == big)
        let output = try await ServerClient.configuration(.configTheme(value: big), location: peer.location)
        #expect(try output.decode(Int.self) == big.utf8.count)
    }

    @Test func oversizedControlResponseIsRefusedEvenWhenItsLastReadContainsTheNewline() async throws {
        let peer = try ServerPeer()
        let big = String(repeating: "x", count: ServerProtocol.maxMessage + 1)
        peer.serve { message, respond in
            guard message["type"] as? String == "request" else { return true }
            respond(["type": "response", "revisions": NSNull(), "id": message["id"]!, "trace_id": "trace", "result": big])
            return true
        }
        do {
            _ = try await ServerClient.read(.repoPath(id: "repo_1"), location: peer.location)
            Issue.record("An oversized response bypassed the control connection's limit")
        } catch { #expect(error is RegistryQueryError) }
    }

    @Test func eventWatchReconnectsWithAFreshBaseline() async throws {
        let peer = try ServerPeer()
        peer.serve { message, respond in
            if message["type"] as? String == "mark" { return false }
            if message["type"] as? String == "subscribe" {
                respond(["type": "response", "revisions": NSNull(), "id": message["id"]!, "trace_id": "trace", "result": NSNull()])
                respond(["type": "reading", "id": message["id"]!, "resume": "old", "frame": ["answers": NSNull(), "unavailable": NSNull(), "body": "old"]])
            }
            return true
        }
        let subscription = ServerClient.subscribeEvents(.allPlans, location: peer.location)
        var updates = subscription.updates.makeAsyncIterator()
        guard case .reading = try await updates.next() else { Issue.record("Missing initial baseline"); return }
        peer.serve { message, respond in
            switch message["type"] as? String {
            case "subscribe":
                #expect(message["resume"] is NSNull)
                respond(["type": "response", "revisions": NSNull(), "id": message["id"]!, "trace_id": "trace", "result": NSNull()])
                respond(["type": "reading", "id": message["id"]!, "resume": "fresh", "frame": ["answers": NSNull(), "unavailable": NSNull(), "body": "fresh"]])
            case "cancel": return false
            default: break
            }
            return true
        }
        subscription.checkpoint(1)
        guard case .reading(let frame) = try await updates.next() else { Issue.record("Missing reconnect baseline"); return }
        #expect(try frame.fields()["body"]?.string == "fresh")
        subscription.cancel()
    }

    @Test(arguments: [false, true])
    func eventRecoveryEndsOnlyEventConsumers(gap: Bool) async throws {
        let peer = try ServerPeer()
        peer.serve { message, respond in
            switch message["type"] as? String {
            case "subscribe":
                #expect(message["resume"] is NSNull)
                let id = message["id"]!
                respond(["type": "response", "revisions": NSNull(), "id": id, "trace_id": "trace", "result": NSNull()])
                respond(["type": "reading", "id": id, "resume": "baseline", "frame": ["answers": NSNull(), "unavailable": NSNull(), "body": [:]]])
            case "mark":
                let id = message["id"]!
                // Another ID's event occupies seq=1. Routing must follow sequence checking.
                respond(["type": "event", "id": "elsewhere", "seq": 1, "event": ["kind": "future.event"]])
                respond(["type": "event", "id": id, "seq": gap ? 3 : 2, "event": ["kind": "task.steer", "task_id": "task", "comment": NSNull(), "steer": ["id": "steer", "sequence": 1, "source": "comment", "revision": "1", "author": ["kind": "user"], "text": "new direction"]]])
                if !gap {
                    respond(["type": "event", "id": id, "seq": 3, "event": ["kind": "future.event"]])
                }
            case "request":
                respond(["type": "response", "revisions": NSNull(), "id": message["id"]!, "trace_id": "trace", "result": "still here"])
            default: break
            }
            return true
        }
        let subscription = ServerClient.subscribeEvents(.allPlans, location: peer.location)
        var frames = subscription.updates.makeAsyncIterator()
        guard case .reading = try await frames.next() else { Issue.record("Missing baseline"); return }
        subscription.checkpoint(7)
        if !gap {
            guard case .event(.taskSteer(_, let steer, _)) = try await frames.next() else { Issue.record("Missing event after baseline"); return }
            #expect(steer.text == "new direction")
        }
        do {
            _ = try await frames.next()
            Issue.record("A gap or unsupported event must require a new baseline")
        } catch {
            #expect(error.localizedDescription.contains("subscribe again"))
        }
        #expect(try await ServerClient.read(.machineSelf, location: peer.location).decode(String.self) == "still here")
        let fresh = ServerClient.subscribe(.allPlans, location: peer.location)
        var readings = fresh.lines.makeAsyncIterator()
        #expect(try await readings.next() != nil)
        await fresh.cancel()
    }

    @Test func anotherBuildKeepsServingCompatibleReadsAndActions() async throws {
        let peer = try ServerPeer()
        peer.serve { message, respond in
            guard let id = message["id"], let operation = message["operation"] as? [String: Any],
                  let kind = operation["kind"] as? String else { return true }
            let result: Any
            switch kind {
            case "machine.self": result = ["id": "home_fixture", "older_field": true] as [String: Any]
            case "task.list": result = ["next": NSNull()]
            case "session.history.get": result = "First line\nSecond line"
            case "graph.customize": result = ["path": "/repo/code.yaml"]
            default:
                respond(["type": "error", "id": id, "code": "invalid", "message": "Unknown operation: \(kind)",
                         "data": ["kind": kind], "revisions": NSNull()])
                return true
            }
            respond(["type": "response", "id": id, "trace_id": "trace", "revisions": NSNull(), "result": result])
            return true
        }
        let query = RegistryQuery(serve: { try await ServerClient.read($0, location: peer.location) },
                                  write: { try await ServerClient.write($0, location: peer.location) }) { _, _ in
            throw RegistryQueryError("Unexpected CLI call")
        }
        do {
            _ = try await query.closedTasks(wave: "desktop", cwd: "/repo")
            Issue.record("A Task page without tasks decoded")
        } catch {
            let client = "\(LaunchJournal.appVersion)+\(DesktopLog.sourceRevision)"
            #expect(error.localizedDescription == "This Loopflow (\(client)) can't read what the server (test) sent. (missing tasks at root)")
        }
        do {
            try await query.rankTask(issue: "task_fixture", rank: 1, cwd: "/repo")
            Issue.record("The older peer accepted an unknown operation")
        } catch let error as ServerError {
            #expect(error.code == .invalid)
            #expect(error.message.contains("task.update"))
        }
        #expect(try await query.localMachineId() == "home_fixture")
        #expect(try await query.sessionHistoryText(id: "session_fixture") == "First line\nSecond line")
        #expect(try await query.customizeGraph("code", cwd: "/repo") == "/repo/code.yaml")
    }

    @Test("A reading from another build fails its part with a sentence naming both builds")
    func aReadingThisBuildCannotDecodeNamesBothBuilds() async throws {
        let peer = try ServerPeer()
        peer.serve { message, respond in
            guard message["type"] as? String == "subscribe" else { return true }
            let id = message["id"]!
            respond(["type": "response", "revisions": NSNull(), "id": id, "trace_id": "trace", "result": NSNull()])
            // A plan without the fields this build requires, as another build sends it.
            respond(["type": "reading", "id": id, "resume": "fixture-checkpoint",
                     "frame": ["answers": NSNull(), "unavailable": NSNull(), "body": ["tasks": []], "read_at": NSNull()]])
            return true
        }
        let location = peer.location
        let observation = try WorkSubscriptions.observe { ServerClient.subscribe($0, location: location) }
        var frames = observation.frames.makeAsyncIterator()
        let frame = try #require(try await frames.next())
        #expect(frame.content.part == "planning")
        let reason = try #require(frame.unavailable)
        #expect(reason.hasPrefix("This Loopflow (\(LaunchJournal.appVersion)+\(DesktopLog.sourceRevision)) can't read what the server (test) sent. (missing "))
        // The Notice a window shows for it, with the link up.
        let shown = await MainActor.run {
            let notices = NoticeCenter()
            notices.read("planning", "The plan", from: nil, to: reason, link: .connected)
            return notices.current?.text
        }
        #expect(shown == "The plan couldn't be read: \(reason)")
        await observation.cancel()
    }

    @Test func serverEndingASubscriptionFailsItAlone() async throws {
        let peer = try ServerPeer()
        let subscriptionID = Mutex<String?>(nil)
        peer.serve { message, respond in
            switch (message["type"] as? String, (message["operation"] as? [String: Any])?["kind"] as? String) {
            case ("subscribe", _):
                let id = message["id"] as! String
                subscriptionID.set(id)
                respond(["type": "response", "revisions": NSNull(), "id": id, "trace_id": "trace", "result": NSNull()])
                respond(["type": "reading", "id": id, "resume": "fixture-checkpoint", "frame": ["answers": 1, "unavailable": NSNull(), "body": NSNull()]])
            case ("mark", _):
                #expect(message["mark"] as? Int == 4)
                let id = subscriptionID.get()!
                respond(["type": "reading", "id": id, "resume": "fixture-checkpoint", "frame": ["answers": 4, "unavailable": "gone", "body": NSNull()]])
                respond(["type": "error", "revisions": NSNull(), "id": id, "code": "unavailable", "message": "gone", "data": NSNull()])
            case ("request", _):
                respond(["type": "response", "revisions": NSNull(), "id": message["id"]!, "trace_id": "trace", "result": "still here"])
            default: break
            }
            return true
        }
        let subscription = ServerClient.subscribe(.allPlans, location: peer.location)
        var frames = subscription.lines.makeAsyncIterator()
        let first = try #require(try await frames.next())
        #expect((try JSONSerialization.jsonObject(with: first) as? [String: Any])?["answers"] as? Int == 1)
        subscription.checkpoint(4)
        let last = try #require(try await frames.next())
        #expect((try JSONSerialization.jsonObject(with: last) as? [String: Any])?["unavailable"] as? String == "gone")
        do {
            _ = try await frames.next()
            Issue.record("An ended subscription kept its stream open")
        } catch {
            #expect((error as? ServerError)?.code == .unavailable)
            #expect(error.localizedDescription == "gone")
        }
        // The connection outlives the subscription.
        #expect(try await ServerClient.read(.repoPath(id: "repo_1"), location: peer.location).decode(String.self) == "still here")
        await subscription.cancel()
    }

    @Test func visitorReportsStoppedServerAndRecoversOnNextRead() async throws {
        let attempts = Mutex(0)
        let location = ServerLocation(startsServer: false) { args in
            #expect(args == ["server", "status"])
            return attempts.increment() == 1
                ? #"{"socket":"/fixture","ready":false,"error":"Connection refused"}"#
                : #"{"socket":"/fixture","ready":true}"#
        }
        await #expect {
            try await location.path()
        } throws: { error in
            error.localizedDescription == "Loopflow's server isn't running. Open Loopflow, or run `lf install server`. Connection refused"
        }
        #expect(try await location.path() == "/fixture")
    }

    @Test(arguments: [false, true])
    func failedSetupDoesNotRegisterOnWorkRefresh(unreadyReply: Bool) async throws {
        let root = URL(fileURLWithPath: "/tmp").appendingPathComponent("server-\(UUID().uuidString)")
        let fm = FileManager.default
        try fm.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: root) }
        let lf = try BuiltLf(home: root, overriding: ["TEST_LF": BuiltLf.binary("lf")])
        for args in [["init", "-b", "main"], ["config", "user.name", "Fixture Person"],
                     ["config", "user.email", "fixture@example.invalid"], ["commit", "--allow-empty", "-m", "Fixture"]] {
            _ = try await lf.run(args, executable: "/usr/bin/git")
        }
        _ = try await lf.run(["task", "create", "--title", "Recovered Work", "--json"])
        let installer = root.appendingPathComponent("installer")
        let failure = unreadyReply
            ? #"printf '%s\n' '{"socket":"/unused","ready":false,"instance":null,"error":"fixture Background Items disabled"}'"#
            : "echo 'fixture Background Items disabled' >&2; exit 1"
        try """
        #!/bin/sh
        if [ "$1" = install ] && [ "$2" = server ]; then
            printf 'attempt\\n' >> "$HOME/setup-attempts"
            if [ ! -f "$HOME/setup-allowed" ]; then
                \(failure)
                exit 0
            fi
            touch "$HOME/registered-again"
            exec "$TEST_LF" server status
        fi
        sleep 0.1
        exec "$TEST_LF" "$@"
        """.write(to: installer, atomically: true, encoding: .utf8)
        try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: installer.path)
        let location = ServerLocation(startsServer: true) { try await lf.run($0, executable: installer.path) }
        let query = ServedRead.planList(directory: root.path, wave: nil, task: nil, all: true)
        do {
            _ = try await ServerClient.read(query, location: location)
            Issue.record("Initial setup must report its failure")
        } catch {
            #expect(error.localizedDescription.contains("fixture Background Items disabled"))
        }
        try Data().write(to: root.appendingPathComponent("setup-allowed"))
        // Both a refreshed reading and reopened subscriptions share one consumed
        // readiness attempt. Installation is now possible but remains untouched.
        try await withThrowingTaskGroup(of: Void.self) { group in
            for attempt in 0..<3 {
                group.addTask {
                    if attempt == 0 {
                        do {
                            _ = try await ServerClient.read(query, location: location)
                            Issue.record("The server is still unavailable")
                        } catch {
                            #expect(error.localizedDescription.contains("fixture Background Items disabled"))
                        }
                    } else {
                        let subscription = ServerClient.subscribe(query, location: location)
                        do {
                            for try await _ in subscription.lines { Issue.record("The server is still unavailable") }
                            Issue.record("The subscription must report unavailability")
                        } catch {
                            #expect(error.localizedDescription.contains("fixture Background Items disabled"))
                        }
                        await subscription.cancel()
                    }
                }
            }
            try await group.waitForAll()
        }
        #expect(try String(contentsOf: root.appendingPathComponent("setup-attempts"), encoding: .utf8) == "attempt\n")
        #expect(!fm.fileExists(atPath: root.appendingPathComponent("registered-again").path))

        // Installation repairs availability independently of the shared client.
        let server = LocalServerFixture(lf)
        do {
            _ = try await server.status()
            let reading = try await ServerClient.read(query, location: location)
            #expect(reading.text.contains("Recovered Work"))
            let subscription = ServerClient.subscribe(query, location: location)
            do {
                var frames = subscription.lines.makeAsyncIterator()
                let first = try #require(try await frames.next())
                #expect(String(decoding: first, as: UTF8.self).contains("Recovered Work"))
            } catch {
                await subscription.cancel()
                throw error
            }
            await subscription.cancel()
            #expect(try String(contentsOf: root.appendingPathComponent("setup-attempts"), encoding: .utf8) == "attempt\n")
            #expect(!fm.fileExists(atPath: root.appendingPathComponent("registered-again").path))
        } catch {
            await server.stop()
            throw error
        }
        await server.stop()
    }

    @Test func rawOperationForwardsJSONPayloadWithRequestId() async throws {
        let peer = try ServerPeer()
        let seenRequestID = Mutex<String?>(nil)
        let seenKind = Mutex<String?>(nil)
        peer.serve { message, respond in
            guard message["type"] as? String == "request" else { return true }
            seenRequestID.set(message["idempotency_key"] as? String)
            seenKind.set((message["operation"] as? [String: Any])?["kind"] as? String)
            if (message["operation"] as? [String: Any])?["kind"] as? String == "task.create" {
                respond(["type": "response", "revisions": NSNull(), "id": message["id"]!, "trace_id": "trace",
                         "result": ["task": ["identifier": "LOO-1202"]]])
            } else {
                respond(["type": "error", "revisions": NSNull(), "id": message["id"]!, "code": "invalid",
                         "message": "bad operation", "data": NSNull()])
            }
            return true
        }
        let op = JSONValue.object([
            "kind": .string("task.create"),
            "directory": .string("/repo"),
            "title": .string("From page"),
        ])
        let raw = try await ServerClient.rawOperation(op, requestID: "req-raw-1", location: peer.location)
        let decoded = try raw.decode(JSONValue.self)
        #expect(decoded["task"]["identifier"] == .string("LOO-1202"))
        #expect(seenRequestID.get() == "req-raw-1")
        #expect(seenKind.get() == "task.create")

        do {
            _ = try await ServerClient.rawOperation(.object(["kind": .string("unknown.op")]), location: peer.location)
            Issue.record("Expected ServerError")
        } catch let error as ServerError {
            #expect(error.code == .invalid && error.message == "bad operation")
        }
    }
}

/// A tiny lock around one value, for test coordination across threads.
private final class Mutex<Value>: @unchecked Sendable {
    let lock = NSLock()
    private var value: Value
    init(_ value: Value) { self.value = value }
    func get() -> Value { lock.withLock { value } }
    func set(_ next: Value) { lock.withLock { value = next } }
}

extension Mutex where Value == Int {
    func increment() -> Int { lock.withLock { value += 1; return value } }
}

/// One same-account peer speaking this build's revision. Each `serve` accepts one
/// connection, welcomes it, then runs `handle` for every client message on a
/// reader thread until the handler closes it or the client disconnects.
private final class ServerPeer: @unchecked Sendable {
    private let listener: Int32
    let path: String
    let location: ServerLocation
    private let lock = NSLock()
    private var messages: [[String: Any]] = []

    init() throws {
        let path = "/tmp/lf-peer-\(UUID().uuidString).sock"
        self.path = path
        location = ServerLocation(startsServer: false) { args in
            #expect(args == ["server", "status"])
            return String(decoding: try JSONSerialization.data(withJSONObject: ["socket": path, "ready": true]), as: UTF8.self)
        }
        listener = socket(AF_UNIX, SOCK_STREAM, 0)
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: path.utf8) }
        let bound = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.bind(listener, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard bound == 0, listen(listener, 2) == 0 else {
            Darwin.close(listener)
            throw RegistryQueryError("Cannot listen for fixture request")
        }
    }

    deinit {
        Darwin.close(listener)
        unlink(path)
    }

    /// `handle` returns false to close the connection after this message.
    func serve(_ handle: @escaping @Sendable (_ message: [String: Any], _ respond: (_ line: [String: Any]) -> Void) -> Bool) {
        Thread.detachNewThread { [self] in
            let fd = accept(listener, nil, nil)
            guard fd >= 0 else { return }
            let connection = PeerConnection(fd: fd)
            defer { connection.close() }
            do {
                _ = try connection.read() // hello
                try connection.write([
                    "type": "welcome", "client_id": "fixture-client", "revision": ServerProtocol.revision, "server_revision": ServerProtocol.revision, "min_revision": ServerProtocol.minRevision, "instance": "fixture",
                    "build": "test", "executable_sha256": String(repeating: "f", count: 64), "machine": NSNull(),
                    "limits": ["max_message": 1_048_576, "max_connections": 64,"max_open":256,"max_retained_bytes":67108864],
                ])
                while let message = try connection.read() {
                    lock.withLock { messages.append(message) }
                    if !handle(message, { try? connection.write($0) }) { return }
                }
            } catch {}
        }
    }

    /// Accept one ticketed connection presenting `ticket`, admit it, then let
    /// `handle` exchange on it.
    func admit(_ ticket: String, initial: [String: Any]? = nil, _ handle: (PeerConnection) throws -> Void) throws {
        let fd = accept(listener, nil, nil)
        guard fd >= 0 else { throw RegistryQueryError("No ticketed connection arrived") }
        let connection = PeerConnection(fd: fd)
        defer { connection.close() }
        let presented = try connection.read()
        guard presented?["type"] as? String == "attach", presented?["ticket"] as? String == ticket else {
            throw RegistryQueryError("The ticketed connection presented \(presented ?? [:])")
        }
        // Coalesce admission and payload so the client's greeting read may
        // already contain the beginning of the bulk response.
        try connection.write([["type": "admitted"]] + (initial.map { [$0] } ?? []))
        try handle(connection)
    }

    /// Accept one connection and answer nothing until the client closes it.
    func stall() {
        Thread.detachNewThread { [self] in
            let fd = accept(listener, nil, nil)
            guard fd >= 0 else { return }
            let connection = PeerConnection(fd: fd)
            defer { connection.close() }
            while (try? connection.read()) != nil {}
        }
    }

    func waitForMessage(where matches: @escaping ([String: Any]) -> Bool) {
        let deadline = Date().addingTimeInterval(10)
        while Date() < deadline {
            if lock.withLock({ messages.contains(where: matches) }) { return }
            usleep(5000)
        }
    }
}

/// The peer's side of one connection: whole JSON lines in and out.
private final class PeerConnection: @unchecked Sendable {
    private let fd: Int32
    private var buffer = Data()

    init(fd: Int32) { self.fd = fd }

    /// The next message, or nil once the client closes.
    func read() throws -> [String: Any]? {
        while true {
            if let newline = buffer.firstIndex(of: 10) {
                let line = buffer.subdata(in: buffer.startIndex..<newline)
                buffer.removeSubrange(buffer.startIndex...newline)
                return try JSONSerialization.jsonObject(with: line) as? [String: Any]
            }
            var chunk = [UInt8](repeating: 0, count: 65536)
            let received = chunk.withUnsafeMutableBytes { Darwin.read(fd, $0.baseAddress!, $0.count) }
            if received < 0 && errno == EINTR { continue }
            guard received > 0 else { return nil }
            buffer.append(contentsOf: chunk[..<received])
        }
    }

    func write(_ message: [String: Any]) throws {
        try write([message])
    }

    func write(_ messages: [[String: Any]]) throws {
        let bytes = try messages.reduce(into: Data()) { bytes, message in
            bytes.append(try JSONSerialization.data(withJSONObject: message))
            bytes.append(10)
        }
        try bytes.withUnsafeBytes { buffer in
            var offset = 0
            while offset < buffer.count {
                let sent = Darwin.write(fd, buffer.baseAddress!.advanced(by: offset), buffer.count - offset)
                if sent < 0 && errno == EINTR { continue }
                guard sent > 0 else { throw RegistryQueryError("Fixture write failed") }
                offset += sent
            }
        }
    }

    func close() { Darwin.close(fd) }
}
#endif
