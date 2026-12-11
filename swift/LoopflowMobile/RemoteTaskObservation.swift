import Foundation
import Loopflow

/// The phone's Task list: `work.ls` joined to `machines.state`. Whole replacement
/// readings may coalesce. Checkpoint acknowledgements are handled before
/// coalescing, so refresh never waits on a discarded frame. A lost connection
/// resumes the same reading on the next one. Each good frame's wire bytes are
/// saved for the next launch.
@MainActor
public final class RemoteTaskObservation {
    enum Part: String, CaseIterable, Sendable {
        case works, machines

        var read: ServedRead {
            switch self {
            case .works: .workLs(includeEnded: true)
            case .machines: .machinesState()
            }
        }
    }

    private enum Content: Sendable {
        case works(WorkList)
        case machines([MachineReading<MachineState>])
        case unavailable(String)
    }

    public let readings: AsyncThrowingStream<Reading<MobileTaskTree>, any Error>
    private let continuation: AsyncThrowingStream<Reading<MobileTaskTree>, any Error>.Continuation
    private let saved: SavedReadings
    private let machine: String
    private var watches: [Part: ServerWatch<RawJSON>] = [:]
    private var readers: [Task<Void, Never>] = []
    private var latest: [Part: Content] = [:]
    private var answered: [Part: UInt64] = [:]
    private var nextCheckpoint: UInt64 = 0
    private var refreshing: (id: UInt64, continuation: CheckedContinuation<Void, any Error>)?
    private var closed = false

    init(saved: SavedReadings, machine: String, observe: (ServedRead) -> ServerWatch<RawJSON>) {
        self.saved = saved
        self.machine = machine
        (readings, continuation) = AsyncThrowingStream.makeStream(bufferingPolicy: .bufferingNewest(1))
        for part in Part.allCases {
            let watch = observe(part.read)
            watches[part] = watch
            readers.append(Task { [weak self] in
                do {
                    for try await frame in watch.updates {
                        // A reading is tens to hundreds of kilobytes; decoding it here
                        // would stall a scroll for each one.
                        let decoded = try await Task.detached { try Self.decode(part, frame: frame) }.value
                        guard let self, !self.closed else { return }
                        self.receive(part, decoded.content, answers: decoded.answers, wire: frame.bytes)
                    }
                    throw RegistryQueryError("Task updates ended. Refresh to reconnect.")
                } catch { self?.close(error: error) }
            })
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
                for watch in watches.values { watch.checkpoint(checkpoint) }
            }
        } onCancel: {
            Task { @MainActor [weak self] in self?.close() }
        }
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

    private func receive(_ part: Part, _ content: Content, answers: UInt64?, wire: Data) {
        latest[part] = content
        if case .unavailable = content {} else { saved.save(wire, part.rawValue) }
        if let answers { answered[part] = answers }
        if let reading = Self.join(latest, machine: machine) { continuation.yield(reading) }
        if let refreshing, Part.allCases.allSatisfy({ (answered[$0] ?? 0) >= refreshing.id }) {
            self.refreshing = nil
            refreshing.continuation.resume()
        }
    }

    /// The readings the last connection saved, joined as live ones are.
    public nonisolated static func restore(_ saved: SavedReadings, machine: String) -> Reading<MobileTaskTree>? {
        var latest: [Part: Content] = [:]
        for part in Part.allCases {
            guard let wire = saved.load(part.rawValue),
                  let content = try? decode(part, frame: RawJSON(wire)).content else { return nil }
            latest[part] = content
        }
        return join(latest, machine: machine)
    }

    private nonisolated static func decode(_ part: Part, frame: RawJSON) throws -> (answers: UInt64?, content: Content) {
        func read<Body: Decodable>(_: Body.Type, _ content: (Body) -> Content) throws -> (UInt64?, Content) {
            let frame = try frame.decode(SubscriptionFrame<Body>.self)
            let answers = frame.answers.map(UInt64.init)
            if let reason = frame.unavailable { return (answers, .unavailable(reason)) }
            guard let body = frame.body else { throw RegistryQueryError("Task reading is missing its contents") }
            return (answers, content(body))
        }
        return switch part {
        case .works: try read(WorkList.self, Content.works)
        case .machines: try read([MachineReading<MachineState>].self, Content.machines)
        }
    }

    /// Nil until both subscriptions have answered. The reading is as old as the
    /// older of the Work tree and the paired Machine's own state.
    private nonisolated static func join(_ latest: [Part: Content], machine: String) -> Reading<MobileTaskTree>? {
        for part in Part.allCases {
            if case .unavailable(let reason) = latest[part] {
                return .unavailable(lastGood: nil, reason: reason)
            }
        }
        guard case .works(let list) = latest[.works], case .machines(let machines) = latest[.machines] else { return nil }
        var readAt = list.revisions
        let paired = StructuredIdentity.prefixed(machine, "home_")
        for reading in machines where StructuredIdentity.prefixed(reading.machine, "home_") == paired {
            if case .live(let state) = reading.reading {
                for (domain, revision) in state.readAt.domains {
                    readAt.domains[domain] = min(readAt.domains[domain] ?? revision, revision)
                }
            }
        }
        return .available(MobileTaskTree(works: list.works, machines: machines), readAt: readAt)
    }
}
