public enum FileAccessSubject: Codable, Equatable, Sendable {
    case app(name: String, bundlePath: String)
    case binary(path: String)
    case unknown

    private enum CodingKeys: String, CodingKey {
        case kind, name, path
        case bundlePath = "bundle_path"
    }

    private enum Kind: String, Codable {
        case app, binary, unknown
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(Kind.self, forKey: .kind) {
        case .app:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .name, .bundlePath])
            self = .app(name: try fields.decode(String.self, forKey: .name),
                        bundlePath: try fields.decode(String.self, forKey: .bundlePath))
        case .binary:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .path])
            self = .binary(path: try fields.decode(String.self, forKey: .path))
        case .unknown:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind])
            self = .unknown
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case let .app(name, bundlePath):
            try fields.encode(Kind.app, forKey: .kind)
            try fields.encode(name, forKey: .name)
            try fields.encode(bundlePath, forKey: .bundlePath)
        case let .binary(path):
            try fields.encode(Kind.binary, forKey: .kind)
            try fields.encode(path, forKey: .path)
        case .unknown:
            try fields.encode(Kind.unknown, forKey: .kind)
        }
    }
}

public enum FullDiskAccess: String, Codable, Sendable {
    case granted, unknown
    case notGranted = "not_granted"
}

public struct FileAccess: Codable, Equatable, Sendable {
    public let subject: FileAccessSubject
    public let fullDisk: FullDiskAccess
    public let sentence: String
    public let warning: Bool
    public let settingsURL: String?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case subject, sentence, warning
        case fullDisk = "full_disk"
        case settingsURL = "settings_url"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        subject = try fields.decode(FileAccessSubject.self, forKey: .subject)
        fullDisk = try fields.decode(FullDiskAccess.self, forKey: .fullDisk)
        sentence = try fields.decode(String.self, forKey: .sentence)
        warning = try fields.decode(Bool.self, forKey: .warning)
        settingsURL = try fields.decode(String?.self, forKey: .settingsURL)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(subject, forKey: .subject)
        try fields.encode(fullDisk, forKey: .fullDisk)
        try fields.encode(sentence, forKey: .sentence)
        try fields.encode(warning, forKey: .warning)
        try fields.encode(settingsURL, forKey: .settingsURL)
    }
}
