import Foundation
import Loopflow
import Observation

extension Reading where Value: Sendable {
    func refreshed(by read: @Sendable () async throws -> Value) async -> Self {
        do { return .available(try await read()) }
        catch { return failed(error.localizedDescription) }
    }
}

struct RepositorySeat: Identifiable {
    let id: WorkId
    let title: String
    let activity: WorkTreeProjection.Rollup
    let usage: RepositoryUsage?
    let registration: RepositoryRegistration?
    let explicitlyAdded: Bool

    var checkout: String? { registration?.standing == .current ? registration?.path : nil }

    enum Membership: Equatable {
        case noCheckout
        case folder
        case removable(String)
        case retained(String)
    }

    func membership(in mode: PortfolioMode) -> Membership {
        if mode == .manual, let registration, registration.standing == .notSelected {
            return .retained(registration.sentence)
        }
        guard let checkout, let registration else { return .noCheckout }
        if mode == .folder { return .folder }
        return explicitlyAdded ? .removable(checkout) : .retained(registration.sentence)
    }

    private var attention: Int { activity.waiting + activity.stopped }

    static func higherPriority(_ a: Self, _ b: Self) -> Bool {
        if a.attention != b.attention { return a.attention > b.attention }
        for window in [UsageWindow.days7, .days30] {
            let lhs = a.usage.map { window.scale($0.series) }?.totals.totalTokens
            let rhs = b.usage.map { window.scale($0.series) }?.totals.totalTokens
            if lhs != rhs {
                guard let lhs, let rhs else { return lhs != nil }
                return lhs > rhs
            }
        }
        return a.title.localizedStandardCompare(b.title) == .orderedAscending
    }
}

struct RepositoryStage {
    let seats: [RepositorySeat]
    let setAside: Int
    let setAsideTurns: UInt64
    let untracked: [String]

    init(usage: RepositoryUsageSeries, portfolio: Portfolio?, projection: WorkTreeProjection,
         attended: Set<WorkId>, localMachine: String?, order: [WorkId] = [], selected: WorkId? = nil) {
        let projects = projection.projects(attended: attended)
        let labels = projection.disambiguators(for: projects)
        let local = localMachine.flatMap { projection.machines[$0]?.state?.repositories }
        let registrations = Dictionary(grouping: local ?? [], by: \.repositoryId)
        let explicit = Set(portfolio?.repos.filter(\.explicitlyAdded).map(\.path) ?? [])
        var remaining = Dictionary(uniqueKeysWithValues: usage.repositories.map { ($0.repositoryId, $0) })
        var rows = projects.compactMap { id -> RepositorySeat? in
            guard let work = projection.work(id), work.isRepository else { return nil }
            let records = registrations[id]
            let record = records?.first { $0.standing == .current } ?? records?.first
            return RepositorySeat(id: id, title: work.displayName + (labels[id].map { " (\($0))" } ?? ""),
                                  activity: projection.projectActivity(id), usage: remaining.removeValue(forKey: id),
                                  registration: record, explicitlyAdded: record.map { explicit.contains($0.path) } == true)
        }
        setAside = projection.setAsideCount(attended: attended)
        setAsideTurns = remaining.values.reduce(0) { $0 + $1.series.days30.totals.turns }
        if let local, let portfolio, portfolio.mode == .folder {
            let known = Set(local.map(\.path))
            untracked = portfolio.repos.filter {
                !$0.explicitlyAdded && $0.error == nil && !known.contains($0.path)
            }.map(\.path)
        } else {
            untracked = []
        }

        // Keep existing slots through live updates. New projects follow the settled cards.
        let positions = Dictionary(uniqueKeysWithValues: order.enumerated().map { ($1, $0) })
        rows.sort { a, b in
            if positions[a.id] != positions[b.id] {
                return (positions[a.id] ?? .max) < (positions[b.id] ?? .max)
            }
            return RepositorySeat.higherPriority(a, b)
        }
        if order.isEmpty {
            let busiest = rows.max {
                ($0.usage?.series.hours24.totals.totalTokens ?? 0) < ($1.usage?.series.hours24.totals.totalTokens ?? 0)
            }
            let focus = selected ?? busiest?.id
            if let index = rows.firstIndex(where: { $0.id == focus }) {
                rows.insert(rows.remove(at: index), at: 0)
            }
        }
        seats = rows
    }

    func notes(_ usage: RepositoryUsageSeries, machineName: (String) -> String) -> [String] {
        func turns(_ n: UInt64) -> String { "\(n.formatted()) \(n == 1 ? "turn" : "turns")" }
        var notes = usage.machines.compactMap { machine -> String? in
            let name = machineName(machine.machineId)
            switch machine.status {
            case .complete: return nil
            case .hourlyMissing:
                let omitted = machine.missingHourlyTurns == 1 ? "that turn" : "those turns"
                return "\(name) has no hourly detail for \(turns(machine.missingHourlyTurns)) this week. The 24-hour and week graphs omit \(omitted)."
            case .neverReported: return "\(name) has never reported usage."
            }
        }
        if let error = usage.syncError { notes.append(error) }
        let count = usage.unattributed.days30.totals.turns
        if count > 0 { notes.append("\(turns(count)) this month \(count == 1 ? "belongs" : "belong") to no repository.") }
        if setAsideTurns > 0 { notes.append("\(turns(setAsideTurns)) this month came from set-aside repositories.") }
        return notes
    }
}

@MainActor @Observable
final class RepositoriesStore {
    let work: WorkStore
    private(set) var usage = Reading<RepositoryUsageSeries>.loading
    private(set) var portfolio = Reading<Portfolio>.loading
    private(set) var harnesses = Reading<HarnessCatalog>.loading
    var settings: RepositorySettings?
    var expandedReply: WaitingStop.ID?
    private(set) var continuing: Set<WorkId> = []
    private(set) var changing = false
    var curationError: String?
    private(set) var order: [WorkId] = []
    var window = UsageWindow.hours24
    @ObservationIgnored private var generation = 0

    init(work: WorkStore) { self.work = work }

    func stage(_ series: RepositoryUsageSeries, resettle: Bool = false) -> RepositoryStage {
        RepositoryStage(usage: series, portfolio: portfolio.current, projection: work.projection,
                        attended: work.attendedWork, localMachine: work.localMachineId,
                        order: resettle ? [] : order, selected: order.first)
    }

    func settle(_ ids: [WorkId]) {
        if order.first != ids.first { expandedReply = nil }
        if order != ids { order = ids }
    }

    func swap(_ id: WorkId) {
        guard let index = order.firstIndex(of: id) else { return }
        expandedReply = nil
        order.swapAt(0, index)
    }

    func refresh() async {
        guard !changing else { return }
        generation += 1
        let request = generation
        let now = UnixSeconds(rawValue: Int64(Date().timeIntervalSince1970))
        let transport = work.transport
        async let series = usage.refreshed { try await transport.repositoryUsage(asOf: now) }
        async let membership = portfolio.refreshed { try await transport.portfolio() }
        async let catalog = harnesses.refreshed { try await transport.harnessCatalog(refresh: false) }
        let next = await series
        guard request == generation, !Task.isCancelled else { return }
        if let current = next.current { settle(stage(current, resettle: true).seats.map(\.id)) }
        usage = next

        let selection = await membership
        guard request == generation, !Task.isCancelled else { return }
        portfolio = selection

        let options = await catalog
        guard request == generation, !Task.isCancelled else { return }
        harnesses = options
    }

    func useManualList(_ stage: RepositoryStage) async {
        let paths = Set(stage.seats.compactMap(\.checkout)).sorted()
        await change(.add(paths: paths), .manual)
    }

    func resume(_ report: WorkTreeProjection.Report<WorkExecution>) async {
        let id = report.value.workId
        guard let current = work.projection.stoppedExecution(for: id),
              current.machine == report.machine, current.value.primaryRun == report.value.primaryRun,
              current.value.resumeTitle != nil, continuing.insert(id).inserted else { return }
        defer { continuing.remove(id) }
        do {
            try await work.transport.continueRun(id, on: report.machine)
        } catch {
            work.notices.post(Notice(error.localizedDescription))
        }
    }

    func change(_ changes: PortfolioChange...) async {
        guard !changing else { return }
        generation += 1
        changing = true
        curationError = nil
        do {
            for change in changes {
                let next = try await work.transport.changePortfolio(change, requestID: UUID().uuidString)
                portfolio = .available(next)
            }
        } catch {
            curationError = error.localizedDescription
        }
        changing = false
        await refresh()
    }
}
