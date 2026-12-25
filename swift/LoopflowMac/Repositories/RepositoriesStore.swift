import Foundation
import Loopflow
import Observation

extension Reading where Value: Sendable {
    func refreshed(by read: @Sendable () async throws -> Value) async -> Self {
        do { return .available(try await read()) }
        catch { return failed(error.localizedDescription) }
    }
}

typealias CheckoutReport = WorkTreeProjection.Report<RepositoryRegistration>

struct RepositorySeat: Identifiable {
    let id: WorkId
    let title: String
    let activity: WorkTreeProjection.Rollup
    let usage: RepositoryUsage?
    let registrations: [CheckoutReport]
    let checkout: String?
    let explicitlyAdded: Bool

    private var attention: Int { activity.waiting + activity.stopped }

    static func higherPriority(_ a: Self, _ b: Self) -> Bool {
        if a.attention != b.attention { return a.attention > b.attention }
        for window in [\UsageMultiScale.days7, \.days30] {
            let lhs = a.usage?.series[keyPath: window].totals.totalTokens
            let rhs = b.usage?.series[keyPath: window].totals.totalTokens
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
    let missingSetAside: [WorkTreeProjection.Report<[RepositoryRegistration]>]
    let setAsideTurns: UInt64
    let untracked: [String]
    let checkoutErrors: [PortfolioRepo]

    init(usage: RepositoryUsageSeries, portfolio: Portfolio?, projection: WorkTreeProjection,
         attended: Set<WorkId>, localMachine: String?, order: [WorkId] = [], selected: WorkId? = nil) {
        let projects = projection.portfolioRows(.init(attended: attended))
        let local = localMachine.flatMap { projection.machines[$0]?.state?.repositories }
        func localFirst<T>(_ lhs: WorkTreeProjection.Report<T>, _ rhs: WorkTreeProjection.Report<T>) -> Bool {
            if lhs.machine == localMachine { return rhs.machine != localMachine }
            if rhs.machine == localMachine { return false }
            return (lhs.label, lhs.machine) < (rhs.label, rhs.machine)
        }
        let explicit = Set(portfolio?.repos.filter(\.explicitlyAdded).map(\.path) ?? [])
        var remaining = Dictionary(uniqueKeysWithValues: usage.repositories.map { ($0.repositoryId, $0) })
        var rows = projects.filter(\.work.isRepository).map { row in
            let records = (projection.registrations[row.id] ?? []).sorted(by: localFirst)
            let checkout = records.first { $0.machine == localMachine && $0.value.standing == .current }?.value.path
            let title = row.work.displayName + (row.disambiguator.map { " (\($0))" } ?? "")
            return RepositorySeat(id: row.id, title: title, activity: row.activity,
                                  usage: remaining.removeValue(forKey: row.id), registrations: records,
                                  checkout: checkout, explicitlyAdded: checkout.map(explicit.contains) == true)
        }
        let hidden = projection.setAsideIDs(attended: attended)
        setAside = hidden.count
        let missing = hidden.flatMap { projection.registrations[$0] ?? [] }.filter { $0.value.standing == .checkoutMissing }
        missingSetAside = Dictionary(grouping: missing, by: \.machine).values.map { reports in
            let records = reports.map(\.value).sorted {
                ($0.path, $0.repositoryId.rawValue) < ($1.path, $1.repositoryId.rawValue)
            }
            return reports[0].withValue(records)
        }.sorted(by: localFirst)
        // An explicit missing checkout already has a recovery row in Setup or the footer.
        let missingPaths = Set((local ?? []).filter { $0.standing == .checkoutMissing }.map(\.path))
        checkoutErrors = (portfolio?.repos ?? []).filter { $0.error != nil && !missingPaths.contains($0.path) }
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
        async let catalog = harnesses.refreshed { try await transport.harnessCatalog() }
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

    func removalSentence(for report: CheckoutReport) -> String {
        let projection = work.projection
        let attended = work.attendedWork
        let outcome: String
        if projection.setAsideIDs(attended: attended).contains(report.value.repositoryId) {
            outcome = "This repository stays set aside."
        } else if projection.wouldSetAside(removing: report, attended: attended) {
            outcome = "This card will be set aside."
        } else {
            outcome = "This card stays in Repositories."
        }
        return outcome + " Files and Work history stay."
    }

    func change(_ changes: PortfolioChange...) async {
        curationError = nil
        do { try await apply(changes, on: nil) }
        catch { curationError = error.localizedDescription }
    }

    func change(_ change: PortfolioChange, on report: CheckoutReport) async throws {
        // A picker can remain open while the Machine disconnects or the path changes.
        guard let current = work.projection.registrations[report.value.repositoryId]?.first(where: {
            $0.machine == report.machine
        }), current.cachedAt == nil, current.value == report.value else { return }
        try await apply([change], on: report.machine == work.localMachineId ? nil : report.machine)
    }

    private func apply(_ changes: [PortfolioChange], on machine: String?) async throws {
        guard !changing else { return }
        changing = true
        let local = machine == nil || machine == work.localMachineId
        if local { generation += 1 }
        var failure: Error?
        do {
            for change in changes {
                let result = try await work.transport.changePortfolio(change, on: machine)
                if local { portfolio = .available(result) }
            }
        } catch { failure = error }
        changing = false
        if local { await refresh() }
        if let failure { throw failure }
    }
}
