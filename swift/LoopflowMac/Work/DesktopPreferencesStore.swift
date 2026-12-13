import Foundation
import Loopflow

enum WorkPageSelection: Codable, Hashable {
    case work(WorkId)
    case workspace(machineId: String, id: WorkspaceId)
    case session(machineId: String, id: String)
}

struct DesktopPreferences: Codable, Equatable {
    var visits: WorkVisitLog
    var primarySplitRatio: Double?
    var shellHeightRatio: Double?
    var zoomed = false
    var sidebarCollapsed = false
    var sidebarFilter = WorkSidebarFilter()
    var collapsedWork: Set<WorkId> = []

    init(selection: WorkPageSelection? = nil) {
        visits = WorkVisitLog(canvas: selection.map(WorkCanvas.page) ?? .allWork)
    }

    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        let legacy = try decoder.container(keyedBy: LegacyKeys.self)
        let selection = try legacy.decodeIfPresent(WorkPageSelection.self, forKey: .selection)
        visits = try fields.decodeIfPresent(WorkVisitLog.self, forKey: .visits)
            ?? WorkVisitLog(canvas: selection.map(WorkCanvas.page) ?? .allWork)
        primarySplitRatio = try fields.decodeIfPresent(Double.self, forKey: .primarySplitRatio)
        shellHeightRatio = try fields.decodeIfPresent(Double.self, forKey: .shellHeightRatio)
        zoomed = try fields.decodeIfPresent(Bool.self, forKey: .zoomed) ?? false
        sidebarCollapsed = try fields.decodeIfPresent(Bool.self, forKey: .sidebarCollapsed) ?? false
        sidebarFilter = try fields.decodeIfPresent(WorkSidebarFilter.self, forKey: .sidebarFilter) ?? .init()
        collapsedWork = try fields.decodeIfPresent(Set<WorkId>.self, forKey: .collapsedWork) ?? []
    }

    private enum CodingKeys: String, CodingKey {
        case sidebarFilter, collapsedWork, visits, sidebarCollapsed, primarySplitRatio, shellHeightRatio, zoomed
    }

    private enum LegacyKeys: String, CodingKey { case selection }
}

actor DesktopPreferencesStore {
    private let url: URL

    init(directory: URL) {
        url = Self.url(in: directory)
    }

    static func url(in directory: URL) -> URL {
        directory.appendingPathComponent("desktop-preferences.json")
    }

    static func load(from directory: URL) -> DesktopPreferences {
        let url = url(in: directory)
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
