import Foundation
import Loopflow

struct DesktopPreferences: Codable, Equatable {
    var visits: WorkVisitLog
    var primarySplitRatio: Double?
    var shellHeightRatio: Double?
    var shellTabs: [WorkspaceAddress: [String]] = [:]
    var zoomed = false
    var sidebarCollapsed = false
    var sidebarFilter = WorkSidebarFilter()
    var expandedWork: Set<WorkId>?
    var portfolioRecords = PortfolioRecords.repositories
    private var legacyCollapsed: Set<WorkId> = []

    mutating func seedExpansion(in projection: WorkTreeProjection) {
        guard expandedWork == nil, !projection.topLevelIds.isEmpty, !projection.machines.isEmpty else { return }
        var expanded: Set<WorkId> = []
        for id in projection.attendedOwners.keys { expanded.formUnion(projection.branchPath(to: id)) }
        expandedWork = expanded.subtracting(legacyCollapsed)
        legacyCollapsed = []
    }

    init(selection: ViewAddress.Place? = nil) {
        visits = WorkVisitLog(canvas: selection ?? .portfolio)
    }

    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        let legacy = try decoder.container(keyedBy: LegacyKeys.self)
        let selection = try legacy.decodeIfPresent(ViewAddress.Place.self, forKey: .selection)
        visits = try fields.decodeIfPresent(WorkVisitLog.self, forKey: .visits)
            ?? WorkVisitLog(canvas: selection ?? .portfolio)
        primarySplitRatio = try fields.decodeIfPresent(Double.self, forKey: .primarySplitRatio)
        shellTabs = try fields.decodeIfPresent([WorkspaceAddress: [String]].self, forKey: .shellTabs) ?? [:]
        shellHeightRatio = try fields.decodeIfPresent(Double.self, forKey: .shellHeightRatio)
        zoomed = try fields.decodeIfPresent(Bool.self, forKey: .zoomed) ?? false
        sidebarCollapsed = try fields.decodeIfPresent(Bool.self, forKey: .sidebarCollapsed) ?? false
        sidebarFilter = try fields.decodeIfPresent(WorkSidebarFilter.self, forKey: .sidebarFilter) ?? .init()
        expandedWork = try fields.decodeIfPresent(Set<WorkId>.self, forKey: .expandedWork)
        portfolioRecords = try fields.decodeIfPresent(PortfolioRecords.self, forKey: .portfolioRecords) ?? .repositories
        if expandedWork == nil {
            legacyCollapsed = try legacy.decodeIfPresent(Set<WorkId>.self, forKey: .collapsedWork) ?? []
        }
    }

    private enum CodingKeys: String, CodingKey {
        case sidebarFilter, expandedWork, visits, sidebarCollapsed, primarySplitRatio, shellHeightRatio, shellTabs, zoomed
        case portfolioRecords = "portfolioScope"
    }

    private enum LegacyKeys: String, CodingKey { case selection, collapsedWork }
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
