import Foundation

public enum WorkspaceFileKind: String, Decodable, Sendable {
    case file, directory, symlink
}

public struct WorkspaceFileEntry: Decodable, Sendable, Hashable, Identifiable {
    public var id: String { path }
    public let path: String
    public let kind: WorkspaceFileKind

    public init(path: String, kind: WorkspaceFileKind) {
        self.path = path
        self.kind = kind
    }
}

public struct WorkspaceFileInventory: Codable, Sendable {
    public let paths: [String]
    public let truncated: Bool
}

public struct WorkspaceDirectory: Decodable, Sendable, Hashable {
    public let path: String
    public let entries: [WorkspaceFileEntry]
    public let nextCursor: String?

    public init(path: String, entries: [WorkspaceFileEntry], nextCursor: String?) {
        self.path = path
        self.entries = entries
        self.nextCursor = nextCursor
    }

    enum CodingKeys: String, CodingKey {
        case path, entries
        case nextCursor = "next_cursor"
    }
}

public enum WorkspaceFileState: String, Codable, Sendable {
    case text, binary, truncated, missing
    case unsupportedEncoding = "unsupported_encoding"

    /// What a person sees in place of a file that cannot be shown as text.
    public var title: String {
        switch self {
        case .text: "File"
        case .binary: "Binary file"
        case .missing: "File no longer exists"
        case .truncated: "File exceeds 1 MB · preview unavailable"
        case .unsupportedEncoding: "Unsupported text encoding"
        }
    }
}

public struct WorkspaceFileSnapshot: Codable, Sendable, Hashable {
    public let path: String
    public let content: String?
    /// A `binary` file's bytes (base64 on the wire), up to 16 MiB; nil over that and for other states.
    public let data: Data?
    public let state: WorkspaceFileState
    public let revision: String?
    public let readOnlyReason: String?
    public let sizeBytes: UInt64

    public init(path: String, content: String?, data: Data?, state: WorkspaceFileState,
                revision: String?, readOnlyReason: String?, sizeBytes: UInt64) {
        self.path = path; self.content = content; self.data = data; self.state = state; self.revision = revision
        self.readOnlyReason = readOnlyReason; self.sizeBytes = sizeBytes
    }

    public init(from decoder: any Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        path = try values.decode(String.self, forKey: .path)
        content = try values.decode(String?.self, forKey: .content)
        data = try values.decode(Data?.self, forKey: .data)
        state = try values.decode(WorkspaceFileState.self, forKey: .state)
        revision = try values.decode(String?.self, forKey: .revision)
        readOnlyReason = try values.decode(String?.self, forKey: .readOnlyReason)
        sizeBytes = try values.decode(UInt64.self, forKey: .sizeBytes)
    }

    public func encode(to encoder: any Encoder) throws {
        var values = encoder.container(keyedBy: CodingKeys.self)
        try values.encode(path, forKey: .path)
        try values.encode(content, forKey: .content)
        try values.encode(data, forKey: .data)
        try values.encode(state, forKey: .state)
        try values.encode(revision, forKey: .revision)
        try values.encode(readOnlyReason, forKey: .readOnlyReason)
        try values.encode(sizeBytes, forKey: .sizeBytes)
    }

    enum CodingKeys: String, CodingKey {
        case path, content, data, state, revision
        case sizeBytes = "size_bytes"
        case readOnlyReason = "read_only_reason"
    }
}

/// A scratch page or the review tour with a metadata stamp
/// derived from modification time and byte length.
public struct WorkspaceScratchFile: Codable, Sendable, Equatable {
    public let path: String
    public let stamp: String

    public init(path: String, stamp: String) {
        self.path = path
        self.stamp = stamp
    }
}

/// A Workspace watch clears checkout and revision while the checkout is missing
/// or after the Workspace ends. Scratch stamps track pages independently.
public struct WorkspaceFilesRevision: Codable, Sendable, Equatable {
    public let machineID: String
    public let checkout: String?
    public let revision: String?
    public let scratchFiles: [WorkspaceScratchFile]

    func fileStamp(for path: String) -> String? {
        scratchFiles.first { $0.path == path }?.stamp ?? revision
    }

    enum CodingKeys: String, CodingKey {
        case checkout, revision
        case machineID = "machine_id"
        case scratchFiles = "scratch_files"
    }

    public init(from decoder: any Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        machineID = StructuredIdentity.prefixed(try values.decode(String.self, forKey: .machineID), "home_")
        checkout = try values.decode(String?.self, forKey: .checkout)
        revision = try values.decode(String?.self, forKey: .revision)
        scratchFiles = try values.decode([WorkspaceScratchFile].self, forKey: .scratchFiles)
    }

    public func encode(to encoder: any Encoder) throws {
        var values = encoder.container(keyedBy: CodingKeys.self)
        try values.encode(machineID, forKey: .machineID)
        try values.encode(checkout, forKey: .checkout)
        try values.encode(revision, forKey: .revision)
        try values.encode(scratchFiles, forKey: .scratchFiles)
    }
}
