import Foundation

/// The fleet can lose contact with a Machine while we still hold its last reports.
public struct MachineReport: Codable, Equatable, Sendable {
    public enum Reach: Equatable, Sendable {
        case live
        case cached(at: UnixSeconds?)
        case unreachable(lastSeenAt: UnixSeconds?, reason: String)

        public var isLive: Bool { self == .live }

        public func freshness(observedAt: UnixSeconds?) -> String {
            switch self {
            case .live: "live"
            case .cached(let at): (at ?? observedAt).map(MachineReport.asOf) ?? "awaiting report"
            case .unreachable(let lastSeenAt, let reason):
                [[observedAt, lastSeenAt].compactMap { $0 }.max { $0.rawValue < $1.rawValue }
                    .map(MachineReport.asOf), "unreachable: \(reason)"]
                    .compactMap { $0 }.joined(separator: " · ")
            }
        }

        public func cachedAt(observedAt: UnixSeconds) -> UnixSeconds? {
            switch self {
            case .live: nil
            case .cached(let at): at ?? observedAt
            case .unreachable: observedAt
            }
        }
    }

    public let label: String
    public var state: MachineState?
    public var stateReach: Reach = .cached(at: nil)

    private enum CodingKeys: String, CodingKey { case label, state }

    public init(_ row: MachineReading<MachineState>, holding state: MachineState?) {
        label = row.label
        switch row.reading {
        case .live(let value):
            self.state = value
            stateReach = .live
        case .cached(let at, let value):
            self.state = value
            stateReach = .cached(at: at)
        case .unreachable(let lastSeenAt, let reason):
            self.state = state
            stateReach = .unreachable(lastSeenAt: lastSeenAt, reason: reason)
        }
    }

    public init(label: String, state: MachineState?) {
        self.label = label
        self.state = state
    }

    public var cached: Self {
        guard stateReach.isLive else { return self }
        var report = self
        report.stateReach = .cached(at: state?.observedAt)
        return report
    }

    public func registration(_ repository: WorkId) -> RepositoryRegistration? {
        state?.repositories.first { $0.repositoryId == repository }
    }

    public func liveRegistration(_ repository: WorkId) -> RepositoryRegistration? {
        stateReach.isLive ? registration(repository) : nil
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
