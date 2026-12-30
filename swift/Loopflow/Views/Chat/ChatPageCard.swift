import LoopflowDesign
import SwiftUI

struct ChatPageCard: View {
    let path: String
    let pages: ChatPages

    @State private var reading: ReviewPage?
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            if let page = reading {
                let comments = pages.comments
                HStack {
                    Text(verbatim: URL(fileURLWithPath: path).lastPathComponent).font(Typography.textStrong)
                    Spacer()
                    button("Open full page")
                }
                ForEach(Array(page.controls.enumerated()), id: \.offset) { _, control in
                    let state = comments.savedPageState(path: path, buildID: page.buildId) ?? .null
                    let selected = control.selected(in: state)
                    if control.kind == .question {
                        InputField(control.label, text: Binding(
                            get: { selected.first ?? "" },
                            set: { comments.select([$0], for: control, on: page) }))
                            .prose()
                    } else {
                        Text(verbatim: control.label).font(Typography.meta).foregroundStyle(palette.textSecondary)
                        ForEach(Array(control.options.enumerated()), id: \.offset) { _, option in
                            let isSelected = selected.contains(option.value)
                            Button {
                                let next = if isSelected { selected.filter { $0 != option.value } }
                                else if control.kind == .multiselect { selected + [option.value] }
                                else { [option.value] }
                                comments.select(next, for: control, on: page)
                            } label: {
                                HStack {
                                    Image(systemName: isSelected ? "checkmark.circle.fill" : "circle")
                                        .foregroundStyle(isSelected ? palette.accentInk : palette.textSecondary)
                                    Text(verbatim: option.label)
                                }
                                .frame(maxWidth: .infinity, minHeight: HitTarget.control, alignment: .leading)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .accessibilityAddTraits(isSelected ? .isSelected : [])
                        }
                    }
                }
                if let elsewhere = pages.elsewhere {
                    QueuedNotesLine(title: "Open", message: {
                        QueuedNotesLine.sentence(count: comments.queued(onPage: path), destination: elsewhere.title)
                    }, action: elsewhere.open)
                }
            } else {
                button(path)
            }
        }
        .font(Typography.text)
        .padding(.horizontal, density.textInset)
        .padding(.vertical, Spacing.xs)
        .task(id: path) {
            let page = try? await pages.read(path, ReviewPage.maxBytes)
            guard !Task.isCancelled else { return }
            let stamp = page.flatMap(ReviewPage.read)
            if let stamp { _ = pages.comments.pageReady(path: path, buildID: stamp.buildId) }
            reading = stamp
        }
    }

    private func button(_ title: String) -> some View {
        Button { pages.open(path) } label: {
            Text(verbatim: title).underline().foregroundStyle(palette.linkInk).font(Typography.meta)
        }
        .buttonStyle(.plain)
    }
}
