import Foundation

/// The Desktop receipt for registering a Wave, including its saved ID.
public struct WaveAdded: Decodable, Sendable, Hashable {
    public let id: String
    public let name: String
    public let created: Bool
    public let mainCheckout: String
    public let files: WaveRemoval.AuthoredFiles
    public let summary: [String]

    enum CodingKeys: String, CodingKey {
        case id, name, created, files, summary
        case mainCheckout = "main_checkout"
    }
}
