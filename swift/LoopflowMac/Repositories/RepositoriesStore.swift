import Foundation
import Loopflow
import Observation

extension Reading where Value: Sendable {
    func refreshed(by read: @Sendable () async throws -> Value) async -> Self {
        do { return .available(try await read()) }
        catch { return failed(FailureText(error)) }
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
    let checkoutErrors: [(path: String, failure: FailureText)]

    init(usage: RepositoryUsageSeries, repositories: Repositories?, projection: WorkTreeProjection,
         attended: Set<WorkId>, localMachine: String?, order: [WorkId] = [], selected: WorkId? = nil) {
        let local = localMachine.flatMap { projection.machines[$0]?.state?.repositories }
        func localFirst<T>(_ lhs: WorkTreeProjection.Report<T>, _ rhs: WorkTreeProjection.Report<T>) -> Bool {
            if lhs.machine == localMachine { return rhs.machine != localMachine }
            if rhs.machine == localMachine { return false }
            return (lhs.label, lhs.machine) < (rhs.label, rhs.machine)
        }
        let explicit = Set(repositories?.repos.filter(\.explicitlyAdded).map(\.path) ?? [])
        var remaining = Dictionary(uniqueKeysWithValues: usage.repositories.map { ($0.repositoryId, $0) })
        var rows = projection.portfolioRows(.init(attended: attended)).filter(\.work.isRepository).map { row in
            let records = (projection.registrations[row.id] ?? []).sorted(by: localFirst)
            let checkout = records.first { $0.machine == localMachine && $0.value.standing == .current }?.value.path
            return RepositorySeat(id: row.id, title: row.title, activity: row.activity,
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
        checkoutErrors = (repositories?.repos ?? []).compactMap { repo in
            guard let error = repo.error, !missingPaths.contains(repo.path) else { return nil }
            return (repo.path, .machine(error))
        }
        setAsideTurns = remaining.values.reduce(0) { $0 + $1.series.days30.totals.turns }
        if let local, let repositories, repositories.mode == .folder {
            let known = Set(local.map(\.path)).union(local.flatMap(\.foundAt))
            untracked = repositories.repos.filter {
                !$0.explicitlyAdded && $0.error == nil && !known.contains($0.path)
            }.map(\.path)
        } else {
            untracked = []
        }

        // Keep existing slots through live updates. New repositories follow the settled cards.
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
    let notices = NoticeCenter()
    private(set) var repositories = Reading<Repositories>.loading
    private(set) var harnesses = Reading<HarnessCatalog>.loading
    var settings: RepositorySettings?
    var expandedReply: WaitingStop.ID?
    private(set) var continuing: Set<WorkId> = []
    private(set) var changing = false
    var curationError: FailureText?
    private(set) var order: [WorkId] = []
    var window = UsageWindow.hours24
    @ObservationIgnored private var generation = 0

    init(work: WorkStore) { self.work = work }

    func stage(_ series: RepositoryUsageSeries, resettle: Bool = false) -> RepositoryStage {
        RepositoryStage(usage: series, repositories: repositories.current, projection: work.projection,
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
        let transport = work.transport
        async let membership = repositories.refreshed { try await transport.repositories() }
        async let catalog = harnesses.refreshed { try await transport.harnessCatalog() }
        await work.refreshRepositoryUsage()
        guard request == generation, !Task.isCancelled else { return }
        if let current = work.repositoryUsage.current {
            settle(stage(current, resettle: true).seats.map(\.id))
        }

        let selection = await membership
        guard request == generation, !Task.isCancelled else { return }
        repositories = selection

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
            work.refusals.dismiss(id)
        } catch {
            if !work.refusals.take(error, for: id) {
                notices.post(Notice("Run couldn’t be continued", failure: FailureText(error)))
            }
        }
    }

    func removalSentence(for report: CheckoutReport) -> String {
        let hidden = work.projection.setAsideIDs(attended: work.attendedWork, removing: report)
        let outcome: String
        if !hidden.contains(report.value.repositoryId) {
            outcome = "This card stays in Repositories."
        } else if report.value.standing == .current {
            outcome = "This card will be set aside."
        } else {
            outcome = "This repository stays set aside."
        }
        return outcome + " Files and Work history stay."
    }

    func change(_ changes: RepositoryChange...) async {
        curationError = nil
        do { try await apply(changes, on: nil) }
        catch { curationError = FailureText(error) }
    }

    func change(_ change: RepositoryChange, on report: CheckoutReport) async throws {
        // A picker can remain open while the Machine disconnects or the path changes.
        guard let current = work.projection.registrations[report.value.repositoryId]?.first(where: {
            $0.machine == report.machine
        }), current.cachedAt == nil, current.value == report.value else { return }
        try await apply([change], on: report.machine == work.localMachineId ? nil : report.machine)
    }

    private func apply(_ changes: [RepositoryChange], on machine: String?) async throws {
        guard !changing else { return }
        changing = true
        let local = machine == nil
        if local { generation += 1 }
        var failure: Error?
        do {
            for change in changes {
                let result = try await work.transport.changeRepositories(change, on: machine)
                if local { repositories = .available(result) }
            }
        } catch { failure = error }
        changing = false
        if local { await refresh() }
        if let failure { throw failure }
    }
}
