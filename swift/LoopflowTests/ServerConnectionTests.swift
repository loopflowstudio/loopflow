#if os(macOS)
import Darwin
import Foundation
import Testing
import ViewInspector
@testable import LoopflowMac

@Suite(.serialized)
@MainActor
struct ServerConnectionTests {
    @Test func serverConnectionRoundTripsAndRequiresNullableKeys() throws {
        let fixture = try loadFixture("server_connection_reading_ended_replaced.json")
        let reading = try roundTrip(ServerConnectionReading.self, fixture)
        #expect(reading.state == .ended)
        #expect(reading.close == .replaced)
        try requireKeys(ServerConnectionReading.self, in: fixture, ["message", "close", "take_over_cost"])
    }

    @Test func statusSocketFitsTheUnixAddressIncludingItsTerminator() {
        let home = URL(fileURLWithPath: "/tmp/isolated/app-home")
        let preferred = ServerConnection.statusSocket(in: home)
        #expect(preferred.deletingLastPathComponent().deletingLastPathComponent().path == home.path)
        #expect(preferred.lastPathComponent == "status.sock")
        let capacity = MemoryLayout.size(ofValue: sockaddr_un().sun_path)
        let long = home.appendingPathComponent(String(repeating: "é", count: capacity / 3))
        let fallback = ServerConnection.statusSocket(in: long)
        #expect(fallback.path.hasPrefix("/tmp/lf-view-"))
        #expect(fallback.path.utf8.count < capacity)
    }

    @Test(arguments: [
        (nil, nil),
        (.finished, nil),
        (.replaced, "Session terminal replaced; reattach by Session."),
        (.retired, "Session terminal retired; resume when needed."),
    ] as [(ServerConnectionReading.Close?, String?)])
    func orderlyClosePreservesItsReasonWithoutRetry(close: ServerConnectionReading.Close?, message: String?) async throws {
        let connection = ServerConnection()
        defer { connection.stop() }
        try connection.start { _ in }
        var relay: Relay? = try Relay(connection)
        try relay?.publish(generation: 1, state: .ended, nativeReady: false, message: message, close: close)
        try await wait { connection.reading.state == .ended }
        #expect(connection.reading.title == (message ?? "Session ended."))
        #expect(!connection.reading.acceptsInput)
        #expect(!connection.canRetry)
        connection.retry()
        #expect(try relay?.pendingAction() == nil)
        relay = nil
        try await Task.sleep(for: .milliseconds(60))
        connection.relayExited()
        #expect(connection.reading.state == .ended)
        #expect(connection.reading.close == close)
    }

    @Test func relayExitAllowsOnlyItsFinalReasonThrough() async throws {
        let connection = ServerConnection()
        defer { connection.stop() }
        var states: [ServerConnectionReading.State] = []
        try connection.start { states.append($0.state) }
        let relay = try Relay(connection)
        connection.relayExited()
        #expect(connection.reading.title == "Terminal disconnected.")
        #expect(!connection.canRetry)
        try relay.publish(generation: 1, state: .connected)
        try relay.publish(generation: 1, state: .ended, nativeReady: false, close: .replaced)
        try await wait { connection.reading.state == .ended }
        #expect(states == [.connecting, .unavailable, .ended])
        #expect(connection.reading.close == .replaced)
    }

    @Test func openingWaitsForNativeReadinessAndRecoversInPlace() async throws {
        let connection = ServerConnection()
        defer { connection.stop() }
        try connection.start { _ in }
        #expect(connection.reading.title == nil)
        #expect(!connection.reading.acceptsInput)
        let relay = try Relay(connection)
        try relay.publish(generation: 1, state: .connected, nativeReady: false)
        try await wait { connection.reading.state == .connected }
        #expect(!connection.reading.acceptsInput)
        #expect(connection.reading.title == nil)
        #expect(connection.reading.attachment == .opening)
        try relay.publish(generation: 1, state: .connected)
        try await wait { connection.reading.acceptsInput }
        #expect(connection.reading.title == nil)
        #expect(connection.reading.attachment == .usable)
        try relay.publish(generation: 2, state: .reconnecting)
        try await wait { connection.reading.state == .reconnecting }
        #expect(connection.reading.title == "Reconnecting… Input paused; last screen may be stale.")
        #expect(!connection.reading.acceptsInput)
        try relay.publish(generation: 2, state: .connected)
        try await wait { connection.reading.acceptsInput }
        #expect(connection.reading.title == nil)
        #expect(connection.reading.attachment == .usable)
    }

    @Test func brokenStatusStreamPausesInputAndFreshStreamRestoresIt() async throws {
        let connection = ServerConnection()
        defer { connection.stop() }
        try connection.start { _ in }
        var relay: Relay? = try Relay(connection)
        try relay?.publish(generation: 1, state: .connected)
        try await wait { connection.reading.acceptsInput }
        relay = nil
        try await wait { connection.reading.state == .unavailable }
        #expect(!connection.reading.acceptsInput)
        #expect(connection.reading.title == "Connection status unavailable. Input paused.")
        #expect(!connection.canRetry)
        relay = try Relay(connection)
        try relay?.publish(generation: 2, state: .connected)
        try await wait { connection.reading.acceptsInput }
        #expect(connection.reading.generation == 2)
    }

    @Test func replacementSocketMustOfferRetryBeforeReceivingIt() async throws {
        let connection = ServerConnection()
        defer { connection.stop() }
        try connection.start { _ in }
        let first = try Relay(connection)
        try first.publish(generation: 1, state: .unavailable)
        try await wait { connection.canRetry }
        let next = try Relay(connection)
        try await wait { connection.reading.title == "Connection status unavailable. Input paused." }
        #expect(!connection.canRetry)
        connection.retry()
        try next.publish(generation: 2, state: .connected)
        try await wait { connection.reading.acceptsInput }
        #expect(try next.pendingAction() == nil)
        withExtendedLifetime(first) {}
    }

    @Test func fragmentedReadingsWaitAndMalformedReadingsRevokeInput() async throws {
        let connection = ServerConnection()
        defer { connection.stop() }
        try connection.start { _ in }
        let relay = try Relay(connection)
        let reading = ServerConnectionReading(generation: 1, state: .connected, nativeReady: true, message: nil, close: nil, takeOverCost: nil)
        var bytes = try JSONEncoder().encode(reading)
        bytes.append(10)
        try relay.write(bytes.prefix(10))
        try await Task.sleep(for: .milliseconds(60))
        #expect(!connection.reading.acceptsInput)
        try relay.write(bytes.dropFirst(10))
        try await wait { connection.reading.acceptsInput }
        try relay.write(Data("{\n".utf8))
        try await wait { connection.reading.state == .unavailable }
        #expect(!connection.reading.acceptsInput)
    }

    @Test func onlyConfirmingTheCurrentRefusalSendsTakeOver() async throws {
        let fixture = try loadFixture("server_connection_reading_take_over.json")
        let refusal = try roundTrip(ServerConnectionReading.self, fixture)
        let connection = ServerConnection()
        defer { connection.stop() }
        try connection.start { _ in }
        let relay = try Relay(connection)
        try relay.write(try JSONEncoder().encode(refusal) + Data([10]))
        try await wait { connection.takeOver != nil }
        #expect(!connection.canRetry)
        #expect(!connection.reading.acceptsInput)
        #expect(connection.reading.title == refusal.message)
        connection.retry()
        let offer = try #require(connection.takeOver)
        #expect(offer.cost == refusal.takeOverCost)
        let sheet = TakeOverConfirmationSheet(cost: offer.cost, confirm: offer.confirm)
        try sheet.inspect().find(button: "Cancel").tap()
        #expect(try relay.pendingAction() == nil)
        try sheet.inspect().find(button: "Take over").tap()
        #expect(try relay.action() as? [String: String] == ["kind": "take_over"])
        offer.confirm()
        #expect(try relay.pendingAction() == nil)
        try relay.publish(generation: 1, state: .connected)
        try await wait { connection.reading.acceptsInput }
        #expect(connection.takeOver == nil)
    }

    @Test func replacementRelayCannotReceiveAnOldConfirmation() async throws {
        let connection = ServerConnection()
        defer { connection.stop() }
        try connection.start { _ in }
        let first = try Relay(connection)
        let refusal = try JSONSerialization.data(withJSONObject: loadFixture("server_connection_reading_take_over.json")) + Data([10])
        try first.write(refusal)
        try await wait { connection.takeOver != nil }
        let offer = try #require(connection.takeOver)
        let next = try Relay(connection)
        try next.write(refusal)
        try await wait { connection.takeOver != nil && connection.takeOver !== offer }
        offer.confirm()
        #expect(try next.pendingAction() == nil)
        connection.relayExited()
        #expect(connection.takeOver == nil)
        withExtendedLifetime(first) {}
    }

    @Test func retryIsDeliberateAndNeverReplayed() async throws {
        let connection = ServerConnection()
        defer { connection.stop() }
        try connection.start { _ in }
        let relay = try Relay(connection)
        try relay.publish(generation: 3, state: .unavailable)
        try await wait { connection.reading.generation == 3 }
        #expect(connection.reading.title == "Session unavailable. Input paused; last screen may be stale.")
        #expect(connection.canRetry)
        connection.retry()
        #expect(try relay.action() as? [String: String] == ["kind": "retry"])
        try relay.publish(generation: 3, state: .connected)
        try await wait { connection.reading.acceptsInput }
        connection.retry()
        #expect(try relay.pendingAction() == nil)
    }

    @Test func closingSurfaceDropsStatusAndIgnoresQueuedReadings() async throws {
        var connection: ServerConnection? = ServerConnection()
        let directory = try #require(connection?.directory)
        var updates = 0
        try connection?.start { _ in updates += 1 }
        let relay = try Relay(try #require(connection))
        try relay.publish(generation: 1, state: .connected)
        connection?.stop()
        connection = nil
        try await Task.sleep(for: .milliseconds(60))
        #expect(updates == 1)
        #expect(!FileManager.default.fileExists(atPath: directory.path))
    }

    private func wait(_ condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(2)
        while !condition() {
            try #require(ContinuousClock.now < deadline)
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    final class Relay {
        let fd: Int32
        @MainActor convenience init(_ connection: ServerConnection) throws { try self.init(path: connection.path) }
        init(path: String) throws {
            fd = socket(AF_UNIX, SOCK_STREAM, 0)
            var address = sockaddr_un()
            address.sun_family = sa_family_t(AF_UNIX)
            withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: path.utf8) }
            let result = withUnsafePointer(to: &address) {
                $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                    Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
                }
            }
            #expect(result == 0)
            var enabled: Int32 = 1
            setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &enabled, socklen_t(MemoryLayout<Int32>.size))
            _ = fcntl(fd, F_SETFL, O_NONBLOCK)
        }
        deinit { close(fd) }

        func publish(generation: UInt64, state: ServerConnectionReading.State, nativeReady: Bool = true,
                     message: String? = nil, close: ServerConnectionReading.Close? = nil,
                     takeOverCost: String? = nil) throws {
            let reading = ServerConnectionReading(generation: generation, state: state, nativeReady: nativeReady,
                                                  message: message, close: close, takeOverCost: takeOverCost)
            var bytes = try JSONEncoder().encode(reading)
            bytes.append(10)
            try write(bytes)
        }
        func write(_ bytes: Data) throws {
            let sent = bytes.withUnsafeBytes { Darwin.send(fd, $0.baseAddress, $0.count, 0) }
            try #require(sent == bytes.count)
        }
        func pendingAction() throws -> [String: Any]? {
            var bytes = [UInt8](repeating: 0, count: 4096)
            let count = Darwin.read(fd, &bytes, bytes.count)
            if count < 0 && errno == EAGAIN { return nil }
            try #require(count > 0)
            return try JSONSerialization.jsonObject(with: Data(bytes.prefix(count))) as? [String: Any]
        }
        func action() throws -> [String: Any] { try #require(try pendingAction()) }
    }
}
#endif
