import Foundation
import Loopflow

struct WorkWindowID: Codable, Hashable {
    let rawValue: UUID

    init() { rawValue = UUID() }
}

struct WorkWindowState: Codable, Equatable {
    let id: WorkWindowID
    var visits: WorkVisitLog
    var primarySplitRatio: Double?
    var shellHeightRatio: Double?
    var zoomed = false
    var sidebarCollapsed = false
    var sidebarFilter = WorkSidebarFilter()
    var expandedWork: Set<WorkId>?
    var portfolioRecords = PortfolioRecords.repositories

    mutating func seedExpansion(in projection: WorkTreeProjection) {
        guard expandedWork == nil, !projection.topLevelIds.isEmpty, !projection.machines.isEmpty else { return }
        var expanded: Set<WorkId> = []
        for id in projection.attendedOwners.keys { expanded.formUnion(projection.branchPath(to: id)) }
        expandedWork = expanded
    }

    init(id: WorkWindowID = WorkWindowID(), selection: ViewAddress.Place? = nil, scope: WorkId? = nil) {
        self.id = id
        visits = WorkVisitLog(canvas: selection ?? .portfolio, scope: scope)
    }

    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        id = try fields.decodeIfPresent(WorkWindowID.self, forKey: .id) ?? WorkWindowID()
        visits = try fields.decode(WorkVisitLog.self, forKey: .visits)
        primarySplitRatio = try fields.decodeIfPresent(Double.self, forKey: .primarySplitRatio)
        shellHeightRatio = try fields.decodeIfPresent(Double.self, forKey: .shellHeightRatio)
        zoomed = try fields.decodeIfPresent(Bool.self, forKey: .zoomed) ?? false
        sidebarCollapsed = try fields.decodeIfPresent(Bool.self, forKey: .sidebarCollapsed) ?? false
        sidebarFilter = try fields.decodeIfPresent(WorkSidebarFilter.self, forKey: .sidebarFilter) ?? .init()
        expandedWork = try fields.decodeIfPresent(Set<WorkId>.self, forKey: .expandedWork)
        portfolioRecords = try fields.decodeIfPresent(PortfolioRecords.self, forKey: .portfolioRecords) ?? .repositories
    }

    private enum CodingKeys: String, CodingKey {
        case id, sidebarFilter, expandedWork, visits, sidebarCollapsed, primarySplitRatio, shellHeightRatio, zoomed
        case portfolioRecords = "portfolioScope"
    }
}

struct DesktopPreferences: Codable, Equatable {
    var windows: [WorkWindowState] = [WorkWindowState()]
    var shellTabs: [WorkspaceAddress: [String]] = [:]

    init() {}

    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        // The previous file stored one window alongside the shared shell tabs.
        windows = try fields.decodeIfPresent([WorkWindowState].self, forKey: .windows)
            ?? [WorkWindowState(from: decoder)]
        shellTabs = try fields.decodeIfPresent([WorkspaceAddress: [String]].self, forKey: .shellTabs) ?? [:]
    }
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
