import LoopflowDesign
import SwiftUI

struct MachineThemeNoticeView: View {
    let notice: ThemeNotice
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
                        InlineCallout(problem.sentence, detail: problem.fix(in: notice.places),
                                      machine: problem.detail, tone: .warning)
                    }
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
