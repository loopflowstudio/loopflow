import Loopflow
import LoopflowDesign
import SwiftUI

struct MachineThemeNoticeView: View {
    let notice: ThemeNotice
    let check: () async -> FailureText?
    @Environment(\.dismiss) private var dismiss
    @State private var checking = false
    @State private var failure: FailureText?

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: Spacing.lg) {
                    ForEach(notice.problems, id: \.self) { problem in
                        InlineCallout(problem.sentence, detail: problem.fix(in: notice.places),
                                      machine: problem.detail, tone: .warning)
                    }
                    if let failure {
                        InlineCallout("Couldn’t check theme", detail: failure.sentence, machine: failure.machine, tone: .failure)
                    }
                    Button(checking ? "Checking…" : "Check again") {
                        checking = true
                        failure = nil
                        Task {
                            failure = await check()
                            checking = false
                        }
                    }
                    .buttonStyle(LoopflowButtonStyle())
                    .disabled(checking)
                }
                .padding(Spacing.lg)
            }
            .modifier(SheetSurface())
            .navigationTitle("Theme")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Close") { dismiss() }
                }
            }
        }
    }
}
