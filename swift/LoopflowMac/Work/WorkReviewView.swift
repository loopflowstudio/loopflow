import Loopflow
import LoopflowDesign
import SwiftUI

struct WorkReviewView: View {
    let store: WorkStore
    let work: WorkId
    let deck: WorkSessionDeckStore
    let target: ViewAddress.Target
    @State private var review = ReviewContents()
    @State private var loading = true
    @State private var after: WorkId?
    @State private var attempt = 0
    @State private var pageAttempt = 0

    private struct Request: Equatable {
        let after: WorkId?
        let attempt: Int
    }

    var body: some View {
        let reach = store.machines.mapValues { $0.stateReach.isLive }
        let pointers = Set(store.projection.reviewCheckpoints(in: work).map(\.id))
        let request = Request(after: after, attempt: attempt)
        VStack(alignment: .leading, spacing: 0) {
            if !review.unavailableMachines.isEmpty {
                let names = review.unavailableMachines.map(store.machineName).formatted()
                InlineCallout("Review unavailable on \(names)", detail: "Some pages and PR details may be missing.") {
                    Button("Retry") {
                        store.retryFleet()
                        reload()
                    }
                }
                .padding(Spacing.sm)
            }
            if !review.hasAnswer {
                if loading { StateView("Loading Review…") }
                else if review.unavailableMachines.isEmpty {
                    StateView("No Machine reports yet") { Button("Retry") { store.retryFleet() } }
                }
            } else if count == 0 && target == .review {
                if review.unavailableMachines.isEmpty {
                    let name = store.projection.title(for: .work(work))
                    StateView("Nothing to review yet", sentence: "Pages a Run compiles and work that lands under \(name) appear here.")
                }
            } else {
                GeometryReader { geometry in
                    columns(width: geometry.size.width)
                }
            }
        }
        .onChange(of: reach) { reload() }
        .onChange(of: store.localMachineId) { reload() }
        .onChange(of: pointers) { reload() }
        .task(id: request) {
            loading = true
            let window = await store.review(work, after: request.after)
            guard !Task.isCancelled else { return }
            if request.after != nil || !window.hasAnswer {
                review.append(window)
            } else {
                review = window
            }
            loading = false
        }
    }

    @ViewBuilder private func columns(width: CGFloat) -> some View {
        let wide = width >= 720
        let selected = review.selection(target, wide: wide)
        HStack(spacing: 0) {
            if wide || selected == nil {
                ReviewList(pages: review.pages, landed: review.landed, selected: selected,
                           machineName: store.machineName, select: select,
                           earlier: review.next.map { id in { after = id } }, loading: loading)
                    .frame(width: wide ? min(340, max(260, width / 3)) : nil)
            }
            if wide { Divider() }
            if let selected {
                VStack(alignment: .leading, spacing: Spacing.sm) {
                    if !wide {
                        Button { select(.review) } label: {
                            Label("All \(count)", systemImage: "chevron.left")
                        }
                        .buttonStyle(LoopflowButtonStyle(.quiet))
                    }
                    detail(selected)
                }
                .padding(Spacing.sm)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            } else if wide {
                StateView("Choose a page")
            }
        }
    }

    private var count: Int { review.pages.count + review.landed.count }

    private func showEarlier() { after = review.next }

    private func reload() {
        after = nil
        attempt += 1
        pageAttempt += 1
    }

    private func select(_ target: ViewAddress.Target) {
        store.navigate(to: .init(place: store.canvas, target: target))
    }

    @ViewBuilder private func detail(_ selected: ViewAddress.Target) -> some View {
        if let page = review.pages.first(where: { $0.id == selected }) ?? linkedPage(selected) {
            reader(page).id(page.id)
        } else if let item = review.landed.first(where: { $0.target == selected }) {
            ScrollView {
                VStack(alignment: .leading, spacing: Spacing.md) {
                    Text(verbatim: item.row.title).font(Typography.textStrong)
                    MetaText("#\(item.row.number)", item.time, item.parent)
                    if let summary = item.row.body ?? item.row.brief { MarkdownBlocks(source: summary) }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(Spacing.sm)
            }.id(item.id)
        } else if case .landed = selected, review.next != nil {
            StateView("This Work may be on an earlier page") {
                Button("Show earlier", action: showEarlier).disabled(loading)
            }
        } else {
            StateView(isPage ? "This page is no longer available" : "This Work is no longer available") {
                Button("Back to Review") { select(.review) }
            }
        }
    }

    // Chat and Workflow can point directly to a compiled file outside the
    // discovery window. Only the addressed Workspace can supply its Work.
    private func linkedPage(_ selected: ViewAddress.Target) -> ReviewPageItem? {
        guard case .page(let machine, let id?, let path) = selected,
              !TaskFileInventory.compiledPages([path]).isEmpty else { return nil }
        let address = WorkspaceAddress(workspace: id, machine: machine)
        guard let workspace = store.projection.workspace(address.place)?.value, workspace.endedAt == nil,
              let owner = workspace.workId,
              owner == work || store.projection.ancestors(of: owner).contains(where: { $0.id == work }) else { return nil }
        return ReviewPageItem(address: address, path: path, work: owner,
                              title: store.projection.title(for: .work(owner)), branch: workspace.branch,
                              modified: nil, waiting: false)
    }

    private var isPage: Bool {
        if case .page = target { return true }
        return false
    }

    static func baseURL(machine: String, local: String?, directory: String, path: String) -> URL? {
        guard machine == local, directory.hasPrefix("/") else { return nil }
        return URL(fileURLWithPath: directory).appending(path: path)
    }

    private func reader(_ page: ReviewPageItem) -> some View {
        let files = page.address
        let workspace = store.projection.workspace(files.place)?.value
        let query = deck.query
        return PageReader(query: query, address: files, path: page.path, content: { path, html in
            let base = workspace.flatMap {
                Self.baseURL(machine: files.machine, local: store.localMachineId, directory: $0.path, path: path)
            }
            let bridge = html.contains(ReviewPageBridge.stamp)
                ? TaskHTMLBridge(comments: deck.reviewComments(for: page.work), path: path, localDirectoryOverride: {
                    if base != nil { return nil }
                    guard let workspace else { throw RegistryQueryError("Workspace unavailable") }
                    return try await query.repositoryPath(workspace.repository.rawValue)
                }) : nil
            TaskHTMLView(html: html, baseURL: base, bridge: bridge) { url in
                store.openDeepLink(url, using: query)
            }
        }, attempt: $pageAttempt, listFailure: nil)
    }
}
