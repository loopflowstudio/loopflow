import LoopflowDesign
import LoopflowMobile
import SwiftUI

struct MachineThemeNoticeView: View {
    let notice: MachineThemeNotice
    let check: () async -> String?
    @Environment(\.dismiss) private var dismiss
    @State private var checking = false
    @State private var failure: String?

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: Spacing.lg) {
                    ForEach(notice.problems.indices, id: \.self) { index in
                        let problem = notice.problems[index]
                        InlineCallout(problem.sentence,
                                      machine: problem.machine.isEmpty ? nil : problem.machine.joined(separator: "\n"),
                                      tone: .warning)
                    }
                    MetaText(notice.fix).textSelection(.enabled)
                    if let failure { InlineCallout(failure) }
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
