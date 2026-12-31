import Loopflow
import LoopflowDesign
import SwiftUI

struct CompleteChildrenSheet: View {
    let window: WorkWindow
    let question: WorkWindow.ChildQuestion
    @Environment(\.interfaceDensity) private var density

    var body: some View {
        let listHeight = density.rowHeight * 8
        let parents = question.preview.parents
        let issue = parents.count == 1 ? parents[0].work.displayName : "\(parents.count) parents"
        VStack(alignment: .leading, spacing: Spacing.md) {
            Text(WorkEnding.complete.question(issue: issue, openChildren: parents.reduce(0) { $0 + $1.children.count }))
                .font(Typography.lede)
                .fixedSize(horizontal: false, vertical: true)
            ViewThatFits(in: .vertical) {
                children
                ScrollView { children }.frame(height: listHeight)
            }
            .frame(maxHeight: listHeight, alignment: .topLeading)
            .fixedSize(horizontal: false, vertical: true)
            if question.preview.allMerged {
                MetaText("Every open child’s PR has merged. Finishing marks them done.")
            } else {
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    if question.preview.openGrandchildren {
                        MetaText("Abandoning also ends their open children.")
                    }
                    MetaText("Abandoning marks merged children done and abandons the rest.")
                }
            }
            HStack(spacing: Spacing.sm) {
                Spacer(minLength: 0)
                Button("Cancel") { window.completing = nil }
                    .buttonStyle(LoopflowButtonStyle())
                    .fixedSize()
                    .keyboardShortcut(.cancelAction)
                if question.preview.allMerged {
                    moveButton.buttonStyle(LoopflowButtonStyle())
                    Button("Finish Children") { answer(.abandon) }
                        .buttonStyle(LoopflowButtonStyle(.accent))
                        .fixedSize()
                        .keyboardShortcut(.defaultAction)
                } else {
                    Button("Abandon Children") { answer(.abandon) }
                        .buttonStyle(LoopflowButtonStyle(.destructive))
                        .fixedSize()
                    moveButton
                        .buttonStyle(LoopflowButtonStyle(.accent))
                        .keyboardShortcut(.defaultAction)
                }
            }
        }
        .padding(Spacing.xl)
        .frame(width: SheetSurface.formWidth)
        .modifier(SheetSurface())
    }

    private var moveButton: some View {
        Button(question.preview.moveTitle) { answer(.rehome) }
            .help(question.preview.moveTitle)
    }

    private func answer(_ policy: TaskChildPolicy) {
        Task { await window.answer(question, with: policy) }
    }

    private var children: some View {
        VStack(alignment: .leading, spacing: Spacing.md) {
            ForEach(question.preview.parents, id: \.work.id) { parent in
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    if question.preview.parents.count > 1 {
                        Text(parent.work.displayName).font(Typography.textStrong)
                    }
                    ForEach(parent.children, id: \.id) { Text($0.displayName).font(Typography.text) }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .fixedSize(horizontal: false, vertical: true)
    }
}
