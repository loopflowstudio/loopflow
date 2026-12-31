public extension Work {
    var isOpen: Bool {
        ended == nil && kind != .personalRoot
    }

    var displayName: String {
        guard let shortName, !shortName.isEmpty else { return title }
        return shortName
    }
}

public extension WorkEnding {
    static func retained(_ names: [String]) -> String {
        if names.count == 1 {
            return "\(names[0]) is canceled, but cleanup didn’t finish. Its checkout, branch or PR may remain."
        }
        return "Canceled, but cleanup didn’t finish for \(names.count) Work. Checkouts, branches or PRs may remain."
    }

    var consequence: String? {
        switch self {
        case .complete: nil
        case .abandon: "Cancels the Work, closes its PRs and deletes its branches."
        }
    }

    func question(issue: String, openChildren: Int) -> String {
        let verb = self == .complete ? "Complete" : "Abandon"
        let question = "\(verb) \(issue)?"
        switch openChildren {
        case 0: return question
        case 1: return "\(question) 1 child is open"
        default: return "\(question) \(openChildren) children are open"
        }
    }
}

public extension CompletionPreview {
    var moveTitle: String {
        let destination = parents.first?.destination
        guard parents.allSatisfy({ $0.destination?.id == destination?.id }) else {
            return "Move Children Up"
        }
        return "Move Children to \(destination?.displayName ?? "Top Level")"
    }
}

public extension WorkExecutionStatus {
    var isAgent: Bool { self != .idle }
}

public protocol WorkExecutionReading: Sendable {
    var execution: WorkExecution { get }
}

extension WorkExecution: WorkExecutionReading {
    public var execution: WorkExecution { self }
}

/// Planning structure in work.ls order, independent of Machine readings and visibility.
public struct WorkScopes: Equatable, Sendable {
    public let works: [WorkId: Work]
    public let roots: [WorkId]
    public let personalRoot: WorkId?
    public let topLevel: [WorkId]
    public let children: [WorkId: [WorkId]]
    private let openChildren: [WorkId: Int]

    public struct Node: Equatable, Sendable {
        public let id: WorkId
        public let depth: Int
        fileprivate let isOpen: Bool
        fileprivate var descendants: Range<Int>
        fileprivate var openDescendants = 0
    }

    public let preorder: [Node]
    private let indices: [WorkId: Int]

    public init(works: [Work]) {
        var byID: [WorkId: Work] = [:]
        byID.reserveCapacity(works.count)
        var unique: [Int] = []
        unique.reserveCapacity(works.count)
        for (index, work) in works.enumerated() where byID[work.id] == nil {
            byID[work.id] = work
            unique.append(index)
        }
        var roots: [WorkId] = []
        var children: [WorkId: [WorkId]] = [:]
        var openChildren: [WorkId: Int] = [:]
        for index in unique {
            let work = works[index]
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
        let personal = roots.first { byID[$0]?.kind == .personalRoot }
        personalRoot = personal
        topLevel = roots.flatMap { id in
            id == personal ? children[id, default: []] : [id]
        }

        // Each ID has one parent. Cycles have no root and stay outside the catalog.
        var nodes: [Node] = []
        var indices: [WorkId: Int] = [:]
        nodes.reserveCapacity(byID.count)
        indices.reserveCapacity(byID.count)
        func visit(_ id: WorkId, depth: Int) -> Int {
            let index = nodes.count
            indices[id] = index
            let isOpen = byID[id]?.isOpen == true
            nodes.append(Node(id: id, depth: depth, isOpen: isOpen, descendants: 0..<0))
            var open = 0
            for child in children[id] ?? [] {
                open += visit(child, depth: depth + 1)
            }
            nodes[index].descendants = (index + 1)..<nodes.count
            nodes[index].openDescendants = open
            return open + (isOpen ? 1 : 0)
        }
        for root in roots { _ = visit(root, depth: 0) }
        self.preorder = nodes
        self.indices = indices
    }

    public func subtree(of id: WorkId) -> ArraySlice<Node> {
        guard let index = indices[id] else { return [] }
        return preorder[index..<preorder[index].descendants.upperBound]
    }

    public func descendants(of id: WorkId) -> ArraySlice<Node> {
        subtree(of: id).dropFirst()
    }

    public func openChildCount(_ id: WorkId) -> Int { openChildren[id, default: 0] }

    public func canScope(_ id: WorkId) -> Bool {
        guard let work = works[id], work.isOpen else { return false }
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
        ancestors(of: id).first(where: \.isOpen)?.id
    }

    /// Root first. Keep the current Work on the stack even after its last child ends.
    public func scopePath(_ id: WorkId?) -> [WorkId] {
        guard let id, let work = works[id] else { return [] }
        var path = ancestors(of: id).reversed().filter(\.isOpen).map(\.id)
        if work.isOpen { path.append(id) }
        return path
    }

    public func nearestScope(of id: WorkId?) -> WorkId? {
        scopePath(id).last(where: canScope)
    }

    public func resolvedScope(_ recorded: WorkId?, at id: WorkId?) -> WorkId? {
        guard let recorded else { return nil }
        if let work = works[recorded], work.isOpen { return recorded }
        return nearestScope(of: id)
    }
}

public extension WorkScopes {
    enum Reading<Report: WorkExecutionReading>: Sendable {
        case live(Report)
        case lastKnown([String: UnixSeconds])
    }

    struct Rollup<Report: WorkExecutionReading>: Sendable {
        public let open: Int
        public private(set) var waiting = 0
        public private(set) var working = 0
        public private(set) var stopped = 0
        public private(set) var failed = 0
        public private(set) var strongest: Report?
        public fileprivate(set) var staleMachines: [String: UnixSeconds] = [:]

        public init(open: Int = 0, including report: Report? = nil) {
            self.open = open
            if let report { include(report) }
        }

        public mutating func include(_ report: Report) {
            switch report.execution.status {
            case .waiting: waiting += 1
            case .working: working += 1
            case .stopped:
                stopped += 1
                if report.execution.failed { failed += 1 }
            case .idle: break
            }
            prefer(report)
        }

        fileprivate mutating func include(_ branch: Self) {
            waiting += branch.waiting
            working += branch.working
            stopped += branch.stopped
            failed += branch.failed
            if let strongest = branch.strongest { prefer(strongest) }
            staleMachines.merge(branch.staleMachines) { first, _ in first }
        }

        private mutating func prefer(_ report: Report) {
            if report.execution.statusPriority > (strongest?.execution.statusPriority ?? -1) {
                strongest = report
            }
        }
    }

    struct Summary<Report: WorkExecutionReading>: Sendable {
        public fileprivate(set) var rollups: [WorkId: Rollup<Report>] = [:]
        fileprivate var agents: [Report] = []
        fileprivate var agentRanges: [WorkId: Range<Int>] = [:]

        public func agents(under scope: WorkId?) -> ArraySlice<Report> {
            guard let scope else { return agents[...] }
            return agentRanges[scope].map { agents[$0] } ?? []
        }
    }

    /// Read disjoint subtrees in order. A branch includes its own Run in the
    /// rollup, but only its descendants appear in the scoped Agents list.
    func summarize<Report: WorkExecutionReading>(
        under subtrees: [WorkId]? = nil, reading: (WorkId) -> Reading<Report>?
    ) -> Summary<Report> {
        var result = Summary<Report>()
        func record(_ node: Node, in branch: inout Rollup<Report>) {
            guard node.isOpen, let value = reading(node.id) else { return }
            switch value {
            case .live(let report):
                branch.include(report)
                if report.execution.status.isAgent { result.agents.append(report) }
            case .lastKnown(let machines):
                branch.staleMachines.merge(machines) { first, _ in first }
            }
        }

        func visit(_ range: Range<Int>, parent: inout Rollup<Report>) {
            var index = range.lowerBound
            while index < range.upperBound {
                let node = preorder[index]
                index = node.descendants.upperBound
                if node.descendants.isEmpty {
                    record(node, in: &parent)
                    continue
                }
                var branch = Rollup<Report>(open: node.openDescendants)
                record(node, in: &branch)
                let start = result.agents.count
                visit(node.descendants, parent: &branch)
                if node.isOpen, start < result.agents.count {
                    result.agentRanges[node.id] = start..<result.agents.count
                }
                result.rollups[node.id] = branch
                parent.include(branch)
            }
        }

        var forest = Rollup<Report>()
        if let subtrees {
            for id in subtrees { visit(subtree(of: id).indices, parent: &forest) }
        } else {
            visit(preorder.indices, parent: &forest)
        }
        return result
    }
}

extension WorkScopes.Rollup: Equatable where Report: Equatable {}
extension WorkScopes.Summary: Equatable where Report: Equatable {}
