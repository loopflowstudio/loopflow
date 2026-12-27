import LoopflowDesign
import SwiftUI

public struct ReviewPageItem: Identifiable, Sendable {
    public let address: WorkspaceAddress
    public let path: String
    public let work: WorkId
    public let workTitle: String
    public let title: String?
    public let branch: String
    public let modified: UnixSeconds?
    public var waiting: Bool

    public var id: ViewAddress.Target {
        .page(machineId: address.machine, workspace: address.workspace, path: path)
    }

    public init(address: WorkspaceAddress, path: String, work: WorkId, workTitle: String, title: String?,
                branch: String, modified: UnixSeconds?, waiting: Bool) {
        self.address = address
        self.path = path
        self.work = work
        self.workTitle = workTitle
        self.title = title
        self.branch = branch
        self.modified = modified
        self.waiting = waiting
    }
}

extension LandedRow {
    public var summary: String? {
        guard let body, !body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        return body
    }

    func summary(using fetched: PrBody?) -> String? {
        if let summary { return summary }
        if case .available(let text) = fetched { return text }
        return brief
    }
}

public struct ReviewLanding: Identifiable, Sendable {
    public struct RetainedPage: Identifiable, Sendable {
        public let machine: String
        public let work: WorkId
        public let path: String
        public let title: String?

        public var id: ViewAddress.Target { .retainedPage(machineId: machine, work: work, path: path) }
    }

    public let row: LandedRow
    public let parent: String?
    public let proofMachine: String?
    public let retainedPages: [RetainedPage]
    public internal(set) var mergeCommit: String?
    public var followUps: [FollowUp]

    public var id: WorkId { row.workId }
    public var target: ViewAddress.Target { .landed(work: id) }
    var metadata: [String] { ["#\(row.number)", time, parent].compactMap { $0 } }

    fileprivate var mergeOrder: (Int64, String) { (row.landedAt.rawValue, id.rawValue) }

    private var time: String? {
        guard row.landedAt.rawValue > 0 else { return nil }
        let date = row.landedAt.date
        return Calendar.current.isDateInToday(date)
            ? date.formatted(date: .omitted, time: .shortened)
            : date.formatted(date: .abbreviated, time: .omitted)
    }

    public init(row: LandedRow, parent: String?, proofMachine: String?, mergeCommit: String?,
                retainedPages: [RetainedPage], followUps: [FollowUp]) {
        self.row = row
        self.parent = parent
        self.proofMachine = proofMachine
        self.mergeCommit = mergeCommit
        self.retainedPages = retainedPages
        self.followUps = followUps
    }
}

public struct ReviewGroups {
    public private(set) var openMerged: [ReviewLanding] = []
    public private(set) var landed: [ReviewLanding] = []
    public let resumeAfter: WorkId?

    public init(_ rows: [ReviewLanding], completed: Set<WorkId>, next: LandedRow?) {
        // Merge confirmed completions from the open prefix into the server's landing order.
        var moved: ArraySlice<ReviewLanding> = []
        for item in rows {
            if item.row.open {
                if completed.contains(item.id) { moved.append(item) }
                else { openMerged.append(item) }
                continue
            }
            while let first = moved.first, first.mergeOrder > item.mergeOrder {
                landed.append(moved.removeFirst())
            }
            landed.append(item)
        }
        // Completing an open cursor changes its server rank. Resume at the last
        // still-open row until the server returns a closed cursor.
        resumeAfter = next?.open == true ? openMerged.last?.id : next?.workId

        if next == nil {
            landed.append(contentsOf: moved)
        } else if let next, !next.open, let end = moved.firstIndex(where: { $0.id == next.workId }) {
            // A previously open row can itself be the end of the newly loaded page.
            landed.append(contentsOf: moved[...end])
        }
    }
}

public struct ReviewList: View {
    private let pages: [ReviewPageItem]
    private let groups: ReviewGroups
    private let complete: (WorkId) -> (() -> Void)?
    private let selected: ViewAddress.Target?
    private let machineName: (String) -> String
    private let select: (ViewAddress.Target) -> Void
    private let earlier: (() -> Void)?
    private let loading: Bool

    public init(pages: [ReviewPageItem], groups: ReviewGroups, selected: ViewAddress.Target?,
                machineName: @escaping (String) -> String, select: @escaping (ViewAddress.Target) -> Void,
                complete: @escaping (WorkId) -> (() -> Void)?, earlier: (() -> Void)?, loading: Bool) {
        self.pages = pages
        self.groups = groups
        self.complete = complete
        self.selected = selected
        self.machineName = machineName
        self.select = select
        self.earlier = earlier
        self.loading = loading
    }

    public var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: Spacing.xs) {
                if !pages.isEmpty {
                    SectionHeading("Review pages").padding(Spacing.sm)
                    ForEach(pages) { page in
                        let machine = machineName(page.address.machine)
                        let filename = (page.path as NSString).lastPathComponent
                        let title = page.title ?? filename
                        let metadata = [page.title == nil ? nil : filename, page.workTitle, machine, page.branch]
                        SidebarRow(title: title, subtitle: MetaLine.plainText(metadata),
                                   selected: page.id == selected, action: { select(page.id) }, trailing: {
                            if page.waiting { StatusDot(.filled(.warning)).accessibilityLabel("Waiting") }
                        })
                        .accessibilityLabel(title)
                        .accessibilityValue(MetaLine.plainText([page.waiting ? "Waiting" : nil] + metadata))
                        .help(MetaLine.plainText([machine, page.branch, page.path]))
                    }
                }
                if !groups.openMerged.isEmpty {
                    SectionHeading("Open merged", detail: "\(groups.openMerged.count)").padding(Spacing.sm)
                    // LazyVStack reuses rows across both loops by ID. Give the
                    // actionable row a distinct identity so its checkmark stays here.
                    ForEach(groups.openMerged, id: \.target) { item in
                        let action = complete(item.id)
                        landing(item) {
                            RexIconButton("checkmark", "Complete") { action?() }
                                .disabled(action == nil)
                                .padding(.trailing, Spacing.xs)
                        }
                    }
                }
                if !groups.landed.isEmpty {
                    SectionHeading("Landed").padding(Spacing.sm)
                    ForEach(groups.landed) { item in
                        landing(item) { EmptyView() }
                    }
                }
                if let earlier {
                    Button("Show earlier", action: earlier)
                        .buttonStyle(LoopflowButtonStyle(.quiet))
                        .disabled(loading)
                }
            }
            .padding(Spacing.sm)
        }
    }

    private func landing(_ item: ReviewLanding, @ViewBuilder actions: @escaping () -> some View) -> some View {
        SidebarRow(title: item.row.title, subtitle: MetaLine.plainText(item.metadata),
                   selected: item.target == selected || item.retainedPages.contains { $0.id == selected },
                   action: { select(item.target) }, actions: actions)
    }
}
