import Foundation
import Loopflow

/// Only bare contract bodies reach disk. Opening the file can never convey
/// liveness or restore permission to send a command.
actor DesktopSnapshotCache {
    struct Snapshot: Equatable {
        var work: WorkList?
        var machines: [String: MachineReport] = [:]
        var setAside: SetAside?
    }

    static let maxBytes = 8 * 1024 * 1024
    private let url: URL
    private var saved: Snapshot

    init(directory: URL, snapshot: Snapshot?) {
        url = Self.url(in: directory)
        saved = snapshot ?? Snapshot()
    }

    static func url(in directory: URL) -> URL {
        directory.appendingPathComponent("desktop-snapshot.json")
    }

    static func load(from directory: URL) -> Snapshot? {
        let url = url(in: directory)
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

    func saveMachines(_ machines: [String: MachineReport], setAside: SetAside) throws {
        try update { snapshot in
            snapshot.setAside = setAside
            snapshot.machines = machines.mapValues { MachineReport(label: $0.label, state: $0.state) }
        }
    }

    private func update(_ change: (inout Snapshot) -> Void) throws {
        var snapshot = saved
        change(&snapshot)
        guard snapshot != saved else { return }
        let data = try JSONEncoder().encode(snapshot)
        // Keep the last usable snapshot rather than replacing it with one
        // that would exceed the cold-start read limit.
        guard data.count <= Self.maxBytes else {
            throw CocoaError(.fileWriteUnknown, userInfo: [NSLocalizedDescriptionKey: "Desktop snapshot exceeds 8 MiB."])
        }
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try data.write(to: url, options: .atomic)
        saved = snapshot
    }
}

extension DesktopSnapshotCache.Snapshot: Codable {
    private enum CodingKeys: CodingKey { case work, machines, setAside }

    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        work = try fields.decodeIfPresent(WorkList.self, forKey: .work)
        machines = try fields.decode([String: MachineReport].self, forKey: .machines)
        // Null means the planning stream arrived first. Older snapshots lack this key.
        setAside = try fields.decode(SetAside?.self, forKey: .setAside)
    }

    func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encodeIfPresent(work, forKey: .work)
        try fields.encode(machines, forKey: .machines)
        try fields.encode(setAside, forKey: .setAside)
    }
}
