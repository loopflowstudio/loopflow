import Foundation
import Loopflow
import Observation

/// The last Ready report from each registered Machine. The paired server
/// supplies fleet membership and the Ready predicate.
@MainActor @Observable
public final class MobileReadyFeed {
    public private(set) var reports: [String: MachineReport] = [:]
    public private(set) var loaded = false
    public private(set) var failure: String?
    public private(set) var titles: [WorkId: String] = [:]

    @ObservationIgnored private var active: UUID?

    public init() {}

    public func follow(_ client: RemoteMobileClient) async {
        let id = UUID()
        active = id
        failure = nil
        markCached()
        let watch = client.observeReady()
        let workTitles = Task { await followTitles(client, id: id) }
        defer {
            watch.cancel()
            workTitles.cancel()
            if active == id {
                active = nil
                markCached()
            }
        }
        do {
            for try await frame in watch.updates {
                guard !Task.isCancelled, active == id else { return }
                if let reason = frame.unavailable {
                    failure = reason
                    markCached()
                } else if let rows = frame.body {
                    apply(rows)
                }
            }
            if !Task.isCancelled, active == id { failure = "Ready updates ended." }
        } catch {
            if !Task.isCancelled, active == id { failure = machineConnectionMessage(error) }
        }
    }

    private func followTitles(_ client: RemoteMobileClient, id: UUID) async {
        let watch = client.observeWorkTree()
        defer { watch.cancel() }
        do {
            for try await frame in watch.updates {
                guard !Task.isCancelled, active == id else { return }
                if let tree = frame.body {
                    titles = Dictionary(tree.works.map { ($0.id, $0.title) }, uniquingKeysWith: { first, _ in first })
                }
            }
        } catch {
            // Fleet reports still identify Work when planning is unavailable.
        }
    }

    func apply(_ rows: [MachineReading<MachineState>]) {
        reports = MachineReport.merge(rows, holding: reports)
        loaded = true
        failure = nil
    }

    public func markCached() {
        for id in reports.keys where reports[id]?.stateReach.isLive == true {
            reports[id]?.stateReach = .cached(at: nil)
        }
    }

    public func canReply(to target: ReadyCheckpointTarget) -> Bool {
        readyTargets(for: target.work, on: target.machine).contains(where: target.matches)
    }

    public func readyTarget(for work: WorkId) -> ReadyCheckpointTarget? {
        for machine in reports.keys.sorted() {
            if let target = readyTargets(for: work, on: machine).first { return target }
        }
        return nil
    }

    private func readyTargets(for work: WorkId, on machine: String) -> [ReadyCheckpointTarget] {
        guard let report = reports[machine], report.stateReach.isLive,
              let execution = report.state?.works.first(where: { $0.workId == work && $0.status == .waiting })
        else { return [] }
        return execution.checkpoints.compactMap { checkpoint in
            guard checkpoint.addressee == .person, checkpoint.answer == nil else { return nil }
            return ReadyCheckpointTarget(machine: machine, work: work, checkpoint: checkpoint)
        }
    }
}
