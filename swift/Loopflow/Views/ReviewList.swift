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

    public static func isCompiledPath(_ path: String) -> Bool {
        path.hasSuffix(".html") && !path.hasSuffix(".page.html")
            && !path.hasPrefix("/") && !path.split(separator: "/").contains("..")
    }

    func comesBefore(_ other: Self) -> Bool {
        let first = modified?.rawValue ?? .min
        let second = other.modified?.rawValue ?? .min
        if first != second { return first > second }
        return (path, address.machine, address.workspace.rawValue)
            < (other.path, other.address.machine, other.address.workspace.rawValue)
    }

    public var id: ViewAddress.Target {
        .page(machineId: address.machine, workspace: address.workspace, path: path)
    }
}

extension LandedRow {
    fileprivate var mergeOrder: (Int64, String) { (landedAt.rawValue, workId.rawValue) }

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
    public static let filesUnavailable = "This Work landed. View files in the PR."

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
    public internal(set) var mergeCommit: String?
    public let retainedPages: [RetainedPage]
    public internal(set) var followUps: [FollowUp]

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
}

public struct ReviewGroups {
    public private(set) var openMerged: [ReviewLanding] = []
    public private(set) var landed: [ReviewLanding] = []
    public let resumeAfter: WorkId?

    public init(_ rows: [ReviewLanding], ended: (WorkId) -> Bool?, next: LandedRow?) {
        var completed: ArraySlice<ReviewLanding> = []
        for item in rows {
            let isEnded = ended(item.id) ?? !item.row.open
            if item.row.open {
                if isEnded { completed.append(item) }
                else { openMerged.append(item) }
                continue
            }
            // Even a reopened row tells us how far the server paged through Landed.
            while let first = completed.first, first.row.mergeOrder > item.row.mergeOrder {
                landed.append(completed.removeFirst())
            }
            if isEnded {
                landed.append(item)
            } else {
                let index = openMerged.firstIndex { item.row.mergeOrder > $0.row.mergeOrder }
                openMerged.insert(item, at: index ?? openMerged.endIndex)
            }
        }

        guard let next else {
            landed.append(contentsOf: completed)
            resumeAfter = nil
            return
        }
        guard !next.open else {
            resumeAfter = openMerged.last?.id
            return
        }
        // A completion can return as the cursor even when its row was already loaded.
        landed.append(contentsOf: completed.prefix { $0.row.mergeOrder >= next.mergeOrder })
        resumeAfter = ended(next.workId) == false
            ? landed.last(where: { !$0.row.open })?.id ?? openMerged.last?.id
            : next.workId
    }
}

public struct ReviewUnavailableCallout: View {
    let sentence: String
    let tone: CalloutTone
    private let retry: () -> Void

    public init(_ unavailable: [ReviewContents.Unavailable], machineName: (String) -> String, retry: @escaping () -> Void) {
        sentence = "Review unavailable on \(unavailable.map { machineName($0.machine) }.formatted())"
        tone = unavailable.contains(where: \.failed) ? .failure : .neutral
        self.retry = retry
    }

    public var body: some View {
        InlineCallout(sentence, detail: "Some pages and PR details may be missing.", tone: tone) {
            Button("Retry", action: retry)
        }
        .padding(Spacing.sm)
    }
}

public struct ReviewList: View {
    private let pages: [ReviewPageItem]
    private let waiting: Set<ViewAddress.Target>
    private let queues: ReviewQueues
    private let groups: ReviewGroups
    private let complete: (WorkId) -> (() -> Void)?
    private let selected: ViewAddress.Target?
    private let machineName: (String) -> String
    private let select: (ViewAddress.Target) -> Void
    private let earlier: (() -> Void)?
    private let loading: Bool

    public init(pages: [ReviewPageItem], waiting: Set<ViewAddress.Target>, queues: ReviewQueues,
                groups: ReviewGroups, selected: ViewAddress.Target?,
                machineName: @escaping (String) -> String, select: @escaping (ViewAddress.Target) -> Void,
                complete: @escaping (WorkId) -> (() -> Void)?, earlier: (() -> Void)?, loading: Bool) {
        self.pages = pages
        self.waiting = waiting
        self.queues = queues
        self.groups = groups
        self.complete = complete
        self.selected = selected?.withoutFragment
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
                        PageRow(page: page, waiting: waiting.contains(page.id), comments: queues[page.work],
                                machine: machineName(page.address.machine), selected: page.id == selected,
                                select: { select(page.id) })
                    }
                }
                if !groups.openMerged.isEmpty {
                    SectionHeading("Open merged", detail: "\(groups.openMerged.count)").padding(Spacing.sm)
                    // LazyVStack reuses rows across both loops by ID. Give the
                    // actionable row a distinct identity so its checkmark stays here.
                    ForEach(groups.openMerged, id: \.target) { item in
                        landingRow(item, showComplete: true)
                    }
                }
                if !groups.landed.isEmpty {
                    SectionHeading("Landed").padding(Spacing.sm)
                    ForEach(groups.landed) { item in
                        landingRow(item, showComplete: false)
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

    private func landingRow(_ item: ReviewLanding, showComplete: Bool) -> some View {
        let isSelected = item.target == selected || item.retainedPages.contains { $0.id == selected }
        return RowChrome(selected: isSelected, select: { select(item.target) }) {
            RowLabel(item.row.title, subtitle: MetaLine.plainText(item.metadata))
        } actions: { _ in
            if showComplete {
                let action = complete(item.id)
                RexIconButton("checkmark", "Complete") { action?() }
                    .disabled(action == nil)
            }
        }
    }
}

private struct PageRow: View {
    let page: ReviewPageItem
    let waiting: Bool
    let comments: ReviewComments
    let machine: String
    let selected: Bool
    let select: () -> Void

    var body: some View {
        let filename = (page.path as NSString).lastPathComponent
        let subtitle = MetaLine.plainText([page.title == nil ? nil : filename, page.workTitle, machine, page.branch])
        let notes = QueuedNotesLine.countLabel(comments.queued(onPage: page.path))
        let value = MetaLine.plainText([notes.map { "\($0) queued" }, waiting ? "Waiting" : nil, subtitle])
        RowChrome(selected: selected, select: select) {
            RowLabel(page.title ?? filename, subtitle: subtitle, trailing: {
                if let notes {
                    MetaText(notes).monospacedDigit().fixedSize().accessibilityHidden(true)
                }
                if waiting { StatusDot(.filled(.warning)) }
            })
            .accessibilityValue(value, isEnabled: notes != nil || waiting)
            .help(MetaLine.plainText([machine, page.branch, page.path]))
        }
    }
}
