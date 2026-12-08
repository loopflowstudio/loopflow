import Foundation

public struct SessionImageSaved: Codable, Equatable, Sendable {
    public let path: String
    public let byteCount: Int

    public init(path: String = "", byteCount: Int = 0) {
        self.path = path
        self.byteCount = byteCount
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        path = try fields.decode(String.self, forKey: .path)
        byteCount = try fields.decode(Int.self, forKey: .byteCount)
    }

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case path
        case byteCount = "byte_count"
    }
}
