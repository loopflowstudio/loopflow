import Foundation

/// The fleet can lose contact with a Machine while we still hold its last reports.
public struct MachineReport: Codable, Equatable, Sendable {
    public enum Reach: Equatable, Sendable {
        case live
        case cached
        case unreachable(lastSeenAt: UnixSeconds?, reason: String)

        public var isLive: Bool { self == .live }
    }

    public static let unnamed = "another Machine"
    public let name: String?
    public var displayName: String { name ?? Self.unnamed }

    public var state: MachineState?
    public var stateReach: Reach = .cached

    private enum CodingKeys: String, CodingKey { case name, state }

    public init(_ row: MachineReading<MachineState>, holding state: MachineState?) {
        // machines.state uses the Machine ID as the label for an unnamed peer.
        name = Self.normalized(row.label, machine: row.machine)
        switch row.reading {
        case .live(let value):
            self.state = value
            stateReach = .live
        case .cached(_, let value):
            self.state = value
        case .unreachable(let lastSeenAt, let reason):
            self.state = state
            stateReach = .unreachable(lastSeenAt: lastSeenAt, reason: reason)
        }
    }

    public init(name: String?, state: MachineState?) {
        self.name = Self.normalized(name)
        self.state = state
    }

    private static func normalized(_ raw: String?, machine: String? = nil) -> String? {
        guard let name = raw?.trimmingCharacters(in: .whitespacesAndNewlines),
              !name.isEmpty, name != machine else { return nil }
        return name
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        try self.init(name: fields.decode(String?.self, forKey: .name),
                      state: fields.decode(MachineState?.self, forKey: .state))
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(name, forKey: .name)
        try fields.encode(state, forKey: .state)
    }

    /// Dates the held state even if the Machine was last seen later.
    public var cachedAt: UnixSeconds? {
        stateReach.isLive ? nil : state?.observedAt
    }

    public var freshness: String { staleness ?? "live" }

    public var staleness: String? {
        switch stateReach {
        case .live:
            return nil
        case .cached:
            return cachedAt.map(Self.asOf) ?? "awaiting report"
        case .unreachable(let lastSeenAt, let reason):
            let latest = [state?.observedAt, lastSeenAt].compactMap { $0 }.max { $0.rawValue < $1.rawValue }
            let message = "unreachable: \(reason)"
            return latest.map { "\(Self.asOf($0)) · \(message)" } ?? message
        }
    }

    public var cached: Self {
        stateReach.isLive ? Self(name: name, state: state) : self
    }

    public func registration(_ repository: WorkId) -> RepositoryRegistration? {
        state?.repositories.first { $0.repositoryId == repository }
    }

    public static func asOf(_ at: UnixSeconds) -> String {
        "as of " + at.date.formatted(.dateTime.hour().minute())
    }

    public static func merge(_ rows: [MachineReading<MachineState>],
                             holding previous: [String: Self]) -> [String: Self] {
        Dictionary(rows.map { row in
            (row.machine, Self(row, holding: previous[row.machine]?.state))
        }, uniquingKeysWith: { first, _ in first })
    }
}
