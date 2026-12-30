import Foundation

public enum TaskFileKind: String, Decodable, Sendable {
    case file, directory, symlink
}

public struct TaskFileEntry: Decodable, Sendable, Hashable, Identifiable {
    public var id: String { path }
    public let path: String
    public let kind: TaskFileKind

    public init(path: String, kind: TaskFileKind) {
        self.path = path
        self.kind = kind
    }
}

public struct TaskFileInventory: Codable, Sendable {
    public let paths: [String]
    public let truncated: Bool
}

public struct TaskDirectory: Decodable, Sendable, Hashable {
    public let path: String
    public let entries: [TaskFileEntry]
    public let nextCursor: String?

    public init(path: String, entries: [TaskFileEntry], nextCursor: String?) {
        self.path = path
        self.entries = entries
        self.nextCursor = nextCursor
    }

    enum CodingKeys: String, CodingKey {
        case path, entries
        case nextCursor = "next_cursor"
    }
}

/// One path changed from a Task's immutable base commit.
public struct TaskChangedFile: Codable, Sendable, Identifiable, Hashable {
    public var id: String { path }

    public let path: String
    public let oldPath: String?
    public let committed: Bool
    public let staged: Bool
    public let unstaged: Bool
    public let untracked: Bool
    /// Runs of changed lines in the file's patch, known before its lines are read.
    public let changes: Int
    public struct ChangedLines: Codable, Hashable, Sendable {
        public let added: Int
        public let removed: Int
    }
    public let lines: ChangedLines?

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        path = try values.decode(String.self, forKey: .path)
        oldPath = try values.decode(String?.self, forKey: .oldPath)
        committed = try values.decode(Bool.self, forKey: .committed)
        staged = try values.decode(Bool.self, forKey: .staged)
        unstaged = try values.decode(Bool.self, forKey: .unstaged)
        untracked = try values.decode(Bool.self, forKey: .untracked)
        changes = try values.decode(Int.self, forKey: .changes)
        lines = try values.decode(ChangedLines?.self, forKey: .lines)
    }

    public func encode(to encoder: Encoder) throws {
        var values = encoder.container(keyedBy: CodingKeys.self)
        try values.encode(path, forKey: .path)
        try values.encode(oldPath, forKey: .oldPath)
        try values.encode(committed, forKey: .committed)
        try values.encode(staged, forKey: .staged)
        try values.encode(unstaged, forKey: .unstaged)
        try values.encode(untracked, forKey: .untracked)
        try values.encode(changes, forKey: .changes)
        try values.encode(lines, forKey: .lines)
    }

    enum CodingKeys: String, CodingKey {
        case path, committed, staged, unstaged, untracked, changes, lines
        case oldPath = "old_path"
    }
}

/// One commit in a Task's comparison. A Graph step's commits share the
/// subject prefix `lf <step>:`.
public struct TaskCommit: Codable, Sendable, Hashable {
    public let sha: String
    /// The first parent: a step starting here compares against it.
    public let parent: String
    public let subject: String
}

public struct TaskChangesSnapshot: Codable, Sendable, Hashable {
    public let identifier: String
    public let workId: WorkId
    public let baseCommit: String
    public let headCommit: String
    /// Head's first-parent line since base, oldest first, without merges.
    public let commits: [TaskCommit]
    public let files: [TaskChangedFile]
    public let scratch: [String]
    public let scratchTruncated: Bool

    enum CodingKeys: String, CodingKey {
        case identifier, commits, files, scratch
        case scratchTruncated = "scratch_truncated"
        case workId = "work_id"
        case baseCommit = "base_commit"
        case headCommit = "head_commit"
    }
}

public struct TaskDiffSnapshot: Codable, Sendable, Hashable {
    public let baseCommit: String
    public let headCommit: String?
    public let identifier: String
    public let workId: WorkId
    public let path: String?
    public let patch: String
    public let binary: Bool
    public let truncated: Bool

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        baseCommit = try values.decode(String.self, forKey: .baseCommit)
        headCommit = try values.decode(String?.self, forKey: .headCommit)
        identifier = try values.decode(String.self, forKey: .identifier)
        workId = try values.decode(WorkId.self, forKey: .workId)
        path = try values.decode(String?.self, forKey: .path)
        patch = try values.decode(String.self, forKey: .patch)
        binary = try values.decode(Bool.self, forKey: .binary)
        truncated = try values.decode(Bool.self, forKey: .truncated)
    }

    public func encode(to encoder: Encoder) throws {
        var values = encoder.container(keyedBy: CodingKeys.self)
        try values.encode(baseCommit, forKey: .baseCommit)
        try values.encode(headCommit, forKey: .headCommit)
        try values.encode(identifier, forKey: .identifier)
        try values.encode(workId, forKey: .workId)
        try values.encode(path, forKey: .path)
        try values.encode(patch, forKey: .patch)
        try values.encode(binary, forKey: .binary)
        try values.encode(truncated, forKey: .truncated)
    }

    enum CodingKeys: String, CodingKey {
        case identifier, path, patch, binary, truncated
        case baseCommit = "base_commit"
        case headCommit = "head_commit"
        case workId = "work_id"
    }
}

public enum TaskFileState: String, Codable, Sendable {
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

public struct TaskFileRecovery: Codable, Sendable, Hashable, Identifiable {
    public var id: String { directory }
    public let directory: String
    public let changed: Bool
    public let message: String
}

public struct TaskFileSnapshot: Codable, Sendable, Hashable {
    public let recoveries: [TaskFileRecovery]
    public let path: String
    public let content: String?
    /// A `binary` file's bytes (base64 on the wire), up to 16 MiB; nil over that and for other states.
    public let data: Data?
    public let state: TaskFileState
    public let revision: String?
    public let readOnlyReason: String?
    public let sizeBytes: UInt64

    public init(recoveries: [TaskFileRecovery], path: String,
                content: String?, data: Data?, state: TaskFileState, revision: String?, readOnlyReason: String?,
                sizeBytes: UInt64) {
        self.recoveries = recoveries
        self.path = path; self.content = content; self.data = data; self.state = state; self.revision = revision
        self.readOnlyReason = readOnlyReason; self.sizeBytes = sizeBytes
    }

    public init(from decoder: any Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        recoveries = try values.decode([TaskFileRecovery].self, forKey: .recoveries)
        path = try values.decode(String.self, forKey: .path)
        content = try values.decode(String?.self, forKey: .content)
        data = try values.decode(Data?.self, forKey: .data)
        state = try values.decode(TaskFileState.self, forKey: .state)
        revision = try values.decode(String?.self, forKey: .revision)
        readOnlyReason = try values.decode(String?.self, forKey: .readOnlyReason)
        sizeBytes = try values.decode(UInt64.self, forKey: .sizeBytes)
    }

    public func encode(to encoder: any Encoder) throws {
        var values = encoder.container(keyedBy: CodingKeys.self)
        try values.encode(recoveries, forKey: .recoveries)
        try values.encode(path, forKey: .path)
        try values.encode(content, forKey: .content)
        try values.encode(data, forKey: .data)
        try values.encode(state, forKey: .state)
        try values.encode(revision, forKey: .revision)
        try values.encode(readOnlyReason, forKey: .readOnlyReason)
        try values.encode(sizeBytes, forKey: .sizeBytes)
    }

    enum CodingKeys: String, CodingKey {
        case path, content, data, state, revision, recoveries
        case sizeBytes = "size_bytes"
        case readOnlyReason = "read_only_reason"
    }
}

/// A scratch page or the review tour with a metadata stamp
/// derived from modification time and byte length.
public struct TaskScratchFile: Codable, Sendable, Equatable {
    public let path: String
    public let stamp: String

    public init(path: String, stamp: String) {
        self.path = path
        self.stamp = stamp
    }
}

/// A Workspace watch clears checkout and revision while the checkout is missing
/// or after the Workspace ends. Scratch stamps track pages independently.
public struct TaskFilesRevision: Codable, Sendable, Equatable {
    public let machineID: String
    public let checkout: String?
    public let revision: String?
    public let scratchFiles: [TaskScratchFile]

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
        scratchFiles = try values.decode([TaskScratchFile].self, forKey: .scratchFiles)
    }

    public func encode(to encoder: any Encoder) throws {
        var values = encoder.container(keyedBy: CodingKeys.self)
        try values.encode(machineID, forKey: .machineID)
        try values.encode(checkout, forKey: .checkout)
        try values.encode(revision, forKey: .revision)
        try values.encode(scratchFiles, forKey: .scratchFiles)
    }
}
