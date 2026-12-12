import LoopflowDesign
import SwiftUI

struct ChatPageCard: View {
    let path: String
    let comments: ReviewComments
    let read: (String, UInt64) async throws -> TaskFileSnapshot
    let open: (String) -> Void

    @State private var reading: ReviewPage?
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density

    private var spine: Color {
        guard let page = reading else { return palette.textTertiary }
        let state = comments.pageState(path: path, buildID: page.buildId) ?? .null
        return page.controls.contains { !$0.selected(in: state).isEmpty } ? palette.selectionEdge : palette.textTertiary
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            if let page = reading {
                HStack {
                    Text(verbatim: URL(fileURLWithPath: path).lastPathComponent).font(Typography.textStrong)
                    Spacer()
                    button("Open full page")
                }
                ForEach(Array(page.controls.enumerated()), id: \.offset) { _, control in
                    let state = comments.pageState(path: path, buildID: page.buildId) ?? .null
                    let selected = control.selected(in: state)
                    if control.kind == .question {
                        TextField(control.label, text: Binding(
                            get: { selected.first ?? "" },
                            set: { comments.select([$0], for: control, on: page) }))
                        .font(Typography.text)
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
            } else {
                button(path)
            }
        }
        .font(Typography.text)
        .padding(.horizontal, density.textInset)
        .overlay(alignment: .leading) { Rectangle().fill(spine).frame(width: Mark.spine) }
        .padding(.vertical, Spacing.xs)
        .task(id: path) {
            let page = try? await read(path, ReviewPage.maxBytes)
            guard !Task.isCancelled else { return }
            let stamp = page.flatMap(ReviewPage.read)
            if let stamp { _ = comments.pageReady(path: path, buildID: stamp.buildId) }
            reading = stamp
        }
    }

    private func button(_ title: String) -> some View {
        Button { open(path) } label: {
            Text(verbatim: title).underline().foregroundStyle(palette.linkInk).font(Typography.meta)
        }
        .buttonStyle(.plain)
    }
}
