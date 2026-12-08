import Foundation

public struct UnixSeconds: RawRepresentable, Codable, Hashable, Sendable {
    public let rawValue: Int64

    public init(rawValue: Int64) {
        self.rawValue = rawValue
    }

    public var date: Date { Date(timeIntervalSince1970: Double(rawValue)) }
}

public struct UnixMillis: RawRepresentable, Codable, Hashable, Sendable {
    public let rawValue: Int64

    public init(rawValue: Int64) {
        self.rawValue = rawValue
    }

    public var date: Date { Date(timeIntervalSince1970: Double(rawValue) / 1000) }
}

public struct ProviderTimestamp: RawRepresentable, Codable, Hashable, Sendable {
    public let rawValue: String

    public init(rawValue: String) {
        self.rawValue = rawValue
    }
}
