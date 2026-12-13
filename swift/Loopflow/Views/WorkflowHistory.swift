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
    private let message: (any Error) -> String
    private let current: () -> Current
    private let steps: (Run) -> Steps

    private struct PageRequest: Equatable {
        var cursor: RunId?
        var retry = 0
    }

    @State private var entries: [ListedRun] = []
    @State private var page: Reading<RunList> = .loading
    @State private var request = PageRequest()
    @State private var selected: RunId?
    @State private var prior: Reading<Run> = .loading
    @State private var retry = 0

    public init(query: RegistryQuery, work: WorkId, machine: String?, primary: RunId?,
                message: @escaping (any Error) -> String = { $0.localizedDescription },
                @ViewBuilder current: @escaping () -> Current, @ViewBuilder steps: @escaping (Run) -> Steps) {
        self.query = query
        self.work = work
        self.machine = machine
        self.primary = primary
        self.message = message
        self.current = current
        self.steps = steps
    }

    public var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: Spacing.lg) {
                if let selected {
                    Button("Back to Workflow") { self.selected = nil }
                    VStack(alignment: .leading, spacing: Spacing.lg) {
                        if let run = prior.value { steps(run) }
                        else if let error = prior.failure {
                            StateView("Workflow unavailable", sentence: error) { Button("Retry") { retry += 1 } }
                        } else { StateView("Reading workflow…") }
                    }
                    .task(id: retry) {
                        prior = .loading
                        do {
                            let run = try await query.runShow(selected, work: work, machine: machine)
                            if !Task.isCancelled { prior = .available(run) }
                        } catch {
                            if !Task.isCancelled { prior = .loading.failed(message(error)) }
                        }
                    }
                } else {
                    current()
                    if !entries.isEmpty {
                        SectionHeading("Earlier workflows")
                        ForEach(entries, id: \.runId) { entry in
                            Button {
                                prior = .loading
                                selected = entry.runId
                            } label: { Text(verbatim: entry.sentence).lineLimit(nil) }
                        }
                    }
                    if let error = page.failure {
                        StateView("History unavailable", sentence: error) { Button("Retry") { request.retry += 1 } }
                    } else if page.isLoading {
                        StateView("Reading history…")
                    } else if let next = page.value?.next {
                        Button("Show more") { request.cursor = next }
                    } else if primary == nil && entries.isEmpty {
                        StateView("No workflows yet")
                    }
                }
            }
        }
        .task(id: request) {
            page = .loading
            do {
                let result = try await query.runLs(work: work, machine: machine, after: request.cursor)
                try Task.checkCancellation()
                var seen = Set(entries.map(\.runId))
                entries += result.entries.filter { $0.runId != primary && seen.insert($0.runId).inserted }
                page = .available(result)
            } catch {
                if !Task.isCancelled { page = page.failed(message(error)) }
            }
        }
    }
}
