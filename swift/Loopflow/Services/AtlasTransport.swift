/// Atlas consumes the planning tree and fleet reports directly.
public protocol AtlasTransport: Sendable {
    func observeWorkList() async -> AsyncThrowingStream<Reading<WorkList>, any Error>
    func observeFleet() async -> AsyncStream<AtlasFleetUpdate>
    func setWorkOpen(_ work: WorkId, open: Bool, requestID: String) async throws -> Int64?
    func workDetail(_ work: WorkId) async throws -> WorkDetail
    /// Agent declarations and explanations for Skills available at this Work scope.
    func routing(for work: WorkId) async throws -> [ConfigExplain]
    /// nil means no usage report is available, not that this scope had zero usage.
    func usage(for work: WorkId) async throws -> UsageReport?
    /// A nil Agent clears the declaration at this Work, so it inherits again.
    func setAgent(_ agent: String?, for key: String, in work: WorkId) async throws -> ConfigExplain
    func perform(_ action: AtlasWorkspaceAction, workspace: WorkspaceId, on machine: String) async throws -> Workspace
    func run(_ id: RunId, on machine: String) async throws -> Run
    func bindSession(_ id: String, on machine: String, to work: WorkId) async throws -> Session
    func bindWorkspace(_ id: WorkspaceId, on machine: String, to work: WorkId) async throws -> Workspace
    func reply(_ request: CheckpointReplyRequest, work: WorkId, requestID: String) async throws -> CheckpointReplyResult
    func previewSteer(_ target: SteerTarget) async throws -> SteerReaders?
    func sendSteer(_ body: String, to target: SteerTarget, task: WorkId?,
                   delivery: SteerDeliveryMode, requestID: String) async throws -> SteerReceipt
    func observeSteer(_ id: String, task: String?) async -> AsyncThrowingStream<Steer, any Error>
    func retractSteer(_ id: String, requestID: String) async throws -> SteerRetraction
    func observeSession(_ id: String, on machine: String) async -> AsyncThrowingStream<Session, any Error>
    func attachment(for session: String, on machine: String) async throws -> AtlasTerminalAttachment?
    func openViewer(_ viewer: AtlasTerminalViewer, argv: [String], on machine: String) async throws
}

extension CheckpointReplyRequest {
    public init(runStepId: RunStepId, generation: UInt64, value: String) {
        self.runStepId = runStepId
        self.generation = generation
        self.value = value
    }
}

/// Launch data is obtained from the terminal transport, not from Session presence.
public struct AtlasTerminalAttachment: Equatable, Sendable {
    public let workingDirectory: String
    public let argv: [String]

    public init(workingDirectory: String, executable: String, arguments: [String] = []) {
        self.workingDirectory = workingDirectory
        argv = [executable] + arguments
    }
}

public enum AtlasTerminalViewer: String, CaseIterable, Sendable {
    case ghostty = "Ghostty"
    case herdr
    case rex
}

public enum AtlasFleetUpdate: Sendable {
    case state(Reading<[Remote<MachineState>]>)
    case ready(Reading<[Remote<ReadyList>]>)
}

/// A command against the Workspace on its reporting Machine. Move names the
/// destination, while the resource address always names the source.
public enum AtlasWorkspaceAction: Equatable, Sendable {
    case sync, publish
    case land(expectedHead: String)
    case move(to: String)
}
