import Foundation

public enum ProgramStatusState: String, Codable, Sendable, Hashable {
    case idle, working, done, blocked, error, clear
}

public enum ProgramStatusKind: String, Codable, Sendable, Hashable {
    case permission, question, auth
}

/// Validated program claims. These values confer no process or completion authority.
public struct ProgramStatusReport: Codable, Sendable, Hashable {
    public let state: ProgramStatusState
    public let id: String?
    public let kind: ProgramStatusKind?
    public let progress: UInt8?
    public let app: String?
    public let title: String?
    public let msg: String?

    public init(state: ProgramStatusState, id: String?, kind: ProgramStatusKind?, progress: UInt8?,
                app: String?, title: String?, msg: String?) {
        self.state = state
        self.id = id
        self.kind = kind
        self.progress = progress
        self.app = app
        self.title = title
        self.msg = msg
    }

    public var ask: String? {
        guard state == .blocked else { return nil }
        var parts: [String] = []
        if let kind { parts.append(kind.rawValue.capitalized) }
        if let progress { parts.append("\(progress)%") }
        if let msg {
            let text = Self.displaySafe(msg).trimmingCharacters(in: .whitespacesAndNewlines)
            if !text.isEmpty { parts.append(text) }
        }
        return parts.isEmpty ? "Open the terminal to respond." : parts.joined(separator: " · ")
    }

    /// Strip invisible formatting only at presentation; preserve the reported bytes.
    private static func displaySafe(_ text: String) -> String {
        String(text.unicodeScalars.filter {
            $0.properties.generalCategory != .format && !CharacterSet.controlCharacters.contains($0)
        })
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(state, forKey: .state)
        try c.encode(id, forKey: .id)
        try c.encode(kind, forKey: .kind)
        try c.encode(progress, forKey: .progress)
        try c.encode(app, forKey: .app)
        try c.encode(title, forKey: .title)
        try c.encode(msg, forKey: .msg)
    }
}

public struct ProgramStatusRecords: Codable, Sendable, Hashable {
    public let seen: Bool
    /// Oldest update first, newest last, matching the terminal reducer.
    public let records: [ProgramStatusReport]

    public init(seen: Bool, records: [ProgramStatusReport]) {
        self.seen = seen
        self.records = records
    }

    public var blocked: ProgramStatusReport? {
        records.last { $0.state == .blocked }
    }
}

/// Events copied out of Ghostty's callback before crossing to the main actor.
public enum ProgramStatusEvent: Sendable, Equatable {
    case report(ProgramStatusReport)
    case prompt, reset, exit, interaction
}

/// A terminal endpoint reducer; Session availability is always supplied by Rust.
public struct ProgramStatusReducer: Sendable {
    public private(set) var snapshot = ProgramStatusRecords(seen: false, records: [])

    public init() {}

    public mutating func apply(_ event: ProgramStatusEvent) {
        var records = snapshot.records
        var seen = snapshot.seen
        switch event {
        case .report(let report):
            seen = true
            let id = report.id ?? ""
            if report.state == .clear {
                records.removeAll { id.isEmpty || ($0.id ?? "") == id || ($0.id ?? "").hasPrefix(id + "/") }
            } else {
                records.removeAll { $0.id == report.id }
                records.append(report)
                if records.count > 64 { records.removeFirst() }
            }
        case .prompt, .exit:
            records.removeAll { $0.state != .done && $0.state != .error }
        case .reset:
            records.removeAll()
        case .interaction:
            records.removeAll { $0.state == .done || $0.state == .error }
        }
        snapshot = ProgramStatusRecords(seen: seen, records: records)
    }
}
