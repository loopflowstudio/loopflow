import Foundation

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
