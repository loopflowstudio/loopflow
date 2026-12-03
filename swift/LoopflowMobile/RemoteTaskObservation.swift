import Foundation
import Loopflow

/// One repository's Tasks in a reading, in the Machine's order.
public struct RepositoryTasks: Equatable, Sendable {
    /// The repository's durable ID, as `WorkWorkspaceKey.repository` carries it.
    public let repository: String
    /// Its path on the Machine, which is how Waves name their repository.
    public let path: String
    public let tasks: [WorkViewPlan.Content]

    public init(repository: String, path: String, tasks: [WorkViewPlan.Content]) {
        self.repository = repository
        self.path = path
        self.tasks = tasks
    }

    public var name: String { URL(fileURLWithPath: path).lastPathComponent }
}

/// The Tasks a Work reading shows, in the Machine's order.
func mobileTasks(_ plan: WorkViewPlan) throws -> [WorkViewPlan.Content] {
    guard plan.resolution.unavailable.isEmpty else {
        throw RegistryQueryError(plan.resolution.unavailable.joined(separator: "; "))
    }
    let contents = Dictionary(plan.contents.map { ($0.work, $0) }, uniquingKeysWith: { first, _ in first })
    return try plan.projection.visible.filter { $0.work.kind == .task }.map { member in
        guard let task = contents[member.work] else {
            throw RegistryQueryError("The Machine returned an incomplete Task reading")
        }
        return task
    }
}

/// Whole replacement readings may coalesce. Checkpoint acknowledgements are
/// handled before coalescing, so refresh never waits on a discarded frame. A
/// lost connection resumes the same reading on the next one. Each good reading's
/// wire bytes are saved under `subscription`.
@MainActor
public final class RemoteTaskObservation {
    public let readings: AsyncThrowingStream<Reading<[RepositoryTasks]>, any Error>
    private let continuation: AsyncThrowingStream<Reading<[RepositoryTasks]>, any Error>.Continuation
    private let saved: SavedReadings
    private let subscription: String
    private let watch: ServerWatch<RawJSON>
    private var reader: Task<Void, Never>?
    private var nextCheckpoint: UInt64 = 0
    private var refreshing: (id: UInt64, continuation: CheckedContinuation<Void, any Error>)?
    private var closed = false

    init(query: ServedRead, saved: SavedReadings, subscription: String,
         connect: @escaping @Sendable () async throws -> ServerLink) {
        self.saved = saved
        self.subscription = subscription
        watch = ServerLink.subscribe(query, connect: connect) { update -> RawJSON? in
            guard case .reading(let frame) = update else { return nil }
            return frame
        }
        (readings, continuation) = AsyncThrowingStream.makeStream(bufferingPolicy: .bufferingNewest(1))
        reader = Task { [weak self, watch] in
            do {
                for try await frame in watch.updates {
                    guard let self, !self.closed else { return }
                    // A reading is tens to hundreds of kilobytes; decoding it here would
                    // stall a scroll for each one.
                    let reading = try await Task.detached { try Self.decode(frame: frame) }.value
                    guard !self.closed else { return }
                    self.receive(reading, wire: frame.bytes)
                }
                throw RegistryQueryError("Task updates ended. Refresh to reconnect.")
            } catch { self?.close(error: error) }
        }
    }

    public func refresh() async throws {
        guard !closed else { throw RegistryQueryError("Task updates disconnected; reconnect for current Tasks") }
        guard refreshing == nil else { return }
        nextCheckpoint += 1
        let checkpoint = nextCheckpoint
        let timeout = Task { [weak self] in
            do { try await Task.sleep(for: ServerLink.readDeadline) } catch { return }
            self?.close(error: RegistryQueryError("The Machine did not respond in time"))
        }
        defer { timeout.cancel() }
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                refreshing = (checkpoint, continuation)
                watch.checkpoint(checkpoint)
            }
        } onCancel: {
            Task { @MainActor [weak self] in self?.close() }
        }
    }

    public func close() { close(error: CancellationError()) }

    private func close(error: any Error) {
        guard !closed else { return }
        closed = true
        watch.cancel()
        reader?.cancel()
        continuation.finish(throwing: error)
        refreshing?.continuation.resume(throwing: error)
        refreshing = nil
    }

    private func receive(_ frame: (answers: UInt64?, reading: Reading<[RepositoryTasks]>), wire: Data) {
        if frame.reading.failure == nil { saved.save(wire, subscription) }
        continuation.yield(frame.reading)
        if let refreshing, let answers = frame.answers, answers >= refreshing.id {
            self.refreshing = nil
            refreshing.continuation.resume()
        }
    }

    public nonisolated static func decode(frame: RawJSON) throws -> (answers: UInt64?, reading: Reading<[RepositoryTasks]>) {
        struct Frame: Decodable {
            let answers: UInt64?
            let unavailable: String?
            let body: [WorkViewPlan]?
            let readAt: Revisions?

            enum CodingKeys: String, CodingKey { case answers, unavailable, body, readAt = "read_at" }

            init(from decoder: any Decoder) throws {
                let box = try decoder.container(keyedBy: CodingKeys.self)
                answers = try box.decode(UInt64?.self, forKey: .answers)
                unavailable = try box.decode(String?.self, forKey: .unavailable)
                body = try box.decode([WorkViewPlan]?.self, forKey: .body)
                readAt = try box.decode(Revisions?.self, forKey: .readAt)
            }
        }
        let reading = try frame.decode(Frame.self)
        if let reason = reading.unavailable {
            return (reading.answers, .unavailable(lastGood: nil, reason: reason, readAt: reading.readAt))
        }
        guard let plans = reading.body else { throw RegistryQueryError("Task reading is missing its contents") }
        // One repository that cannot answer leaves the others listed; the reading
        // fails only when none could.
        var failure: RegistryQueryError?
        let repositories = plans.map { plan in
            do { return RepositoryTasks(repository: plan.repository, path: plan.repositoryPath, tasks: try mobileTasks(plan)) } catch {
                failure = failure ?? (error as? RegistryQueryError) ?? RegistryQueryError(error.localizedDescription)
                return RepositoryTasks(repository: plan.repository, path: plan.repositoryPath, tasks: [])
            }
        }
        if let failure, repositories.allSatisfy(\.tasks.isEmpty), plans.allSatisfy({ !$0.resolution.unavailable.isEmpty }) {
            return (reading.answers, .unavailable(lastGood: nil, reason: failure.message, readAt: reading.readAt))
        }
        return (reading.answers, .available(repositories, readAt: reading.readAt))
    }
}
