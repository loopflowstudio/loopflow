/// Atlas consumes the wire contracts directly. An observer owns one feed per
/// Machine; the feed reports changes in reader freshness as well as new bodies.
public protocol AtlasTransport: Sendable {
    func workList() async throws -> WorkList
    func workDetail(_ work: WorkId) async throws -> WorkDetail
    func run(_ id: RunId, on machine: String) async throws -> Run
    func bindSession(_ id: String, on machine: String, to work: WorkId) async throws -> Session
    func bindWorkspace(_ id: WorkspaceId, on machine: String, to work: WorkId) async throws -> Workspace
    func machines() async throws -> [MachineRef]
    func observeMachine(_ id: String) async -> AsyncThrowingStream<AtlasMachineUpdate, any Error>
}

public enum AtlasMachineUpdate: Sendable {
    case state(Remote<MachineState>)
    case ready(Remote<ReadyList>)
}
