import Darwin
import Foundation
import Loopflow
import Synchronization

struct PreparedQuery: Sendable {
    let raw: String
    let asciiNeedle: [UInt8]?

    var isEmpty: Bool { raw.isEmpty }

    init(_ raw: String, locale: Locale = .current) {
        self.raw = raw
        if !raw.isEmpty, Self.supportsASCIIFastPath(locale: locale) {
            self.asciiNeedle = Self.asciiLowercasedBytes(of: raw)
        } else {
            self.asciiNeedle = nil
        }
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

    mutating func appendJoined(
        _ p1: String,
        _ p2: String,
        _ p3: String? = nil,
        _ p4: String? = nil,
        _ p5: String? = nil,
        separator: UInt8 = 0x20
    ) -> Range<Int>? {
        let start = bytes.count
        let ok = appendASCII(p1)
            && appendSeparated(p2, separator: separator)
            && (p3 == nil || appendSeparated(p3!, separator: separator))
            && (p4 == nil || appendSeparated(p4!, separator: separator))
            && (p5 == nil || appendSeparated(p5!, separator: separator))
        guard ok else {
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

    private mutating func appendSeparated(_ string: String, separator: UInt8) -> Bool {
        bytes.append(separator)
        return appendASCII(string)
    }

    private mutating func appendASCII(_ string: String) -> Bool {
        if let result = string.utf8.withContiguousStorageIfAvailable({ buf -> Bool in
            bytes.reserveCapacity(bytes.count + buf.count)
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
        let idRange: Range<Int>?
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

        func matchesTitleOrShortName(_ work: Work) -> Bool {
            guard !query.isEmpty else { return false }
            let slot = slots[work.id]
            if matches(work.title, range: slot?.titleRange) { return true }
            guard let shortName = work.shortName else { return false }
            return matches(shortName, range: slot?.shortNameRange)
        }

        func matchesID(_ work: Work) -> Bool {
            guard !query.isEmpty else { return false }
            return matches(work.id.rawValue, range: slots[work.id]?.idRange)
        }
    }

    private let buffer: ASCIISearchBuffer
    private let slots: [WorkId: Slot]

    init(works: [Work]) {
        var buffer = ASCIISearchBuffer(minimumCapacity: works.count * 48)
        var slots: [WorkId: Slot] = [:]
        slots.reserveCapacity(works.count)
        for work in works where slots[work.id] == nil {
            let titleRange = buffer.append(work.title)
            let shortNameRange = work.shortName.flatMap { buffer.append($0) }
            let idRange = buffer.append(work.id.rawValue)
            slots[work.id] = Slot(titleRange: titleRange, shortNameRange: shortNameRange, idRange: idRange)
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

enum PortfolioScope: String, Codable, CaseIterable, Sendable {
    case projects, allRecords
}

struct PortfolioQuery: Equatable, Sendable {
    var scope = PortfolioScope.projects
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

    struct Entry: Identifiable {
        let work: Work
        let depth: Int
        var id: WorkId { work.id }
    }

    enum RecordStanding: Sendable {
        case project
        case setAside([Report<RepositoryRegistration>])
    }

    struct Rollup: Sendable {
        var open = 0
        var waiting = 0
        var working = 0
        var stopped = 0
        var strongestExecution: Report<WorkExecution>?
        var staleMachines: [String: UnixSeconds] = [:]
        fileprivate var hasExecution = false

        fileprivate mutating func include(_ reports: [Report<WorkExecution>], ended: Bool) -> WorkExecutionStatus? {
            var best: Report<WorkExecution>?
            for report in reports {
                let work = report.value
                if work.attended || !work.sessions.isEmpty || !work.workspaces.isEmpty
                    || work.primaryRun != nil || work.status != .idle {
                    hasExecution = true
                }
                if !ended, report.cachedAt == nil, work.statusPriority > (best?.value.statusPriority ?? -1) {
                    best = report
                }
            }
            guard !ended else { return nil }
            guard let best else {
                for report in reports { staleMachines[report.machine] = report.cachedAt }
                return nil
            }
            switch best.value.status {
            case .waiting: waiting += 1
            case .working: working += 1
            case .stopped: stopped += 1
            case .idle: break
            }
            prefer(best)
            return best.value.status
        }

        fileprivate mutating func include(_ branch: Self) {
            open += branch.open
            waiting += branch.waiting
            working += branch.working
            stopped += branch.stopped
            hasExecution = hasExecution || branch.hasExecution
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
        let standing: RecordStanding
        let disambiguator: String?
        let filtered: Bool
        let collapsed: Bool
        let hidesActive: Bool
        let execution: Report<WorkExecution>?
        let machine: String?
        var id: WorkId { work.id }
        var hasChildren: Bool { rollup != nil }
    }

    struct SteerReach {
        let sessions: [Report<SessionStatus>]
        let unconfirmedMachines: [MachineRef]
    }

    private struct EntryKey: Hashable {
        let filter: WorkStatusFilter
        let search: String
    }

    private final class EntryMemo: @unchecked Sendable {
        struct Carried {
            let lists: [EntryKey: [Entry]]
            let searchIndex: WorkSearchIndex?
        }

        private let lock = NSLock()
        private var lists: [EntryKey: [Entry]] = [:]
        private var portfolios: [(query: PortfolioQuery, hiddenSelection: WorkId?, rows: [PortfolioRow])] = []
        private var searchIndex: WorkSearchIndex?
        private var walkCount = 0

        var walks: Int { lock.withLock { walkCount } }
        var hasSearchIndex: Bool { lock.withLock { searchIndex != nil } }

        init(carrying carried: Carried? = nil) {
            self.lists = carried?.lists ?? [:]
            self.searchIndex = carried?.searchIndex
        }

        /// Lists and search index that read only the Work tree, so a Machine frame leaves them valid.
        var machineIndependent: Carried {
            lock.withLock {
                Carried(lists: lists.filter { $0.key.filter == .all }, searchIndex: searchIndex)
            }
        }

        func entries(
            _ key: EntryKey,
            makeSearchIndex: () -> WorkSearchIndex,
            compute: (WorkSearchIndex?) -> [Entry]
        ) -> [Entry] {
            let index = key.search.isEmpty ? nil : index(makeSearchIndex)
            return lock.withLock {
                if let list = lists[key] { return list }
                let list = compute(index)
                walkCount += 1
                lists[key] = list
                return list
            }
        }

        func index(_ make: () -> WorkSearchIndex) -> WorkSearchIndex {
            lock.withLock {
                if let searchIndex { return searchIndex }
                let built = make()
                searchIndex = built
                return built
            }
        }

        func portfolio(
            _ query: PortfolioQuery, hiddenSelection: WorkId?,
            makeSearchIndex: () -> WorkSearchIndex,
            compute: (WorkSearchIndex?) -> [PortfolioRow]
        ) -> [PortfolioRow] {
            let search = query.search.isEmpty ? nil : index(makeSearchIndex)
            return lock.withLock {
                if let hit = portfolios.first(where: { $0.query == query && $0.hiddenSelection == hiddenSelection }) {
                    return hit.rows
                }
                let rows = compute(search)
                walkCount += 1
                // Keep the sidebar and canvas hot without retaining every search keystroke.
                if portfolios.count == 2 { portfolios.removeFirst() }
                portfolios.append((query, hiddenSelection, rows))
                return rows
            }
        }
    }

    private static let nextRevision = Atomic<UInt64>(0)

    let revision: UInt64
    private let memo: EntryMemo
    private let sourceWorks: [Work]
    let machines: [String: MachineReport]
    private var sessionStatuses: [SessionAddress: Report<SessionStatus>] = [:]
    var retainedSessions: Set<SessionAddress> { Set(sessionStatuses.keys) }
    private var sessionWork: [SessionAddress: WorkId] = [:]
    private let works: [WorkId: Work]
    private let rootIds: [WorkId]
    private let personalRoot: WorkId?
    let topLevelIds: [WorkId]
    private(set) var unreportedMachines: [String] = []
    private(set) var rollups: [WorkId: Rollup] = [:]
    private var registrations: [WorkId: [Report<RepositoryRegistration>]] = [:]
    private var setAside: [WorkId: [Report<RepositoryRegistration>]] = [:]
    private let childIds: [WorkId: [WorkId]]
    private(set) var states: [WorkId: [Report<WorkExecution>]] = [:]
    private(set) var hasAnyState = false
    private(set) var hasAnyFlow = false
    private(set) var hasAnyOpenCheckpoint = false
    private(set) var liveRunPositions: Set<RunPosition> = []
    private(set) var attendedOwners: [WorkId: Set<String>] = [:]
    private(set) var waiting: [WaitingItem] = []
    private var waitingRanges: [WorkId: Range<Int>] = [:]
    /// Live, unended Work that is running and asks nothing of the person, in tree order.
    private(set) var workingOrder: [WorkId] = []
    private(set) var providerLimits: [Report<ProviderLimit>] = []
    private(set) var unboundWorkspaces: [Report<Workspace>] = []
    private(set) var unboundSessions: [Report<SessionStatus>] = []
    private var workspaces: [String: [WorkspaceId: Report<Workspace>]] = [:]

    /// Reuse the planning tree and search index across Machine frames.
    init(works: [Work], machines: [String: MachineReport],
         carrying previous: WorkTreeProjection? = nil) {
        self.revision = Self.nextRevision.wrappingAdd(1, ordering: .relaxed).newValue
        self.machines = machines
        self.sourceWorks = works
        if let previous, previous.sourceWorks == works {
            memo = EntryMemo(carrying: previous.memo.machineIndependent)
            self.works = previous.works
            rootIds = previous.rootIds
            childIds = previous.childIds
            topLevelIds = previous.topLevelIds
            personalRoot = previous.personalRoot
        } else {
            memo = EntryMemo()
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
        }

        for id in machines.keys.sorted() {
            guard let machine = machines[id] else { continue }
            guard let body = machine.state else {
                unreportedMachines.append(machine.label)
                continue
            }
            let state = Report(machine: id, label: machine.label, cachedAt: machine.stateReach.cachedAt(observedAt: body.observedAt),
                               value: body)
            for record in body.repositories {
                registrations[record.repositoryId, default: []].append(state.withValue(record))
            }
            for session in body.unboundSessions {
                let address = SessionAddress(machine: id, id: session.id)
                sessionStatuses[address] = state.withValue(session)
            }
            for work in state.value.works {
                let report = state.withValue(work)
                states[work.workId, default: []].append(report)
                if self.works[work.workId] != nil {
                    hasAnyState = true
                    if !hasAnyFlow && work.primaryRun != nil { hasAnyFlow = true }
                    if !hasAnyOpenCheckpoint && work.checkpoints.contains(where: { $0.answer == nil }) {
                        hasAnyOpenCheckpoint = true
                    }
                }
                if report.cachedAt == nil {
                    if let status = work.primaryRun {
                        liveRunPositions.insert(RunPosition(machine: id, status: status))
                    }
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
            for workspace in state.value.unboundWorkspaces {
                let report = state.withValue(workspace)
                unboundWorkspaces.append(report)
                workspaces[id, default: [:]][workspace.id] = report
            }
            unboundSessions += state.value.unboundSessions.map(state.withValue)
            providerLimits += body.providerLimits.map(state.withValue)
        }
        summarize(entries(.all))
    }

    func waitingItems(for work: WorkId) -> ArraySlice<WaitingItem> {
        waitingRanges[work].map { waiting[$0] } ?? []
    }

    func status(for id: WorkId) -> WorkExecution? {
        execution(for: id, machine: nil)?.value
    }

    private func execution(for id: WorkId, machine: String?) -> Report<WorkExecution>? {
        guard let work = works[id], work.ended == nil else { return nil }
        return states[id]?.lazy.filter { $0.cachedAt == nil && (machine == nil || $0.machine == machine) }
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

    func branchPath(to id: WorkId) -> [WorkId] {
        ancestors(of: id).map(\.id).filter { $0 != personalRoot }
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

    func entries(_ filter: WorkStatusFilter, search: String = "") -> [Entry] {
        memo.entries(
            EntryKey(filter: filter, search: search),
            makeSearchIndex: { WorkSearchIndex(works: sourceWorks) },
            compute: { searchIndex in computeEntries(filter, search: search, searchIndex: searchIndex) }
        )
    }

    /// Entry-list walks since this projection was built; tests read it.
    var entryWalks: Int { memo.walks }
    var hasSearchIndex: Bool { memo.hasSearchIndex }

    private func computeEntries(
        _ filter: WorkStatusFilter,
        search: String,
        searchIndex: WorkSearchIndex?
    ) -> [Entry] {
        let matches: [WorkId] = switch filter {
        case .all: []
        case .waiting: Array(waitingRanges.keys)
        case .working: workingOrder
        case .stopped: states.keys.filter { status(for: $0)?.status == .stopped }
        case .idle: states.keys.filter { status(for: $0)?.status == .idle }
        case .done: works.values.filter { $0.ended != nil }.map(\.id)
        }
        let matching = Set(matches)
        var visible: Set<WorkId> = []
        if filter != .all {
            visible.reserveCapacity(matches.count)
            for id in matches {
                var next: WorkId? = id
                while let work = next, visible.insert(work).inserted {
                    next = works[work]?.parentId
                }
            }
        }
        var result: [Entry] = []
        guard let index = searchIndex else {
            result.reserveCapacity(filter == .all ? works.count : visible.count)
            func collectAll(_ id: WorkId, at depth: Int) {
                guard filter == .all || visible.contains(id), let work = works[id] else { return }
                let index = result.count
                result.append(Entry(work: work, depth: depth))
                if let children = childIds[id] {
                    for child in children { collectAll(child, at: depth + 1) }
                }
                if result.count == index + 1 && filter != .all && !matching.contains(id) {
                    result.removeLast()
                }
            }
            for root in rootIds { collectAll(root, at: 0) }
            return result
        }

        let query = PreparedQuery(search)
        index.withMatcher(for: query) { matcher in
            func collect(_ id: WorkId, at depth: Int, ancestorMatches: Bool) {
                guard filter == .all || visible.contains(id), let work = works[id] else { return }
                let matches = ancestorMatches || matcher.matchesTitleOrShortName(work)
                let entryIndex = result.count
                result.append(Entry(work: work, depth: depth))
                if let children = childIds[id] {
                    for child in children { collect(child, at: depth + 1, ancestorMatches: matches) }
                }
                if result.count == entryIndex + 1 {
                    let matchesSearch = matches || matcher.matchesID(work)
                    if !matchesSearch || (filter != .all && !matching.contains(id)) {
                        result.removeLast()
                    }
                }
            }
            for root in rootIds { collect(root, at: 0, ancestorMatches: false) }
        }
        return result
    }

    // Visit live stops in tree order and finish each rollup as we leave
    // its branch. Leaves contribute directly to the enclosing branch.
    private mutating func summarize(_ entries: [Entry]) {
        var seen: Set<WaitingItem.ID> = []
        var index = 0
        func includeReports(_ entry: Entry, in branch: inout Rollup) {
            guard let reports = states[entry.id] else { return }
            switch branch.include(reports, ended: entry.work.ended != nil) {
            case .working: workingOrder.append(entry.id)
            case .waiting:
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
            default: break
            }
        }

        func visit(depth: Int, parent: inout Rollup) {
            while index < entries.count, entries[index].depth == depth {
                let entry = entries[index]
                index += 1
                if entry.work.ended == nil { parent.open += 1 }
                let hasChildren = index < entries.count && entries[index].depth > depth
                if !hasChildren && !entry.work.isRepository {
                    includeReports(entry, in: &parent)
                    continue
                }
                var branch = Rollup()
                includeReports(entry, in: &branch)
                if hasChildren {
                    visit(depth: depth + 1, parent: &branch)
                    rollups[entry.id] = branch
                }
                if entry.work.isRepository, !branch.hasExecution, unreportedMachines.isEmpty,
                   let records = registrations[entry.id], records.allSatisfy({ $0.value.standing != .current }) {
                    setAside[entry.id] = records
                }
                parent.include(branch)
            }
        }
        var forest = Rollup()
        visit(depth: 0, parent: &forest)
    }

    func standing(of id: WorkId) -> RecordStanding {
        setAside[id].map(RecordStanding.setAside) ?? .project
    }

    // A pending Attend is evidence even before a Machine reports the write.
    private func setAsideIDs(attended: Set<WorkId>) -> Set<WorkId> {
        var hidden = Set(setAside.keys)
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

    func portfolioRows(_ query: PortfolioQuery, active: WorkId? = nil) -> [PortfolioRow] {
        // Changes of selection inside an expanded branch reuse the same rows.
        let hiddenSelection = query.filtered ? nil : active.flatMap { id in
            branchPath(to: id).last { !query.expanded.contains($0) }
        }
        return memo.portfolio(query, hiddenSelection: hiddenSelection,
                              makeSearchIndex: { WorkSearchIndex(works: sourceWorks) }) { index in
            let hidden = setAsideIDs(attended: query.attended)
            let roots = topLevelIds.filter { query.scope == .allRecords || !hidden.contains($0) }
            let labels = disambiguators(for: roots)
            let matches = query.filtered ? matchingIDs(query, roots: roots, index: index) : nil
            var visible = matches ?? []
            if let matches {
                for id in matches {
                    var next = works[id]?.parentId
                    while let parent = next, visible.insert(parent).inserted { next = works[parent]?.parentId }
                }
            }
            var rows: [PortfolioRow] = []
            rows.reserveCapacity(matches == nil ? roots.count : visible.count)
            func collect(_ id: WorkId, depth: Int) {
                guard matches == nil || visible.contains(id), let work = works[id] else { return }
                let collapsed = matches == nil && rollups[id] != nil && !query.expanded.contains(id)
                let direct = matches?.contains(id) == false ? nil : execution(for: id, machine: query.machine)
                let machine = work.owner?.machineId ?? attendedOwners[id]?.sorted().first ?? direct?.machine
                rows.append(PortfolioRow(
                    work: work, depth: depth, rollup: rollups[id],
                    standing: hidden.contains(id) ? standing(of: id) : .project, disambiguator: labels[id],
                    filtered: matches != nil, collapsed: collapsed, hidesActive: id == hiddenSelection,
                    execution: collapsed ? rollups[id]?.strongestExecution : direct,
                    machine: query.machine ?? machine
                ))
                if !collapsed, let children = childIds[id] {
                    for child in children { collect(child, depth: depth + 1) }
                }
            }
            for root in roots { collect(root, depth: 0) }
            return rows
        }
    }

    /// Called only when a Projects search returns no rows. Count hits, excluding context rows.
    func setAsideMatchCount(_ query: PortfolioQuery) -> Int {
        guard query.scope == .projects, !query.search.isEmpty else { return 0 }
        let hidden = setAsideIDs(attended: query.attended)
        guard !hidden.isEmpty else { return 0 }
        let index = memo.index { WorkSearchIndex(works: sourceWorks) }
        return matchingIDs(query, roots: topLevelIds.filter(hidden.contains), index: index).count
    }

    private func matchingIDs(_ query: PortfolioQuery, roots: [WorkId], index: WorkSearchIndex?) -> Set<WorkId> {
        func collect(_ matcher: WorkSearchIndex.Matcher?) -> Set<WorkId> {
            var matches: Set<WorkId> = []
            func visit(_ id: WorkId, inBranch: Bool, ancestorMatches: Bool) {
                guard let work = works[id] else { return }
                let inBranch = inBranch || query.focusBranch == id
                let titleMatches = ancestorMatches || matcher?.matchesTitleOrShortName(work) == true
                if inBranch, titleMatches || matcher?.matchesID(work) == true, matchesFilter(work, query) {
                    matches.insert(id)
                }
                if let children = childIds[id] {
                    for child in children { visit(child, inBranch: inBranch, ancestorMatches: titleMatches) }
                }
            }
            for root in roots { visit(root, inBranch: query.focusBranch == nil, ancestorMatches: matcher == nil) }
            return matches
        }
        guard let index else { return collect(nil) }
        return index.withMatcher(for: PreparedQuery(query.search)) { collect($0) }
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
