import Darwin
import Foundation
import Loopflow
import os

struct PreparedQuery: Sendable {
    let raw: String
    let asciiNeedle: [UInt8]?
    private let idPrefix: [UInt8]

    init(_ raw: String, locale: Locale = .current) {
        self.raw = raw
        let bytes = Self.asciiLowercasedBytes(of: raw)
        asciiNeedle = !raw.isEmpty && Self.supportsASCIIFastPath(locale: locale) ? bytes : nil
        // IDs use ASCII even where prose needs localized collation.
        let term = bytes ?? []
        let key = term.starts(with: "lf-".utf8) ? term.dropFirst(3) : Self.withoutKind(term)
        idPrefix = key.filter { $0 != UInt8(ascii: "-") }
    }

    private static let kindPrefixes = ["task_", "repo_", "proj_"].map(\.utf8)

    private static func withoutKind<Bytes: Collection>(_ bytes: Bytes) -> Bytes.SubSequence
    where Bytes.Element == UInt8 {
        for prefix in kindPrefixes {
            if bytes.starts(with: prefix, by: { asciiLowercased($0) == $1 }) {
                return bytes.dropFirst(prefix.count)
            }
        }
        return bytes[...]
    }

    func matches(_ id: WorkId) -> Bool {
        guard !idPrefix.isEmpty else { return false }
        return Self.withoutKind(id.rawValue.utf8).lazy
            .filter { $0 != UInt8(ascii: "-") }
            .starts(with: idPrefix, by: { Self.asciiLowercased($0) == $1 })
    }

    func matches(_ haystack: String) -> Bool {
        guard !raw.isEmpty else { return false }
        guard let needle = asciiNeedle else {
            return haystack.localizedStandardContains(raw)
        }
        return Self.asciiCaseInsensitiveContains(haystack, needle: needle)
            ?? haystack.localizedStandardContains(raw)
    }

    static func supportsASCIIFastPath(locale: Locale = .current) -> Bool {
        let identifier = locale.identifier.lowercased()
        if identifier.contains("trad") || identifier.contains("phonebk") {
            return false
        }
        guard let language = locale.language.languageCode?.identifier.lowercased() else {
            return true
        }
        return !nonASCIIFastPathLanguages.contains(language)
    }

    /// Languages with non-1:1 ASCII primary collation (Turkic dotted/dotless I
    /// or ICU ASCII digraph/trigraph contractions).
    private static let nonASCIIFastPathLanguages: Set<String> = [
        "tr", "az",
        "da", "nb", "nn", "fo", "kl",
        "cs", "sk", "hu", "hr", "bs", "sr",
        "cy", "sq", "mt"
    ]

    @inline(__always)
    static func asciiLowercased(_ byte: UInt8) -> UInt8 {
        (byte >= 0x41 && byte <= 0x5A) ? (byte &+ 0x20) : byte
    }

    static func asciiLowercasedBytes(of string: String) -> [UInt8]? {
        var bytes: [UInt8] = []
        bytes.reserveCapacity(string.utf8.count)
        for byte in string.utf8 {
            if byte >= 0x80 { return nil }
            bytes.append(asciiLowercased(byte))
        }
        return bytes
    }

    private static func asciiCaseInsensitiveContains(_ haystack: String, needle: [UInt8]) -> Bool? {
        haystack.utf8.withContiguousStorageIfAvailable { buf -> Bool? in
            for byte in buf where byte >= 0x80 { return nil }
            let needleCount = needle.count
            guard buf.count >= needleCount else { return false }
            let first = needle[0]
            let limit = buf.count - needleCount
            for i in 0...limit where asciiLowercased(buf[i]) == first {
                var j = 1
                while j < needleCount && asciiLowercased(buf[i &+ j]) == needle[j] {
                    j &+= 1
                }
                if j == needleCount { return true }
            }
            return false
        } ?? nil
    }
}

struct ASCIISearchBuffer: Sendable {
    struct Scanner {
        private let hayBase: UnsafePointer<UInt8>?
        private let needleBase: UnsafePointer<UInt8>?
        private let needleCount: Int

        fileprivate init(hayBase: UnsafePointer<UInt8>?, needleBase: UnsafePointer<UInt8>?, needleCount: Int) {
            self.hayBase = hayBase
            self.needleBase = needleBase
            self.needleCount = needleCount
        }

        var canMatchASCII: Bool { hayBase != nil && needleBase != nil }

        @inline(__always)
        func contains(in range: Range<Int>) -> Bool {
            guard needleCount > 0, range.count >= needleCount,
                  let hayBase, let needleBase else { return false }
            return Darwin.memmem(hayBase + range.lowerBound, range.count, needleBase, needleCount) != nil
        }
    }

    private var bytes: [UInt8] = []

    init(minimumCapacity: Int = 0) {
        if minimumCapacity > 0 { bytes.reserveCapacity(minimumCapacity) }
    }

    mutating func append(_ string: String) -> Range<Int>? {
        let start = bytes.count
        guard appendASCII(string) else {
            bytes.removeSubrange(start..<bytes.count)
            return nil
        }
        return start..<bytes.count
    }

    func contains(_ needle: [UInt8], in range: Range<Int>) -> Bool {
        withScanner(for: needle) { $0.contains(in: range) }
    }

    func withScanner<R>(for needle: [UInt8]?, _ body: (Scanner) -> R) -> R {
        guard let needle else {
            return body(Scanner(hayBase: nil, needleBase: nil, needleCount: 0))
        }
        return bytes.withUnsafeBufferPointer { hayBuf in
            needle.withUnsafeBufferPointer { needleBuf in
                body(Scanner(hayBase: hayBuf.baseAddress, needleBase: needleBuf.baseAddress, needleCount: needleBuf.count))
            }
        }
    }

    private mutating func appendASCII(_ string: String) -> Bool {
        if let result = string.utf8.withContiguousStorageIfAvailable({ buf -> Bool in
            for byte in buf {
                if byte >= 0x80 { return false }
                bytes.append(PreparedQuery.asciiLowercased(byte))
            }
            return true
        }) {
            return result
        }
        for byte in string.utf8 {
            if byte >= 0x80 { return false }
            bytes.append(PreparedQuery.asciiLowercased(byte))
        }
        return true
    }
}

struct WorkSearchIndex: Sendable {
    fileprivate struct Slot: Sendable {
        let titleRange: Range<Int>?
        let shortNameRange: Range<Int>?
        let identifierRange: Range<Int>?
    }

    struct Matcher {
        private let query: PreparedQuery
        private let scanner: ASCIISearchBuffer.Scanner
        private let slots: [WorkId: Slot]

        fileprivate init(query: PreparedQuery, scanner: ASCIISearchBuffer.Scanner, slots: [WorkId: Slot]) {
            self.query = query
            self.scanner = scanner
            self.slots = slots
        }

        private func matches(_ text: String, range: Range<Int>?) -> Bool {
            if scanner.canMatchASCII, let range {
                return scanner.contains(in: range)
            }
            return text.localizedStandardContains(query.raw)
        }

        enum Match { case name, identity }

        // Names carry descendants in tree views, even when the identity also matches.
        func match(_ work: Work) -> Match? {
            let slot = slots[work.id]
            if matches(work.title, range: slot?.titleRange) { return .name }
            if let name = work.shortName, matches(name, range: slot?.shortNameRange) { return .name }
            if query.matches(work.id) { return .identity }
            if let identifier = work.tracker?.identifier, matches(identifier, range: slot?.identifierRange) {
                return .identity
            }
            return nil
        }
    }

    private let buffer: ASCIISearchBuffer
    private let slots: [WorkId: Slot]

    init(works: [Work]) {
        var buffer = ASCIISearchBuffer(minimumCapacity: works.count * 60)
        var slots: [WorkId: Slot] = [:]
        slots.reserveCapacity(works.count)
        for work in works where slots[work.id] == nil {
            slots[work.id] = Slot(
                titleRange: buffer.append(work.title),
                shortNameRange: work.shortName.flatMap { buffer.append($0) },
                identifierRange: work.tracker?.identifier.flatMap { buffer.append($0) }
            )
        }
        self.buffer = buffer
        self.slots = slots
    }

    func withMatcher<R>(for query: PreparedQuery, _ body: (Matcher) -> R) -> R {
        buffer.withScanner(for: query.asciiNeedle) { scanner in
            body(Matcher(query: query, scanner: scanner, slots: slots))
        }
    }
}

enum WaitingItem: Identifiable, Sendable {
    case stop(WaitingStop)
    case landing(work: WorkId, machine: String, workspace: WorkspaceId, sentence: String)

    enum ID: Hashable, Sendable {
        case stop(WaitingStop.ID)
        case landing(machine: String, workspace: WorkspaceId)
    }

    var id: ID {
        switch self {
        case .stop(let stop): .stop(stop.id)
        case .landing(_, let machine, let workspace, _): .landing(machine: machine, workspace: workspace)
        }
    }

    var work: WorkId {
        switch self {
        case .stop(let stop): stop.work
        case .landing(let work, _, _, _): work
        }
    }

    var machine: String {
        switch self {
        case .stop(let stop): stop.machine
        case .landing(_, let machine, _, _): machine
        }
    }

    var sentence: String {
        switch self {
        case .stop(let stop): stop.checkpoint.question
        case .landing(_, _, _, let sentence): sentence
        }
    }
}

extension Work {
    var displayName: String {
        guard let shortName, !shortName.isEmpty else { return title }
        return shortName
    }
}

enum PortfolioRecords: String, Codable, Sendable {
    case repositories = "projects" // Preserve saved Desktop preferences.
    case allRecords
}

struct PortfolioQuery: Equatable, Sendable {
    var root: WorkId?
    var records = PortfolioRecords.repositories
    var filter = WorkStatusFilter.all
    var attendedOnly = false
    var attended: Set<WorkId> = []
    var machine: String?
    var search = ""
    var expanded: Set<WorkId> = []
    var focusBranch: WorkId?

    var filtered: Bool {
        filter != .all || attendedOnly || machine != nil || !search.isEmpty || focusBranch != nil
    }
}

struct WorkSidebarFilter: Codable, Equatable, Sendable {
    var run = WorkStatusFilter.all
    var machine: String?
    var attendedOnly = false
}

extension WorkSidebarFilter {
    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        run = try fields.decode(WorkStatusFilter.self, forKey: .run)
        machine = try fields.decodeIfPresent(String.self, forKey: .machine)
        attendedOnly = try fields.decodeIfPresent(Bool.self, forKey: .attendedOnly) ?? false
    }
}

struct WorkTreeProjection: Sendable {
    /// A payload remains attributable to the reporting Machine even when its
    /// Work appears on another Machine too. nil cachedAt means a live report.
    struct Report<Value: Sendable>: Sendable {
        let machine: String
        let label: String
        let cachedAt: UnixSeconds?
        let value: Value

        func withValue<Other: Sendable>(_ value: Other) -> Report<Other> {
            Report<Other>(machine: machine, label: label, cachedAt: cachedAt, value: value)
        }
    }

    struct SessionAddress: Codable, Hashable, Sendable {
        let machine: String
        let id: String
    }

    struct RunPosition: Hashable, Sendable {
        let machine: String
        let status: RunStatus
    }

    struct Entry: Identifiable, Sendable {
        let work: Work
        let depth: Int
        let isMatch: Bool
        var id: WorkId { work.id }
    }

    struct Rollup: Sendable {
        var open = 0
        var waiting = 0
        var working = 0
        var stopped = 0
        var failed = 0
        var strongestExecution: Report<WorkExecution>?
        var staleMachines: [String: UnixSeconds] = [:]

        mutating func include(_ report: Report<WorkExecution>) {
            switch report.value.status {
            case .waiting: waiting += 1
            case .working: working += 1
            case .stopped:
                stopped += 1
                if report.value.failed { failed += 1 }
            case .idle: break
            }
            prefer(report)
        }

        fileprivate mutating func include(_ branch: Self) {
            open += branch.open
            waiting += branch.waiting
            working += branch.working
            stopped += branch.stopped
            failed += branch.failed
            if let strongest = branch.strongestExecution { prefer(strongest) }
            staleMachines.merge(branch.staleMachines) { first, _ in first }
        }

        private mutating func prefer(_ report: Report<WorkExecution>) {
            if report.value.statusPriority > (strongestExecution?.value.statusPriority ?? -1) {
                strongestExecution = report
            }
        }
    }

    struct PortfolioRow: Identifiable, Sendable {
        let work: Work
        let depth: Int
        let rollup: Rollup?
        let setAside: [Report<RepositoryRegistration>]
        let disambiguator: String?
        let expanded: Bool?
        var hidesActive = false
        let execution: Report<WorkExecution>?
        let machine: String?
        var id: WorkId { work.id }

        var title: String { work.displayName + (disambiguator.map { " (\($0))" } ?? "") }

        // Leaf rows have no disclosure rollup, but can run directly.
        var activity: Rollup {
            if let rollup { return rollup }
            var counts = Rollup()
            if let execution { counts.include(execution) }
            return counts
        }
    }

    struct SteerReach {
        let sessions: [Report<SessionStatus>]
        let unconfirmedMachines: [MachineRef]
    }

    private struct Memo: Sendable {
        var searchIndex: WorkSearchIndex?
        var catalogSearch: (text: String, entries: [Entry])?
        var portfolios: [(query: PortfolioQuery, rows: [PortfolioRow])] = []
        var sidebars: [(query: PortfolioQuery, rows: [PortfolioRow], positions: [WorkId: Int])] = []
        var walks = 0

        mutating func index(for works: [Work]) -> WorkSearchIndex {
            if let searchIndex { return searchIndex }
            let index = WorkSearchIndex(works: works)
            searchIndex = index
            return index
        }

        mutating func withMatcher<T>(for search: String, works: [Work],
                                     _ body: (WorkSearchIndex.Matcher?) -> T) -> T {
            guard !search.isEmpty else { return body(nil) }
            return index(for: works).withMatcher(for: PreparedQuery(search), body)
        }
    }

    private let memo: OSAllocatedUnfairLock<Memo>
    private(set) var catalog: [Entry] = []
    private var scopeEntries: [(id: WorkId, root: WorkId, parent: WorkId?, depth: Int)] = []
    private let sourceWorks: [Work]
    let machines: [String: MachineReport]
    private var sessionStatuses: [SessionAddress: Report<SessionStatus>] = [:]
    var retainedSessions: Set<SessionAddress> { Set(sessionStatuses.keys) }
    private var sessionWork: [SessionAddress: WorkId] = [:]
    private let works: [WorkId: Work]
    private let rootIds: [WorkId]
    private let personalRoot: WorkId?
    let topLevelIds: [WorkId]
    private(set) var unreportedDetail: String?

    private(set) var rollups: [WorkId: Rollup] = [:]
    private(set) var registrations: [WorkId: [Report<RepositoryRegistration>]] = [:]
    private var setAside: Set<WorkId>?
    private let childIds: [WorkId: [WorkId]]
    private(set) var states: [WorkId: [Report<WorkExecution>]] = [:]
    private(set) var reportedRunPositions: Set<RunPosition> = []
    private(set) var attendedOwners: [WorkId: Set<String>] = [:]
    private(set) var waiting: [WaitingItem] = []
    private var activityCounts: [WorkId?: (waiting: Int, working: Int)] = [:]
    private var activeReports: [Report<WorkExecution>] = []
    private var crewRanges: [WorkId: Range<Int>] = [:]
    private var waitingRanges: [WorkId: Range<Int>] = [:]
    private(set) var providerLimits: [Report<ProviderLimit>] = []
    private(set) var unboundWorkspaces: [Report<Workspace>] = []
    private(set) var unboundSessions: [Report<SessionStatus>] = []
    private var workspaces: [String: [WorkspaceId: Report<Workspace>]] = [:]

    /// Reuse the planning tree and search index across Machine frames.
    init(works: [Work], machines: [String: MachineReport], setAside: SetAside? = nil,
         carrying previous: WorkTreeProjection? = nil) {
        self.machines = machines
        self.sourceWorks = works
        if let previous, previous.sourceWorks == works {
            catalog = previous.catalog
            scopeEntries = previous.scopeEntries
            memo = OSAllocatedUnfairLock(initialState: previous.memo.withLock {
                Memo(searchIndex: $0.searchIndex, catalogSearch: $0.catalogSearch)
            })
            self.works = previous.works
            rootIds = previous.rootIds
            childIds = previous.childIds
            topLevelIds = previous.topLevelIds
            personalRoot = previous.personalRoot
        } else {
            memo = OSAllocatedUnfairLock(initialState: Memo())
            var workById: [WorkId: Work] = [:]
            workById.reserveCapacity(works.count)
            for work in works where workById[work.id] == nil {
                workById[work.id] = work
            }
            self.works = workById
            var roots: [WorkId] = []
            var children: [WorkId: [WorkId]] = [:]
            for work in works {
                if let parent = work.parentId, workById[parent] != nil {
                    children[parent, default: []].append(work.id)
                } else {
                    roots.append(work.id)
                }
            }
            rootIds = roots
            childIds = children
            if roots.count == 1, let id = roots.first, let root = workById[id],
               root.parentId == nil, !root.isRepository, let projects = children[id] {
                personalRoot = id
                topLevelIds = projects
            } else {
                personalRoot = nil
                topLevelIds = roots
            }
            catalog = entries(roots: roots)
            // Index the picker once per planning tree, including Waves nested under Tasks.
            for entry in catalog where isScope(entry.work) {
                let parents = ancestors(of: entry.id).prefix { $0.id != personalRoot }
                let scopes = parents.filter(isScope)
                scopeEntries.append((entry.id, parents.last?.id ?? entry.id, scopes.first?.id, scopes.count))
            }
        }

        switch setAside {
        case .known(let repositories):
            self.setAside = Set(repositories).intersection(topLevelIds)
        case .unknown(let sentence):
            unreportedDetail = sentence
        case nil:
            break
        }

        for (id, machine) in machines.sorted(by: { $0.key < $1.key }) {
            guard let body = machine.state else { continue }
            let state = Report(machine: id, label: machine.label, cachedAt: machine.stateReach.cachedAt(observedAt: body.observedAt),
                               value: body)
            for record in body.repositories {
                registrations[record.repositoryId, default: []].append(state.withValue(record))
            }
            for session in body.unboundSessions {
                let report = state.withValue(session)
                unboundSessions.append(report)
                sessionStatuses[SessionAddress(machine: id, id: session.id)] = report
            }
            for work in body.works {
                let report = state.withValue(work)
                states[work.workId, default: []].append(report)
                if let status = work.primaryRun {
                    reportedRunPositions.insert(RunPosition(machine: id, status: status))
                }
                if work.attended { attendedOwners[work.workId, default: []].insert(id) }
                for session in work.sessions {
                    let address = SessionAddress(machine: id, id: session.id)
                    sessionStatuses[address] = state.withValue(session)
                    sessionWork[address] = work.workId
                }
                for workspace in work.workspaces {
                    workspaces[id, default: [:]][workspace.id] = state.withValue(workspace)
                }
            }
            for workspace in body.unboundWorkspaces {
                let report = state.withValue(workspace)
                unboundWorkspaces.append(report)
                workspaces[id, default: [:]][workspace.id] = report
            }
            providerLimits += body.providerLimits.map(state.withValue)
        }
        summarize(catalog)
    }

    func waitingItems(for work: WorkId) -> ArraySlice<WaitingItem> {
        waitingRanges[work].map { waiting[$0] } ?? []
    }

    func crew(of scope: WorkId) -> [Report<WorkExecution>] {
        guard let range = crewRanges[scope] else { return [] }
        return activeReports[range].sorted { $0.value.statusPriority > $1.value.statusPriority }
    }

    func attention(in repository: WorkId, expanded: WaitingStop.ID?) -> (
        waiting: [WaitingItem], stopped: [Report<WorkExecution>]
    ) {
        func includes(_ id: WorkId) -> Bool {
            id == repository || ancestors(of: id).contains { $0.id == repository }
        }
        var items = waiting.filter { includes($0.work) }
        // Keep the open dock available to hold a reply across a disconnect.
        if let expanded, includes(expanded.work), !items.contains(where: { $0.id == .stop(expanded) }),
           let stop = answeringCheckpoint(for: expanded.work, selected: expanded) {
            items.insert(.stop(stop), at: 0)
        }
        let stopped = states.keys.compactMap(stoppedExecution).filter { includes($0.value.workId) }.sorted {
            let lhs = $0.value.workId
            let rhs = $1.value.workId
            return (title(for: .work(lhs)), lhs.rawValue) < (title(for: .work(rhs)), rhs.rawValue)
        }
        return (items, stopped)
    }

    func stoppedExecution(for id: WorkId) -> Report<WorkExecution>? {
        guard let report = execution(for: id), report.value.status == .stopped else { return nil }
        return report
    }

    func status(for id: WorkId) -> WorkExecution? {
        execution(for: id)?.value
    }

    func execution(for id: WorkId, machine: String? = nil) -> Report<WorkExecution>? {
        guard let reports = states[id], let work = works[id], work.ended == nil else { return nil }
        return strongestLive(reports, machine: machine)
    }

    private func strongestLive(_ reports: [Report<WorkExecution>], machine: String? = nil) -> Report<WorkExecution>? {
        reports.lazy.filter { $0.cachedAt == nil && (machine == nil || $0.machine == machine) }
            .max { $0.value.statusPriority < $1.value.statusPriority }
    }

    func work(_ id: WorkId) -> Work? { works[id] }

    func children(of id: WorkId) -> [Work] {
        (childIds[id] ?? []).compactMap { works[$0] }
    }

    func workspace(_ selection: ViewAddress.Place) -> Report<Workspace>? {
        guard case .workspace(let machine, let id) = selection else { return nil }
        return workspaces[machine]?[id]
    }

    func session(_ selection: ViewAddress.Place) -> Report<SessionStatus>? {
        guard case .session(let machine, let id) = selection else { return nil }
        return sessionStatuses[SessionAddress(machine: machine, id: id)]
    }

    func workID(for selection: ViewAddress.Place) -> WorkId? {
        switch selection {
        case .portfolio: nil
        case .work(let id): id
        case .workspace: workspace(selection)?.value.workId
        case .session(let machine, let id): sessionWork[SessionAddress(machine: machine, id: id)]
        }
    }

    func title(for selection: ViewAddress.Place) -> String {
        switch selection {
        case .portfolio: "Portfolio"
        case .work(let id): work(id)?.displayName ?? id.rawValue
        case .workspace(_, let id): workspace(selection)?.value.branch ?? id.rawValue
        case .session(_, let id): session(selection)?.value.title ?? id
        }
    }

    /// Nearest parent first.
    func ancestors(of id: WorkId) -> [Work] {
        var seen: Set<WorkId> = [id]
        var chain: [Work] = []
        var next = works[id]?.parentId
        while let parent = next, seen.insert(parent).inserted, let work = works[parent] {
            chain.append(work)
            next = work.parentId
        }
        return chain
    }

    func branchPath(to id: WorkId, inside root: WorkId? = nil) -> [WorkId] {
        guard id != root else { return [] }
        return ancestors(of: id).prefix { $0.id != root && $0.id != personalRoot }.map(\.id)
    }

    func isScope(_ work: Work) -> Bool {
        guard work.ended == nil, work.id != personalRoot else { return false }
        if work.isRepository { return true }
        // A Wave can be a tracker project or a local name. Issues can also have short names.
        return work.tracker?.kind == "project" || (work.shortName != nil && work.tracker?.kind != "issue")
    }

    func scopeParent(of id: WorkId) -> WorkId? {
        ancestors(of: id).first(where: isScope)?.id
    }

    /// Live scopes containing a Place, nearest first. All repositories is implicit.
    func scopePath(for place: ViewAddress.Place) -> [WorkId] {
        guard let id = workID(for: place), let work = works[id] else { return [] }
        return ([work] + ancestors(of: id)).filter(isScope).map(\.id)
    }

    func resolvedScope(_ recorded: WorkId?, at place: ViewAddress.Place) -> WorkId? {
        guard let recorded else { return nil }
        if let work = works[recorded], isScope(work) { return recorded }
        return scopePath(for: place).first
    }

    func windowTitle(for scope: WorkId?) -> String {
        guard let scope, works[scope] != nil else { return "Loopflow" }
        return scopePath(for: .work(scope)).reversed().map { title(for: .work($0)) }.joined(separator: " › ")
    }

    func scopeChoices(attended: Set<WorkId>, including current: WorkId?) -> [(id: WorkId, depth: Int, label: String)] {
        var hidden = setAsideIDs(attended: attended)
        if let current {
            hidden.remove(current)
            hidden.subtract(branchPath(to: current))
        }
        let visible = scopeEntries.filter { !hidden.contains($0.root) }
        let labels = disambiguators(for: visible.map(\.id))
        return visible.map { entry in
            let label = title(for: .work(entry.id)) + (labels[entry.id].map { " (\($0))" } ?? "")
            return (entry.id, entry.depth, label)
        }
    }

    func reporting(to id: WorkId, attended: Set<WorkId>) -> [Work] {
        // Do not cross into another attended Work's reporting scope.
        var pending = Array((childIds[id] ?? []).reversed())
        var result: [Work] = []
        while let child = pending.popLast(), let work = works[child] {
            guard !attended.contains(child) else { continue }
            result.append(work)
            pending.append(contentsOf: (childIds[child] ?? []).reversed())
        }
        return result
    }

    var entryWalks: Int { memo.withLock { $0.walks } }
    var hasSearchIndex: Bool { memo.withLock { $0.searchIndex != nil } }

    var searchIndex: WorkSearchIndex {
        memo.withLock { $0.index(for: sourceWorks) }
    }

    /// The binding and routing pickers include My Work and every saved record.
    func catalog(matching search: String) -> [Entry] {
        guard !search.isEmpty else { return catalog }
        return memo.withLock { cache in
            if let last = cache.catalogSearch, last.text == search { return last.entries }
            let result = cache.withMatcher(for: search, works: sourceWorks) {
                entries(roots: rootIds, matcher: $0)
            }
            cache.catalogSearch = (search, result)
            cache.walks += 1
            return result
        }
    }

    // Reserve each ancestor's position, then prune it if its entire branch missed.
    private func entries(roots: [WorkId], matcher: WorkSearchIndex.Matcher? = nil,
                         portfolio: PortfolioQuery? = nil, excludingScopes: Bool = false) -> [Entry] {
        let filter = portfolio.flatMap { $0.filtered ? $0 : nil }
        let expanded = filter == nil ? portfolio?.expanded : nil
        var result: [Entry] = []
        result.reserveCapacity(portfolio == nil && matcher == nil ? works.count : roots.count)
        func visit(_ id: WorkId, depth: Int, inBranch: Bool, ancestorMatches: Bool) {
            guard let work = works[id] else { return }
            if excludingScopes && isScope(work) { return }
            if let portfolio, portfolio.filter != .done, work.ended != nil { return }
            let inBranch = inBranch || filter?.focusBranch == id
            let match = ancestorMatches ? .name : matcher?.match(work)
            let matches = inBranch && match != nil
                && (filter.map { matchesFilter(work, $0) } ?? true)
            let position = result.count
            result.append(Entry(work: work, depth: depth, isMatch: matches))
            if let children = childIds[id], expanded?.contains(id) != false {
                for child in children {
                    visit(child, depth: depth + 1, inBranch: inBranch, ancestorMatches: match == .name)
                }
            }
            if !matches && result.count == position + 1 { result.removeLast() }
        }
        for root in roots { visit(root, depth: 0, inBranch: filter?.focusBranch == nil, ancestorMatches: matcher == nil) }
        return result
    }

    // Visit live stops in tree order and finish each rollup as we leave
    // its branch. Leaves contribute directly to the enclosing branch.
    private mutating func summarize(_ entries: [Entry]) {
        var seen: Set<WaitingItem.ID> = []
        var index = 0
        func includeReports(_ entry: Entry, in branch: inout Rollup) {
            guard entry.work.ended == nil, let reports = states[entry.id] else { return }
            guard let best = strongestLive(reports) else {
                for report in reports { branch.staleMachines[report.machine] = report.cachedAt }
                return
            }
            branch.include(best)
            if best.value.status != .idle { activeReports.append(best) }
            guard best.value.status == .waiting else { return }
            let start = waiting.count
            for report in reports where report.cachedAt == nil && report.value.status == .waiting {
                for stop in report.value.waitingStops(on: report.machine) {
                    let item = WaitingItem.stop(stop)
                    if seen.insert(item.id).inserted { waiting.append(item) }
                }
                for workspace in report.value.workspaces where workspace.endedAt == nil {
                    guard let landing = workspace.landing, landing.state == .blocked else { continue }
                    let item = WaitingItem.landing(work: entry.id, machine: report.machine, workspace: workspace.id,
                                                  sentence: landing.sentence)
                    if seen.insert(item.id).inserted { waiting.append(item) }
                }
            }
            if start < waiting.count { waitingRanges[entry.id] = start..<waiting.count }
        }

        func visit(depth: Int, parent: inout Rollup) {
            while index < entries.count, entries[index].depth == depth {
                let entry = entries[index]
                index += 1
                if entry.work.ended == nil { parent.open += 1 }
                guard index < entries.count, entries[index].depth > depth else {
                    includeReports(entry, in: &parent)
                    continue
                }
                var branch = Rollup()
                includeReports(entry, in: &branch)
                // Preorder keeps active descendants contiguous, excluding the scope's own Run.
                let crewStart = activeReports.count
                // The Waiting chip counts Work with a visible stop only.
                let waitingBefore = waitingRanges.count
                let workingBefore = branch.working
                visit(depth: depth + 1, parent: &branch)
                if crewStart < activeReports.count, isScope(entry.work) {
                    crewRanges[entry.id] = crewStart..<activeReports.count
                }
                activityCounts[entry.id] = (waitingRanges.count - waitingBefore, branch.working - workingBefore)
                rollups[entry.id] = branch
                parent.include(branch)
            }
        }
        var forest = Rollup()
        visit(depth: 0, parent: &forest)
        activityCounts[nil] = personalRoot.flatMap { activityCounts[$0] } ?? (waitingRanges.count, forest.working)
    }

    func activity(in scope: WorkId?) -> (waiting: Int, working: Int) {
        activityCounts[scope] ?? (0, 0)
    }

    func activity(for query: PortfolioQuery) -> (waiting: Int, working: Int) {
        guard query.attendedOnly || query.machine != nil || !query.search.isEmpty else {
            return activity(in: query.root)
        }
        // Changing a status chip clears drill-down but keeps the other filters.
        var filtered = query
        filtered.focusBranch = nil
        func matches(_ status: WorkStatusFilter) -> Int {
            filtered.filter = status
            return portfolioRows(filtered).count { $0.execution != nil }
        }
        return (matches(.waiting), matches(.working))
    }

    private func wouldSetAside(removing report: Report<RepositoryRegistration>) -> Bool {
        let id = report.value.repositoryId
        guard setAside != nil, topLevelIds.contains(id), report.value.standing == .current,
              let records = registrations[id] else { return false }
        let current = records.filter { $0.value.standing == .current }
        guard current.count == 1, current.first?.machine == report.machine,
              current.first?.value == report.value else { return false }

        // Cached execution and execution on ended Work still hold the card.
        return !subtree(id).contains { child in
            states[child]?.contains { report in
                let work = report.value
                return work.attended || !work.sessions.isEmpty || !work.workspaces.isEmpty
                    || work.primaryRun != nil || work.status != .idle
            } == true
        }
    }

    // A pending Attend is evidence even before a Machine reports the write.
    func setAsideIDs(attended: Set<WorkId>, removing report: Report<RepositoryRegistration>? = nil) -> Set<WorkId> {
        var hidden = setAside ?? []
        if let report, wouldSetAside(removing: report) {
            hidden.insert(report.value.repositoryId)
        }
        guard !hidden.isEmpty else { return hidden }
        for id in attended where attendedOwners[id] == nil {
            hidden.remove(id)
            for parent in ancestors(of: id) { hidden.remove(parent.id) }
        }
        return hidden
    }

    func setAsideCount(attended: Set<WorkId>) -> Int {
        setAsideIDs(attended: attended).count
    }

    /// Search and Chat use the Repositories scope. Binding and routing keep the full catalog.
    func projectCatalog(attended: Set<WorkId>) -> some Sequence<Entry> {
        let hidden = Set(setAsideIDs(attended: attended).flatMap(subtree))
        return catalog.lazy.filter { !hidden.contains($0.id) }
    }

    func projectLabels(attended: Set<WorkId>, alongside recent: [WorkId]) -> [WorkId: String] {
        let hidden = setAsideIDs(attended: attended)
        let roots = Set(topLevelIds.filter { !hidden.contains($0) })
        return disambiguators(for: Array(roots.union(recent)))
    }

    private func disambiguators(for roots: [WorkId]) -> [WorkId: String] {
        let projects = roots.compactMap { works[$0] }.filter(\.isRepository)
        var labels: [WorkId: String] = [:]
        for group in Dictionary(grouping: projects, by: { $0.displayName.lowercased() }).values where group.count > 1 {
            func distinct(_ candidates: [String?]) -> [String]? {
                let values = candidates.compactMap { $0 }.filter { !$0.isEmpty }
                return Set(values.map { $0.lowercased() }).count == group.count ? values : nil
            }
            let records = group.map { work in
                let reports = registrations[work.id] ?? []
                return reports.first { $0.value.standing == .current } ?? reports.first
            }
            let names = distinct(group.map { $0.repository?.remoteUrl.flatMap(Self.remoteName) })
                ?? distinct(records.map { report in
                    report.map { URL(fileURLWithPath: $0.value.path, isDirectory: true).deletingLastPathComponent().lastPathComponent }
                })
                ?? distinct(records.map { $0?.label })
                ?? distinct(group.map { String($0.id.rawValue.dropFirst("repo_".count).prefix(6)) })
                ?? group.map { $0.id.rawValue }
            for (work, name) in zip(group, names) { labels[work.id] = name }
        }
        return labels
    }

    private static func remoteName(_ remote: String) -> String? {
        let path: String
        if remote.contains("://") {
            guard let url = URLComponents(string: remote) else { return nil }
            path = url.path
        } else {
            path = remote.split(separator: ":", maxSplits: 1).last.map(String.init) ?? remote
        }
        let parts = path.split(separator: "/").suffix(2)
        guard parts.count == 2 else { return nil }
        let name = parts.joined(separator: "/")
        return name.hasSuffix(".git") ? String(name.dropLast(4)) : name
    }

    private func row(_ entry: Entry, query: PortfolioQuery, expanded: Bool?, label: String? = nil,
                     setAside: [Report<RepositoryRegistration>] = []) -> PortfolioRow {
        let id = entry.id
        let direct = entry.isMatch ? execution(for: id, machine: query.machine) : nil
        let machine = entry.work.owner?.machineId ?? attendedOwners[id]?.min() ?? direct?.machine
        let rollup = rollups[id]
        let disclosure = rollup == nil ? nil : expanded
        return PortfolioRow(work: entry.work, depth: entry.depth, rollup: rollup,
                            setAside: setAside, disambiguator: label, expanded: disclosure,
                            execution: disclosure == false ? rollup?.strongestExecution : direct,
                            machine: query.machine ?? machine)
    }

    func portfolioRows(_ query: PortfolioQuery) -> [PortfolioRow] {
        memo.withLock { cache in
            if let index = cache.portfolios.firstIndex(where: { $0.query == query }) {
                let hit = cache.portfolios.remove(at: index)
                cache.portfolios.append(hit)
                return hit.rows
            }
            let hidden = setAsideIDs(attended: query.attended)
            let roots = query.root.map { childIds[$0] ?? [] }
                ?? topLevelIds.filter { query.records == .allRecords || !hidden.contains($0) }
            let labels = disambiguators(for: roots)
            let entries = cache.withMatcher(for: query.search, works: sourceWorks) { matcher in
                self.entries(roots: roots, matcher: matcher, portfolio: query)
            }
            let rows = entries.map { entry in
                row(entry, query: query, expanded: query.filtered ? nil : query.expanded.contains(entry.id),
                    label: labels[entry.id], setAside: hidden.contains(entry.id) ? registrations[entry.id] ?? [] : [])
            }
            if cache.portfolios.count == 8 { cache.portfolios.removeFirst() }
            cache.portfolios.append((query, rows))
            cache.walks += 1
            return rows
        }
    }

    func sidebarEntries(_ query: PortfolioQuery, active: WorkId? = nil) -> [PortfolioRow] {
        let cached = memo.withLock { cache in
            if let index = cache.sidebars.firstIndex(where: { $0.query == query }) {
                let hit = cache.sidebars.remove(at: index)
                cache.sidebars.append(hit)
                return hit
            }
            let rows = cache.withMatcher(for: query.search, works: sourceWorks) { matcher in
                sidebarRows(query, matcher: matcher)
            }
            let positions = Dictionary(uniqueKeysWithValues: rows.indices.map { (rows[$0].id, $0) })
            if cache.sidebars.count == 8 { cache.sidebars.removeFirst() }
            cache.sidebars.append((query, rows, positions))
            cache.walks += 1
            return (query, rows, positions)
        }
        guard let active, cached.positions[active] == nil,
              let parent = ancestors(of: active).first(where: { cached.positions[$0.id] != nil }),
              let index = cached.positions[parent.id] else { return cached.rows }
        var rows = cached.rows
        rows[index].hidesActive = true
        return rows
    }

    private func sidebarRows(_ query: PortfolioQuery, matcher: WorkSearchIndex.Matcher?) -> [PortfolioRow] {
        let hidden = setAsideIDs(attended: query.attended)
        let scopes = scopeEntries.filter { scope in
            if let root = query.root { return scope.parent == root }
            return !hidden.contains(scope.root) && works[scope.root]?.isRepository == true
                && (scope.id == scope.root || scope.parent == scope.root)
        }
        let roots = scopes.filter { query.root != nil || $0.id == $0.root }.map(\.id)
        let labels = disambiguators(for: roots)
        // A matching descendant keeps its enclosing scopes even when the leaf is omitted.
        let matches = query.filtered
            ? Set(entries(roots: roots, matcher: matcher, portfolio: query).lazy.filter { isScope($0.work) }.map(\.id))
            : nil
        var rows = scopes.compactMap { scope -> PortfolioRow? in
            guard matches?.contains(scope.id) != false, let work = works[scope.id] else { return nil }
            let entry = Entry(work: work, depth: query.root == nil ? scope.depth : 0, isMatch: true)
            return row(entry, query: query, expanded: false, label: labels[scope.id])
        }
        if let root = query.root {
            let leaves = entries(roots: childIds[root] ?? [], matcher: matcher, portfolio: query, excludingScopes: true)
            for entry in leaves {
                let expandable = !query.filtered && (childIds[entry.id] ?? []).contains { id in
                    guard let child = works[id] else { return false }
                    return child.ended == nil && !isScope(child)
                }
                rows.append(row(entry, query: query, expanded: expandable ? query.expanded.contains(entry.id) : nil))
            }
        }
        return rows
    }

    /// Count Portfolio matches under omitted roots, excluding ancestors shown only for context.
    func setAsideMatchLabel(_ query: PortfolioQuery) -> String? {
        guard query.root == nil, query.records == .repositories, !query.search.isEmpty else { return nil }
        let roots = setAsideIDs(attended: query.attended)
        guard !roots.isEmpty else { return nil }
        let count = memo.withLock { cache in
            cache.withMatcher(for: query.search, works: sourceWorks) { matcher in
                entries(roots: Array(roots), matcher: matcher, portfolio: query).count(where: \.isMatch)
            }
        }
        guard count > 0 else { return nil }
        return count == 1 ? "1 match in set-aside records" : "\(count) matches in set-aside records"
    }

    private func matchesFilter(_ work: Work, _ query: PortfolioQuery) -> Bool {
        if query.attendedOnly && !query.attended.contains(work.id) { return false }
        if let machine = query.machine, work.owner?.machineId != machine,
           states[work.id]?.contains(where: { $0.machine == machine }) != true { return false }
        switch query.filter {
        case .done: return work.ended != nil
        case .all: return work.ended == nil
        case .waiting: return waitingItems(for: work.id).contains { query.machine == nil || $0.machine == query.machine }
        case .working: return execution(for: work.id, machine: query.machine)?.value.status == .working
        case .stopped: return execution(for: work.id, machine: query.machine)?.value.status == .stopped
        case .idle: return execution(for: work.id, machine: query.machine)?.value.status == .idle
        }
    }

    func steerReach(for id: WorkId) -> SteerReach {
        let sessions = subtree(id).flatMap(workSessions).filter(Self.liveSession)
        let unconfirmed = machines.keys.sorted().compactMap { id -> MachineRef? in
            guard let machine = machines[id], !machine.stateReach.isLive else { return nil }
            return MachineRef(id: id, label: machine.label)
        }
        return SteerReach(sessions: sessions, unconfirmedMachines: unconfirmed)
    }

    func liveSessions(for selection: ViewAddress.Place) -> [SessionAddress] {
        sessionAddresses(for: selection, includingCached: false, where: Self.liveSession)
    }

    func chatSessions(for selection: ViewAddress.Place) -> [SessionAddress] {
        let sessions = sessionAddresses(for: selection, includingCached: true) { _ in true }
        guard case .work(let id) = selection else { return sessions }
        let primary = (states[id] ?? []).filter { $0.cachedAt == nil }.compactMap { report in
            report.value.primarySessionId.map { SessionAddress(machine: report.machine, id: $0) }
        }.first(where: sessions.contains) ?? sessions.first { sessionStatuses[$0]?.cachedAt == nil }
        guard let primary else { return sessions }
        return [primary] + sessions.filter { $0 != primary }
    }

    func sessionStatus(at address: SessionAddress) -> Report<SessionStatus>? {
        sessionStatuses[address]
    }

    private func sessionAddresses(for selection: ViewAddress.Place, includingCached: Bool,
                                  where includes: (Report<SessionStatus>) -> Bool) -> [SessionAddress] {
        let reports: [Report<SessionStatus>]
        switch selection {
        case .portfolio: return []
        case .work(let id):
            reports = workSessions(id)
        case .workspace(let machine, _):
            guard let workspace = workspace(selection), includingCached || workspace.cachedAt == nil else { return [] }
            let candidates = workspace.value.workId.map(workSessions) ?? unboundSessions
            reports = candidates.filter { $0.machine == machine }
        case .session:
            reports = session(selection).map { [$0] } ?? []
        }
        var seen: Set<SessionAddress> = []
        return reports.filter(includes).compactMap { report in
            let address = SessionAddress(machine: report.machine, id: report.value.id)
            return seen.insert(address).inserted ? address : nil
        }
    }

    func liveSession(at address: SessionAddress) -> SessionStatus? {
        guard let report = sessionStatuses[address], Self.liveSession(report) else { return nil }
        return report.value
    }

    func hasLiveSession(_ address: SessionAddress) -> Bool {
        liveSession(at: address) != nil
    }

    func hasWakeableSession(_ address: SessionAddress) -> Bool {
        guard let report = sessionStatuses[address] else { return false }
        return report.cachedAt == nil && Self.isWakeable(report.value)
    }

    /// The Machine a selection lives on: its own, or the first Machine reporting the Work.
    func machine(for selection: ViewAddress.Place) -> String? {
        switch selection {
        case .portfolio: nil
        case .workspace(let machine, _), .session(let machine, _): machine
        case .work(let id): states[id]?.first?.machine
        }
    }

    func work(for address: SessionAddress) -> WorkId? {
        sessionWork[address]
    }

    func answeringCheckpoint(for work: WorkId, selected: WaitingStop.ID? = nil) -> WaitingStop? {
        for item in waitingItems(for: work) {
            guard case .stop(let stop) = item, selected == nil || stop.id == selected else { continue }
            return stop
        }

        // The existing answering surface can hold a reply while a Machine is
        // offline. Cached evidence stays out of the live Waiting index.
        guard let entry = works[work], entry.ended == nil else { return nil }
        for report in states[work] ?? [] where report.cachedAt != nil {
            if let stop = report.value.waitingStops(on: report.machine).first(where: { selected == nil || $0.id == selected }) {
                return stop
            }
        }
        return nil
    }

    private func workSessions(_ id: WorkId) -> [Report<SessionStatus>] {
        (states[id] ?? []).flatMap { report in
            report.value.sessions.map(report.withValue)
        }
    }

    private static func liveSession(_ report: Report<SessionStatus>) -> Bool {
        report.cachedAt == nil && isAttachable(report.value)
    }

    /// The server lists a `.closed` Session only when idle shutdown parked it
    /// and its Work still wants it; opening it wakes its process.
    static func isWakeable(_ session: SessionStatus) -> Bool {
        isAttachable(session) || session.state == .closed
    }

    static func isAttachable(_ session: SessionStatus) -> Bool {
        session.state == .active || session.state == .detached
    }

    private func subtree(_ root: WorkId) -> [WorkId] {
        var pending = [root]
        var seen: Set<WorkId> = []
        var result: [WorkId] = []
        while let id = pending.popLast() {
            guard seen.insert(id).inserted else { continue }
            result.append(id)
            pending.append(contentsOf: (childIds[id] ?? []).reversed())
        }
        return result
    }
}
