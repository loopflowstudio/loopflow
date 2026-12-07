import Foundation
import Loopflow

/// Only bare contract bodies reach disk. Opening the file can never convey
/// liveness or restore permission to send a command.
actor AtlasSnapshotCache {
    struct Snapshot: Codable, Equatable {
        var work: WorkList?
        var machines: [String: MachineSnapshot] = [:]
    }

    struct MachineSnapshot: Codable, Equatable {
        var state: MachineState?
        var ready: ReadyList?

        var machine: MachineRef? { state?.machine ?? ready?.machine }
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

    func saveStates(_ states: [String: Remote<MachineState>]) throws {
        try update { snapshot in
            snapshot.machines = snapshot.machines.filter { states[$0.key] != nil }
            for (id, row) in states {
                if case .live(let value) = row { snapshot.machines[id, default: .init()].state = value }
            }
        }
    }

    func saveReadyLists(_ lists: [String: Remote<ReadyList>]) throws {
        try update { snapshot in
            for (id, row) in lists {
                if case .live(let value) = row { snapshot.machines[id, default: .init()].ready = value }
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
