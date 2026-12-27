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

    mutating func apply(_ window: Self, after cursor: WorkId?) {
        guard window.hasAnswer else {
            unavailableMachines = window.unavailableMachines
            return
        }
        let previous = landed
        self = window
        if cursor != nil {
            var seen = Set(previous.map(\.id))
            landed = previous + window.landed.filter { seen.insert($0.id).inserted }
        }
    }
}

extension WorkStore {
    func review(_ work: WorkId, after: WorkId?) async -> ReviewContents {
        let local = localMachineId
        let ids = machines.keys.sorted()
        let replies = await withTaskGroup(of: (String, WorkReview?).self) { group in
            for id in ids where isLive(id) {
                group.addTask { [transport] in
                    let response = try? await transport.workReview(work, after: after, on: id)
                    return (id, response)
                }
            }
            var reports: [String: WorkReview] = [:]
            for await (id, answer) in group { reports[id] = answer }
            return reports
        }

        var result = ReviewContents()
        result.unavailableMachines = ids.filter { replies[$0] == nil }
        let order = ids.filter { $0 == local } + ids.filter { $0 != local }
        let reports = order.compactMap { id in
            replies[id].map { (machine: id, review: $0) }
        }
        guard let primary = reports.first?.review else { return result }
        result.hasAnswer = true
        result.pages = projection.reviewPages(work, reports: reports)
        result.next = primary.landedNext

        // The primary Machine owns the window. Other Machines can supply
        // details for the same PR without moving it across the cursor.
        let details = Dictionary(grouping: reports.flatMap { machine, report in
            report.landed.map { (machine: machine, row: $0) }
        }, by: \.row.workId)
        let links = Dictionary(grouping: reports.flatMap(\.review.followUps), by: \.follows)
        result.landed = primary.landed.map { synced in
            let matches = details[synced.workId, default: []].filter { $0.row.number == synced.number }
            let body = matches.first { $0.row.body != nil }
            var seen = Set<WorkId>()
            return ReviewLanding(row: body?.row ?? synced,
                                 parent: synced.parentId.flatMap(projection.work)?.displayName,
                                 proofMachine: body?.machine ?? local,
                                 mergeCommit: matches.lazy.compactMap(\.row.mergeCommit).first,
                                 followUps: links[synced.workId, default: []].filter { seen.insert($0.workId).inserted })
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
