import Loopflow
import LoopflowDesign
import SwiftUI

struct EndWorkSheet: View {
    let window: WorkWindow
    let question: WorkWindow.EndingQuestion
    @Environment(\.interfaceDensity) private var density

    var body: some View {
        let preview = question.preview
        let abandoning = question.ending == .abandon
        let subjects = abandoning ? question.works : preview.parents.map(\.work)
        let issue = subjects.count == 1 ? subjects[0].displayName
            : abandoning ? "\(subjects.count) selected Work" : "\(subjects.count) parents"
        let count = preview.parents.reduce(0) { $0 + $1.children.count }
        VStack(alignment: .leading, spacing: Spacing.md) {
            Text(question.ending.question(issue: issue, openChildren: count))
                .font(Typography.lede)
                .fixedSize(horizontal: false, vertical: true)
            if subjects.count > 1 || count > 0 {
                workList(subjects)
            }
            VStack(alignment: .leading, spacing: Spacing.xs) {
                if let consequence = question.ending.consequence { MetaText(consequence) }
                if preview.allMerged {
                    MetaText("Every open child’s PR has merged. Finishing marks them done.")
                } else if count > 0 {
                    if preview.openGrandchildren {
                        MetaText("Abandon Children also ends their open children.")
                    }
                    MetaText("Abandon Children marks merged children done and abandons the rest.")
                }
            }
            HStack(spacing: Spacing.sm) {
                Spacer(minLength: 0)
                Button("Cancel") { window.asking = nil }
                    .buttonStyle(LoopflowButtonStyle())
                    .fixedSize()
                    .keyboardShortcut(.cancelAction)
                if preview.parents.isEmpty {
                    answer("Abandon Work", nil, .destructive)
                } else if preview.allMerged {
                    answer(preview.moveTitle, .rehome, .neutral).help(preview.moveTitle)
                    answer("Finish Children", .abandon, .accent)
                } else {
                    answer("Abandon Children", .abandon, .destructive)
                    answer(preview.moveTitle, .rehome, .accent).help(preview.moveTitle)
                }
            }
        }
        .padding(Spacing.xl)
        .frame(width: SheetSurface.formWidth)
        .modifier(SheetSurface())
    }

    private func answer(_ title: String, _ policy: TaskChildPolicy?, _ completeRole: LoopflowButtonStyle.Role) -> some View {
        let role = question.ending == .abandon ? .destructive : completeRole
        return Button(title) { Task { await window.answer(question, with: policy) } }
            .buttonStyle(LoopflowButtonStyle(role))
            .fixedSize(horizontal: policy != .rehome, vertical: true)
            .keyboardShortcut(role == .accent ? .defaultAction : nil)
    }

    private func workList(_ subjects: [Work]) -> some View {
        let listHeight = density.rowHeight * 8
        let children = Dictionary(uniqueKeysWithValues: question.preview.parents.map { ($0.work.id, $0.children) })
        let list = VStack(alignment: .leading, spacing: Spacing.md) {
            ForEach(subjects, id: \.id) { work in
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    if subjects.count > 1 {
                        Text(work.displayName).font(children.isEmpty ? Typography.text : Typography.textStrong)
                    }
                    ForEach(children[work.id, default: []], id: \.id) { Text($0.displayName).font(Typography.text) }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .fixedSize(horizontal: false, vertical: true)

        return ViewThatFits(in: .vertical) {
            list
            ScrollView { list }.frame(height: listHeight)
        }
        .frame(maxHeight: listHeight, alignment: .topLeading)
        .fixedSize(horizontal: false, vertical: true)
    }
}
