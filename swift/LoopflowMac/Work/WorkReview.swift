import Foundation
import Loopflow

struct ReviewContents {
    var pages: [ReviewPageItem] = []
    var landed: [ReviewLanding] = []
    var next: WorkId?
    var unavailableMachines: [String] = []
    var hasAnswer = false

    func selection(_ target: ViewAddress.Target, wide: Bool) -> ViewAddress.Target? {
        switch target {
        case .review:
            return wide ? pages.first?.id ?? landed.first?.target : nil
        case .page(let machine, nil, let path):
            let matches = pages.filter { $0.address.machine == machine && $0.path == path }
            return matches.count > 1 ? nil : matches.first?.id ?? target
        default: return target
        }
    }

    // work.ls refreshes the sidebar. Apply the confirmed link in place so
    // filing against an older landing never resets the list or its cursor.
    mutating func record(_ submission: FollowUpSubmission, receipt: TaskCreateReceipt) {
        let link = FollowUp(submission: submission, task: receipt.task)
        guard let index = landed.firstIndex(where: { $0.id == link.follows }),
              !landed[index].followUps.contains(where: { $0.workId == link.workId }) else { return }
        landed[index].followUps.append(link)
    }

    mutating func append(_ window: Self) {
        unavailableMachines = window.unavailableMachines
        guard window.hasAnswer else { return }
        pages = window.pages
        var seen = Set(landed.map(\.id))
        landed.append(contentsOf: window.landed.filter { seen.insert($0.id).inserted })
        next = window.next
    }
}

extension WorkStore {
    func review(_ work: WorkId, after: WorkId?) async -> ReviewContents {
        let local = localMachineId
        let ids = machines.keys.sorted()
        let live = ids.filter(isLive)
        let replies = await withTaskGroup(of: (String, WorkReview?).self) { group in
            for id in live {
                group.addTask { [transport] in
                    let response = try? await transport.workReview(work, limit: nil, after: after, on: id)
                    return (id, response)
                }
            }
            var reports: [String: WorkReview] = [:]
            for await (id, answer) in group { reports[id] = answer }
            return reports
        }

        var result = ReviewContents()
        result.unavailableMachines = ids.filter { replies[$0] == nil }
        let order = live.filter { $0 == local } + live.filter { $0 != local }
        let reports = order.compactMap { id in replies[id].map { (id, $0) } }
        guard let (_, primary) = reports.first else { return result }
        result.hasAnswer = true
        result.pages = projection.reviewPages(work, reports: reports)
        result.next = primary.landedNext

        // Only the primary answer owns the cursor and row order. A more precise
        // merge timestamp from another Machine must never move a row between windows.
        let numbers = Dictionary(uniqueKeysWithValues: primary.landed.map { ($0.workId, $0.number) })
        var bodies: [WorkId: (machine: String, row: LandedRow)] = [:]
        var commits: [WorkId: String] = [:]
        var links: [WorkId: [FollowUp]] = [:]
        var linked: [WorkId: Set<WorkId>] = [:]
        for (machine, report) in reports {
            for row in report.landed where numbers[row.workId] == row.number {
                if row.body != nil, bodies[row.workId] == nil { bodies[row.workId] = (machine, row) }
                if commits[row.workId] == nil { commits[row.workId] = row.mergeCommit }
            }
            for link in report.followUps where linked[link.follows, default: []].insert(link.workId).inserted {
                links[link.follows, default: []].append(link)
            }
        }
        result.landed = primary.landed.map { synced in
            let detail = bodies[synced.workId]
            return ReviewLanding(row: detail?.row ?? synced,
                                 parent: synced.parentId.flatMap(projection.work)?.displayName,
                                 proofMachine: detail?.machine ?? local, mergeCommit: commits[synced.workId],
                                 followUps: links[synced.workId] ?? [])
        }
        return result
    }
}

extension WorkTreeProjection {
    func reviewCheckpoints(in root: WorkId) -> [ReviewPageItem] {
        var pointers: [ReviewPageItem] = []
        for (id, reports) in states {
            for report in reports where report.cachedAt == nil && !report.value.checkpoints.isEmpty {
                guard id == root || ancestors(of: id).contains(where: { $0.id == root }) else { continue }
                let paths = report.value.checkpoints.filter { $0.answer == nil }.compactMap(\.pagePath)
                for path in TaskFileInventory.compiledPages(paths) {
                    for workspace in report.value.workspaces where workspace.endedAt == nil {
                        pointers.append(ReviewPageItem(
                            address: .init(workspace: workspace.id, machine: report.machine), path: path, work: id,
                            title: work(id)?.title ?? workspace.branch, branch: workspace.branch, modified: nil, waiting: true))
                    }
                }
            }
        }
        return pointers
    }

    func reviewPages(_ root: WorkId, reports: [(String, WorkReview)]) -> [ReviewPageItem] {
        var pages: [ViewAddress.Target: ReviewPageItem] = [:]
        let machines = Set(reports.map(\.0))
        for (machine, report) in reports {
            for row in report.pages {
                let item = ReviewPageItem(address: .init(workspace: row.workspaceId, machine: machine),
                                          path: row.path, work: row.workId, title: row.workTitle,
                                          branch: row.workspaceBranch, modified: row.modifiedAt, waiting: false)
                pages[item.id] = item
            }
        }

        // A checkpoint can name a page beyond the bounded scratch walk.
        for pointer in reviewCheckpoints(in: root) where machines.contains(pointer.address.machine) {
            pages[pointer.id, default: pointer].waiting = true
        }
        return pages.values.sorted { a, b in
            let first = a.modified?.rawValue ?? .min
            let second = b.modified?.rawValue ?? .min
            if first != second { return first > second }
            return (a.path, a.address.machine, a.address.workspace.rawValue)
                < (b.path, b.address.machine, b.address.workspace.rawValue)
        }
    }
}
