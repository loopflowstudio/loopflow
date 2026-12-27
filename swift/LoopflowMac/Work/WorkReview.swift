import Foundation
import Loopflow

struct ReviewContents {
    var pages: [ReviewPageItem] = []
    var landed: [ReviewLanding] = []
    var next: LandedRow?
    var unavailableMachines: [String] = []
    var hasAnswer = false

    func selection(_ target: ViewAddress.Target, wide: Bool) -> ViewAddress.Target? {
        switch target {
        case .review:
            guard wide else { return nil }
            if let page = pages.first { return page.id }
            // Opening the list alone must never trigger a GitHub read.
            guard let first = landed.first, first.row.summary != nil else { return nil }
            return first.target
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

    mutating func apply(_ window: Self, appending: Bool) {
        guard window.hasAnswer else {
            unavailableMachines = window.unavailableMachines
            return
        }
        let previous = landed
        self = window
        if appending {
            var seen = Set(previous.map(\.id))
            landed = previous + window.landed.filter { seen.insert($0.id).inserted }
        }
    }
}

extension WorkStore {
    func review(_ work: WorkId, after: WorkId?, checkpoints: [ReviewPageItem]) async -> ReviewContents {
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
        result.pages = reviewPages(replies, checkpoints: checkpoints)
        // Keep the cursor from this page even if its row already appears in the snapshot.
        result.next = primary.landedNext.flatMap { id in primary.landed.last { $0.workId == id } }

        // The primary Machine owns the window. Other Machines can supply
        // details for the same PR without moving it across the cursor.
        let details = Dictionary(grouping: reports.flatMap { machine, report in
            report.landed.map { (machine: machine, row: $0) }
        }, by: \.row.workId)
        let links = Dictionary(grouping: reports.flatMap(\.review.followUps), by: \.follows)
        result.landed = primary.landed.map { synced in
            let matches = details[synced.workId, default: []].filter { $0.row.number == synced.number }
            let body = matches.first { $0.row.summary != nil }
            let retained = matches.flatMap { machine, row in
                row.pages.map { ViewAddress.Target.retainedPage(machineId: machine, work: row.workId, path: $0.path) }
            }
            var seen = Set<WorkId>()
            return ReviewLanding(row: LandedRow(synced: synced, detail: body?.row),
                                 parent: synced.parentId.flatMap(projection.work)?.displayName,
                                 proofMachine: body?.machine ?? reports.first?.machine,
                                 mergeCommit: matches.lazy.compactMap(\.row.mergeCommit).first,
                                 retainedPages: retained,
                                 followUps: links[synced.workId, default: []].filter { seen.insert($0.workId).inserted })
        }
        return result
    }

    private func reviewPages(_ replies: [String: WorkReview], checkpoints: [ReviewPageItem]) -> [ReviewPageItem] {
        var pages: [ViewAddress.Target: ReviewPageItem] = [:]
        for (machine, report) in replies {
            for row in report.pages {
                let item = ReviewPageItem(address: .init(workspace: row.workspaceId, machine: machine),
                                          path: row.path, work: row.workId, title: row.workTitle,
                                          branch: row.workspaceBranch, modified: row.modifiedAt, waiting: false)
                pages[item.id] = item
            }
        }

        // A checkpoint can name a page beyond the bounded scratch walk.
        for pointer in checkpoints where replies[pointer.address.machine] != nil {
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

extension WorkTreeProjection {
    func reviewCheckpoints(in root: WorkId) -> [ReviewPageItem] {
        var pointers: [ReviewPageItem] = []
        for (id, reports) in states {
            for report in reports where report.cachedAt == nil && !report.value.checkpoints.isEmpty {
                let paths = report.value.checkpoints.compactMap { $0.answer == nil ? $0.pagePath : nil }
                guard !paths.isEmpty, includes(id, under: root) else { continue }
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
}
