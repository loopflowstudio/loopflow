import Foundation

/// How a repository's work travels, as `lf repo tracker --json` answers it.
public struct RepositoryPlan: Decodable, Sendable, Equatable {
    public let tracker: TrackerKind?
    public let hub: HubCarrier?

    enum CodingKeys: String, CodingKey { case tracker, hub }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        tracker = try values.decode(TrackerKind?.self, forKey: .tracker)
        hub = try values.decode(HubCarrier?.self, forKey: .hub)
    }

    /// The line `lf repo tracker` starts with: `Tracker: linear.`,
    /// `Hub mini.` or `Hub this Machine.`
    public var line: String {
        if let tracker { return "Tracker: \(tracker.rawValue)." }
        return hubLine
    }

    public var hubLine: String {
        hub?.line ?? "Hub status unavailable."
    }
}

/// The hub's line: `Hub mini, failing since 14:02, 2 unsent.`
public struct HubCarrier: Decodable, Sendable, Equatable {
    public let machine: String
    public let machineID: String
    public let line: String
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
        case machine, line, unsent, records, error
        case machineID = "machine_id"
        case failingSince = "failing_since"
        case notTaken = "not_taken"
    }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        machine = try values.decode(String.self, forKey: .machine)
        machineID = try values.decode(String.self, forKey: .machineID)
        line = try values.decode(String.self, forKey: .line)
        unsent = try values.decode(Int.self, forKey: .unsent)
        records = try values.decode([String].self, forKey: .records)
        error = try values.decode(String?.self, forKey: .error)
        failingSince = try values.decode(Int?.self, forKey: .failingSince)
        notTaken = try values.decode(NotTaken?.self, forKey: .notTaken)
    }
}
