import Foundation
import Loopflow
import Synchronization
import Testing
@testable import LoopflowMobile

@MainActor
struct MobileControlConnectionTests {
    @Test func idleControlLossAndReturnDoNotNeedATaskListReading() async throws {
        let first = PhoneControlPeer(machine: "paired-machine")
        let next = PhoneControlPeer(machine: "paired-machine")
        defer { first.close(); next.close() }
        let peers = Mutex([first, next])
        let endpoint = ServerEndpoint(
            client: ServerClientIdentity(kind: "mobile", platform: "ios", name: "Loopflow", version: "test"),
            control: { try peers.withLock {
                guard !$0.isEmpty else { throw RegistryQueryError("Unexpected hello") }
                return $0.removeFirst()
            } },
            ticketed: { throw RegistryQueryError("Unexpected ticket") })
        let client = RemoteMobileClient(
            savedMachine: SavedMachine(endpoint: try #require(URL(string: "https://machine.invalid")), machineID: "paired-machine"),
            endpoint: endpoint)
        let changes = PendingChanges(send: { _, _ in nil }, transportReportsLink: true)
        client.reportControlLink(to: changes)
        #expect(try await client.themeChoice() == "fixture-theme")
        #expect(changes.link == .connected)

        first.close()
        try await eventually("control closes even with no subscriptions", timeout: .seconds(2)) { changes.link == .blip }
        #expect(try await client.themeChoice() == "fixture-theme")
        #expect(changes.link == .connected)
    }

    @Test(arguments: [nil, "other-machine"] as [String?])
    func aRejectedWelcomeClosesTheLinkAndTheNextRequestGreetsAgain(machine: String?) async throws {
        let rejected = PhoneControlPeer(machine: machine)
        let accepted = PhoneControlPeer(machine: "paired-machine")
        defer {
            rejected.close()
            accepted.close()
        }
        let peers = Mutex([rejected, accepted])
        let endpoint = ServerEndpoint(
            client: ServerClientIdentity(kind: "mobile", platform: "ios", name: "Loopflow", version: "test"),
            control: {
                try peers.withLock { peers in
                    guard !peers.isEmpty else { throw RegistryQueryError("Unexpected hello") }
                    return peers.removeFirst()
                }
            },
            ticketed: { throw RegistryQueryError("Unexpected ticket") })
        let address = try #require(URL(string: "https://machine.invalid"))
        let client = RemoteMobileClient(savedMachine: SavedMachine(endpoint: address, machineID: "paired-machine"),
                                        endpoint: endpoint)

        do {
            _ = try await client.themeChoice()
            Issue.record("Expected the phone to reject the welcome")
        } catch let error as RegistryQueryError {
            #expect(error.message.contains(machine == nil ? "did not return its identity" : "different Machine"))
        }
        try await eventually("the phone closes the rejected connection", timeout: .seconds(2)) {
            rejected.closed
        }
        #expect(try await client.themeChoice() == "fixture-theme")
    }
}

private actor PhoneControlPeer: ServerCarrier {
    private let machine: String?
    private let responses: AsyncStream<Data>
    private nonisolated let reply: AsyncStream<Data>.Continuation
    private nonisolated let closeState = Mutex(false)

    nonisolated var closed: Bool { closeState.withLock { $0 } }

    init(machine: String?) {
        self.machine = machine
        (responses, reply) = AsyncStream.makeStream()
    }

    func send(_ message: Data) throws {
        let request = try JSONDecoder().decode(JSONValue.self, from: message)
        let response: [String: Any]
        if request["type"] == .string("hello") {
            response = [
                "type": "welcome", "client_id": "phone", "instance": "fixture", "build": "test",
                "revision": ServerProtocol.revision, "server_revision": ServerProtocol.revision,
                "min_revision": ServerProtocol.minRevision, "executable_sha256": String(repeating: "f", count: 64),
                "machine": machine.map { ["id": $0] as Any } ?? NSNull(),
                "limits": ["max_message": 1_048_576, "max_connections": 64, "max_open": 256, "max_retained_bytes": 67_108_864],
            ]
        } else {
            guard case .string(let id) = request["id"] else { throw RegistryQueryError("Missing request ID") }
            response = [
                "type": "response", "id": id, "trace_id": "fixture", "revisions": NSNull(),
                "result": ["path": "/config.yaml", "key": "theme", "value": "fixture-theme", "lifecycle": "live"],
            ]
        }
        reply.yield(try JSONSerialization.data(withJSONObject: response))
    }

    func receive() async -> Data? {
        await responses.first { _ in true }
    }

    nonisolated func close() {
        closeState.withLock { $0 = true }
        reply.finish()
    }
}
