import Foundation
import Loopflow

/// Only bare contract bodies reach disk. Opening the file can never convey
/// liveness or restore permission to send a command.
actor AtlasSnapshotCache {
    struct Snapshot: Codable, Equatable {
        var work: WorkList?
        var machines: [String: AtlasMachine] = [:]
    }

    static let maxBytes = 8 * 1024 * 1024
    nonisolated let url: URL
    private var saved: Snapshot?

    init(directory: URL) {
        url = directory.appendingPathComponent("atlas-snapshot.json")
    }

    nonisolated func load() -> Snapshot? {
        guard let file = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? file.close() }
        guard let data = try? file.read(upToCount: Self.maxBytes + 1),
              data.count <= Self.maxBytes,
              let snapshot = try? JSONDecoder().decode(Snapshot.self, from: data) else {
            try? FileManager.default.removeItem(at: url)
            return nil
        }
        return snapshot
    }

    func saveWork(_ work: WorkList) throws {
        try update { $0.work = work }
    }

    func saveMachines(_ machines: [String: AtlasMachine]) throws {
        try update { snapshot in
            snapshot.machines = machines.compactMapValues { machine in
                guard machine.state != nil || machine.ready != nil else { return nil }
                return AtlasMachine(state: machine.state, ready: machine.ready)
            }
        }
    }

    private func update(_ change: (inout Snapshot) -> Void) throws {
        let previous = saved ?? load() ?? Snapshot()
        var snapshot = previous
        change(&snapshot)
        guard snapshot != previous else { return }
        let data = try JSONEncoder().encode(snapshot)
        // Keep the last usable snapshot rather than replacing it with one
        // that would exceed the cold-start read limit.
        guard data.count <= Self.maxBytes else {
            throw CocoaError(.fileWriteUnknown, userInfo: [NSLocalizedDescriptionKey: "Atlas snapshot exceeds 8 MiB."])
        }
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try data.write(to: url, options: .atomic)
        saved = snapshot
    }
}

/// The fleet can lose contact with a Machine while we still hold its last reports.
struct AtlasMachine: Codable, Equatable, Sendable {
    enum Reach: Equatable, Sendable {
        case live
        case cached(at: Int64?)
        case unreachable(lastSeenAt: Int64?, reason: String)

        var isLive: Bool { self == .live }

        func freshness(observedAt: Int64?) -> String {
            switch self {
            case .live: "live"
            case .cached(let at): (at ?? observedAt).map(atlasAsOf) ?? "awaiting report"
            case .unreachable(let lastSeenAt, let reason):
                [(observedAt ?? lastSeenAt).map(atlasAsOf), "unreachable: \(reason)"]
                    .compactMap { $0 }.joined(separator: " · ")
            }
        }

        func cachedAt(observedAt: Int64) -> Int64? {
            switch self {
            case .live: nil
            case .cached(let at): at ?? observedAt
            case .unreachable: observedAt
            }
        }
    }

    var state: MachineState?
    var ready: ReadyList?
    var stateReach: Reach = .cached(at: nil)
    var readyReach: Reach = .cached(at: nil)
    var reference: MachineRef?
    var machine: MachineRef? { reference ?? state?.machine ?? ready?.machine }

    // Preserve the existing disk format and restore every reading as cached.
    private enum CodingKeys: String, CodingKey { case state, ready }

    static func reference<Value>(in row: Remote<Value>, body: KeyPath<Value, MachineRef>) -> MachineRef {
        switch row {
        case .live(let value), .cached(_, let value): value[keyPath: body]
        case .unreachable(let machine, _, _): machine
        }
    }

    mutating func apply<Value>(_ row: Remote<Value>, to body: WritableKeyPath<Self, Value?>,
                              reach: WritableKeyPath<Self, Reach>, reference: MachineRef) {
        self.reference = reference
        switch row {
        case .live(let value):
            self[keyPath: body] = value
            self[keyPath: reach] = .live
        case .cached(let at, let value):
            self[keyPath: body] = value
            self[keyPath: reach] = .cached(at: at)
        case .unreachable(_, let lastSeenAt, let reason):
            self[keyPath: reach] = .unreachable(lastSeenAt: lastSeenAt, reason: reason)
        }
    }
}
