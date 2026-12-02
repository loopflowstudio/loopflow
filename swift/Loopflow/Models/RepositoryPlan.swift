import Foundation

/// How a repository's work travels, as `lf repo tracker --json` answers it.
public struct RepositoryPlan: Decodable, Sendable, Equatable {
    public let tracker: TrackerKind?
    public let plan: PlanCarriers?

    enum CodingKeys: String, CodingKey { case tracker, plan }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        tracker = try values.decode(TrackerKind?.self, forKey: .tracker)
        plan = try values.decode(PlanCarriers?.self, forKey: .plan)
    }

    /// The line `lf repo tracker` starts with: `Tracker: linear.`,
    /// `Hub mini.` or `Plan: this Machine.`
    public var line: String {
        if let tracker { return "Tracker: \(tracker.rawValue)." }
        return plan?.line ?? "Plan: this Machine."
    }
}

/// How Loopflow's records reach other Machines.
public struct PlanCarriers: Decodable, Sendable, Equatable {
    /// The Machine `lf machine hub` names; nil without one.
    public let hub: HubCarrier?

    enum CodingKeys: String, CodingKey { case hub }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        hub = try values.decode(HubCarrier?.self, forKey: .hub)
    }

    public var line: String {
        hub?.line ?? "Plan: this Machine."
    }
}

/// The hub's line: `Hub mini, failing since 14:02, 2 unsent.`
public struct HubCarrier: Decodable, Sendable, Equatable {
    public let machine: String
    /// How many records changed here the carrier has not taken.
    public let unsent: Int
    /// The first pending records, by name.
    public let records: [String]
    public let error: String?
    /// Unix seconds since the carrier stopped working.
    public let failingSince: Int?
    /// What the carrier's last read brought that this Machine could not
    /// write.
    public let notTaken: NotTaken?

    public struct NotTaken: Decodable, Sendable, Equatable {
        /// How many records.
        public let count: Int
        /// Why the first was not, and what to do about it.
        public let reason: String
    }

    enum CodingKeys: String, CodingKey {
        case machine, unsent, records, error
        case failingSince = "failing_since"
        case notTaken = "not_taken"
    }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        machine = try values.decode(String.self, forKey: .machine)
        unsent = try values.decode(Int.self, forKey: .unsent)
        records = try values.decode([String].self, forKey: .records)
        error = try values.decode(String?.self, forKey: .error)
        failingSince = try values.decode(Int?.self, forKey: .failingSince)
        notTaken = try values.decode(NotTaken?.self, forKey: .notTaken)
    }

    public var line: String {
        var line = "Hub \(machine)"
        if let failingSince {
            line += ", failing since \(Date(timeIntervalSince1970: TimeInterval(failingSince)).formatted(date: .omitted, time: .shortened))"
        }
        if unsent > 0 { line += ", \(unsent) unsent" }
        if let notTaken { line += ", \(notTaken.count) not taken" }
        return line + "."
    }
}
