import Foundation

public enum WorkSelectionState: String, CaseIterable, Codable, Sendable, Hashable {
    case open, available, busy, blocked, error, unstarted, idle, active, moving, backlog, working, done
    /// An open Task whose auto setting is on.
    case auto
    /// An open Active Task parked at a Graph breakpoint.
    case breakpoint
}

public enum ChangeComparison: Codable, Hashable, Sendable {
    case workingTree(base: String)
    case branch(base: String, head: String)
    case pullRequest(number: UInt64, base: String, head: String)

    public var base: String {
        switch self { case .workingTree(let base), .branch(let base, _), .pullRequest(_, let base, _): base }
    }
    public var head: String? {
        switch self { case .workingTree: nil; case .branch(_, let head), .pullRequest(_, _, let head): head }
    }
    public var title: String {
        switch self { case .workingTree: "Working tree"; case .branch: "Branch comparison"; case .pullRequest(let number, _, _): "PR #\(number)" }
    }
    private enum Keys: String, CodingKey { case kind, base, head, number }
    private enum Kind: String, Codable { case workingTree = "working_tree"; case branch; case pullRequest = "pull_request" }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        let base = try c.decode(String.self, forKey: .base)
        switch try c.decode(Kind.self, forKey: .kind) {
        case .workingTree: self = .workingTree(base: base)
        case .branch: self = .branch(base: base, head: try c.decode(String.self, forKey: .head))
        case .pullRequest: self = .pullRequest(number: try c.decode(UInt64.self, forKey: .number), base: base, head: try c.decode(String.self, forKey: .head))
        }
    }
    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        try c.encode(base, forKey: .base)
        switch self {
        case .workingTree: try c.encode(Kind.workingTree, forKey: .kind)
        case .branch(_, let head): try c.encode(Kind.branch, forKey: .kind); try c.encode(head, forKey: .head)
        case .pullRequest(let number, _, let head):
            try c.encode(Kind.pullRequest, forKey: .kind); try c.encode(number, forKey: .number); try c.encode(head, forKey: .head)
        }
    }
}
