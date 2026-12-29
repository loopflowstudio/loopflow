import Loopflow
import LoopflowDesign
import LoopflowMobile
import SwiftUI

struct MobileReviewView: View {
    let feed: TaskFeed
    let work: WorkId
    let title: String
    @Binding var target: ViewAddress.Target
    let connectionRetry: Int
    let openWork: (MobileTask) -> Void
    let showChat: () -> Void
    let links: MobileLinks

    @State private var review = ReviewContents()
    @State private var loading = true
    @State private var request = Request()
    @State private var pageAttempt = 0

    private struct Request: Equatable {
        var earlier = false
        var attempt = 0
    }

    private var query: RegistryQuery { feed.client.query }

    var body: some View {
        let tree = feed.tree
        let machines = feed.machines
        let link = feed.currentReadingLink
        let reach = machines.mapValues(\.stateReach.isLive)
        let selected = review.hasAnswer ? review.selection(target, wide: false) : nil
        let readingPage = switch selected {
        case .page, .retainedPage: true
        default: false
        }
        let checkpoints = tree?.reviewCheckpoints(in: work) ?? ReviewCheckpoints()
        let groups = ReviewGroups(review.landed, ended: { feed.row($0)?.ended }, next: review.next)
        VStack(alignment: .leading, spacing: 0) {
            if !readingPage, link != nil, !review.unavailable.isEmpty {
                ReviewUnavailableCallout(review.unavailable, retry: retry)
            }
            if let selected {
                VStack(alignment: .leading, spacing: Spacing.sm) {
                    if case .retainedPage(_, let owner, _) = selected {
                        Button { target = .landed(work: owner) } label: {
                            Label("Back to landed Work", systemImage: "chevron.left")
                        }
                    } else {
                        Button { target = .review } label: {
                            Label("All \(review.pages.count + groups.openMerged.count + groups.landed.count)", systemImage: "chevron.left")
                        }
                    }
                    detail(selected)
                }
                .buttonStyle(LoopflowButtonStyle(.quiet))
                .padding(Spacing.sm)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            } else if review.pages.isEmpty && review.landed.isEmpty {
                emptyState
            } else {
                ReviewList(pages: review.pages, waiting: checkpoints.waiting, queues: feed.reviewQueues,
                           groups: groups, selected: nil, machineName: feed.machineName, select: { target = $0 }, complete: complete,
                           earlier: showEarlier, loading: loading)
                    .refreshable { reload() }
            }
        }
        .onChange(of: reach) { reload() }
        .onChange(of: link) { reload() }
        .onChange(of: connectionRetry) { reload() }
        .onChange(of: checkpoints.listed) { reload() }
        .task(id: request) { [request, query] in
            loading = true
            guard let link, feed.currentReadingLink == link else { return }
            let after = request.earlier ? groups.resumeAfter : nil
            let root = work
            let window = await ReviewContents.load(
                machines: machines, local: feed.client.machineID,
                checkpoints: checkpoints.pages, parentName: { tree?.rows[$0]?.displayName }
            ) { machine in
                try await query.workReview(root, after: after, on: machine)
            }
            guard !Task.isCancelled, feed.currentReadingLink == link else { return }
            review.apply(window, appending: request.earlier)
            loading = false
        }
    }

    @ViewBuilder private var emptyState: some View {
        let awaitingReports = feed.currentReadingLink == nil
        let stillLoading = awaitingReports ? !feed.failed : loading
        if review.hasAnswer, review.unavailable.isEmpty {
            StateView("Nothing to review yet", sentence: "Pages a Run compiles and work that lands under \(title) appear here.")
        } else if feed.pendingChanges.link != .connected {
            StateView("Review unavailable", sentence: "Review opens when the Machine reconnects.") {
                Button("Retry", action: retry)
            }
        } else if stillLoading {
            StateView("Loading Review…")
        } else if awaitingReports || review.unavailable.isEmpty {
            StateView("No Machine reports yet") { Button("Retry", action: retry) }
        }
    }

    private func retry() {
        Task { await feed.refresh() }
        reload()
    }

    private func reload() {
        request = Request(attempt: request.attempt + 1)
        pageAttempt += 1
    }

    private var showEarlier: (() -> Void)? {
        guard review.next != nil else { return nil }
        return { request = Request(earlier: true, attempt: request.attempt + 1) }
    }

    private func complete(_ id: WorkId) -> (() -> Void)? {
        guard feed.pendingChanges.acceptsChanges, let row = feed.row(id), !row.ended, !row.isRepository else { return nil }
        return { feed.complete(row) }
    }

    private func pageAway(_ machine: String) -> PageAway? {
        if feed.currentReadingLink == nil { return .link }
        let report = feed.machines[machine]
        if report?.stateReach.isLive == true { return nil }
        return .machine(report?.label ?? feed.ready.reports[machine]?.label ?? "Another Machine")
    }

    @ViewBuilder func detail(_ selected: ViewAddress.Target) -> some View {
        if case .retainedPage(let machine, let owner, let path) = selected {
            PageReader(path: path, attempt: $pageAttempt, away: pageAway(machine), message: machineConnectionMessage, load: {
                try await query.workReviewPage(owner, path: path, on: machine).html
            }) { path, html in
                MobileReviewPage(html: html, path: path, client: feed.client, interaction: nil,
                                 openLink: landedLinks.open)
            }
            .id(selected)
        } else if case .page(let machine, let workspace, let path, let fragment) = selected {
            let away = pageAway(machine)
            let compiled = ReviewPageItem.isCompiledPath(path)
            if compiled, let workspace {
                let pageID = selected.withoutFragment
                let address = WorkspaceAddress(workspace: workspace, machine: machine)
                let listed = review.pages.first { $0.id == pageID }
                let resolved = listed?.work ?? feed.tree?.reviewOwner(of: address, in: work)
                ReviewPageOwner(resolved: resolved, away: away, retry: retry) { owner in
                    let current = feed.row(work)?.workspace
                    let ownPage = current?.machine == machine && current?.workspace.id == workspace
                    let fileLinks = ownPage ? links
                        : links.withFiles(.unavailable("Open this page’s Work to view files."))
                    let selectPage: (String, String?) -> Void = { nextPath, nextFragment in
                        if nextPath != path, let away = pageAway(machine) {
                            fileLinks.open(.refused(away.refusal))
                            return
                        }
                        target = .page(machineId: machine, workspace: workspace, path: nextPath, fragment: nextFragment)
                    }
                    let comments = feed.reviewQueues[owner]
                    PageReader(query: query, address: address, path: path, attempt: $pageAttempt,
                               away: away, message: machineConnectionMessage) { path, html in
                        MobileReviewPage(html: html, path: path, fragment: fragment, client: feed.client,
                                         interaction: (comments, {
                            try await query.workspaceFile(workspace, machine: machine, path: $0)
                        }), openLink: fileLinks.reviewHandler(openPage: selectPage), fragmentChanged: { live in
                            guard review.selection(target, wide: false)?.withoutFragment == pageID else { return }
                            selectPage(path, live)
                        })
                    }
                    .withQueuedNotes(comments, reviewing: work, owner: owner,
                                     title: feed.workTitle(owner) ?? listed?.workTitle, open: open, showChat: showChat)
                }
                .id(pageID)
            } else {
                unavailablePage(compiled ? away : nil, retry: retry)
            }
        } else if let item = review.landed.first(where: { $0.target == selected }) {
            landedDetail(item)
                .id(item.id)
                .id(item.row.number)
        } else if let showEarlier {
            StateView("This Work may be on an earlier page") {
                Button("Show earlier", action: showEarlier).disabled(loading)
            }
        } else {
            StateView("This Work is no longer available")
        }
    }

    func landedDetail(_ item: ReviewLanding) -> LandedDetail {
        LandedDetail(item: item, machineName: feed.machineName, select: { target = $0 }, readPr: {
            try await query.workReviewPr(item.id, on: item.proofMachine)
        }, proof: {
            try await query.workProof(work: item.id.rawValue, machine: item.proofMachine)
        }, openLink: landedLinks.open, open: open, file: { submission in
            let receipt = try await query.fileFollowUp(submission)
            review.record(submission, receipt: receipt)
        })
    }

    private var landedLinks: MobileLinks {
        links.withFiles(.unavailable(ReviewLanding.filesUnavailable))
    }

    private func open(_ id: WorkId) {
        if let row = feed.row(id) {
            openWork(MobileTask(row))
            return
        }
        // The creation receipt can arrive before work.ls catches up.
        Task {
            do { openWork(try await feed.client.task(id: id.rawValue)) }
            catch { feed.notices.post(Notice(machineConnectionMessage(error), key: "review-open")) }
        }
    }
}

@MainActor @ViewBuilder
private func unavailablePage(_ away: PageAway?, retry: @escaping () -> Void) -> some View {
    if let away {
        StateView("Page unavailable", sentence: away.empty) { Button("Retry", action: retry) }
    } else {
        StateView("This page is no longer available")
    }
}

/// Keep the open reader's Work until its Machine can confirm ownership again.
private struct ReviewPageOwner<Reader: View>: View {
    let resolved: WorkId?
    let away: PageAway?
    let retry: () -> Void
    @ViewBuilder let reader: (WorkId) -> Reader
    @State private var held: WorkId?

    var body: some View {
        let owner = reviewPageOwner(resolved: resolved, held: held, machineIsLive: away == nil)
        Group {
            if let owner {
                reader(owner)
            } else {
                unavailablePage(away, retry: retry)
            }
        }
        .onChange(of: owner, initial: true) { _, next in held = next }
    }
}

func reviewPageOwner(resolved: WorkId?, held: WorkId?, machineIsLive: Bool) -> WorkId? {
    resolved ?? (machineIsLive ? nil : held)
}
