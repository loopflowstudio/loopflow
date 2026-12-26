import LoopflowDesign
import SwiftUI

public extension RunRail {
    init(step: RunStep, @ViewBuilder links: () -> Links) {
        self.init(ordinal: step.executionOrdinal, name: step.name,
                  state: step.state == .running ? "Working" : step.state.rawValue.capitalized,
                  exit: step.exitCode, error: step.error, links: links)
    }
}

/// The hosting app owns the live Run. Earlier Runs are snapshots on the same Machine.
public struct WorkflowHistory<Current: View, Steps: View>: View {
    private let query: RegistryQuery
    private let work: WorkId
    private let machine: String?
    private let primary: RunId?
    private let cachedAt: UnixSeconds?
    private let message: (any Error) -> String
    private let current: () -> Current
    private let steps: (Run) -> Steps

    private struct PageRequest: Equatable {
        var cursor: RunId?
        var retry = 0
    }

    @State private var page: Reading<RunList> = .loading
    @State private var loadingMore = false
    @State private var request = PageRequest()
    @State private var selected: RunId?
    @State private var prior: Reading<Run> = .loading
    @State private var retry = 0

    public init(query: RegistryQuery, work: WorkId, machine: String?, primary: RunId?, cachedAt: UnixSeconds? = nil,
                message: @escaping (any Error) -> String = { $0.localizedDescription },
                @ViewBuilder current: @escaping () -> Current, @ViewBuilder steps: @escaping (Run) -> Steps) {
        self.query = query
        self.work = work
        self.machine = machine
        self.primary = primary
        self.cachedAt = cachedAt
        self.message = message
        self.current = current
        self.steps = steps
    }

    public var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: Spacing.lg) {
                if let selected {
                    Button("Back to Workflow") { self.selected = nil }
                    ReadingView(prior, loading: "Reading workflow…", unavailable: "Workflow unavailable",
                                retry: { retry += 1 }, content: steps)
                    .task(id: retry) {
                        do {
                            let run = try await query.runShow(selected, work: work, machine: machine)
                            if !Task.isCancelled { prior = .available(run) }
                        } catch {
                            if !Task.isCancelled { prior = prior.failed(message(error)) }
                        }
                    }
                } else {
                    current()
                    ReadingView(page, loading: "Reading history…", unavailable: "History unavailable",
                                retry: { request.retry += 1 }) { history in
                        if !history.entries.isEmpty {
                            SectionHeading("Earlier workflows")
                            ForEach(history.entries, id: \.runId) { entry in
                                Button {
                                    prior = .loading
                                    selected = entry.runId
                                } label: { Text(verbatim: entry.sentence).lineLimit(nil) }
                            }
                        }
                        if let next = history.next, page.failure == nil {
                            Button("Show more") { request.cursor = next }.disabled(loadingMore)
                        } else if primary == nil && history.entries.isEmpty && page.failure == nil {
                            StateView("No workflows yet")
                        }
                    }
                }
            }
        }
        .onChange(of: cachedAt) { _, date in
            guard date == nil else { return }
            if page.failure != nil { request.retry += 1 }
            if prior.failure != nil { retry += 1 }
        }
        .task(id: request) {
            loadingMore = true
            defer { if !Task.isCancelled { loadingMore = false } }
            do {
                let result = try await query.runLs(work: work, machine: machine, after: request.cursor)
                try Task.checkCancellation()
                var entries = page.value?.entries ?? []
                var seen = Set(entries.map(\.runId))
                entries += result.entries.filter { $0.runId != primary && seen.insert($0.runId).inserted }
                page = .available(RunList(entries: entries, next: result.next))
            } catch {
                if !Task.isCancelled { page = page.failed(message(error)) }
            }
        }
    }
}
