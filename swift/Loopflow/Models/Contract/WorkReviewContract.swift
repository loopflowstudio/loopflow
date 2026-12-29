public enum FollowUpKind: String, Codable, Sendable {
    case followUp = "follow_up"
    case revert
}

public enum PublishedPrPhase: String, Codable, Sendable {
    case open, merged, abandoned
}

public struct WorkReview: Codable, Equatable, Sendable {
    public let pages: [ReviewPageRow]
    public let landed: [LandedRow]
    public let landedNext: WorkId?
    public let followUps: [FollowUp]

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case pages
        case landed
        case landedNext = "landed_next"
        case followUps = "follow_ups"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        pages = try fields.decode([ReviewPageRow].self, forKey: .pages)
        landed = try fields.decode([LandedRow].self, forKey: .landed)
        landedNext = try fields.decode(WorkId?.self, forKey: .landedNext)
        followUps = try fields.decode([FollowUp].self, forKey: .followUps)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(pages, forKey: .pages)
        try fields.encode(landed, forKey: .landed)
        try fields.encode(landedNext, forKey: .landedNext)
        try fields.encode(followUps, forKey: .followUps)
    }
}

public struct ReviewPageRow: Codable, Equatable, Sendable {
    public let workId: WorkId
    public let workTitle: String
    public let workspaceId: WorkspaceId
    public let workspaceBranch: String
    public let path: String
    public let title: String?
    public let modifiedAt: UnixSeconds

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case workId = "work_id"
        case workTitle = "work_title"
        case workspaceId = "workspace_id"
        case workspaceBranch = "workspace_branch"
        case path, title
        case modifiedAt = "modified_at"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        workId = try fields.decode(WorkId.self, forKey: .workId)
        workTitle = try fields.decode(String.self, forKey: .workTitle)
        workspaceId = try fields.decode(WorkspaceId.self, forKey: .workspaceId)
        workspaceBranch = try fields.decode(String.self, forKey: .workspaceBranch)
        path = try fields.decode(String.self, forKey: .path)
        title = try fields.decode(String?.self, forKey: .title)
        modifiedAt = try fields.decode(UnixSeconds.self, forKey: .modifiedAt)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(workId, forKey: .workId)
        try fields.encode(workTitle, forKey: .workTitle)
        try fields.encode(workspaceId, forKey: .workspaceId)
        try fields.encode(workspaceBranch, forKey: .workspaceBranch)
        try fields.encode(path, forKey: .path)
        try fields.encode(title, forKey: .title)
        try fields.encode(modifiedAt, forKey: .modifiedAt)
    }
}

public struct LandedRow: Codable, Equatable, Sendable {
    public let workId: WorkId
    public let repositoryId: WorkId
    public let parentId: WorkId?
    public let number: UInt32
    public let url: String
    public private(set) var title: String
    public let brief: String?
    public private(set) var body: String?
    public private(set) var mergeCommit: String?
    public let open: Bool
    public let landedAt: UnixSeconds
    public private(set) var pages: [RetainedPageRow]

    public init(synced: Self, detail: Self?) {
        self = synced
        guard let detail else { return }
        title = detail.title
        body = detail.body
        mergeCommit = detail.mergeCommit
        pages = detail.pages
    }

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case workId = "work_id"
        case repositoryId = "repository_id"
        case parentId = "parent_id"
        case number
        case url
        case title
        case brief
        case body
        case mergeCommit = "merge_commit"
        case open
        case landedAt = "landed_at"
        case pages
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        workId = try fields.decode(WorkId.self, forKey: .workId)
        repositoryId = try fields.decode(WorkId.self, forKey: .repositoryId)
        parentId = try fields.decode(WorkId?.self, forKey: .parentId)
        number = try fields.decode(UInt32.self, forKey: .number)
        url = try fields.decode(String.self, forKey: .url)
        title = try fields.decode(String.self, forKey: .title)
        brief = try fields.decode(String?.self, forKey: .brief)
        body = try fields.decode(String?.self, forKey: .body)
        mergeCommit = try fields.decode(String?.self, forKey: .mergeCommit)
        open = try fields.decode(Bool.self, forKey: .open)
        landedAt = try fields.decode(UnixSeconds.self, forKey: .landedAt)
        pages = try fields.decode([RetainedPageRow].self, forKey: .pages)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(workId, forKey: .workId)
        try fields.encode(repositoryId, forKey: .repositoryId)
        try fields.encode(parentId, forKey: .parentId)
        try fields.encode(number, forKey: .number)
        try fields.encode(url, forKey: .url)
        try fields.encode(title, forKey: .title)
        try fields.encode(brief, forKey: .brief)
        try fields.encode(body, forKey: .body)
        try fields.encode(mergeCommit, forKey: .mergeCommit)
        try fields.encode(open, forKey: .open)
        try fields.encode(landedAt, forKey: .landedAt)
        try fields.encode(pages, forKey: .pages)
    }
}

public struct RetainedPageRow: Codable, Equatable, Sendable {
    public let path: String
    public let title: String?
    public let modifiedAt: UnixSeconds

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case path, title
        case modifiedAt = "modified_at"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        path = try fields.decode(String.self, forKey: .path)
        title = try fields.decode(String?.self, forKey: .title)
        modifiedAt = try fields.decode(UnixSeconds.self, forKey: .modifiedAt)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(path, forKey: .path)
        try fields.encode(title, forKey: .title)
        try fields.encode(modifiedAt, forKey: .modifiedAt)
    }
}

public struct RetainedReviewPage: Codable, Equatable, Sendable {
    public let workId: WorkId
    public let path: String
    public let html: String
    public let modifiedAt: UnixSeconds

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case workId = "work_id"
        case path
        case html
        case modifiedAt = "modified_at"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        workId = try fields.decode(WorkId.self, forKey: .workId)
        path = try fields.decode(String.self, forKey: .path)
        html = try fields.decode(String.self, forKey: .html)
        modifiedAt = try fields.decode(UnixSeconds.self, forKey: .modifiedAt)
    }
}

public struct LandedPr: Codable, Equatable, Sendable {
    public let title: String
    public let mergeCommit: String?
    public let mergedAt: UnixSeconds?
    public let body: PrBody

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case title
        case mergeCommit = "merge_commit"
        case mergedAt = "merged_at"
        case body
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        title = try fields.decode(String.self, forKey: .title)
        mergeCommit = try fields.decode(String?.self, forKey: .mergeCommit)
        mergedAt = try fields.decode(UnixSeconds?.self, forKey: .mergedAt)
        body = try fields.decode(PrBody.self, forKey: .body)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(title, forKey: .title)
        try fields.encode(mergeCommit, forKey: .mergeCommit)
        try fields.encode(mergedAt, forKey: .mergedAt)
        try fields.encode(body, forKey: .body)
    }
}

public enum PrBody: Codable, Equatable, Sendable {
    case available(text: String)
    case empty
    case unavailable(reason: String)

    private enum Key: String, CodingKey { case state, text, reason }
    private enum State: String, Codable { case available, empty, unavailable }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: Key.self)
        switch try fields.decode(State.self, forKey: .state) {
        case .available:
            try decoder.rejectUnknownContractFields(except: [Key.state, .text])
            self = .available(text: try fields.decode(String.self, forKey: .text))
        case .empty:
            try decoder.rejectUnknownContractFields(except: [Key.state])
            self = .empty
        case .unavailable:
            try decoder.rejectUnknownContractFields(except: [Key.state, .reason])
            self = .unavailable(reason: try fields.decode(String.self, forKey: .reason))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: Key.self)
        switch self {
        case .available(let text):
            try fields.encode(State.available, forKey: .state)
            try fields.encode(text, forKey: .text)
        case .empty:
            try fields.encode(State.empty, forKey: .state)
        case .unavailable(let reason):
            try fields.encode(State.unavailable, forKey: .state)
            try fields.encode(reason, forKey: .reason)
        }
    }
}

public struct FollowUp: Codable, Equatable, Sendable {
    public let follows: WorkId
    public let workId: WorkId
    public let title: String
    public let kind: FollowUpKind
    public let pullRequest: PublishedPullRequest?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case follows
        case workId = "work_id"
        case title
        case kind
        case pullRequest = "pull_request"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        follows = try fields.decode(WorkId.self, forKey: .follows)
        workId = try fields.decode(WorkId.self, forKey: .workId)
        title = try fields.decode(String.self, forKey: .title)
        kind = try fields.decode(FollowUpKind.self, forKey: .kind)
        pullRequest = try fields.decode(PublishedPullRequest?.self, forKey: .pullRequest)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(follows, forKey: .follows)
        try fields.encode(workId, forKey: .workId)
        try fields.encode(title, forKey: .title)
        try fields.encode(kind, forKey: .kind)
        try fields.encode(pullRequest, forKey: .pullRequest)
    }
}

public struct WorkFollows: Codable, Equatable, Sendable {
    public let workId: WorkId
    public let kind: FollowUpKind

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case workId = "work_id"
        case kind
    }

    public init(workId: WorkId, kind: FollowUpKind) {
        self.workId = workId
        self.kind = kind
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        workId = try fields.decode(WorkId.self, forKey: .workId)
        kind = try fields.decode(FollowUpKind.self, forKey: .kind)
    }
}

public struct PublishedPullRequest: Codable, Equatable, Sendable {
    public let number: UInt32
    public let url: String
    public let phase: PublishedPrPhase
    public let mergedAt: UnixSeconds?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case number
        case url
        case phase
        case mergedAt = "merged_at"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        number = try fields.decode(UInt32.self, forKey: .number)
        url = try fields.decode(String.self, forKey: .url)
        phase = try fields.decode(PublishedPrPhase.self, forKey: .phase)
        mergedAt = try fields.decode(UnixSeconds?.self, forKey: .mergedAt)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(number, forKey: .number)
        try fields.encode(url, forKey: .url)
        try fields.encode(phase, forKey: .phase)
        try fields.encode(mergedAt, forKey: .mergedAt)
    }
}
