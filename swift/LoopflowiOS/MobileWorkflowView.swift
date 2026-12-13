import Loopflow
import LoopflowDesign
import LoopflowMobile
import SwiftUI

struct MobileWorkflowView: View {
    let query: RegistryQuery
    let work: WorkId
    let machine: String?
    let primary: RunId?
    let current: Loaded<Run>
    let retry: () -> Void
    let waiting: WaitingStop?
    let open: (String?) -> Void

    @State private var earlier: [ListedRun] = []
    @State private var selected: RunId?
    @State private var prior = Loaded<Run>.loading
    @State private var next: RunId?
    @State private var history = Loaded<RunList>.loading
    @State private var attempt = 0

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: Spacing.lg) {
                if let selected {
                    Button("Back to Workflow") { self.selected = nil }
                    VStack(alignment: .leading, spacing: Spacing.lg) { steps(prior) }
                        .task(id: attempt) {
                            do {
                                let run = try await query.runShow(selected, work: work, machine: machine)
                                if !Task.isCancelled { prior = .value(run) }
                            } catch {
                                if !Task.isCancelled { prior = .failed(machineConnectionMessage(error)) }
                            }
                        }
                } else {
                    if primary != nil { steps(current) }
                    if !earlier.isEmpty {
                        SectionHeading("Earlier workflows")
                        ForEach(earlier, id: \.runId) { entry in
                            Button {
                                prior = .loading
                                selected = entry.runId
                            } label: {
                                Text(verbatim: entry.sentence).lineLimit(nil)
                            }
                        }
                    }
                    switch history {
                    case .loading: StateView("Reading history…")
                    case .failed(let message):
                        StateView("History unavailable", sentence: message) {
                            Button("Retry") { Task { await loadMore() } }
                        }
                    case .value:
                        if next != nil {
                            Button("Show more") { Task { await loadMore() } }
                        } else if primary == nil, earlier.isEmpty {
                            StateView("No workflows yet")
                        }
                    }
                }
            }
            .buttonStyle(LoopflowButtonStyle())
            .padding(Spacing.lg)
        }
        .task { await loadMore() }
    }

    private func loadMore() async {
        history = .loading
        do {
            let page = try await query.runLs(work: work, machine: machine, after: next)
            try Task.checkCancellation()
            var seen = Set(earlier.map(\.runId))
            earlier += page.entries.filter { $0.runId != primary && seen.insert($0.runId).inserted }
            next = page.next
            history = .value(page)
        } catch {
            if !Task.isCancelled { history = .failed(machineConnectionMessage(error)) }
        }
    }

    @ViewBuilder private func steps(_ reading: Loaded<Run>) -> some View {
        switch reading {
        case .loading: StateView("Reading workflow…")
        case .failed(let message):
            StateView("Workflow unavailable", sentence: message) {
                Button("Retry") {
                    if selected == nil { retry() } else { attempt += 1 }
                }
            }
        case .value(let run):
            Text(verbatim: run.sentence).font(Typography.textStrong)
            ForEach(run.steps.sorted { $0.executionOrdinal < $1.executionOrdinal }, id: \.id) { step in
                RunRail(ordinal: step.executionOrdinal, name: step.name,
                        state: step.state == .running ? "Working" : step.state.rawValue.capitalized,
                        exit: step.exitCode, error: step.error) {
                    if let id = step.sessionId {
                        Button("Open conversation") { open(id) }
                    }
                    if case .checkpoint(let checkpoint) = step.stop {
                        if let machine, waiting?.id == WaitingStop(machine: machine, work: work, checkpoint: checkpoint).id {
                            CheckpointCard(title: "", question: checkpoint.question, detail: "") { open(step.sessionId) }
                        } else {
                            Text(verbatim: checkpoint.question)
                            if let answer = checkpoint.answer { Text(verbatim: answer.answeredValue) }
                        }
                    }
                }
            }
        }
    }
}
