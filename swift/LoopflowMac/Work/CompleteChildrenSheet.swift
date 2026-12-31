import Loopflow
import LoopflowDesign
import SwiftUI

struct CompleteChildrenSheet: View {
    let question: WorkWindow.ChildQuestion
    let cancel: () -> Void
    let answer: (TaskChildPolicy) -> Void
    @Environment(\.interfaceDensity) private var density

    var body: some View {
        let listHeight = density.rowHeight * 8
        let parents = question.parents
        let issue = parents.count == 1 ? parents[0].title : "\(parents.count) parents"
        VStack(alignment: .leading, spacing: Spacing.md) {
            Text(TaskChildPolicy.question(issue: issue, openChildren: question.shown.count))
                .font(Typography.lede)
                .fixedSize(horizontal: false, vertical: true)
            ViewThatFits(in: .vertical) {
                children
                ScrollView { children }.frame(height: listHeight)
            }
            .frame(maxHeight: listHeight, alignment: .topLeading)
            .fixedSize(horizontal: false, vertical: true)
            VStack(alignment: .leading, spacing: Spacing.xs) {
                if question.endsGrandchildren {
                    MetaText("Abandoning also ends their open children.")
                }
                MetaText("Abandoning marks merged children done and abandons the rest.")
            }
            HStack(spacing: Spacing.sm) {
                Spacer(minLength: 0)
                Button("Cancel", action: cancel)
                    .buttonStyle(LoopflowButtonStyle())
                    .fixedSize()
                    .keyboardShortcut(.cancelAction)
                Button("Abandon Children") { answer(.abandon) }
                    .buttonStyle(LoopflowButtonStyle(.destructive))
                    .fixedSize()
                Button(question.moveButtonTitle) { answer(.rehome) }
                    .buttonStyle(LoopflowButtonStyle(.accent))
                    .keyboardShortcut(.defaultAction)
                    .help(question.moveButtonTitle)
            }
        }
        .padding(Spacing.xl)
        .frame(width: SheetSurface.formWidth)
        .modifier(SheetSurface())
    }

    private var children: some View {
        VStack(alignment: .leading, spacing: Spacing.md) {
            ForEach(question.parents) { parent in
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    if question.parents.count > 1 {
                        Text(parent.title).font(Typography.textStrong)
                    }
                    ForEach(parent.children) { Text($0.title).font(Typography.text) }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .fixedSize(horizontal: false, vertical: true)
    }
}
