import Foundation

public struct ReviewContents: Sendable {
    public struct Unavailable: Equatable, Sendable {
        public let machine: String
        public let name: String
        public let failed: Bool
    }

    public init() {}

    public private(set) var pages: [ReviewPageItem] = []
    public private(set) var landed: [ReviewLanding] = []
    public private(set) var next: LandedRow?
    public private(set) var unavailable: [Unavailable] = []
    public private(set) var hasAnswer = false

    public func selection(_ target: ViewAddress.Target, wide: Bool) -> ViewAddress.Target? {
        switch target {
        case .review:
            guard wide else { return nil }
            if let page = pages.first { return page.id }
            // Opening the list alone must never trigger a GitHub read.
            guard let first = landed.first, first.row.summary != nil else { return nil }
            return first.target
        case .page(let machine, nil, let path, let fragment):
            let matches = pages.filter { $0.address.machine == machine && $0.path == path }
            guard matches.count <= 1 else { return nil }
            return .page(machineId: machine, workspace: matches.first?.address.workspace, path: path, fragment: fragment)
        default: return target
        }
    }

    // work.ls refreshes the sidebar. Apply the confirmed link in place so
    // filing against an older landing never resets the list or its cursor.
    public mutating func record(_ submission: FollowUpSubmission, receipt: TaskCreateReceipt) {
        let link = FollowUp(submission: submission, task: receipt.task)
        guard let index = landed.firstIndex(where: { $0.id == link.follows }),
              !landed[index].followUps.contains(where: { $0.workId == link.workId }) else { return }
        landed[index].followUps.append(link)
    }

    public mutating func apply(_ window: Self, appending: Bool) {
        // Only an answer or departure replaces a Machine's last page list.
        let silent = Set(window.unavailable.map(\.machine))
        let kept = silent.isEmpty ? [] : pages.filter { silent.contains($0.address.machine) }
        unavailable = window.unavailable
        pages = window.pages
        if !kept.isEmpty {
            pages += kept
            pages.sort { $0.comesBefore($1) }
        }

        guard window.hasAnswer else { return }
        hasAnswer = true
        next = window.next
        if appending {
            var seen = Set(landed.map(\.id))
            landed += window.landed.filter { seen.insert($0.id).inserted }
        } else {
            landed = window.landed
        }
    }

    @MainActor
    public static func load(machines: [String: MachineReport], local: String?,
                            checkpoints: [ReviewPageItem], parentName: (WorkId) -> String?,
                            read: @escaping @Sendable (String) async throws -> WorkReview) async -> Self {
        let fleet = machines.sorted { $0.key < $1.key }
        let replies = await withTaskGroup(of: (String, WorkReview?).self) { group in
            for (id, report) in fleet where report.stateReach.isLive {
                group.addTask {
                    (id, try? await read(id))
                }
            }
            var reports: [String: WorkReview] = [:]
            for await (id, answer) in group { reports[id] = answer }
            return reports
        }

        var result = ReviewContents()
        result.unavailable = fleet.compactMap { id, report in
            guard replies[id] == nil else { return nil }
            // machines.state uses the ID as the label for an unnamed peer.
            let name = report.label == id ? "another Machine" : report.label
            return Unavailable(machine: id, name: name, failed: report.stateReach.isLive)
        }
        let ids = fleet.map(\.key)
        let order = ids.filter { $0 == local } + ids.filter { $0 != local }
        let reports = order.compactMap { id in
            replies[id].map { (machine: id, review: $0) }
        }
        guard let (machine, primary) = reports.first else { return result }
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
                row.pages.map { ReviewLanding.RetainedPage(machine: machine, work: row.workId, path: $0.path, title: $0.title) }
            }
            var seen = Set<WorkId>()
            return ReviewLanding(row: LandedRow(synced: synced, detail: body?.row),
                                 parent: synced.parentId.flatMap(parentName),
                                 proofMachine: body?.machine ?? machine,
                                 mergeCommit: matches.lazy.compactMap(\.row.mergeCommit).first,
                                 retainedPages: retained,
                                 followUps: links[synced.workId, default: []].filter { seen.insert($0.workId).inserted })
        }
        return result
    }

    private static func reviewPages(_ replies: [String: WorkReview], checkpoints: [ReviewPageItem]) -> [ReviewPageItem] {
        var pages: [ViewAddress.Target: ReviewPageItem] = [:]
        for (machine, report) in replies {
            for row in report.pages {
                let item = ReviewPageItem(address: .init(workspace: row.workspaceId, machine: machine),
                                          path: row.path, work: row.workId, workTitle: row.workTitle, title: row.title,
                                          branch: row.workspaceBranch, modified: row.modifiedAt)
                pages[item.id] = item
            }
        }

        // A checkpoint can name a page beyond the bounded scratch walk.
        for pointer in checkpoints where replies[pointer.address.machine] != nil {
            if pages[pointer.id] == nil { pages[pointer.id] = pointer }
        }
        return pages.values.sorted { $0.comesBefore($1) }
    }
}

extension WorkExecution {
    public func reviewPage(for checkpoint: Checkpoint) -> (workspace: Workspace, path: String)? {
        guard checkpoint.answer == nil, let path = checkpoint.pagePath, ReviewPageItem.isCompiledPath(path),
              let workspace = workspaces.first(where: { $0.endedAt == nil && $0.primaryRunId == checkpoint.runId })
        else { return nil }
        return (workspace, path)
    }
}

public struct ReviewCheckpoints: Sendable {
    public private(set) var pages: [ReviewPageItem] = []
    public private(set) var waiting: Set<ViewAddress.Target> = []
    public var listed: Set<ViewAddress.Target> { Set(pages.map(\.id)) }

    public init() {}

    public mutating func add(from execution: WorkExecution, machine: String, title: String?) {
        let waitingIds = Set(execution.waitingStops(on: machine).map(\.checkpoint.stopId))
        for checkpoint in execution.checkpoints {
            guard let (workspace, path) = execution.reviewPage(for: checkpoint) else { continue }
            let item = ReviewPageItem(
                address: .init(workspace: workspace.id, machine: machine), path: path, work: execution.workId,
                workTitle: title ?? workspace.branch, title: nil, branch: workspace.branch, modified: nil)
            pages.append(item)
            if waitingIds.contains(checkpoint.stopId) { waiting.insert(item.id) }
        }
    }
}
