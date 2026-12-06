import Foundation
import Loopflow

enum AtlasSelection: Codable, Hashable {
    case work(WorkId)
    case workspace(machineId: String, id: WorkspaceId)
    case session(machineId: String, id: String)
}

struct DesktopPreferences: Codable, Equatable {
    var openWork: Set<WorkId> = []
    var selection: AtlasSelection?
}

struct DesktopPreferencesStore {
    let url: URL

    init(directory: URL) {
        url = directory.appendingPathComponent("desktop-preferences.json")
    }

    func load() -> DesktopPreferences {
        guard let data = try? Data(contentsOf: url) else { return DesktopPreferences() }
        guard let value = try? JSONDecoder().decode(DesktopPreferences.self, from: data) else {
            try? FileManager.default.removeItem(at: url)
            return DesktopPreferences()
        }
        return value
    }

    func save(_ preferences: DesktopPreferences) throws {
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try JSONEncoder().encode(preferences).write(to: url, options: .atomic)
    }
}
