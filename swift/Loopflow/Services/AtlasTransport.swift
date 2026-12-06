/// Atlas consumes the wire contracts directly. An observer owns one feed per
/// Machine; the feed reports changes in reader freshness as well as new bodies.
public protocol AtlasTransport: Sendable {
    func workList() async throws -> WorkList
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
    func reply(_ request: CheckpointReplyRequest, on machine: String) async throws -> CheckpointReplyResult
    func sendSteer(_ body: String, to target: SteerTarget) async throws -> Steer
    func observeSteer(_ id: String) async -> AsyncStream<Steer>
    func retractSteer(_ id: String) async throws -> Steer
    func observeSession(_ id: String, on machine: String) async -> AsyncThrowingStream<Session, any Error>
    func attachment(for session: String, on machine: String) async throws -> AtlasTerminalAttachment?
    func openViewer(_ viewer: AtlasTerminalViewer, argv: [String], on machine: String) async throws
    func machines() async throws -> [MachineRef]
    func observeMachine(_ id: String) async -> AsyncThrowingStream<AtlasMachineUpdate, any Error>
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

public enum AtlasMachineUpdate: Sendable {
    case state(Remote<MachineState>)
    case ready(Remote<ReadyList>)
}

/// A command against the Workspace on its reporting Machine. Move names the
/// destination, while the resource address always names the source.
public enum AtlasWorkspaceAction: Equatable, Sendable {
    case sync, publish
    case land(expectedHead: String)
    case move(to: String)
}
