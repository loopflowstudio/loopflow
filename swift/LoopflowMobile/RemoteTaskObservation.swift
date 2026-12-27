import Foundation
import Loopflow

/// The phone's Task list: `work.ls` joined to `machines.state`. Whole replacement
/// readings may coalesce. Checkpoint acknowledgements are handled before
/// coalescing, so refresh never waits on a discarded frame. A lost connection
/// resumes the same reading on the next one. Each good frame's wire bytes are
/// saved for the next launch.
@MainActor
public final class RemoteTaskObservation {
    private typealias Part = SavedReadings.Part

    private enum Content: Sendable {
        case works(WorkList)
        case fleet(FleetState)
        case unavailable(String)
    }

    public let readings: AsyncThrowingStream<Reading<MobileWorkTree>, any Error>
    private let continuation: AsyncThrowingStream<Reading<MobileWorkTree>, any Error>.Continuation
    private let saved: SavedReadings
    private var watches: [Part: ServerWatch<ServerSubscriptionUpdate>] = [:]
    private var readers: [Task<Void, Never>] = []
    private var latest: [Part: Content] = [:]
    private var generation = 0
    private var answered: [Part: UInt64] = [:]
    private var nextCheckpoint: UInt64 = 0
    private var refreshing: (id: UInt64, continuation: CheckedContinuation<Void, any Error>)?
    private var closed = false

    init(saved: SavedReadings, observe: (ServedRead) -> ServerWatch<ServerSubscriptionUpdate>) {
        self.saved = saved
        (readings, continuation) = AsyncThrowingStream.makeStream(bufferingPolicy: .bufferingNewest(1))
        for part in Part.allCases {
            let watch = observe(part == .works ? .workLs(includeEnded: true) : .machinesState())
            watches[part] = watch
            readers.append(Task { [weak self] in
                do {
                    for try await update in watch.updates {
                        guard case .reading(let output) = update else {
                            // The control link reports the outage. Wait for this part to
                            // return before treating another joined reading as live.
                            self?.generation += 1
                            self?.latest[part] = nil
                            continue
                        }
                        // A reading is tens to hundreds of kilobytes; decoding it here
                        // would stall a scroll for each one.
                        let decoded = try await Task.detached { try Self.decode(part, update) }.value
                        guard let self, !self.closed else { return }
                        await self.receive(part, decoded.content, answers: decoded.answers, wire: output.bytes)
                    }
                    throw RegistryQueryError("Work updates ended. Refresh to reconnect.")
                } catch { self?.close(error: error) }
            })
        }
    }

    public func refresh() async throws {
        guard !closed else { throw RegistryQueryError("Work updates disconnected. Reconnect for current Work.") }
        guard refreshing == nil else { return }
        nextCheckpoint += 1
        let checkpoint = nextCheckpoint
        let timeout = Task { [weak self] in
            do { try await Task.sleep(for: ServerLink.readDeadline) } catch { return }
            self?.endRefresh(checkpoint, error: RegistryQueryError("The Machine did not respond in time"))
        }
        defer { timeout.cancel() }
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                refreshing = (checkpoint, continuation)
                for watch in watches.values { watch.checkpoint(checkpoint) }
            }
        } onCancel: {
            Task { @MainActor [weak self] in self?.endRefresh(checkpoint, error: CancellationError()) }
        }
    }

    // Ending a pull-to-refresh must leave the foreground watches reconnecting.
    private func endRefresh(_ checkpoint: UInt64, error: any Error) {
        guard refreshing?.id == checkpoint else { return }
        refreshing?.continuation.resume(throwing: error)
        refreshing = nil
    }

    public func close() { close(error: CancellationError()) }

    private func close(error: any Error) {
        guard !closed else { return }
        closed = true
        for watch in watches.values { watch.cancel() }
        for reader in readers { reader.cancel() }
        continuation.finish(throwing: error)
        refreshing?.continuation.resume(throwing: error)
        refreshing = nil
    }

    private func receive(_ part: Part, _ content: Content, answers: UInt64?, wire: Data) async {
        latest[part] = content
        if case .unavailable = content {} else { saved.save(wire, part) }
        if let answers { answered[part] = answers }
        // The two watches can interleave while the tree is built off-main.
        generation += 1
        let current = generation
        let reading = await Task.detached { [latest, machine = saved.machine] in
            Self.join(latest, machine: machine)
        }.value
        guard current == generation, !closed else { return }
        if let reading { continuation.yield(reading) }
        if let refreshing, Part.allCases.allSatisfy({ (answered[$0] ?? 0) >= refreshing.id }) {
            self.refreshing = nil
            refreshing.continuation.resume()
        }
    }

    /// The readings the last connection saved, joined as live ones are.
    public nonisolated static func restore(_ saved: SavedReadings) -> Reading<MobileWorkTree>? {
        var latest: [Part: Content] = [:]
        for part in Part.allCases {
            guard let wire = saved.load(part),
                  let content = try? decode(part, .reading(ReadOutput(wire))).content else { return nil }
            latest[part] = content
        }
        return join(latest, machine: saved.machine, restored: true)
    }

    private nonisolated static func decode(_ part: Part, _ update: ServerSubscriptionUpdate) throws -> (answers: UInt64?, content: Content) {
        func read<Body: Decodable>(_: Body.Type, _ content: (Body) -> Content) throws -> (UInt64?, Content) {
            let frame = try SubscriptionFrame<Body>(update)
            if let reason = frame.unavailable { return (frame.answers, .unavailable(reason)) }
            guard let body = frame.body else { throw RegistryQueryError("Work reading is missing its contents") }
            return (frame.answers, content(body))
        }
        return switch part {
        case .works: try read(WorkList.self, Content.works)
        case .machines: try read(FleetState.self, Content.fleet)
        }
    }

    /// Nil until both subscriptions have answered. The reading is as old as the
    /// older of the Work tree and the paired Machine's own state.
    private nonisolated static func join(_ latest: [Part: Content], machine: String, restored: Bool = false) -> Reading<MobileWorkTree>? {
        for part in Part.allCases {
            if case .unavailable(let reason) = latest[part] {
                return .unavailable(lastGood: nil, reason: reason)
            }
        }
        guard case .works(let list) = latest[.works], case .fleet(let fleet) = latest[.machines] else { return nil }
        var readAt = list.revisions
        let paired = StructuredIdentity.prefixed(machine, "home_")
        for reading in fleet.machines where StructuredIdentity.prefixed(reading.machine, "home_") == paired {
            if case .live(let state) = reading.reading {
                for (domain, revision) in state.readAt.domains {
                    readAt.domains[domain] = min(readAt.domains[domain] ?? revision, revision)
                }
            }
        }
        return .available(MobileWorkTree(works: list.works, fleet: fleet, restored: restored), readAt: readAt)
    }
}
