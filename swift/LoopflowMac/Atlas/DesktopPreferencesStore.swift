import Foundation
import Loopflow

enum AtlasSelection: Codable, Hashable {
    case work(WorkId)
    case workspace(machineId: String, id: WorkspaceId)
    case session(machineId: String, id: String)
}

struct DesktopPreferences: Codable, Equatable {
    var selection: AtlasSelection?
    var sidebarFilter = AtlasSidebarFilter()
    var collapsedWork: Set<WorkId> = []

    init(selection: AtlasSelection? = nil) {
        self.selection = selection
    }

    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        selection = try fields.decodeIfPresent(AtlasSelection.self, forKey: .selection)
        sidebarFilter = try fields.decodeIfPresent(AtlasSidebarFilter.self, forKey: .sidebarFilter) ?? .init()
        collapsedWork = try fields.decodeIfPresent(Set<WorkId>.self, forKey: .collapsedWork) ?? []
    }

    private enum CodingKeys: String, CodingKey {
        case selection, sidebarFilter, collapsedWork
    }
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
