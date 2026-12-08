import Foundation

public struct WaveWorkMap: Sendable, Hashable {
    public let objective: String
    public let project: WorkReading<ProjectPlanningSnapshot?>
    public let tasks: WorkEvidence<RoadmapTask>

    public init(objective: String, project: WorkReading<ProjectPlanningSnapshot?>, tasks: WorkEvidence<RoadmapTask>) {
        self.objective = objective
        self.project = project
        self.tasks = tasks
    }
}

public enum ProjectStatus: String, Decodable, Sendable, Hashable {
    case backlog, planned, started, paused, completed, canceled
}

public struct ProjectPlanningSnapshot: Decodable, Sendable, Identifiable, Hashable {
    public let sync: TrackerSync
    public let id: String
    public let trackerId: String?
    public let slug: String
    public let name: String
    public let status: ProjectStatus
    /// Where the tracker shows this Project, once a read has seen it.
    public let url: URL?
    /// Set while the repository's tracker does not hold this Project yet: what
    /// that means and the command that makes it, as the CLI prints it.
    public let unbound: String?

    public func matches(reference: String) -> Bool {
        id == reference || slug == reference || trackerId == reference
    }

    enum CodingKeys: String, CodingKey {
        case id, slug, name, status, sync, url, unbound
        case trackerId = "tracker_id"
    }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        sync = try values.decode(TrackerSync.self, forKey: .sync)
        id = try values.decode(String.self, forKey: .id)
        trackerId = try values.decode(String?.self, forKey: .trackerId)
        slug = try values.decode(String.self, forKey: .slug)
        name = try values.decode(String.self, forKey: .name)
        status = try values.decode(ProjectStatus.self, forKey: .status)
        url = try values.decode(URL?.self, forKey: .url)
        unbound = try values.decode(String?.self, forKey: .unbound)
    }
}

public struct TrackerState: Decodable, Sendable, Hashable {
    public let state: State
    public let syncedAt: Int64?

    public enum State: String, Decodable, Sendable {
        case available, invalid, removed, absent, unavailable
    }

    enum CodingKeys: String, CodingKey {
        case state
        case syncedAt = "synced_at"
    }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        state = try values.decode(State.self, forKey: .state)
        syncedAt = try values.decode(Int64?.self, forKey: .syncedAt)
    }
}

public struct WorkTrackerLink: Codable, Sendable, Hashable {
    public let workId: WorkId
    public let domain: String
    public let provider: String
    public let kind: String
    public let externalId: String
    public let identifier: String?
    public let url: String?

    enum CodingKeys: String, CodingKey {
        case workId = "work_id", externalId = "external_id"
        case domain, provider, kind, identifier, url
    }
}

public struct TaskPlanningSnapshot: Decodable, Sendable, Identifiable, Hashable {
    public let trackerState: TrackerState
    public let sync: TrackerSync
    public let id: String
    public let repositoryId: String
    public let repo: String
    public internal(set) var area: WorkId?
    public var areaId: String? { area?.rawValue }
    private let rankArea: WorkId?
    public let pinned: Bool
    public let links: [WorkTrackerLink]
    public let trackerId: String?
    /// The direct Work parent.
    public internal(set) var parentId: String?
    /// The flat name segment when this Work is a named area.
    public let shortName: String?
    public let identifier: String
    public let title: String
    public let description: String
    public let rank: UInt32
    public let status: String?
    public let endedAt: Int64?
    public let endReason: String?
    public let dueDate: String?
    public let assignee: String?

    enum CodingKeys: String, CodingKey {
        case repositoryId = "repo_id", area = "area_id", rankArea = "rank_area_id"
        case pinned, links
        case repo
        case id, identifier, title, description, rank, status, assignee, sync
        case endedAt = "ended_at", endReason = "end_reason"
        case name, state
        case trackerState = "tracker_state"
        case trackerId = "tracker_id"
        case parentId = "parent_id"
        case shortName = "short_name"
        case completedAt = "completed_at"
        case dueDate = "due_date"
    }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        trackerState = try values.decode(TrackerState.self, forKey: .trackerState)
        sync = try values.decode(TrackerSync.self, forKey: .sync)
        id = try values.decode(String.self, forKey: .id)
        repositoryId = try values.decode(String.self, forKey: .repositoryId)
        repo = try values.decode(String.self, forKey: .repo)
        area = try values.decode(WorkId?.self, forKey: .area)
        rankArea = try values.contains(.title) ? values.decode(WorkId?.self, forKey: .rankArea) : area
        pinned = try values.decode(Bool.self, forKey: .pinned)
        links = try values.decode([WorkTrackerLink].self, forKey: .links)
        trackerId = try values.decode(String?.self, forKey: .trackerId)
        parentId = try values.decode(String?.self, forKey: .parentId)
        shortName = try values.decode(String?.self, forKey: .shortName)
        identifier = try values.decode(String.self, forKey: .identifier)
        if values.contains(.title) {
            title = try values.decode(String.self, forKey: .title)
            description = try values.decode(String?.self, forKey: .description) ?? ""
            status = try values.decode(String?.self, forKey: .status)
            endedAt = try values.decode(Int64?.self, forKey: .endedAt)
            endReason = try values.decode(String?.self, forKey: .endReason)
        } else {
            // Cached planning rows from revision 16.
            title = try values.decode(String.self, forKey: .name)
            description = try values.decode(String.self, forKey: .description)
            status = try values.decode(String?.self, forKey: .state)
            let completedAt = try values.decode(String?.self, forKey: .completedAt)
            endedAt = completedAt.flatMap { timestamp in
                let date = (try? Date.ISO8601FormatStyle(includingFractionalSeconds: true).parse(timestamp))
                    ?? (try? Date.ISO8601FormatStyle().parse(timestamp))
                return date.map { Int64($0.timeIntervalSince1970) }
            }
            endReason = nil
        }
        rank = try values.decode(UInt32.self, forKey: .rank)
        dueDate = try values.decode(String?.self, forKey: .dueDate)
        assignee = try values.decode(String?.self, forKey: .assignee)
    }

    public var isSuccessful: Bool { status == "completed" }

    public var rankScope: (WorkId, String?) {
        if let project = links.first(where: { $0.domain == "tracker" && $0.kind == "project" }) {
            return (project.workId, project.provider)
        }
        return (rankArea ?? WorkId(repositoryId), nil)
    }
}

public struct TaskRuntimeSnapshot: Decodable, Sendable, Hashable {
    public let workId: String
    public let status: TaskState
    /// A durable completion request awaiting settlement.
    public let completionPending: String?
    public let reason: String
    public let updatedAt: String
    public let provider: String?
    /// Who owns the Task on which Machine; absent when it is unowned.
    public internal(set) var owner: TaskOwner?

    enum CodingKeys: String, CodingKey {
        case status, reason, provider, owner
        case workId = "work_id"
        case completionPending = "completion_pending"
        case updatedAt = "updated_at"
    }
}

/// A Machine for display. A missing id is an unknown Machine.
public struct MachineRef: Codable, Sendable, Hashable {
    public let id: String?
    public let label: String?

    public init(id: String?, label: String?) {
        self.id = id
        self.label = label
    }
}

/// The person and Machine that own a Task.
public struct TaskOwner: Codable, Sendable, Hashable {
    public let person: String?
    /// The owner's lowercase Git email: the display fallback when they have no
    /// name, not their identity.
    public let personKey: String?
    /// The owner's `people` id, which says who they are; nil when the claim
    /// named none.
    public let personId: String?
    public let machine: MachineRef

    enum CodingKeys: String, CodingKey {
        case person, machine
        case personKey = "person_key"
        case personId = "person_id"
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        person = try container.decodeIfPresent(String.self, forKey: .person)
        personKey = try container.decodeIfPresent(String.self, forKey: .personKey)
        personId = try container.decode(String?.self, forKey: .personId)
        machine = try container.decode(MachineRef.self, forKey: .machine)
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encodeIfPresent(person, forKey: .person)
        try container.encodeIfPresent(personKey, forKey: .personKey)
        try container.encode(personId, forKey: .personId)
        try container.encode(machine, forKey: .machine)
    }
}

/// Stable Task references shared by `lf wave status` and `lf wave show`. The issue URL
/// comes from the cached PM snapshot; workspace evidence comes from durable
/// Task Work and remains after execution finishes.
public struct TaskReferenceSnapshot: Decodable, Sendable, Hashable {
    public let issueUrl: URL?
    public let pullRequest: PublishedPullRequest?
    public let workspace: TaskWorktreeSnapshot?

    enum CodingKeys: String, CodingKey {
        case workspace
        case issueUrl = "issue_url"
        case pullRequest = "pull_request"
    }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        issueUrl = try values.decodeIfPresent(URL.self, forKey: .issueUrl)
        pullRequest = try values.decode(PublishedPullRequest?.self, forKey: .pullRequest)
        workspace = try values.decodeIfPresent(TaskWorktreeSnapshot.self, forKey: .workspace)
    }
}

public struct PublishedPullRequest: Decodable, Sendable, Hashable {
    public enum Phase: String, Decodable, Sendable, Hashable {
        case open, merged, abandoned
    }

    public let number: UInt32
    public let url: URL
    public let phase: Phase
}

public struct TaskWorktreeSnapshot: Decodable, Sendable, Hashable {
    public let machineId: String?
    public let machineLabel: String?
    public var identity: WorkspaceIdentity? { machineId.map { WorkspaceIdentity(machineId: $0, worktree: worktree) } }
    public let slug: String
    public let branch: String?
    public let baseCommit: String
    public let worktree: String
    public let localExists: Bool?

    enum CodingKeys: String, CodingKey {
        case slug, branch, worktree
        case baseCommit = "base_commit"
        case machineId = "machine_id", machineLabel = "machine_label"
        case localExists = "local_exists"
    }
}

/// Where a Task sits on the Wave board, derived once in Rust: the board, the
/// sidebar's Working Tasks and every count read it.
public enum TaskSection: String, Codable, Sendable, Hashable {
    case area, backlog, working, done, abandoned
}

public enum WorkingGroup: String, Codable, CaseIterable, Sendable {
    case active, shipping

    public var title: String { rawValue.capitalized }
}

public struct RoadmapTask: Decodable, Sendable, Identifiable, Hashable {
    public var id: String { task.id }

    public internal(set) var task: TaskPlanningSnapshot
    public let reference: TaskReferenceSnapshot
    /// Effective lifecycle, including planning withdrawal of never-started work.
    public internal(set) var lifecycle: TaskState
    public internal(set) var workingGroup: WorkingGroup?
    /// The same states Rust uses for Task selections and conversation activity.
    public internal(set) var selectionStates: Set<WorkSelectionState>
    public internal(set) var runtime: TaskRuntimeSnapshot?
    public let nextMove: WorkNextMove
    public let condition: TaskConditionSnapshot
    public let actions: TaskActionModel
    public let graphName: String?
    public let graphSource: String?
    public let latestGraphProcess: GraphProcessDetail?
    public let execution: TaskExecutionSnapshot?
    public internal(set) var runControl: TaskRunControl
    public let breakpointArrival: String?
    public let pr: PrSnapshot?
    public internal(set) var section: TaskSection
    /// Whether its owner is you, decided in Rust; false when nobody owns it.
    public let ownedByYou: Bool

    enum CodingKeys: String, CodingKey {
        case task, reference, runtime, condition, actions, execution, section, pr, lifecycle
        case workingGroup = "working_group"
        case selectionStates = "selection_states"
        case ownedByYou = "owned_by_you"
        case graphName = "graph_name"
        case graphSource = "graph_source"
        case latestGraphProcess = "latest_graph_process"
        case runControl = "run_control"
        case breakpointArrival = "breakpoint_arrival"
        case nextMove = "next_move"
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        task = try c.decode(TaskPlanningSnapshot.self, forKey: .task)
        reference = try c.decode(TaskReferenceSnapshot.self, forKey: .reference)
        lifecycle = try c.decode(TaskState.self, forKey: .lifecycle)
        workingGroup = try c.decode(WorkingGroup?.self, forKey: .workingGroup)
        selectionStates = try c.decode(Set<WorkSelectionState>.self, forKey: .selectionStates)
        runtime = try c.decodeIfPresent(TaskRuntimeSnapshot.self, forKey: .runtime)
        nextMove = try c.decode(WorkNextMove.self, forKey: .nextMove)
        condition = try c.decode(TaskConditionSnapshot.self, forKey: .condition)
        actions = try c.decode(TaskActionModel.self, forKey: .actions)
        graphName = try c.decodeIfPresent(String.self, forKey: .graphName)
        graphSource = try c.decodeIfPresent(String.self, forKey: .graphSource)
        latestGraphProcess = try c.decodeIfPresent(GraphProcessDetail.self, forKey: .latestGraphProcess)
        execution = try c.decodeIfPresent(TaskExecutionSnapshot.self, forKey: .execution)
        runControl = try c.decode(TaskRunControl.self, forKey: .runControl)
        breakpointArrival = try c.decode(String?.self, forKey: .breakpointArrival)
        pr = try c.decodeIfPresent(PrSnapshot.self, forKey: .pr)
        section = try c.decode(TaskSection.self, forKey: .section)
        ownedByYou = try c.decode(Bool.self, forKey: .ownedByYou)
    }

    /// A started Task nobody owns: nothing moves it until someone claims it.
    public var isUnassigned: Bool {
        guard let runtime else { return false }
        return runtime.owner == nil && lifecycle != .unstarted && !lifecycle.isTerminal
    }

    // What a Task's Session slot does follows its state alone, never its owner:
    // unstarted offers Start, working opens by itself, finished opens when asked.

    /// Not yet started and still open: it has no checkout, so no conversation to
    /// open, and its Session slot offers Start instead.
    public var awaitsStart: Bool { lifecycle == .unstarted }

    /// This Machine's row, standing where `owner` (the Task's own reading from
    /// the Machine that runs it) says: whether it has started is known there.
    public func standing(as owner: RoadmapTask) -> RoadmapTask {
        var row = self
        row.lifecycle = owner.lifecycle
        row.section = owner.section
        return row
    }

    /// The Machine this plan says runs the Task, as `WorkspaceIdentity` names it.
    public var ownerMachineId: String? {
        runtime?.owner?.machine.id.map { StructuredIdentity.prefixed($0, "home_") }
    }

    /// Whether a Graph has run for the Task. A stopped Graph still counts: a
    /// Task parked at a step has run, one that was only opened has not.
    public var graphHasRun: Bool { latestGraphProcess != nil }

    /// Whether the Task needs someone. A pause takes effect while the Machine
    /// is still returning the condition from before the hold.
    public var need: TaskConditionState? {
        guard !runControl.held else { return nil }
        return switch condition.state {
        case .clear: nil
        case .waiting:
            isCompleted || (!selectionStates.contains(.breakpoint) && !graphHasRun && actions.recommended == .run)
                ? nil : .waiting
        case .blocked: .blocked
        case .unknown: .unknown
        }
    }

    /// Where a Task that never ran its Graph stands, as the server reads it:
    /// starting that Graph, or why its setup stopped.
    public var setupPosition: String? {
        guard !runControl.held, let execution, [.starting, .blocked].contains(execution.state) else { return nil }
        return execution.reason
    }

    public var isCompleted: Bool { lifecycle.isTerminal }

    /// Working Tasks open their conversation without being asked, owned or not:
    /// opening claims nothing. Unstarted and finished Tasks open one only when a
    /// person asks, or when Desktop already shows its Session.
    public var opensConversationAutomatically: Bool { lifecycle.isWorking }
}

public enum WorkNextMoveOwner: String, Decodable, Sendable, Hashable {
    case user
    case work
    case ci
    case external

    public init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer()
        let label = try value.decode(String.self)
        guard let owner = Self(rawValue: label == "wave" || label == "task" ? "work" : label) else {
            throw DecodingError.dataCorruptedError(in: value, debugDescription: "Unknown next move owner \(label)")
        }
        self = owner
    }
}

public struct WorkNextMove: Decodable, Sendable, Hashable {
    public let owner: WorkNextMoveOwner
    public let reason: String
}

public enum TaskConditionState: String, Decodable, Sendable, Hashable {
    case waiting, blocked, clear, unknown
}

/// The lifecycle actions Task Work can take. Mirrors the Rust
/// `TaskAction`; the server computes which are legal, clients never re-derive.
public enum TaskAction: String, Codable, Sendable, Hashable {
    case run
    case openPr = "open_pr"
    case noAction = "no_action"
}

/// The next legal action and why. A nil recommendation means Task Work has not
/// started; callers do not reconstruct a matrix of blocked alternatives.
public struct TaskActionModel: Codable, Sendable, Hashable {
    public let recommended: TaskAction?
    public let reason: String
}

public enum LocalProgressEvidenceState: String, Decodable, Sendable, Hashable {
    case observed, missing
    case notApplicable = "not_applicable"
    case unavailable
}

public struct LocalProgressEvidence: Decodable, Sendable, Hashable {
    public let state: LocalProgressEvidenceState
    public let unsettled: Bool?
    public let dirty: Bool?
    public let authoredCommits: Bool?
    public let recoveryRequired: Bool?
    public let reason: String?

    enum CodingKeys: String, CodingKey {
        case state, unsettled, dirty, reason
        case authoredCommits = "authored_commits"
        case recoveryRequired = "recovery_required"
    }
}

public struct TaskConditionSnapshot: Decodable, Sendable, Hashable {
    public let state: TaskConditionState
    public let reason: String
    public let observedAt: String
    public let evidenceAgeSeconds: Int?
    public let localProgress: LocalProgressEvidence
    /// Started work a finished plan has not settled; keeps a terminal Task current.
    public let unresolvedExecution: Bool

    enum CodingKeys: String, CodingKey {
        case state, reason
        case observedAt = "observed_at"
        case evidenceAgeSeconds = "evidence_age_secs"
        case localProgress = "local_progress"
        case unresolvedExecution = "unresolved_execution"
    }
}

public enum PrPhase: String, Codable, Sendable, Hashable {
    case working, publishing, open, merged, abandoned
}

public struct PrSnapshot: Decodable, Sendable, Identifiable, Hashable {
    public let id: String
    public let sequence: UInt32
    public let slug: String
    public let branch: String
    public let baseCommit: String
    public let phase: PrPhase
    public let empty: Bool?
    public let publication: PrPublicationSnapshot?
    public let mergeCommit: String?
    public let abandonedAt: String?

    enum CodingKeys: String, CodingKey {
        case id, sequence, slug, branch, phase, empty, publication
        case baseCommit = "base_commit"
        case mergeCommit = "merge_commit"
        case abandonedAt = "abandoned_at"
    }
}

public struct PrPublicationSnapshot: Decodable, Sendable, Hashable {
    public let requestedAt: String
    public let presentation: PrPresentationSnapshot?
    public let github: GithubPrSnapshot?
    public let merge: PrMergeRequestSnapshot?

    enum CodingKeys: String, CodingKey {
        case presentation, github, merge
        case requestedAt = "requested_at"
    }
}

public struct PrPresentationSnapshot: Decodable, Sendable, Hashable {
    public let title: String
    public let body: String
    public let headSha: String

    enum CodingKeys: String, CodingKey {
        case title, body
        case headSha = "head_sha"
    }
}

public enum PrMergeMode: String, Decodable, Sendable, Hashable {
    case user, auto
}

public struct PrMergeRequestSnapshot: Decodable, Sendable, Hashable {
    public let mode: PrMergeMode
    public let requestedAt: String
    public let headSha: String

    enum CodingKeys: String, CodingKey {
        case mode
        case requestedAt = "requested_at"
        case headSha = "head_sha"
    }
}

public struct GithubPrSnapshot: Decodable, Sendable, Hashable {
    public let number: UInt32
    public let url: URL
}

/// A reading from `lf wave status`, or the reason there is none. Mirrors Rust
/// `Evidence<T>` (`lf/commands/waves.rs`): "we looked and found nothing" and "we
/// could not look" are different facts, and a surface that renders them the same
/// is lying. `truncated` says a cap hid older items.
public enum WorkEvidence<Item: Decodable & Sendable & Hashable>: Decodable, Sendable, Hashable {
    case available(items: [Item], truncated: Bool)
    case unavailable(reason: String)

    enum CodingKeys: String, CodingKey {
        case state, items, truncated, reason
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let state = try container.decode(String.self, forKey: .state)
        switch state {
        case "ok":
            self = .available(
                items: try container.decode([Item].self, forKey: .items),
                truncated: try container.decode(Bool.self, forKey: .truncated)
            )
        case "unavailable":
            self = .unavailable(reason: try container.decode(String.self, forKey: .reason))
        default:
            throw DecodingError.dataCorruptedError(
                forKey: .state,
                in: container,
                debugDescription: "unknown evidence state '\(state)'"
            )
        }
    }

    /// What was read. Empty for `unavailable` — callers that render must check
    /// the case, not this, or they turn a broken source into a quiet zero.
    public var items: [Item] {
        if case let .available(items, _) = self { return items }
        return []
    }

    public var unavailableReason: String? {
        if case let .unavailable(reason) = self { return reason }
        return nil
    }

    /// Whether more items exist than were read.
    public var truncated: Bool {
        if case let .available(_, truncated) = self { return truncated }
        return false
    }

    /// The items that pass `isIncluded`; unavailable evidence stays unavailable.
    public func filter(_ isIncluded: (Item) -> Bool) -> WorkEvidence<Item> {
        guard case let .available(items, truncated) = self else { return self }
        return .available(items: items.filter(isIncluded), truncated: truncated)
    }
}

/// One value from `lf wave status`, or the reason there is none. Mirrors Rust
/// `Reading<T>` (`lf/commands/waves.rs`), the single-value `WorkEvidence`.
public enum WorkReading<Value: Decodable & Sendable & Hashable>: Decodable, Sendable, Hashable {
    case available(Value)
    case unavailable(reason: String)

    enum CodingKeys: String, CodingKey {
        case state, value, reason
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let state = try container.decode(String.self, forKey: .state)
        switch state {
        case "ok":
            self = .available(try container.decode(Value.self, forKey: .value))
        case "unavailable":
            self = .unavailable(reason: try container.decode(String.self, forKey: .reason))
        default:
            throw DecodingError.dataCorruptedError(
                forKey: .state,
                in: container,
                debugDescription: "unknown reading state '\(state)'"
            )
        }
    }

    public var unavailableReason: String? {
        if case let .unavailable(reason) = self { return reason }
        return nil
    }
}

extension WorkReading where Value == ProjectPlanningSnapshot? {
    /// The Wave's Project when it was read and the Wave has one. Callers that
    /// render must check `unavailableReason` too, or a failed read looks like
    /// a Wave without a Project.
    public var present: ProjectPlanningSnapshot? {
        if case let .available(project) = self { return project }
        return nil
    }
}
