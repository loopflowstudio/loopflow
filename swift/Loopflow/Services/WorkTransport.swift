/// A `work.attend` answer and the revisions a reading of that Machine must
/// have reached to show it.
public struct AttendReceipt: Sendable {
    public let attendance: WorkAttendance
    public let revisions: Revisions

    public init(attendance: WorkAttendance, revisions: Revisions) {
        self.attendance = attendance
        self.revisions = revisions
    }
}

/// Loopflow Desktop consumes the planning tree and fleet reports directly.
public protocol WorkTransport: Sendable {
    func observeWorkTree(includeEnded: Bool) async -> AsyncThrowingStream<Reading<WorkList>, any Error>
    func observeFleet() async -> AsyncThrowingStream<Reading<FleetState>, any Error>
    func localMachine() async throws -> String
    /// A nil Machine lets the server route the first Attend.
    func attendWork(_ work: WorkId, attended: Bool, on machine: String?, requestID: String) async throws -> AttendReceipt
    func pauseWork(_ work: WorkId, run: RunId) async throws
    func completionPreview(_ works: [WorkId], ending: WorkEnding) async throws -> CompletionPreview
    func completeWork(_ work: WorkId, children: TaskChildChoice?) async throws
        -> (revisions: Revisions?, receipt: TaskCompletionReceipt)
    func abandonWork(_ work: WorkId, children: TaskChildChoice?) async throws
        -> (revisions: Revisions?, receipt: AbandonOutcome)
    func reopenWork(_ work: WorkId) async throws -> Revisions?
    func workDetail(_ work: WorkId) async throws -> WorkDetail
    func workReviewPage(_ work: WorkId, path: String, on machine: String) async throws -> RetainedReviewPage
    func workReviewPr(_ work: WorkId, on machine: String?) async throws -> LandedPr
    func workReview(_ work: WorkId, after: WorkId?, on machine: String) async throws -> WorkReview
    func workProof(_ work: WorkId, on machine: String?) async throws -> WorkProof
    func fileFollowUp(_ submission: FollowUpSubmission) async throws -> TaskCreateReceipt
    func routing(for work: WorkId) async throws -> [String: SkillRoute]
    /// Replace a same-scope pin with a preference, or clear both to inherit.
    func preferAgent(_ agent: String?, for skill: String, in work: WorkId) async throws
    /// nil means no usage report is available, not that this scope had zero usage.
    func usage(for work: WorkId) async throws -> UsageReport?
    func repositoryUsage(asOf: UnixSeconds) async throws -> RepositoryUsageSeries
    func repositories() async throws -> Repositories
    func changeRepositories(_ change: RepositoryChange, on machine: String?) async throws -> Repositories
    func continueRun(_ work: WorkId, on machine: String) async throws
    func harnessCatalog() async throws -> HarnessCatalog
    func trackerStatus(at directory: String) async throws -> RepoTrackerStatus
    func setting(_ key: String, in work: WorkId) async throws -> ConfigExplain
    /// A nil value clears the declaration at this Work, so it inherits again.
    func setSetting(_ value: String?, for key: String, in work: WorkId) async throws -> ConfigExplain
    func perform(_ action: WorkspaceAction, workspace: WorkspaceId, on machine: String) async throws -> Workspace
    func observeFiles(_ workspace: WorkspaceId, on machine: String) async -> AsyncThrowingStream<Reading<WorkspaceFilesRevision>, any Error>
    func run(_ id: RunId, on machine: String) async throws -> Run
    func bindSession(_ id: String, on machine: String, to work: WorkId) async throws
    func checkpointOutcome(_ stop: WaitingStop) async throws -> CheckpointOutcome
    func reply(_ value: String, to target: WaitingStop, requestID: String) async throws -> CheckpointReplyResult
    func previewSteer(_ target: SteerTarget, on machine: String?) async throws -> SteerReaders?
    func sendSteer(_ body: String, to target: SteerTarget, task: WorkId?, on machine: String?,
                   delivery: SteerDeliveryMode, requestID: String) async throws -> SteerReceipt
    func observeSteer(_ id: String, on machine: String?) async -> AsyncThrowingStream<Steer, any Error>
    func retractSteer(_ id: String, on machine: String?, requestID: String) async throws -> SteerRetraction
    func observeSession(_ id: String, on machine: String) async -> AsyncThrowingStream<Session, any Error>
    func attachment(for session: String, on machine: String) async throws -> WorkTerminalAttachment?
    func shellAttachment(_ id: String, in workspace: WorkspaceId, on machine: String, create: Bool) async throws -> WorkTerminalAttachment
    func closeShell(_ id: String, in workspace: WorkspaceId, on machine: String) async throws
    func openViewer(_ viewer: WorkTerminalViewer, session: String, on machine: String) async throws
}

extension CheckpointReplyRequest {
    public init(runStepId: RunStepId, generation: UInt64, value: String, reason: String?) {
        self.runStepId = runStepId
        self.generation = generation
        self.value = value
        self.reason = reason
    }
}

/// Launch data is obtained from the terminal transport, not from Session presence.
public struct WorkTerminalAttachment: Equatable, Sendable {
    public let workingDirectory: String
    public let argv: [String]

    public init(workingDirectory: String, executable: String, arguments: [String] = []) {
        self.workingDirectory = workingDirectory
        argv = [executable] + arguments
    }
}

public enum WorkTerminalViewer: String, CaseIterable, Sendable {
    case ghostty = "Ghostty"
    case herdr
    case rex
}

/// A command against the Workspace on its reporting Machine. Move names the
/// destination, while the resource address always names the source.
public enum WorkspaceAction: Equatable, Sendable {
    case sync, publish
    case move(to: String)
}
