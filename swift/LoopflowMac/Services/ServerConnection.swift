import Darwin
import Foundation
import Loopflow
import Observation

/// A surface's live presentation; it conveys no Session authority.
struct ServerConnectionReading: Codable, Equatable {
    enum State: String, Codable { case connecting, connected, reconnecting, unavailable, ended }
    enum Close: String, Codable { case replaced, finished, retired }

    let generation: UInt64
    let state: State
    let nativeReady: Bool
    let message: String?
    let close: Close?
    let takeOverCost: String?

    enum CodingKeys: String, CodingKey {
        case generation, state, message, close
        case nativeReady = "native_ready"
        case takeOverCost = "take_over_cost"
    }

    var attachment: DesktopOpening.Status {
        switch state {
        case .connecting, .reconnecting: .opening
        case .unavailable, .ended: .failed
        case .connected: nativeReady ? .usable : .opening
        }
    }

    var acceptsInput: Bool { attachment == .usable }

    var title: String? {
        switch state {
        case .connecting: return message
        case .connected: return nil
        case .reconnecting: return "Reconnecting… Input paused; last screen may be stale."
        case .unavailable: return message ?? "Session unavailable. Input paused; last screen may be stale."
        case .ended: return message ?? "Session ended."
        }
    }
}

extension ServerConnectionReading {
    init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        generation = try values.decode(UInt64.self, forKey: .generation)
        state = try values.decode(State.self, forKey: .state)
        nativeReady = try values.decode(Bool.self, forKey: .nativeReady)
        message = try values.decode(String?.self, forKey: .message)
        close = try values.decode(Close?.self, forKey: .close)
        takeOverCost = try values.decode(String?.self, forKey: .takeOverCost)
    }

    func encode(to encoder: Encoder) throws {
        var values = encoder.container(keyedBy: CodingKeys.self)
        try values.encode(generation, forKey: .generation)
        try values.encode(state, forKey: .state)
        try values.encode(nativeReady, forKey: .nativeReady)
        try values.encode(message, forKey: .message)
        try values.encode(close, forKey: .close)
        try values.encode(takeOverCost, forKey: .takeOverCost)
    }
}

@MainActor
@Observable
final class ServerConnection {
    private let channel = Channel()
    var directory: URL { channel.directory }
    var path: String { channel.socketURL.path }

    // The viewer receives the absolute path. Keep it in the per-process temp
    // directory when the entire name and terminator fit in sockaddr_un.
    nonisolated static func statusSocket(in temporary: URL) -> URL {
        let name = "lf-view-" + UUID().uuidString.replacingOccurrences(of: "-", with: "").prefix(16)
        let relative = "\(name)/status.sock"
        let preferred = temporary.appendingPathComponent(relative)
        if preferred.path.utf8.count < MemoryLayout.size(ofValue: sockaddr_un().sun_path) {
            return preferred
        }
        return URL(fileURLWithPath: "/tmp").appendingPathComponent(relative)
    }
    private(set) var reading = ServerConnectionReading(generation: 0, state: .connecting, nativeReady: false, message: nil, close: nil, takeOverCost: nil)
    private var changed: (@MainActor (ServerConnectionReading) -> Void)?
    private var received = Data()
    private var exited = false
    private(set) var action: Action?

    enum Action {
        case retry
        case takeOver(TakeOver)
    }

    /// Keep a sheet tied to one refusal, even if a different relay or
    /// surface replaces the original while the sheet is open.
    @MainActor
    final class TakeOver: Identifiable {
        let cost: String
        private weak var connection: ServerConnection?

        init(cost: String, connection: ServerConnection) {
            self.cost = cost
            self.connection = connection
        }

        func confirm() {
            guard let connection, case .takeOver(let current) = connection.action, current === self else { return }
            connection.action = nil
            connection.send("take_over")
        }
    }

    func start(changed: @escaping @MainActor (ServerConnectionReading) -> Void) throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false,
                                               attributes: [.posixPermissions: 0o700])
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: path.utf8) }
        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else {
            let error = POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
            channel.stop()
            throw error
        }
        let bound = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                bind(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard bound == 0, chmod(path, 0o600) == 0, listen(fd, 1) == 0,
              fcntl(fd, F_SETFL, O_NONBLOCK) == 0 else {
            let error = POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
            close(fd)
            channel.stop()
            throw error
        }
        _ = fcntl(fd, F_SETFD, FD_CLOEXEC)
        let source = DispatchSource.makeReadSource(fileDescriptor: fd, queue: .main)
        channel.listener = source
        source.setEventHandler { [weak self] in
            MainActor.assumeIsolated { self?.accept(fd) }
        }
        source.setCancelHandler { close(fd) }
        self.changed = changed
        source.resume()
        changed(reading)
    }

    private func accept(_ listener: Int32) {
        let fd = Darwin.accept(listener, nil, nil)
        guard fd >= 0 else { return }
        var uid: uid_t = 0
        var gid: gid_t = 0
        guard getpeereid(fd, &uid, &gid) == 0, uid == getuid(),
              fcntl(fd, F_SETFL, O_NONBLOCK) == 0 else { close(fd); return }
        _ = fcntl(fd, F_SETFD, FD_CLOEXEC)
        var enabled: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &enabled, socklen_t(MemoryLayout<Int32>.size))
        if channel.fd >= 0 { statusUnavailable() }
        received.removeAll()
        channel.fd = fd
        let source = DispatchSource.makeReadSource(fileDescriptor: fd, queue: .main)
        channel.reader = source
        source.setEventHandler { [weak self] in
            MainActor.assumeIsolated { self?.readStatus(fd) }
        }
        source.setCancelHandler { close(fd) }
        source.resume()
    }

    private func readStatus(_ fd: Int32) {
        guard channel.fd == fd else { return }
        var bytes = [UInt8](repeating: 0, count: 4096)
        while true {
            let count = Darwin.read(fd, &bytes, bytes.count)
            if count < 0 && (errno == EAGAIN || errno == EWOULDBLOCK) { return }
            guard count > 0 else { statusUnavailable(); return }
            received.append(contentsOf: bytes.prefix(count))
            guard received.count <= 65536 else { statusUnavailable(); return }
            while let end = received.firstIndex(of: 10) {
                let line = Data(received[..<end])
                received.removeSubrange(...end)
                guard let next = try? JSONDecoder().decode(ServerConnectionReading.self, from: line) else {
                    statusUnavailable(); return
                }
                guard next.generation >= reading.generation, !exited || next.state == .ended else { continue }
                action = switch (next.state, next.takeOverCost) {
                case (.unavailable, let cost?): .takeOver(TakeOver(cost: cost, connection: self))
                case (.unavailable, nil): .retry
                default: nil
                }
                reading = next
                changed?(reading)
            }
        }
    }

    // Ghostty and the socket can report exit in either order. Only a final
    // ended reading may supersede the disconnect after the relay has left.
    func relayExited() {
        exited = true
        action = nil
        if reading.state != .ended {
            reading = ServerConnectionReading(generation: reading.generation, state: .unavailable,
                                              nativeReady: false, message: "Terminal disconnected.", close: nil, takeOverCost: nil)
        }
        changed?(reading)
    }

    private func statusUnavailable() {
        channel.disconnect()
        action = nil
        received.removeAll()
        guard !exited, reading.state != .ended else { return }
        // The launcher drops its startup socket when it becomes the viewer.
        if reading.state == .connecting, reading.message != nil { return }
        reading = ServerConnectionReading(generation: reading.generation, state: .unavailable, nativeReady: false,
                                          message: "Connection status unavailable. Input paused.", close: nil, takeOverCost: nil)
        changed?(reading)
    }

    func retry() {
        guard case .retry = action else { return }
        send("retry")
    }

    private func send(_ kind: String) {
        let action = Data("{\"kind\":\"\(kind)\"}\n".utf8)
        let sent = action.withUnsafeBytes { Darwin.send(channel.fd, $0.baseAddress, $0.count, 0) }
        if sent != action.count { statusUnavailable() }
    }

    func stop() {
        action = nil
        channel.stop()
        received.removeAll()
        changed = nil
    }

    // Resource cleanup may run on the thread releasing the last surface.
    private final class Channel {
        let socketURL = ServerConnection.statusSocket(in: terminalTemporaryDirectory())
        var directory: URL { socketURL.deletingLastPathComponent() }
        var listener: DispatchSourceRead?
        var reader: DispatchSourceRead?
        var fd: Int32 = -1

        func disconnect() {
            if fd >= 0 { shutdown(fd, SHUT_RDWR) }
            reader?.cancel()
            reader = nil
            fd = -1
        }

        func stop() {
            disconnect()
            listener?.cancel()
            listener = nil
            // The relay observes closure separately from a broken status stream.
            let closed = directory.appendingPathExtension("closed")
            do {
                try FileManager.default.moveItem(at: directory, to: closed)
                try FileManager.default.removeItem(at: closed)
            } catch {}
        }

        deinit { stop() }
    }
}
