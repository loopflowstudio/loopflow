/// Atlas consumes the wire contracts directly. An observer owns one feed per
/// Machine; the feed reports changes in reader freshness as well as new bodies.
public protocol AtlasTransport: Sendable {
    func workList() async throws -> WorkList
    func workDetail(_ work: WorkId) async throws -> WorkDetail
    func machines() async throws -> [MachineRef]
    func observeMachine(_ id: String) async -> AsyncThrowingStream<AtlasMachineUpdate, any Error>
}

public enum AtlasMachineUpdate: Sendable {
    case state(Remote<MachineState>)
    case ready(Remote<ReadyList>)
}
