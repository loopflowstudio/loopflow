import Foundation
import Loopflow
import Synchronization
import Testing
@testable import LoopflowMobile

@MainActor
struct MobileControlConnectionTests {
    @Test func placementStaysTheSameWhenPullRequestMetadataChanges() async throws {
        let peer = PhoneControlPeer(machine: "paired-machine")
        defer { peer.close() }
        let endpoint = ServerEndpoint(
            client: ServerClientIdentity(kind: "mobile", platform: "ios", name: "Loopflow", version: "test"),
            control: { peer }, ticketed: { throw RegistryQueryError("Unexpected ticket") })
        let client = RemoteMobileClient(
            savedMachine: SavedMachine(endpoint: try #require(URL(string: "https://machine.invalid")), machineID: "paired-machine"),
            endpoint: endpoint)
        let work = WorkId("task_phone")
        let first = try await client.placement(for: work)
        #expect(first.address?.machine == "paired-machine")
        await peer.clearPullRequest()
        #expect(try await client.placement(for: work) == first)
    }

    @Test(arguments: ["redeem", "expired_again", "closed", "ended"])
    func expiredTerminalTicketRetriesAttachOnlyOnce(next: String) async throws {
        let peer = PhoneControlPeer(machine: "paired-machine", terminalEnds: next == "ended")
        defer { peer.close() }
        let endpoint = ServerEndpoint(
            client: ServerClientIdentity(kind: "mobile", platform: "ios", name: "Loopflow", version: "test"),
            control: { peer }, ticketed: { throw RegistryQueryError("Unexpected bulk ticket") })
        let expired = ServerError(code: "conflict", failure: .sentence("Ticket expired"), data: .object(["reason": .string("ticket_expired")]))
        let carrier = TerminalFixtureCarrier()
        var redeemed: [String] = []
        var current = true
        let client = RemoteMobileClient(
            savedMachine: SavedMachine(endpoint: try #require(URL(string: "https://machine.invalid")), machineID: "paired-machine"),
            endpoint: endpoint, openTerminal: { _, ticket in
                redeemed.append(ticket)
                if redeemed.count == 1 {
                    current = next != "closed"
                    throw expired
                }
                if next == "expired_again" { throw expired }
                return carrier
            })

        do {
            let attachment = try await client.terminalAttachment(.shell, work: WorkId("task_phone")) { current }
            #expect(next == "redeem")
            #expect(attachment.address == .shell(machine: "paired-machine", workspace: WorkspaceId(rawValue: "ws_replacement"),
                                                shellID: "mobile-task_phone"))
            attachment.close()
        } catch {
            if next == "closed" { #expect(error is CancellationError) }
            else {
                #expect(next == "expired_again" || next == "ended")
                #expect((error as? ServerError)?.ticketExpired == true)
            }
        }
        #expect(redeemed == (["closed", "ended"].contains(next) ? ["ticket-1"] : ["ticket-1", "ticket-2"]))
        // Each ticket first looks up which Machine and Workspace hold the shell.
        let attach = ["work.show", "workspace.ls", "workspace.shell.attach"].map(JSONValue.string)
        #expect(await peer.operations == (next == "closed" ? attach : attach + attach))
    }

    @Test func replacementDuringControlOpenClosesTheLateConnectionWithoutSending() async throws {
        let peer = PhoneControlPeer(machine: "paired-machine")
        defer { peer.close() }
        let opening = AsyncStream<CheckedContinuation<Void, Never>>.makeStream()
        let endpoint = ServerEndpoint(
            client: ServerClientIdentity(kind: "mobile", platform: "ios", name: "Loopflow", version: "test"),
            control: {
                await withCheckedContinuation { opening.continuation.yield($0) }
                return peer
            }, ticketed: { throw RegistryQueryError("Unexpected ticket") })
        let address = try #require(URL(string: "https://machine.invalid"))
        let client = RemoteMobileClient(savedMachine: SavedMachine(endpoint: address, machineID: "paired-machine"),
                                        endpoint: endpoint)
        let read = Task { try await client.machineTheme() }
        var attempts = opening.stream.makeAsyncIterator()
        let admit = try #require(await attempts.next(isolation: MainActor.shared))
        client.invalidate()
        admit.resume()
        await #expect(throws: (any Error).self) { try await read.value }
        try await eventually("retired control closes", timeout: .seconds(2)) { peer.closed }
        #expect(await peer.operations.isEmpty)
    }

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
        let changes = PendingChanges(send: { _, _ in ServerAnswer(result: RawJSON(Data("null".utf8)), revisions: nil) }, transportReportsLink: true)
        client.reportControlLink(to: changes)
        _ = try await client.machineTheme()
        #expect(changes.link == .connected)

        first.close()
        try await eventually("control closes even with no subscriptions", timeout: .seconds(2)) { changes.link == .blip }
        _ = try await client.machineTheme()
        #expect(changes.link == .connected)
        #expect(await next.operations == [.string("config.theme")])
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
            _ = try await client.machineTheme()
            Issue.record("Expected the phone to reject the welcome")
        } catch let error as RegistryQueryError {
            #expect(error.message.contains(machine == nil ? "did not return its identity" : "different Machine"))
        }
        try await eventually("the phone closes the rejected connection", timeout: .seconds(2)) {
            rejected.closed
        }
        _ = try await client.machineTheme()
        #expect(await accepted.operations == [.string("config.theme")])
    }
}

private actor PhoneControlPeer: ServerCarrier {
    private let machine: String?
    private let responses: AsyncStream<Data>
    private nonisolated let reply: AsyncStream<Data>.Continuation
    private nonisolated let closeState = Mutex(false)
    private let terminalEnds: Bool
    private(set) var operations: [JSONValue] = []

    nonisolated var closed: Bool { closeState.withLock { $0 } }

    init(machine: String?, terminalEnds: Bool = false) {
        self.machine = machine
        self.terminalEnds = terminalEnds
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
            let kind = request["operation"]["kind"]
            operations.append(kind)
            let attaches = operations.filter { $0 == .string("workspace.shell.attach") }.count
            if kind == .string("workspace.shell.attach") && terminalEnds && attaches == 2 {
                response = ["type": "error", "id": id, "code": "not_found",
                            "machine": NSNull(), "sentence": "Shell ended", "data": NSNull(), "revisions": NSNull()]
            } else {
                let result: [String: Any] = if kind == .string("workspace.shell.attach") {
                    ["ticket": "ticket-\(attaches)", "expires_in_ms": 1]
                } else if kind == .string("work.show") {
                    try Self.fixture("contract_work", key: "detail")
                } else if kind == .string("workspace.ls") {
                    try workspaces(moved: attaches > 0)
                } else {
                    ["path": "/config.yaml", "key": "theme", "value": "fixture-theme", "lifecycle": "live", "themes": []]
                }
                response = ["type": "response", "id": id, "trace_id": "fixture", "revisions": NSNull(), "result": result]
            }
        }
        reply.yield(try JSONSerialization.data(withJSONObject: response))
    }

    func receive() async -> Data? {
        await responses.first { _ in true }
    }

    private var hasPullRequest = true

    func clearPullRequest() { hasPullRequest = false }

    private func workspaces(moved: Bool) throws -> [String: Any] {
        var result = try Self.fixture("contract_workspace")
        var rows = try #require(result["workspaces"] as? [[String: Any]])
        if moved { rows[0]["id"] = "ws_replacement" }
        if !hasPullRequest { rows[0]["pull_request"] = NSNull() }
        result["workspaces"] = rows
        return result
    }

    private static func fixture(_ name: String, key: String? = nil) throws -> [String: Any] {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../tests/fixtures/dto/\(name).json").standardized
        let value = try JSONSerialization.jsonObject(with: Data(contentsOf: url))
        let object = try #require(value as? [String: Any])
        guard let key else { return object }
        return try #require(object[key] as? [String: Any])
    }

    nonisolated func close() {
        closeState.withLock { $0 = true }
        reply.finish()
    }
}

@MainActor
private final class TerminalFixtureCarrier: TerminalCarrier {
    func sendBytes(_ bytes: Data) async throws { Issue.record("Redeeming a ticket must not send input") }
    func receiveBytes() async throws -> Data { throw CancellationError() }
    func close() {}
}
