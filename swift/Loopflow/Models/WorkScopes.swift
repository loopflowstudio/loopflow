public extension Work {
    var displayName: String {
        guard let shortName, !shortName.isEmpty else { return title }
        return shortName
    }
}

public extension WorkExecutionStatus {
    var isAgent: Bool { self != .idle }
}

/// Planning structure in work.ls order, independent of Machine readings and visibility.
public struct WorkScopes: Equatable, Sendable {
    public let works: [WorkId: Work]
    public let roots: [WorkId]
    public let personalRoot: WorkId?
    public let topLevel: [WorkId]
    public let children: [WorkId: [WorkId]]
    private let openChildren: [WorkId: Int]

    public init(works: [Work]) {
        let byID = Dictionary(works.lazy.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        var roots: [WorkId] = []
        var children: [WorkId: [WorkId]] = [:]
        var openChildren: [WorkId: Int] = [:]
        for work in works {
            if let parent = work.parentId, byID[parent] != nil {
                children[parent, default: []].append(work.id)
                if work.ended == nil { openChildren[parent, default: 0] += 1 }
            } else {
                roots.append(work.id)
            }
        }
        self.works = byID
        self.roots = roots
        self.children = children
        self.openChildren = openChildren
        if roots.count == 1, let id = roots.first, let root = byID[id],
           root.parentId == nil, !root.isRepository, let projects = children[id] {
            personalRoot = id
            topLevel = projects
        } else {
            personalRoot = nil
            topLevel = roots
        }
    }

    public func openChildCount(_ id: WorkId) -> Int { openChildren[id, default: 0] }

    public func isOpenWork(_ work: Work) -> Bool {
        work.ended == nil && work.id != personalRoot
    }

    public func canScope(_ id: WorkId) -> Bool {
        guard let work = works[id], isOpenWork(work) else { return false }
        return work.isRepository || openChildCount(id) > 0
    }

    /// Nearest parent first, including ended ancestors for history and breadcrumbs.
    public func ancestors(of id: WorkId) -> [Work] {
        var seen: Set<WorkId> = [id]
        var chain: [Work] = []
        var next = works[id]?.parentId
        while let parent = next, seen.insert(parent).inserted, let work = works[parent] {
            chain.append(work)
            next = work.parentId
        }
        return chain
    }

    public func scopeParent(of id: WorkId) -> WorkId? {
        ancestors(of: id).first(where: isOpenWork)?.id
    }

    /// Root first. Keep the current Work on the stack even after its last child ends.
    public func scopePath(_ id: WorkId?) -> [WorkId] {
        guard let id, let work = works[id] else { return [] }
        var path = ancestors(of: id).reversed().filter(isOpenWork).map(\.id)
        if isOpenWork(work) { path.append(id) }
        return path
    }

    public func nearestScope(of id: WorkId?) -> WorkId? {
        scopePath(id).last(where: canScope)
    }

    public func resolvedScope(_ recorded: WorkId?, at id: WorkId?) -> WorkId? {
        guard let recorded else { return nil }
        if let work = works[recorded], isOpenWork(work) { return recorded }
        return nearestScope(of: id)
    }
}
