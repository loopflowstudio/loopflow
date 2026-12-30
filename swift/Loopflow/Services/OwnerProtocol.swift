import Foundation

/// A frame's first byte on an owner connection, as `rust/loopflow-execution/src/transport/wire.rs` names it.
public enum OwnerTag: UInt8, Sendable {
    case reply = 0x01, snapshot = 0x02, out = 0x03, err = 0x04
    /// The PTY byte the stream stands at, lf's own events and reports, and the reason an orderly stream ends.
    case position = 0x05, aside = 0x06, close = 0x07
    case request = 0x11, input = 0x12
}

/// What a terminal renderer receives, after the stream has checked identity and order.
public enum TerminalEvent: Sendable {
    case geometry(columns: Int, rows: Int)
    case snapshot(Data)
    case output(Data)
    /// Whether this view sizes the terminal. Every attached view may type;
    /// a focused attachment, input or focus-in takes the size.
    case sizing(Bool)
    case programStatus(ProgramStatusRecords)
    case ended
    case disconnected(String)
}

/// The Session has no interactive terminal to attach to.
public struct SessionUnavailable: LocalizedError {
    public let message: String
    public init(_ message: String) { self.message = message }
    public var errorDescription: String? { message }
}

/// Consumer of transport/wire.rs. A new attachment always asks for a fresh
/// snapshot; byte replay and input replay are deliberately separate concerns.
public struct OwnerStream: Sendable {
    public static let maxPayload = 4 * 1024 * 1024
    private var frames = Data()
    private var scanner: OwnerEventScanner?
    private var pendingScreen: Data?
    private var baseline: UInt64 = 0
    private var sequence: UInt64 = 0
    private var viewer: String?
    public private(set) var ready = false
    public private(set) var sizing = false
    public private(set) var ended = false
    private var awaiting: UInt64?
    private var awaitingHeartbeat: UInt64?
    public var heartbeatPending: Bool { awaitingHeartbeat != nil }
    public var awaitingAttachment: Bool { awaiting != nil }

    public init() {}

    public mutating func expectAttachment(_ request: UInt64) {
        awaiting = request
    }

    public mutating func heartbeatRequest(id: UInt64) throws -> Data {
        guard awaitingHeartbeat == nil else {
            throw RegistryQueryError("The Session did not answer; reconnect for a fresh screen")
        }
        awaitingHeartbeat = id
        return try Self.frame(.request, body: JSONEncoder().encode(HeartbeatRequest(id: id, kind: "controlled")))
    }

    public mutating func receive(_ bytes: Data) throws -> [TerminalEvent] {
        guard !ended else { return [] }
        frames.append(bytes)
        var consumed = 0
        var events: [TerminalEvent] = []
        while frames.count - consumed >= 5 {
            let start = frames.startIndex + consumed
            guard let tag = OwnerTag(rawValue: frames[start]), tag.rawValue <= OwnerTag.close.rawValue else {
                throw RegistryQueryError("Unsupported Session frame")
            }
            let length = frames[(start + 1)..<(start + 5)].reduce(0) { ($0 << 8) | Int($1) }
            guard length <= Self.maxPayload else { throw RegistryQueryError("Session frame exceeds its limit") }
            guard frames.count - consumed >= length + 5 else { break }
            let body = Data(frames[(start + 5)..<(start + 5 + length)])
            consumed += 5 + length
            switch tag {
            case .reply: try reply(body, events: &events)
            case .snapshot:
                guard viewer != nil, pendingScreen != nil else {
                    throw RegistryQueryError("Unexpected Session snapshot")
                }
                try appendScreen(body)
            case .position:
                // A reconnecting phone asks for a fresh screen, so it keeps no position.
                break
            case .close:
                ended = true
                sizing = false
                switch try JSONDecoder().decode(OwnerClose.self, from: body).reason {
                case "finished": events.append(.ended)
                case "retired": events.append(.disconnected("This Session’s terminal was put away."))
                default: events.append(.disconnected("This Session’s terminal was replaced."))
                }
            default:
                guard scanner != nil else { throw RegistryQueryError("Session output arrived before attachment") }
                for piece in scanner!.scan(body) {
                    switch piece {
                    case .bytes(let data):
                        if pendingScreen != nil { try appendScreen(data) }
                        else { events.append(.output(data)) }
                    case .event(let event): try apply(event, events: &events)
                    }
                }
            }
            if ended { break }
        }
        frames.removeFirst(consumed)
        return events
    }

    private mutating func appendScreen(_ bytes: Data) throws {
        guard (pendingScreen?.count ?? 0) + bytes.count <= Self.maxPayload else {
            throw RegistryQueryError("Session snapshot exceeds its limit")
        }
        pendingScreen?.append(bytes)
    }

    private mutating func reply(_ bytes: Data, events: inout [TerminalEvent]) throws {
        let reply = try JSONDecoder().decode(OwnerReply.self, from: bytes)
        if reply.answers == awaitingHeartbeat {
            guard case .controlled = reply.value else {
                throw RegistryQueryError("Unexpected Session heartbeat response")
            }
            awaitingHeartbeat = nil
            return
        }
        guard reply.answers == awaiting else { throw RegistryQueryError("Unexpected Session reply") }
        awaiting = nil
        switch reply.value {
        case .attached(let attachment):
            guard attachment.terminal else { throw SessionUnavailable("This Session does not have an interactive terminal") }
            viewer = attachment.viewer
            scanner = OwnerEventScanner(nonce: attachment.nonce)
            baseline = reply.sequence
            sequence = reply.sequence
            pendingScreen = Data()
            ready = false
            sizing = attachment.owner == attachment.viewer
        case .accepted, .controlled, .nativeEnded:
            throw RegistryQueryError("Unexpected Session attachment response")
        }
    }

    private mutating func apply(_ event: OwnerEvent, events: inout [TerminalEvent]) throws {
        // Replies can precede already-queued events. A fresh attachment's
        // snapshot supersedes those events; later gaps are never ignored.
        if event.sequence <= baseline { return }
        guard sequence < UInt64.max, event.sequence == sequence + 1 else {
            throw RegistryQueryError("Session events were interrupted; reconnect for a fresh screen")
        }
        sequence = event.sequence
        switch event.value {
        case .resize(let columns, let rows):
            guard columns > 0, rows > 0 else { throw RegistryQueryError("Invalid Session geometry") }
            events.append(.geometry(columns: Int(columns), rows: Int(rows)))
            if let screen = pendingScreen {
                events.append(.snapshot(screen))
                pendingScreen = nil
                ready = true
                events.append(.sizing(sizing))
            }
        case .owner(let id, _, let held):
            // Another device taking the size is an ordinary handoff, not a fault.
            sizing = held && id == viewer
            if ready { events.append(.sizing(sizing)) }
        case .childExited:
            ended = true
            sizing = false
            events.append(.ended)
        case .programStatus(let status):
            events.append(.programStatus(status))
        case .detached:
            ended = true
            sizing = false
            events.append(.disconnected("This Session attachment was closed"))
        case .theme, .hint, .returnToSession, .directory, .title, .live:
            // These carry presentation hints, never commands for the phone to run.
            break
        }
    }

    public static func frame(_ tag: OwnerTag, body: Data) throws -> Data {
        guard body.count <= maxPayload else { throw RegistryQueryError("Session input exceeds its limit") }
        var length = UInt32(body.count).bigEndian
        var result = Data([tag.rawValue])
        withUnsafeBytes(of: &length) { result.append(contentsOf: $0) }
        result.append(body)
        return result
    }

    /// Attach at `rows` × `columns`; attaching makes this view size the terminal.
    public static func attachRequest(id: UInt64, columns: Int, rows: Int, name: String) throws -> Data {
        try frame(.request, body: JSONEncoder().encode(AttachRequest(
            id: id, kind: "attach", rows: rows, cols: columns, name: name, focused: true)))
    }

    public static func resizeRequest(id: UInt64, columns: Int, rows: Int) throws -> Data {
        try frame(.request, body: JSONEncoder().encode(ResizeRequest(id: id, kind: "resize", rows: rows, cols: columns)))
    }

    public static func input(_ bytes: Data) throws -> Data { try frame(.input, body: bytes) }
}

private struct OwnerClose: Decodable {
    let reason: String
}

private struct AttachRequest: Encodable {
    let id: UInt64
    let kind: String
    let rows: Int
    let cols: Int
    let name: String
    let focused: Bool
}

private struct ResizeRequest: Encodable {
    let id: UInt64
    let kind: String
    let rows: Int
    let cols: Int
}

private struct HeartbeatRequest: Encodable {
    let id: UInt64
    let kind: String
}

private struct OwnerAttachment: Decodable {
    let viewer: String
    let nonce: String
    let terminal: Bool
    let owner: String?
}

private struct OwnerReply: Decodable {
    enum Value {
        case attached(OwnerAttachment), accepted, controlled(viewed: Bool), nativeEnded
    }
    let answers: UInt64
    let sequence: UInt64
    let value: Value
    enum Keys: String, CodingKey { case answers, seq, kind, viewed }

    init(from decoder: Decoder) throws {
        let box = try decoder.container(keyedBy: Keys.self)
        answers = try box.decode(UInt64.self, forKey: .answers)
        sequence = try box.decode(UInt64.self, forKey: .seq)
        switch try box.decode(String.self, forKey: .kind) {
        case "attached": value = .attached(try OwnerAttachment(from: decoder))
        case "accepted": value = .accepted
        case "controlled": value = .controlled(viewed: try box.decode(Bool.self, forKey: .viewed))
        case "native_ended": value = .nativeEnded
        default: throw RegistryQueryError("Update Loopflow to read this Session response")
        }
    }
}

private struct OwnerWorkspaceName: Decodable {
    let identifier: String
    let name: String
}

private struct OwnerEvent: Decodable {
    enum Value {
        case resize(columns: UInt16, rows: UInt16)
        case theme(JSONValue)
        case directory(String)
        case title(terminal: String, workspace: OwnerWorkspaceName?)
        case programStatus(ProgramStatusRecords)
        case owner(viewer: String?, name: String?, held: Bool)
        case childExited(UInt8), detached, hint(String), returnToSession(String), live
    }
    let sequence: UInt64
    let value: Value
    enum Keys: String, CodingKey { case seq, type, rows, cols, theme, viewer, name, held, code, text, detach, status, cwd, terminal, workspace }

    init(from decoder: Decoder) throws {
        let box = try decoder.container(keyedBy: Keys.self)
        sequence = try box.decode(UInt64.self, forKey: .seq)
        switch try box.decode(String.self, forKey: .type) {
        case "resize": value = .resize(columns: try box.decode(UInt16.self, forKey: .cols), rows: try box.decode(UInt16.self, forKey: .rows))
        case "theme": value = .theme(try box.decode(JSONValue.self, forKey: .theme))
        case "title":
            value = .title(
                terminal: try box.decode(String.self, forKey: .terminal),
                workspace: try box.decode(OwnerWorkspaceName?.self, forKey: .workspace)
            )
        case "directory": value = .directory(try box.decode(String.self, forKey: .cwd))
        case "program_status": value = .programStatus(try box.decode(ProgramStatusRecords.self, forKey: .status))
        case "owner": value = .owner(viewer: try box.decodeIfPresent(String.self, forKey: .viewer), name: try box.decodeIfPresent(String.self, forKey: .name), held: try box.decode(Bool.self, forKey: .held))
        case "child_exited": value = .childExited(try box.decode(UInt8.self, forKey: .code))
        case "detached": value = .detached
        case "hint": value = .hint(try box.decode(String.self, forKey: .text))
        case "return": value = .returnToSession(try box.decode(String.self, forKey: .detach))
        case "live": value = .live
        default: throw RegistryQueryError("Update Loopflow to read this Session event")
        }
    }
}

/// Matches the owner's nonce-qualified APC scanner, including fragmented escape
/// sequences. Other nonces and malformed APCs remain ordinary terminal output.
private struct OwnerEventScanner {
    enum Piece { case bytes(Data), event(OwnerEvent) }
    private let prefix: [UInt8]
    private var held: [UInt8] = []

    init(nonce: String) { prefix = Array("\u{1b}_lf1;\(nonce);".utf8) }

    mutating func scan(_ incoming: Data) -> [Piece] {
        var data = held
        data.append(contentsOf: incoming)
        held.removeAll(keepingCapacity: true)
        var pieces: [Piece] = []
        var text: [UInt8] = []
        var index = 0
        while index < data.count {
            guard data[index] == 27 else { text.append(data[index]); index += 1; continue }
            let common = min(data.count - index, prefix.count)
            guard data[index..<(index + common)].elementsEqual(prefix.prefix(common)) else {
                text.append(27); index += 1; continue
            }
            guard common == prefix.count else { held = Array(data[index...]); break }
            let bodyStart = index + prefix.count
            var end = bodyStart
            while end + 1 < data.count && !(data[end] == 27 && data[end + 1] == 92) { end += 1 }
            if end + 1 < data.count && end + 2 - index <= OwnerStream.maxPayload {
                if let event = try? JSONDecoder().decode(OwnerEvent.self, from: Data(data[bodyStart..<end])) {
                    if !text.isEmpty { pieces.append(.bytes(Data(text))); text.removeAll(keepingCapacity: true) }
                    pieces.append(.event(event))
                } else { text.append(contentsOf: data[index..<(end + 2)]) }
                index = end + 2
            } else if data.count - index <= OwnerStream.maxPayload {
                held = Array(data[index...]); break
            } else { text.append(27); index += 1 }
        }
        if !text.isEmpty { pieces.append(.bytes(Data(text))) }
        return pieces
    }
}
