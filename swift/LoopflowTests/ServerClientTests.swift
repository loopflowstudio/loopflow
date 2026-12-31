#if os(macOS)
import Darwin
import Foundation
import Testing
@testable import Loopflow
@testable import LoopflowMac

@Suite(.serialized)
struct ServerClientTests {
    @Test(arguments: LinkLoss.allCases)
    func linkLossDependsOnTheCauseEvenWithDiagnostics(_ loss: LinkLoss) {
        let plain = RegistryQueryError(lost: loss)
        let detailed = RegistryQueryError(lost: loss, machine: "Connection reset by peer")
        #expect(plain.loss == loss)
        #expect(detailed.loss == loss)
        #expect(plain.message == loss.sentence)
        #expect(detailed.failure == .sentence(loss.sentence, machine: "Connection reset by peer"))
        #expect(ServerLink.lostLink(plain))
        #expect(ServerLink.lostLink(detailed))
        #expect(!ServerLink.lostLink(RegistryQueryError(loss.sentence)))
        #expect(!ServerLink.lostLink(RegistryQueryError(machine: loss.sentence)))
        #expect(!ServerLink.lostLink(RegistryQueryError(failure: plain.failure)))
    }

    @Test func linkLossExcludesClientCloseAndServerReplies() {
        #expect(!ServerLink.lostLink(RegistryQueryError(ServerLink.closed)))
        #expect(!ServerLink.lostLink(ServerError(code: "unavailable", failure: .sentence(LinkLoss.disconnected.sentence), data: .null)))
    }

    @Test func expiredTransferReportsTheTimeoutThatClosedTheCarrier() async throws {
        let peer = try ServerPeer()
        let carrier = try await ServerEndpoint.unix(path: peer.path).ticketed()
        peer.stall()
        await #expect {
            try await ServerLink.bounded(.zero, carrier, expired: .unanswered) {
                guard try await carrier.receive() != nil else { throw RegistryQueryError(lost: .disconnected) }
            }
        } throws: { error in
            (error as? RegistryQueryError)?.loss == .unanswered
        }
    }

    @Test func reopeningRepositoriesSharesOnlyThePendingAgentDiscovery() async throws {
        let peer = try ServerPeer()
        let requests = Mutex(0)
        peer.serve { message, respond in
            guard message["type"] as? String == "request" else { return true }
            let result: [String: Any] = ["harnesses": [], "observed_at": requests.increment()]
            respond(["type": "response", "revisions": NSNull(), "id": message["id"]!,
                     "trace_id": "trace", "result": result])
            return true
        }
        func reopen(_ transport: isolated LiveWorkTransport) async throws {
            // Start both reads on the transport actor before it can receive a response.
            let first = Task.immediate { try await transport.harnessCatalog() }
            let reopened = Task.immediate { try await transport.harnessCatalog() }
            first.cancel()
            #expect(try await reopened.value.observedAt == 1)
            _ = try? await first.value
            #expect(try await transport.harnessCatalog().observedAt == 2)
            #expect(requests.get() == 2)
        }
        try await reopen(LiveWorkTransport(location: peer.location))
    }

    @Test(.timeLimit(.minutes(1)))
    func workRecoversBeforeBaselineAndConfirmsAnUnchangedReadingAfterReopen() async throws {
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
        let transport = LiveWorkTransport(location: location)
        var fleet = transport.observeFleet().makeAsyncIterator()
        #expect(try await fleet.next()?.failure?.machine?.contains("Offline at launch") == true)
        #expect(try await fleet.next()?.failure == .sentence(LinkLoss.disconnected.sentence))
        let baseline = try loadFixtureData("contract_fleet_known.json")
        first.serve { message, respond in
            if message["type"] as? String == "mark" {
                respond(["type": "reading", "id": message["id"]!, "resume": "work",
                         "frame": ["answers": 0, "unavailable": NSNull(), "read_at": NSNull(),
                                   "body": try! JSONSerialization.jsonObject(with: baseline)]])
            }
            return true
        }
        #expect(try await fleet.next()?.current == JSONDecoder().decode(FleetState.self, from: baseline))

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
        let watch = ServerLink.watchReadings(.machinesState(), as: String.self) {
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
        #expect(try await frames.next()?.unavailable == .sentence(LinkLoss.disconnected.sentence))
        #expect(try await frames.next()?.unavailable == .machine(POSIXError(.ECONNREFUSED).localizedDescription))
        #expect(try await frames.next()?.body == "current")
        #expect(try await frames.next()?.unavailable == .sentence(LinkLoss.disconnected.sentence))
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
                         "machine": NSNull(), "sentence": "Refused by the owner", "data": NSNull(), "revisions": NSNull()])
            }
            return true
        }
        let opens = Mutex(0)
        let watch = ServerLink.watchReadings(.workLs(), as: WorkList.self,
                                             baselineDeadline: .milliseconds(200)) {
            switch opens.increment() {
            case 1: return try await ServerLink.open(.unix(path: stalled.path))
            case 2: return try await ServerLink.open(.unix(path: refused.path))
            default: throw RegistryQueryError("Unexpected reopen")
            }
        }
        defer { watch.cancel() }
        var frames = watch.updates.makeAsyncIterator()
        #expect(try await frames.next()?.unavailable == .sentence(LinkLoss.unanswered.sentence))
        #expect(receivedSubscribe.get())
        do {
            _ = try await frames.next()
            Issue.record("Typed refusal did not end the watch")
        } catch let error as ServerError {
            #expect(error.code == .unavailable && error.failure == .sentence("Refused by the owner"))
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
                         "machine": NSNull(), "sentence": "Upgrade needed", "data": NSNull(), "revisions": NSNull()])
            } else if reason == "bad DTO" {
                respond(["type": "reading", "id": message["id"]!, "resume": "bad",
                         "frame": ["answers": NSNull(), "unavailable": NSNull(), "body": "not Work", "read_at": NSNull()]])
            }
            return true
        }
        let link = try await ServerLink.open(.unix(path: peer.path))
        let watch = ServerLink.watchReadings(.workLs(), as: WorkList.self) {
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
            case "bad DTO": error.localizedDescription == "\(link.unreadable) (unexpected value at body)"
            default: error.localizedDescription == ServerLink.closed
            }
        }
        #expect(opens.get() == 1)
    }

    @Test(.timeLimit(.minutes(1))) @MainActor
    func sixWorkPanesUseOneFleetSubscription() async throws {
        let fleet = try loadFixtureData("contract_machine_reading.json")
        let state = try JSONDecoder().decode(FleetState.self, from: fleet)
        let machine = try #require(state.machines.first?.machine)
        let peer = try ServerPeer(machine: machine)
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
                case "session.show":
                    _ = sessionReads.increment()
                    var detail = try! JSONSerialization.jsonObject(with: session) as! [String: Any]
                    var status = detail["status"] as! [String: Any]
                    status["id"] = operation?["session_id"]
                    detail["status"] = status
                    body = detail
                case "work.ls":
                    body = try! JSONSerialization.jsonObject(with: work)
                default:
                    Issue.record("Unexpected Work subscription")
                    return false
                }
                respond(["type": "response", "revisions": NSNull(), "id": id, "trace_id": "trace", "result": NSNull()])
                respond(["type": "reading", "id": id, "resume": "baseline",
                         "frame": ["answers": NSNull(), "unavailable": NSNull(), "body": body, "read_at": NSNull()]])
            case "request":
                Issue.record("A mounted Work pane issued a one-shot read")
                return false
            default: break
            }
            return true
        }
        let directory = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = WorkStore(transport: LiveWorkTransport(location: peer.location), directory: directory)
        let ids = (1...6).map { "session_work_\($0)" }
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
            try await awaitWorkChange { store.isLive(machine) && store.localMachineId == machine }
            var responses = read.makeAsyncIterator()
            var mounted: Set<String> = []
            for _ in ids { mounted.insert(try #require(await responses.next())) }
            #expect(mounted == Set(ids))
            let detail = try #require(store.projection.unreportedDetail)
            #expect(state.setAside == .unknown(sentence: detail))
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
                try await ServerClient.write(.sessionRename(id: "session_fixture", name: "Focused", work: nil, machine: nil), location: peer.location)
            case "creation":
                try await Self.submission(peer: peer)
            default:
                try await ServerClient.read(.machineLs, location: peer.location).text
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
        let change = ServedWrite.workCreate(creationID: "creation-one", parent: WorkId("repo_fixture"), title: nil,
            request: "A bounded request", flow: nil, session: nil, run: true, follows: nil)
        let result = try await link.write(change, requestID: "creation-one").result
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
                         "machine": NSNull(), "sentence": "server capacity reached; retry shortly",
                         "data": ["limit": "retained_bytes", "max": 67108864]])
            } else {
                _ = effects.increment()
                respond(["type": "response", "revisions": NSNull(), "id": message["id"]!, "trace_id": "trace", "result": "created"])
            }
            return true
        }
        let value = try await ServerClient.write(.flowCustomize(directory: "/", name: "code"), location: peer.location)
        #expect(value == "\"created\"")
        #expect(effects.get() == 1)
    }

    @Test(.timeLimit(.minutes(1))) @MainActor
    func workSteerWithAnUnreadableSuccessStaysUnconfirmed() async throws {
        let peer = try ServerPeer()
        peer.serve { message, respond in
            respond(["type": "response", "revisions": ["planning": 7], "id": message["id"]!,
                     "trace_id": "trace", "result": NSNull()])
            return false
        }
        let directory = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = WorkStore(transport: LiveWorkTransport(location: peer.location), directory: directory)
        let work = WorkId("task_fixture")
        let window = store.window()
        let composer = window.composer(for: .work(work))
        let target = WorkSteerTarget(.work(workId: work), title: "Review", machine: nil)
        composer.edit("Check again", to: target)
        await composer.submit(to: window, target: target)
        guard case .unconfirmed("Check again") = composer.receipt else {
            Issue.record("An unreadable success should leave the original text unconfirmed")
            return
        }
        #expect(composer.draft.isEmpty && composer.draftTarget == nil)
    }

    @Test(.timeLimit(.minutes(1)), arguments: ["outcome_unknown", "unavailable"])
    func workSteerRetriesALostLinkWithOneKeyAndStopsOnAnUnconfirmedReply(code: String) async throws {
        let peer = try ServerPeer()
        let requests = Mutex(0)
        let target = SteerTarget.session(sessionId: "session_fixture")
        let change = ServedWrite.steerSend(target: target, body: "Check again", delivery: .afterTurn,
                                           work: WorkId("task_fixture"), machine: "studio")
        let expected = try JSONEncoder().encode(change)
        @Sendable func check(_ message: [String: Any]) {
            _ = requests.increment()
            #expect(message["idempotency_key"] as? String == "retry-steer")
            let operation = try? JSONSerialization.jsonObject(with: expected) as? NSDictionary
            #expect(message["operation"] as? NSDictionary == operation)
        }
        peer.serve { message, _ in
            check(message)
            peer.serve { retry, respond in
                check(retry)
                respond(["type": "error", "revisions": NSNull(), "id": retry["id"]!, "code": code,
                         "machine": NSNull(), "sentence": "Could not confirm delivery", "data": NSNull()])
                return false
            }
            return false
        }
        let transport = LiveWorkTransport(location: peer.location)
        do {
            _ = try await transport.sendSteer("Check again", to: target, task: WorkId("task_fixture"), on: "studio",
                                               delivery: .afterTurn, requestID: "retry-steer")
            Issue.record("An unknown outcome was reported as saved")
        } catch {
            #expect(error.leavesWriteUnconfirmed)
            if code == "outcome_unknown" {
                #expect((error as? ServerError)?.code == .outcomeUnknown)
            } else {
                #expect(error is UnconfirmedWrite)
            }
        }
        #expect(requests.get() == 2)
    }

    @Test(arguments: ["busy", "outcome_unknown"])
    func aDispatchedFailureIsNeverRetried(code: String) async throws {
        let peer = try ServerPeer()
        let effects = Mutex<Int>(0)
        peer.serve { message, respond in
            guard message["type"] as? String == "request" else { return true }
            _ = effects.increment()
            respond(["type": "error", "revisions": NSNull(), "id": message["id"]!, "code": code,
                     "machine": NSNull(), "sentence": "reply could not be delivered", "data": ["limit": "retained_bytes"]])
            return true
        }
        do {
            _ = try await ServerClient.write(.flowCustomize(directory: "/", name: "code"), location: peer.location)
            Issue.record("A failed request succeeded")
        } catch { #expect((error as? ServerError)?.code?.rawValue == code) }
        #expect(effects.get() == 1)
    }

    @Test(arguments: [true, false])
    func aRequestTheServerCannotParseNamesBothBuilds(parse: Bool) async throws {
        let peer = try ServerPeer()
        // A malformed request and an unknown operation both identify the kind.
        let diagnostic = "config.theme: missing field `path`"
        let instruction = "this server has no operation config.theme; update the selected installation"
        let refusal = parse ? FailureText.machine(diagnostic) : .sentence(instruction)
        peer.serve { message, respond in
            guard message["type"] as? String == "request" else { return true }
            respond(["type": "error", "revisions": NSNull(), "id": message["id"]!, "code": "invalid",
                     "sentence": refusal.sentence as Any, "machine": refusal.machine as Any,
                     "data": ["kind": "config.theme"]])
            return true
        }
        do {
            _ = try await ServerClient.configuration(.configTheme(value: nil), location: peer.location)
            Issue.record("A refused request succeeded")
        } catch {
            let client = "\(LaunchJournal.appVersion)+\(DesktopLog.sourceRevision)"
            let guidance = "The server (test) can't read what this Loopflow (\(client)) asked. Update the older one."
            #expect(FailureText(error) == (parse ? .sentence(guidance, machine: diagnostic) : refusal))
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
        let request = Task { try await ServerClient.read(.machineLs, location: peer.location) }
        peer.waitForMessage { $0["type"] as? String == "request" }
        request.cancel()
        do {
            _ = try await request.value
            Issue.record("A cancelled read returned a reading")
        } catch { #expect(error is CancellationError) }
        // The connection stays open; the dropped late answer does not corrupt it.
        let reading = try await ServerClient.read(.machineLs, location: peer.location)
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
        let subscription = ServerClient.watchReadings(.workLs(), as: String.self, location: peer.location)
        var frames = subscription.updates.makeAsyncIterator()
        peer.waitForMessage { $0["type"] as? String == "subscribe" }
        for _ in 0..<ServerLink.stalledReads {
            do {
                _ = try await ServerClient.read(.machineLs, location: peer.location, deadline: .milliseconds(20))
                Issue.record("An unanswered read returned")
            } catch {
                #expect(error.localizedDescription.contains("did not answer in time"))
            }
        }
        let outage = try #require(try await frames.next())
        #expect(outage.unavailable != nil)
        subscription.cancel()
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
                         "machine": NSNull(), "sentence": "Dashboard changed; read it again before editing", "data": NSNull()])
            }
            return true
        }
        do {
            _ = try await ServerClient.write(.flowCustomize(directory: "/", name: "code"), location: peer.location)
            Issue.record("A refused write succeeded")
        } catch {
            #expect((error as? ServerError)?.code == .conflict)
            #expect((error as? ServerError)?.mayHaveHappened == false)
            #expect(error.localizedDescription == "Dashboard changed; read it again before editing")
        }
        let written = try await ServerClient.write(.flowCustomize(directory: "/", name: "code"), location: peer.location)
        #expect(try JSONDecoder().decode([String: String].self, from: Data(written.utf8)) == ["path": "/r/.lf/graphs/code.yaml"])
    }

    @Test func servedReadDeadlineDoesNotExpireWrites() async throws {
        let peer = try ServerPeer()
        peer.serve { message, respond in
            guard let operation = message["operation"] as? [String: Any],
                  operation["kind"] as? String == "flow.customize" else { return true }
            // The write takes longer than the read deadline, then answers normally.
            Thread.sleep(forTimeInterval: 0.1)
            respond(["type": "response", "revisions": NSNull(), "id": message["id"]!, "trace_id": "trace",
                     "result": ["path": "/r/.lf/graphs/code.yaml"]])
            return true
        }
        let link = try await ServerLink.open(.unix(path: peer.path))
        let query = RegistryQuery.served(readDeadline: .milliseconds(20)) { link }
        do {
            _ = try await query.repositoryPath(WorkId("repo_fixture"))
            Issue.record("An unanswered read returned")
        } catch {
            #expect(error.localizedDescription == LinkLoss.unanswered.sentence)
            #expect(ServerLink.lostLink(error))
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
        let first = Task { try await ServerClient.read(.machineLs, location: peer.location) }
        let second = Task { try await ServerClient.read(.machinesState(), location: peer.location) }
        for pending in [first, second] {
            do {
                _ = try await pending.value
                Issue.record("A request outlived its connection")
            } catch {
                #expect(error.localizedDescription.contains("Server disconnected"))
                #expect(ServerLink.lostLink(error))
            }
        }
        peer.serve { message, respond in
            if message["type"] as? String == "request" {
                respond(["type": "response", "revisions": NSNull(), "id": message["id"]!, "trace_id": "trace", "result": "/src/again"])
            }
            return true
        }
        #expect(try await ServerClient.read(.repoPath(id: WorkId("repo_1")), location: peer.location).decode(String.self) == "/src/again")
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
                     "frame": ["answers": NSNull(), "unavailable": NSNull(), "body": "baseline", "read_at": NSNull()]])
            return true
        }
        let subscription = ServerClient.watchReadings(.workLs(), as: String.self, location: peer.location)
        var frames = subscription.updates.makeAsyncIterator()
        defer { subscription.cancel() }
        let baseline = try #require(try await frames.next())
        #expect(baseline.body == "baseline")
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
                         "frame": ["answers": message["mark"]!, "unavailable": NSNull(), "read_at": NSNull(), "body": "confirmed"]])
            case "cancel": return false
            default: break
            }
            return true
        }
        // Only the newest confirmation needs replay; it answers every earlier request.
        for id in UInt64(1)...100 { subscription.checkpoint(id) }
        let outage = try #require(try await frames.next())
        #expect(outage.unavailable == .sentence(LinkLoss.disconnected.sentence))
        let confirmed = try #require(try await frames.next())
        #expect(confirmed.body == "confirmed")
        #expect(confirmed.answers == 100)
    }

    @Test func disconnectedWatchKeepsItsQueuedBaselineUntilTheConsumerReadsIt() async throws {
        let peer = try ServerPeer()
        peer.serve { message, respond in
            guard message["type"] as? String == "subscribe" else { return true }
            let id = message["id"]!
            respond(["type": "response", "revisions": NSNull(), "id": id, "trace_id": "trace", "result": NSNull()])
            respond(["type": "reading", "id": id, "resume": "queued-baseline",
                     "frame": ["answers": NSNull(), "unavailable": NSNull(), "body": "baseline", "read_at": NSNull()]])
            return false
        }
        let attempts = Mutex(0)
        let subscription = ServerLink.subscribe(.workLs()) {
            switch attempts.increment() {
            case 2, 3: throw ServerWatchUnavailable(.sentence(LinkLoss.disconnected.sentence))
            default: return try await ServerLink.open(.unix(path: peer.path))
            }
        }.frames(String.self)
        defer { subscription.cancel() }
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
                         "frame": ["answers": message["mark"]!, "unavailable": NSNull(), "read_at": NSNull(), "body": "baseline"]])
            case "cancel": return false
            default: break
            }
            return true
        }
        // Do not consume the original stream until the replacement watch is live.
        let deadline = Date().addingTimeInterval(10)
        while !resumed.get(), Date() < deadline { try await Task.sleep(for: .milliseconds(5)) }
        try #require(resumed.get())
        var frames = subscription.updates.makeAsyncIterator()
        let baseline = try #require(try await frames.next())
        #expect(baseline.body == "baseline")
        #expect(baseline.answers == nil)
        let outage = try #require(try await frames.next())
        #expect(outage.unavailable == .sentence(LinkLoss.disconnected.sentence))
        let confirmed = try #require(try await frames.next())
        #expect(confirmed.body == "baseline")
        #expect(confirmed.answers == 0)
        #expect(attempts.get() == 4)
        subscription.cancel()
        #expect(try await frames.next() == nil)
    }

    @Test func stalledHandshakeFailsWithinTheBoundAndTheNextRequestReopens() async throws {
        let peer = try ServerPeer()
        peer.stall()
        let started = Date()
        do {
            _ = try await ServerClient.read(.machineLs, location: peer.location)
            Issue.record("A stalled handshake produced a reading")
        } catch {
            #expect(error.localizedDescription == "Loopflow server did not answer within 10s; check lf server status")
            #expect(ServerLink.lostLink(error))
        }
        let elapsed = Date().timeIntervalSince(started)
        #expect(elapsed >= 9 && elapsed < 20, "waited \(elapsed)s")
        peer.serve { message, respond in
            if message["type"] as? String == "request" {
                respond(["type": "response", "revisions": NSNull(), "id": message["id"]!, "trace_id": "trace", "result": "/src/after-stall"])
            }
            return true
        }
        #expect(try await ServerClient.read(.repoPath(id: WorkId("repo_1")), location: peer.location).decode(String.self) == "/src/after-stall")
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
        let subscription = ServerClient.subscribe(.workLs(), location: peer.location)
        defer { subscription.cancel() }
        peer.waitForMessage { $0["type"] as? String == "subscribe" }
        #expect(try await ServerClient.read(.machineLs, location: peer.location).decode(String.self) == "independent")
        release.signal()
        var frames = subscription.updates.makeAsyncIterator()
        guard case .reading(let first) = try await frames.next(),
              case .reading(let second) = try await frames.next() else {
            Issue.record("Expected two ordered bulk readings")
            return
        }
        #expect(try first.decode(String.self) == "first")
        #expect(try second.decode(String.self) == "second")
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
        #expect(try await ServerClient.read(.repoPath(id: WorkId("repo_1")), location: peer.location).decode(String.self) == big)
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
            _ = try await ServerClient.read(.repoPath(id: WorkId("repo_1")), location: peer.location)
            Issue.record("An oversized response bypassed the control connection's limit")
        } catch { #expect(error is RegistryQueryError) }
    }

    @Test func anotherBuildKeepsServingCompatibleReadsAndActions() async throws {
        let peer = try ServerPeer()
        peer.serve { message, respond in
            guard let id = message["id"], let operation = message["operation"] as? [String: Any],
                  let kind = operation["kind"] as? String else { return true }
            let result: Any
            switch kind {
            case "machine.ls": result = ["id": "home_fixture", "older_field": true] as [String: Any]
            case "work.ls": result = [String: Any]()
            case "repo.path": result = "/repo"
            case "flow.customize": result = ["path": "/repo/code.yaml"]
            default:
                respond(["type": "error", "id": id, "code": "invalid", "machine": NSNull(), "sentence": "Unknown operation: \(kind)",
                         "data": ["kind": kind], "revisions": NSNull()])
                return true
            }
            respond(["type": "response", "id": id, "trace_id": "trace", "revisions": NSNull(), "result": result])
            return true
        }
        let query = RegistryQuery(serve: { try await ServerClient.read($0, location: peer.location) },
                                  operate: { try await ServerClient.request($0, location: peer.location) })
        do {
            _ = try await query.works()
            Issue.record("A Work list without works decoded")
        } catch {
            let client = "\(LaunchJournal.appVersion)+\(DesktopLog.sourceRevision)"
            #expect(error.localizedDescription == "This Loopflow (\(client)) can't read what the server (test) sent. (missing works at root)")
        }
        do {
            _ = try await query.workProof(work: WorkId("task_fixture"))
            Issue.record("The older peer accepted an unknown operation")
        } catch let error as ServerError {
            #expect(error.code == .invalid)
            #expect(error.failure.sentence?.contains("work.proof") == true)
        }
        #expect(try await query.repositoryPath(WorkId("repo_fixture")) == "/repo")
        #expect(try await query.customizeGraph("code", cwd: "/repo") == "/repo/code.yaml")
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
                respond(["type": "reading", "id": id, "resume": "fixture-checkpoint", "frame": ["read_at": NSNull(), "answers": 1, "unavailable": NSNull(), "body": NSNull()]])
            case ("mark", _):
                #expect(message["mark"] as? Int == 4)
                let id = subscriptionID.get()!
                respond(["type": "reading", "id": id, "resume": "fixture-checkpoint", "frame": ["read_at": NSNull(), "answers": 4, "unavailable": "gone", "body": NSNull()]])
                respond(["type": "error", "revisions": NSNull(), "id": id, "code": "unavailable", "machine": NSNull(), "sentence": "gone", "data": NSNull()])
            case ("request", _):
                respond(["type": "response", "revisions": NSNull(), "id": message["id"]!, "trace_id": "trace", "result": "still here"])
            default: break
            }
            return true
        }
        let subscription = ServerClient.watchReadings(.workLs(), as: String.self, location: peer.location)
        var frames = subscription.updates.makeAsyncIterator()
        let first = try #require(try await frames.next())
        #expect(first.answers == 1)
        subscription.checkpoint(4)
        let last = try #require(try await frames.next())
        #expect(last.unavailable == .machine("gone"))
        do {
            _ = try await frames.next()
            Issue.record("An ended subscription kept its stream open")
        } catch {
            #expect((error as? ServerError)?.code == .unavailable)
            #expect(error.localizedDescription == "gone")
        }
        // The connection outlives the subscription.
        #expect(try await ServerClient.read(.repoPath(id: WorkId("repo_1")), location: peer.location).decode(String.self) == "still here")
        subscription.cancel()
    }

    @Test func repeatedDiscoveryKeepsSetupGuidanceOutOfServerDiagnostics() async {
        let location = ServerLocation(startsServer: true) { args in
            if args == ["install", "server"] { throw RegistryQueryError("Enable background items.") }
            return #"{"socket":"/fixture","ready":false,"error":"connect: ECONNREFUSED"}"#
        }
        await #expect { try await location.path() } throws: { error in
            FailureText(error) == .sentence("Enable background items.")
        }
        await #expect { try await location.path() } throws: { error in
            FailureText(error) == .sentence("Initial setup failed. Enable background items.", machine: "connect: ECONNREFUSED")
        }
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
            error.localizedDescription == "Loopflow's server isn't running. Open Loopflow, or run lf install server. Connection refused"
        }
        #expect(try await location.path() == "/fixture")
    }

    @Test(arguments: [false, true])
    func failedSetupDoesNotRegisterOnWorkRefresh(unreadyReply: Bool) async throws {
        let root = URL(fileURLWithPath: "/tmp").appendingPathComponent("server-\(UUID().uuidString)")
        let fm = FileManager.default
        try fm.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: root) }
        let lf = try BuiltLf(home: root)
        for args in [["init", "-b", "main"], ["config", "user.name", "Fixture Person"],
                     ["config", "user.email", "fixture@example.invalid"], ["commit", "--allow-empty", "-m", "Fixture"]] {
            _ = try await lf.run(args, executable: "/usr/bin/git")
        }
        _ = try await lf.run(["task", "create", "--title", "Recovered Work", "--json"])
        let diagnosis = "fixture Background Items disabled"
        let installs = Mutex(0)
        let status = Mutex(#"{"socket":"/unused","ready":false,"error":"fixture server stopped"}"#)
        let location = ServerLocation(startsServer: true) { args in
            if args == ["install", "server"] {
                _ = installs.increment()
                if unreadyReply {
                    return #"{"socket":"/unused","ready":false,"error":"\#(diagnosis)"}"#
                }
                throw RegistryQueryError(diagnosis)
            }
            #expect(args == ["server", "status"])
            return status.get()
        }
        let query = ServedRead.workLs()
        await #expect {
            try await ServerClient.read(query, location: location)
        } throws: {
            $0.localizedDescription.contains(diagnosis)
        }

        let subscriptions = (0..<2).map { _ in ServerClient.watchReadings(query, as: WorkList.self, location: location) }
        let server = LocalServerFixture(lf)
        do {
            await #expect {
                try await ServerClient.read(query, location: location)
            } throws: {
                $0.localizedDescription.contains(diagnosis)
            }
            for subscription in subscriptions {
                let frame = try #require(try await subscription.updates.first { _ in true })
                #expect(frame.unavailable?.line.contains(diagnosis) == true)
                #expect(frame.body == nil)
            }
            #expect(installs.get() == 1)

            // Reveal readiness only after both subscriptions observed the outage.
            status.set(try await server.status())
            // A pending connection may still have observed the stopped server.
            // Wait for the watches to establish the shared connection before reading.
            for subscription in subscriptions {
                let frame = try #require(try await subscription.updates.first { $0.unavailable == nil })
                #expect(frame.body?.works.contains { $0.title == "Recovered Work" } == true)
            }
            let reading = try await ServerClient.read(query, location: location)
            #expect(reading.text.contains("Recovered Work"))
            #expect(installs.get() == 1)
        } catch {
            for subscription in subscriptions { subscription.cancel() }
            await server.stop()
            throw error
        }
        for subscription in subscriptions { subscription.cancel() }
        await server.stop()
    }

    @Test func rawOperationForwardsJSONPayloadWithRequestId() async throws {
        let peer = try ServerPeer()
        let workID = "task_00000000000040008000000000000001"
        peer.serve { message, respond in
            guard message["type"] as? String == "request" else { return true }
            let operation = message["operation"] as? [String: Any]
            if operation?["kind"] as? String == "work.update" {
                #expect(message["idempotency_key"] as? String == "req-raw-1")
                #expect(operation?["work_id"] as? String == workID)
                #expect(operation?["notes"] as? String == "From page")
                #expect(operation?["rank"] is NSNull)
                respond(["type": "response", "revisions": NSNull(), "id": message["id"]!, "trace_id": "trace",
                         "result": ["id": workID, "sync": ["actions": []]]])
            } else {
                respond(["type": "error", "revisions": NSNull(), "id": message["id"]!, "code": "invalid",
                         "sentence": NSNull(), "machine": "bad operation", "data": NSNull()])
            }
            return true
        }
        let op = JSONValue.object([
            "kind": .string("work.update"), "work_id": .string(workID),
            "notes": .string("From page"), "rank": .null,
        ])
        let raw = try await ServerClient.rawOperation(op, requestID: "req-raw-1", location: peer.location)
        #expect(try raw.decode(JSONValue.self)["id"] == .string(workID))

        do {
            _ = try await ServerClient.rawOperation(.object(["kind": .string("unknown.op")]), location: peer.location)
            Issue.record("Expected ServerError")
        } catch let error as ServerError {
            #expect(error.code == .invalid && error.failure == .machine("bad operation"))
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
    private let machine: String?

    init(machine: String? = nil) throws {
        self.machine = machine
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
                    "build": "test", "executable_sha256": String(repeating: "f", count: 64),
                    "machine": machine.map { ["id": $0] as Any } ?? NSNull(),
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
