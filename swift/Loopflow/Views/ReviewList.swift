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

public struct ReviewList: View {
    private let pages: [ReviewPageItem]
    private let landed: [ReviewLanding]
    private let selected: ViewAddress.Target?
    private let machineName: (String) -> String
    private let select: (ViewAddress.Target) -> Void
    private let earlier: (() -> Void)?
    private let loading: Bool

    public init(pages: [ReviewPageItem], landed: [ReviewLanding], selected: ViewAddress.Target?,
                machineName: @escaping (String) -> String, select: @escaping (ViewAddress.Target) -> Void,
                earlier: (() -> Void)?, loading: Bool) {
        self.pages = pages
        self.landed = landed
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
                if !landed.isEmpty {
                    SectionHeading("Landed").padding(Spacing.sm)
                    ForEach(landed) { item in
                        let facts = MetaLine.plainText(item.metadata)
                        SidebarRow(title: item.row.title, subtitle: facts,
                                   selected: item.target == selected || selected.map { item.retainedPages.contains($0) } == true,
                                   action: { select(item.target) })
                            .accessibilityLabel(item.row.title)
                            .accessibilityValue(facts)
                    }
                    if let earlier {
                        Button("Show earlier", action: earlier)
                            .buttonStyle(LoopflowButtonStyle(.quiet))
                            .disabled(loading)
                    }
                }
            }
            .padding(Spacing.sm)
        }
    }
}
