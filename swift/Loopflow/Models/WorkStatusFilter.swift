import Foundation

public enum WorkStatusFilter: String, CaseIterable, Codable, Sendable {
    case all, waiting, working, stopped, idle, done

    public var title: String { rawValue.capitalized }

    public init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer()
        let spelling = try value.decode(String.self)
        switch spelling {
        case "any": self = .all
        case "running": self = .working
        default:
            guard let filter = Self(rawValue: spelling) else {
                throw DecodingError.dataCorruptedError(in: value, debugDescription: "Unknown Work status filter")
            }
            self = filter
        }
    }
}
