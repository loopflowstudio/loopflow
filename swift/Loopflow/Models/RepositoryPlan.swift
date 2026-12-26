import Foundation

/// The hub's line: `Hub mini, failing since 14:02, 2 unsent.`
public struct HubCarrier: Codable, Sendable, Equatable {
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

    public struct NotTaken: Codable, Sendable, Equatable {
        /// How many records.
        public let count: Int
        /// Why the first was not, and what to do about it.
        public let reason: String

        private enum CodingKeys: String, CodingKey, CaseIterable { case count, reason }

        public init(from decoder: Decoder) throws {
            let fields = try decoder.contractFields(CodingKeys.self)
            count = try fields.decode(Int.self, forKey: .count)
            reason = try fields.decode(String.self, forKey: .reason)
        }
    }

    enum CodingKeys: String, CodingKey, CaseIterable {
        case machine, line, unsent, records, error
        case machineID = "machine_id"
        case failingSince = "failing_since"
        case notTaken = "not_taken"
    }

    public init(from decoder: Decoder) throws {
        let values = try decoder.contractFields(CodingKeys.self)
        machine = try values.decode(String.self, forKey: .machine)
        machineID = try values.decode(String.self, forKey: .machineID)
        line = try values.decode(String.self, forKey: .line)
        unsent = try values.decode(Int.self, forKey: .unsent)
        records = try values.decode([String].self, forKey: .records)
        error = try values.decode(String?.self, forKey: .error)
        failingSince = try values.decode(Int?.self, forKey: .failingSince)
        notTaken = try values.decode(NotTaken?.self, forKey: .notTaken)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(machine, forKey: .machine)
        try fields.encode(machineID, forKey: .machineID)
        try fields.encode(line, forKey: .line)
        try fields.encode(unsent, forKey: .unsent)
        try fields.encode(records, forKey: .records)
        try fields.encode(error, forKey: .error)
        try fields.encode(failingSince, forKey: .failingSince)
        try fields.encode(notTaken, forKey: .notTaken)
    }
}
