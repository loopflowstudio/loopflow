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

public struct TaskFileInventory: Decodable, Sendable {
    public static func compiledPages(_ paths: [String]) -> [String] {
        var seen: Set<String> = []
        return paths.filter {
            $0.hasSuffix(".html") && !$0.hasSuffix(".page.html") && !$0.hasPrefix("/")
                && !$0.split(separator: "/").contains("..") && seen.insert($0).inserted
        }
    }

    public let paths: [String]
    public let scratch: [String]
    public let latestScratchPage: String?
    public let truncated: Bool

    enum CodingKeys: String, CodingKey {
        case paths, scratch, truncated
        case latestScratchPage = "latest_scratch_page"
    }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        paths = try values.decode([String].self, forKey: .paths)
        scratch = try values.decode([String].self, forKey: .scratch)
        latestScratchPage = try values.decode(String?.self, forKey: .latestScratchPage)
        truncated = try values.decode(Bool.self, forKey: .truncated)
    }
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
    /// Runs of changed lines in the file's patch: the Diff's stops, known
    /// before its lines are read.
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

public enum TaskFileState: String, Decodable, Sendable {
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

/// A raw patch row, including headers and markers that occupy space but have no source line.
public struct PatchLine: Sendable {
    public enum Kind: Sendable { case header, hunk, added, removed, context }

    public let text: Substring
    public let kind: Kind
    public let newLine: Int?

    public static func parse(_ patch: String) -> [PatchLine] {
        var next: Int?
        // Git delimits rows with LF. Swift treats CRLF as one character.
        let rows = patch.split(omittingEmptySubsequences: false, whereSeparator: { $0 == "\n" || $0 == "\r\n" })
        return rows.map { text in
            if text.hasPrefix("@@") {
                next = ReviewDiff.hunkSpan(String(text)).new
                return PatchLine(text: text, kind: .hunk, newLine: nil)
            }
            if text.hasPrefix("diff ") { next = nil }
            guard let number = next else { return PatchLine(text: text, kind: .header, newLine: nil) }
            switch text.first {
            case "+", " ":
                next = number + 1
                return PatchLine(text: text, kind: text.first == "+" ? .added : .context, newLine: number)
            case "-": return PatchLine(text: text, kind: .removed, newLine: nil)
            default: return PatchLine(text: text, kind: .context, newLine: nil)
            }
        }
    }
}

public struct TaskFileRecovery: Decodable, Sendable, Hashable, Identifiable {
    public var id: String { directory }
    public let directory: String
    public let changed: Bool
    public let message: String
}

public struct TaskFileSnapshot: Decodable, Sendable, Hashable {
    public let recoveries: [TaskFileRecovery]
    public let issueIdentifier: String
    public let taskId: String
    public let path: String
    public let content: String?
    /// A `binary` file's bytes (base64 on the wire), up to 16 MiB; nil over that and for other states.
    public let data: Data?
    public let state: TaskFileState
    public let revision: String?
    public let readOnlyReason: String?
    public let sizeBytes: UInt64

    public init(recoveries: [TaskFileRecovery], issueIdentifier: String, taskId: String, path: String,
                content: String?, data: Data?, state: TaskFileState, revision: String?, readOnlyReason: String?,
                sizeBytes: UInt64) {
        self.recoveries = recoveries; self.issueIdentifier = issueIdentifier; self.taskId = taskId
        self.path = path; self.content = content; self.data = data; self.state = state; self.revision = revision
        self.readOnlyReason = readOnlyReason; self.sizeBytes = sizeBytes
    }

    enum CodingKeys: String, CodingKey {
        case path, content, data, state, revision, recoveries
        case issueIdentifier = "issue_identifier"
        case taskId = "task_id"
        case sizeBytes = "size_bytes"
        case readOnlyReason = "read_only_reason"
    }
}

/// A scratch page or the review tour with a metadata stamp
/// derived from modification time and byte length.
public struct TaskScratchFile: Decodable, Sendable, Equatable {
    public let path: String
    public let stamp: String

    public init(path: String, stamp: String) {
        self.path = path
        self.stamp = stamp
    }
}

/// One `workspace.files.watch` reading: the Machine running the Task, its checkout
/// there, an opaque revision for working-tree/Git changes, and stamped
/// scratch files tracked independently of the diff.
public struct TaskFilesRevision: Decodable, Sendable, Equatable {
    public let taskID: String
    public let machineID: String
    /// The serving Machine's name for the owner.
    public let machineLabel: String?
    public let checkout: String?
    public let revision: String?
    public let scratchFiles: [TaskScratchFile]

    public var notStarted: Bool { checkout == nil }

    enum CodingKeys: String, CodingKey {
        case checkout, revision
        case taskID = "task_id", machineID = "machine_id", machineLabel = "machine_label"
        case scratchFiles = "scratch_files"
    }

    public init(from decoder: any Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        taskID = try values.decode(String.self, forKey: .taskID)
        machineID = StructuredIdentity.prefixed(try values.decode(String.self, forKey: .machineID), "home_")
        machineLabel = try values.decode(String?.self, forKey: .machineLabel)
        checkout = try values.decode(String?.self, forKey: .checkout)
        revision = try values.decode(String?.self, forKey: .revision)
        scratchFiles = try values.decode([TaskScratchFile].self, forKey: .scratchFiles)
    }
}
