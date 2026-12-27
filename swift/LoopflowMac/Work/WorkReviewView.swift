import Loopflow
import LoopflowDesign
import SwiftUI

struct WorkReviewView: View {
    let window: WorkWindow
    let work: WorkId
    let target: ViewAddress.Target
    private var store: WorkStore { window.store }
    @State private var review = ReviewContents()
    @State private var loading = true
    @State private var request = Request()
    @State private var pageAttempt = 0

    private struct Request: Equatable {
        var after: WorkId?
        var attempt = 0
    }

    var body: some View {
        let reach = store.machines.mapValues { $0.stateReach.isLive }
        let checkpoints = store.projection.reviewCheckpoints(in: work)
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
            } else if review.pages.isEmpty && review.landed.isEmpty && target == .review {
                if review.unavailableMachines.isEmpty {
                    let name = store.projection.title(for: .work(work))
                    StateView("Nothing to review yet", sentence: "Pages a Run compiles and work that lands under \(name) appear here.")
                }
            } else {
                let groups = review.landed.grouped(completed: window.completed, next: review.next)
                GeometryReader { geometry in
                    columns(groups, width: geometry.size.width)
                }
            }
        }
        .onChange(of: reach) { reload() }
        .onChange(of: store.localMachineId) { reload() }
        .onChange(of: Set(checkpoints.map(\.id))) { reload() }
        .task(id: request) { [request] in
            loading = true
            // The server looks up the cursor's current rank. Completing the
            // last open row can move it past landings we haven't loaded yet.
            var after = request.after
            if let cursor = after, window.completed.contains(cursor),
               let last = review.landed.last, last.id == cursor, last.row.open {
                after = review.landed.last { !window.completed.contains($0.id) }?.id
            }
            let page = await store.review(work, after: after, checkpoints: checkpoints)
            guard !Task.isCancelled else { return }
            review.apply(page, after: request.after)
            loading = false
        }
    }

    @ViewBuilder private func columns(_ groups: ReviewGroups, width: CGFloat) -> some View {
        let count = review.pages.count + groups.openMerged.count + groups.landed.count
        let wide = width >= 720
        let selected = review.selection(target, wide: wide)
        HStack(spacing: 0) {
            if wide || selected == nil {
                ReviewList(pages: review.pages, groups: groups, selected: selected,
                           machineName: store.machineName, select: select, complete: complete,
                           earlier: showEarlier, loading: loading)
                    .frame(width: wide ? min(340, max(260, width / 3)) : nil)
            }
            if wide { Divider() }
            if let selected {
                VStack(alignment: .leading, spacing: Spacing.sm) {
                    if case .retainedPage(_, let owner, _) = selected {
                        Button { select(.landed(work: owner)) } label: {
                            Label("Back to landed Work", systemImage: "chevron.left")
                        }
                        .buttonStyle(LoopflowButtonStyle(.quiet))
                    } else if !wide {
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
                StateView("Choose a page or landed Work")
            }
        }
    }

    private func complete(_ id: WorkId) -> (() -> Void)? {
        guard window.canTriage(.complete, selection: [id]) else { return nil }
        return { Task { await window.triage(.complete, works: [id]) } }
    }

    private var showEarlier: (() -> Void)? {
        review.next.map { cursor in { request = Request(after: cursor, attempt: request.attempt + 1) } }
    }

    private func reload() {
        request = Request(attempt: request.attempt + 1)
        pageAttempt += 1
    }

    private func select(_ target: ViewAddress.Target) {
        window.navigate(to: .init(place: window.canvas, target: target))
    }

    @ViewBuilder private func detail(_ selected: ViewAddress.Target) -> some View {
        if case .retainedPage(let machine, let owner, let path) = selected {
            PageReader(path: path, attempt: $pageAttempt, load: {
                try await store.transport.workReviewPage(owner, path: path, on: machine).html
            }) { _, html in
                TaskHTMLView(html: html, baseURL: nil) { url in
                    window.openDeepLink(url, using: window.deck.query)
                }
            }
            .id(selected)
        } else if case .page(let machine, let id, let path) = selected {
            let files = id.map { WorkspaceAddress(workspace: $0, machine: machine) }
            let workspace = files.flatMap { store.projection.workspace($0.place)?.value }
            let listed = review.pages.first { $0.id == selected }
            if let files, let owner = listed?.work ?? linkedOwner(workspace, path: path) {
                reader(files, workspace: workspace, path: path, owner: owner).id(selected)
            } else {
                unavailable("This page is no longer available")
            }
        } else if let item = review.landed.first(where: { $0.target == selected }) {
            LandedDetail(item: item, machineName: store.machineName, select: select, readPr: {
                try await store.transport.workReviewPr(item.id, on: item.proofMachine)
            }, proof: {
                try await store.transport.workProof(item.id, on: item.proofMachine)
            }, open: { id in
                window.navigate(to: .init(place: .work(id)))
            }, file: { submission in
                let receipt = try await store.transport.fileFollowUp(submission)
                review.record(submission, receipt: receipt)
                window.revealChildren(of: submission.parent)
            })
            .id(item.id)
            .id(item.row.number)
        } else if case .landed = selected, let showEarlier {
            StateView("This Work may be on an earlier page") {
                Button("Show earlier", action: showEarlier).disabled(loading)
            }
        } else {
            unavailable("This Work is no longer available")
        }
    }

    private func unavailable(_ message: String) -> some View {
        StateView(message) {
            Button("Back to Review") { select(.review) }
        }
    }

    // Direct links can name files outside the bounded scratch walk.
    private func linkedOwner(_ workspace: Workspace?, path: String) -> WorkId? {
        guard let workspace, workspace.endedAt == nil, let owner = workspace.workId,
              !TaskFileInventory.compiledPages([path]).isEmpty,
              store.projection.includes(owner, under: work) else { return nil }
        return owner
    }

    static func baseURL(machine: String, local: String?, directory: String, path: String) -> URL? {
        guard machine == local, directory.hasPrefix("/") else { return nil }
        return URL(fileURLWithPath: directory).appending(path: path)
    }

    private func reader(_ files: WorkspaceAddress, workspace: Workspace?, path: String, owner: WorkId) -> some View {
        let query = window.deck.query
        return PageReader(query: query, address: files, path: path, attempt: $pageAttempt) { path, html in
            let base = workspace.flatMap {
                Self.baseURL(machine: files.machine, local: store.localMachineId, directory: $0.path, path: path)
            }
            let bridge = html.contains(ReviewPageBridge.stamp)
                ? TaskHTMLBridge(comments: window.deck.reviewComments(for: owner), path: path, readImage: {
                    try await query.workspaceFile(files.workspace, machine: files.machine, path: $0)
                }, localDirectoryOverride: {
                    if base != nil { return nil }
                    guard let workspace else { throw RegistryQueryError("Workspace unavailable") }
                    return try await query.repositoryPath(workspace.repository.rawValue)
                }) : nil
            TaskHTMLView(html: html, baseURL: base, bridge: bridge) { url in
                window.openDeepLink(url, using: query)
            }
        }
    }
}
