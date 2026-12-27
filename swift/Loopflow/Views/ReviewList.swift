import LoopflowDesign
import SwiftUI

public struct ReviewPageItem: Identifiable, Sendable {
    public let address: WorkspaceAddress
    public let path: String
    public let work: WorkId
    public let title: String
    public let branch: String
    public let modified: UnixSeconds?
    public var waiting: Bool

    public var id: ViewAddress.Target {
        .page(machineId: address.machine, workspace: address.workspace, path: path)
    }

    public init(address: WorkspaceAddress, path: String, work: WorkId, title: String,
                branch: String, modified: UnixSeconds?, waiting: Bool) {
        self.address = address
        self.path = path
        self.work = work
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
    public let row: LandedRow
    public let parent: String?
    public let proofMachine: String?
    public let retainedPages: [ViewAddress.Target]
    public internal(set) var mergeCommit: String?
    public var followUps: [FollowUp]

    public var id: WorkId { row.workId }
    public var target: ViewAddress.Target { .landed(work: id) }
    var metadata: [String] { ["#\(row.number)", time, parent].compactMap { $0 } }

    private var time: String? {
        guard row.landedAt.rawValue > 0 else { return nil }
        let date = row.landedAt.date
        return Calendar.current.isDateInToday(date)
            ? date.formatted(date: .omitted, time: .shortened)
            : date.formatted(date: .abbreviated, time: .omitted)
    }

    public init(row: LandedRow, parent: String?, proofMachine: String?, mergeCommit: String?,
                retainedPages: [ViewAddress.Target], followUps: [FollowUp]) {
        self.row = row
        self.parent = parent
        self.proofMachine = proofMachine
        self.mergeCommit = mergeCommit
        self.retainedPages = retainedPages
        self.followUps = followUps
    }
}

public struct ReviewGroups {
    public var openMerged: [ReviewLanding] = []
    public var landed: [ReviewLanding] = []
}

extension Array where Element == ReviewLanding {
    public func grouped(completed: Set<WorkId>, next: WorkId?) -> ReviewGroups {
        // The server sends two sorted runs. Merge confirmed completions from
        // the open prefix into the loaded landings without sorting either run.
        var groups = ReviewGroups()
        var moved: ArraySlice<ReviewLanding> = []
        for item in self {
            if item.row.open {
                if completed.contains(item.id) {
                    moved.append(item)
                } else {
                    groups.openMerged.append(item)
                }
                continue
            }
            while let first = moved.first,
                  (first.row.landedAt.rawValue, first.id.rawValue) > (item.row.landedAt.rawValue, item.id.rawValue) {
                groups.landed.append(moved.removeFirst())
            }
            groups.landed.append(item)
        }
        // Older completions stay in the detail lookup until their page loads.
        if next == nil { groups.landed.append(contentsOf: moved) }
        return groups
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
                        SidebarRow(title: filename,
                                   subtitle: MetaLine.plainText([page.title, machine, page.branch]),
                                   selected: page.id == selected, action: { select(page.id) }, trailing: {
                            if page.waiting { StatusDot(.filled(.warning)).accessibilityLabel("Waiting") }
                        })
                        .accessibilityLabel(filename)
                        .accessibilityValue(MetaLine.plainText([page.waiting ? "Waiting" : nil, page.title, machine, page.branch]))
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
                   selected: item.target == selected || selected.map { item.retainedPages.contains($0) } == true,
                   action: { select(item.target) }, actions: actions)
    }
}
