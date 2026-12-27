public enum RepositoryMode: String, Codable, Sendable {
    case folder, manual
}

public struct Repositories: Codable, Equatable, Sendable {
    public let configured: Bool
    public let mode: RepositoryMode
    public let root: String
    public let repos: [SelectedRepository]
    public let error: String?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case configured
        case mode
        case root
        case repos
        case error
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        configured = try fields.decode(Bool.self, forKey: .configured)
        mode = try fields.decode(RepositoryMode.self, forKey: .mode)
        root = try fields.decode(String.self, forKey: .root)
        repos = try fields.decode([SelectedRepository].self, forKey: .repos)
        error = try fields.decode(String?.self, forKey: .error)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(configured, forKey: .configured)
        try fields.encode(mode, forKey: .mode)
        try fields.encode(root, forKey: .root)
        try fields.encode(repos, forKey: .repos)
        try fields.encode(error, forKey: .error)
    }
}

public struct SelectedRepository: Codable, Equatable, Sendable {
    public let path: String
    public let explicitlyAdded: Bool
    public let error: String?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case path
        case explicitlyAdded = "explicitly_added"
        case error
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        path = try fields.decode(String.self, forKey: .path)
        explicitlyAdded = try fields.decode(Bool.self, forKey: .explicitlyAdded)
        error = try fields.decode(String?.self, forKey: .error)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(path, forKey: .path)
        try fields.encode(explicitlyAdded, forKey: .explicitlyAdded)
        try fields.encode(error, forKey: .error)
    }
}

public enum RepositoryChange: Encodable, Equatable, Sendable {
    case folder(path: String?)
    case manual
    case add(paths: [String])
    case remove(path: String)
    case relocate(repository: WorkId, path: String)

    private enum CodingKeys: String, CodingKey { case action, path, paths, repository }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .folder(let path):
            try fields.encode("folder", forKey: .action)
            try fields.encode(path, forKey: .path)
        case .manual:
            try fields.encode("manual", forKey: .action)
        case .add(let paths):
            try fields.encode("add", forKey: .action)
            try fields.encode(paths, forKey: .paths)
        case .remove(let path):
            try fields.encode("remove", forKey: .action)
            try fields.encode(path, forKey: .path)
        case .relocate(let repository, let path):
            try fields.encode("relocate", forKey: .action)
            try fields.encode(repository, forKey: .repository)
            try fields.encode(path, forKey: .path)
        }
    }
}
