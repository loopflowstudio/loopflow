import AppKit
import Loopflow
import SwiftUI

struct WorkCompanionPane: View {
    let store: WorkStore
    let selection: WorkPageSelection
    @Bindable var companion: WorkCompanion
    let deck: WorkSessionDeckStore
    var hasSessions = false
    var focused = true
    var didFocus: () -> Void = {}
    var canNote = false
    let open: (WorkCompanionView) -> Void
    var openDeepLink: (@MainActor (URL) -> Void)? = nil

    @State private var memoryRevision = 0
    @Environment(\.interfaceDensity) private var density
    @Environment(\.palette) private var palette

    private var work: Work? {
        if case .work(let id) = selection { return store.projection.work(id) }
        return nil
    }

    var body: some View {
        VStack(spacing: 0) {
            header
            Rectangle().fill(focused ? palette.stageEdge : .clear).frame(height: Mark.hairline)
            if case .changes(let range) = companion.view, let checkout = companion.checkout {
                WorkChangesView(changes: companion.changes, comments: deck.reviewComments(for: checkout.work),
                    sent: deck.transcripts.sentLineNotes(for: checkout.work),
                    canNote: canNote, showBranch: { open(.changes(.branch)) }, openFile: { path in
                        open(.files)
                        companion.files.openFile(path)
                    })
                    .id(checkout)
                    .id(range)
                    .environment(\.extendsDiffSelection, { NSEvent.modifierFlags.contains(.shift) })
                    .environment(\.stateTitleUsesSerif, false)
            } else if companion.view == .files, let checkout = companion.checkout {
                WorkFilesView(browser: companion.files)
                    .id(checkout)
            } else if let request = companion.pageRequest {
                reviewPage(request)
                    .id(request.identity)
                    .environment(\.stateTitleUsesSerif, false)
            } else {
                WorkDetailView(store: store, selection: selection, didFocus: didFocus,
                               memoryRevision: memoryRevision)
            }
        }
    }

    private func reviewPage(_ request: WorkCompanion.PageRequest) -> some View {
        let page = request.identity
        let workspace = store.projection.workspace(.workspace(machineId: page.checkout.machine, id: page.checkout.workspace))
        let remote = page.checkout.machine != store.localMachineId
        return Group {
            if let failure = companion.pageFailure {
                StateView("Review page unavailable", sentence: failure) {
                    Button("Retry", action: companion.reloadPage)
                        .buttonStyle(LoopflowButtonStyle(.neutral))
                }
            } else if let html = companion.reviewHTML {
                let stamped = html.contains(ReviewPageBridge.stamp)
                let bridge = stamped ? TaskHTMLBridge(
                    comments: deck.reviewComments(for: page.checkout.work), path: page.path,
                    localDirectoryOverride: {
                        guard remote else { return nil }
                        guard let repository = workspace?.value.repository else {
                            throw RegistryQueryError("This operation needs a local repository checkout.")
                        }
                        return try await deck.query.repositoryPath(repository.rawValue)
                    }) : nil
                TaskHTMLView(html: html, baseURL: remote ? nil : workspace.map {
                    URL(fileURLWithPath: $0.value.path).appending(path: page.path)
                }, bridge: bridge, onOpenDeepLink: openDeepLink,
                    initialOffset: companion.savedOffset(for: page),
                    onScrollOffsetChange: { companion.noteScroll($0, for: request) })
                    .id(stamped)
            } else {
                ProgressView("Reading review page…").frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .task(id: request) { await companion.readPage(request) }
    }

    private var header: some View {
        HStack(spacing: Spacing.sm) {
            if let checkout = companion.checkout {
                // The view switch selects the surface. The range row selects the comparison.
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: Spacing.xs) {
                        SegmentedSwitch(items: viewItems, selection: companion.view, compact: true) { view in
                            if view != companion.view { open(view) }
                        }
                        WorkReviewPagesPicker(companion: companion, checkout: checkout, open: open)
                    }
                    HStack(spacing: 0) {
                        WorkReviewPagesPicker(companion: companion, checkout: checkout, items: baseItems, open: open)
                        if let page = companion.pageRequest?.identity {
                            Button(action: companion.closePage) {
                                Image(systemName: "xmark")
                            }
                            .buttonStyle(LoopflowButtonStyle(.quiet))
                            .accessibilityLabel("Close \(page.title)")
                            .help("Close \(page.title)")
                        }
                    }
                }
                .id(checkout)
            }
            Spacer(minLength: 0)
            HStack(spacing: Spacing.xs) {
                if let work {
                    let attended = store.isAttended(work.id)
                    Button(attended ? "Unattend" : "Attend") {
                        if attended { store.unattend(work.id) } else { store.attend(work.id) }
                    }
                    .buttonStyle(LoopflowButtonStyle(.quiet))
                    .fixedSize()
                    .disabled(!store.canSetAttended(work.id))
                    .help(attended ? store.unattendHelp(work.id) : "Attend")
                    if let repository = work.isRepository
                        ? work : store.projection.ancestors(of: work.id).first(where: \.isRepository) {
                        WorkMemoryButton(work: work, repository: repository.id, query: deck.query) {
                            memoryRevision += 1
                        }
                    }
                }
                if hasSessions {
                    Menu {
                        WorkPageLayoutPicker(layout: $companion.layout)
                    } label: {
                        Image(systemName: "ellipsis")
                            .font(Typography.meta)
                            .foregroundStyle(palette.textSecondary)
                            .frame(width: HitTarget.minimum, height: HitTarget.minimum)
                    }
                    .menuStyle(.button)
                    .buttonStyle(LoopflowButtonStyle(.quiet))
                    .menuIndicator(.hidden)
                    .fixedSize()
                    .accessibilityLabel("Page layout")
                }
            }
            .layoutPriority(1)
        }
        .padding(.horizontal, Spacing.sm)
        .frame(height: density.stripHeight)
    }

    private var viewItems: [SegmentedSwitch<WorkCompanionView>.Item] {
        var items = baseItems
        if let page = companion.pageRequest?.identity {
            items.append(.init(companion.view, page.title, close: companion.closePage))
        }
        return items
    }

    private var baseItems: [SegmentedSwitch<WorkCompanionView>.Item] {
        [.init(.page, "Page"), .init(.changes(companion.changes.range), "Changes"), .init(.files, "Files")]
    }
}

private struct WorkReviewPagesPicker: View {
    let companion: WorkCompanion
    let checkout: WorkCheckout
    var items: [SegmentedSwitch<WorkCompanionView>.Item] = []
    let open: (WorkCompanionView) -> Void

    @State private var presented = false
    @State private var attempt = 0
    @Environment(\.palette) private var palette

    private var title: String {
        guard !items.isEmpty else { return "Review pages" }
        switch companion.view {
        case .page: return "Page"
        case .changes: return "Changes"
        case .files: return "Files"
        case .reviewPage: return "Review"
        }
    }

    var body: some View {
        Button { presented.toggle() } label: {
            HStack(spacing: Spacing.xs) {
                Text(title)
                Image(systemName: "chevron.down").foregroundStyle(palette.textTertiary)
            }
        }
        .buttonStyle(LoopflowButtonStyle(.quiet))
        .fixedSize()
        .accessibilityLabel(items.isEmpty ? "Review pages" : "Companion views")
        .popover(isPresented: $presented, arrowEdge: .bottom) {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: Spacing.xs) {
                    if !items.isEmpty {
                        ForEach(items) { item in
                            SidebarRow(title: item.title, selected: companion.view == item.value) {
                                presented = false
                                open(item.value)
                            }
                        }
                        SectionHeading("Review pages").padding(.horizontal, Spacing.sm)
                    }
                    if let failure = companion.availablePages.failure {
                        Text(failure).font(Typography.meta)
                            .foregroundStyle(palette.textSecondary).padding(Spacing.sm)
                        SidebarRow(title: "Retry") { attempt += 1 }
                    } else if let pages = companion.availablePages.current {
                        if pages.isEmpty {
                            Text("No review pages yet.").font(Typography.meta)
                                .foregroundStyle(palette.textSecondary).padding(Spacing.sm)
                        }
                        ForEach(pages, id: \.self) { path in
                            let view = WorkCompanionView.reviewPage(path: path)
                            SidebarRow(title: ReviewPageIdentity(checkout: checkout, path: path).title,
                                       selected: companion.view == view) {
                                presented = false
                                open(view)
                            }
                            .help(path)
                        }
                    } else {
                        ProgressView("Finding review pages…").padding(Spacing.sm)
                    }
                }
                .padding(Spacing.xs)
            }
            .frame(width: 280)
            .frame(minHeight: HitTarget.minimum, maxHeight: 320)
            .defaultScrollAnchor(.top)
            .task(id: attempt) { await companion.discoverPages(for: checkout) }
        }
    }
}
