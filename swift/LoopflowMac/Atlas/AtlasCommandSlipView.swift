import Loopflow
import SwiftUI

/// One line at the top of the Command Bar: the Work that waits on the person,
/// or the Work that is moving, with a step control to walk the list.
struct AtlasCommandSlipView: View {
    enum Tab: Hashable { case waiting, working }

    let store: AtlasStore

    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @State private var tab = Tab.waiting
    @State private var index = 0

    private var projection: AtlasTreeProjection { store.projection }
    private func ids(_ tab: Tab) -> [WorkId] { tab == .waiting ? projection.attentionOrder : projection.movingOrder }

    @State private var listOpen = false

    var body: some View {
        let shown = ids(tab)
        let position = shown.isEmpty ? 0 : min(index, shown.count - 1)
        HStack(spacing: Spacing.sm) {
            tabButton(.waiting, "Waiting")
            tabButton(.working, "Working")
            if let id = shown.indices.contains(position) ? shown[position] : nil {
                Text(verbatim: "\(position + 1)/\(shown.count)")
                    .font(Typography.metaMono)
                    .foregroundStyle(palette.textSecondary)
                Circle().fill(tab == .waiting ? palette.warning : palette.textSecondary).frame(width: 6, height: 6)
                    .accessibilityHidden(true)
                Button { store.show(.page(.work(id))) } label: {
                    HStack(spacing: Spacing.xs) {
                        if let key = projection.work(id)?.shortName {
                            Text(verbatim: key).font(Typography.metaMono).foregroundStyle(palette.textSecondary)
                        }
                        Text(verbatim: slipText(id)).font(Typography.meta).foregroundStyle(palette.text).lineLimit(1)
                    }
                }
                .buttonStyle(.plain)
                Spacer(minLength: 0)
                if tab == .waiting, let checkpoint = projection.checkpoint(for: id)?.value {
                    ForEach(Array(checkpoint.options.prefix(9).enumerated()), id: \.offset) { number, option in
                        Button { answer(checkpoint, option, for: id) } label: {
                            Text(verbatim: "\(number + 1) \(option.label)")
                                .font(Typography.metaMono)
                                .foregroundStyle(palette.text)
                                .padding(.horizontal, Spacing.xs)
                                .overlay(alignment: .bottom) {
                                    Rectangle().fill(palette.borderStrong).frame(height: Mark.keycapBase)
                                }
                        }
                        .buttonStyle(.plain)
                    }
                }
                if shown.count > 1 {
                    Button { index = (position + 1) % shown.count } label: { Text(verbatim: "›") }
                        .buttonStyle(.plain)
                        .foregroundStyle(palette.textSecondary)
                        .accessibilityLabel("Next")
                    Button { listOpen.toggle() } label: { Text(verbatim: "⌃") }
                        .buttonStyle(.plain)
                        .foregroundStyle(palette.textSecondary)
                        .accessibilityLabel("List")
                        .popover(isPresented: $listOpen, arrowEdge: .top) { list(shown) }
                }
            } else {
                Spacer(minLength: 0)
            }
        }
        .frame(height: density.slipHeight)
        .onChange(of: tab) { index = 0 }
    }

    private func slipText(_ id: WorkId) -> String {
        if tab == .waiting, let checkpoint = projection.checkpoint(for: id)?.value { return checkpoint.question }
        return projection.title(for: .work(id))
    }

    private func answer(_ checkpoint: Checkpoint, _ option: CheckpointOption, for id: WorkId) {
        let request = CheckpointReplyRequest(runStepId: checkpoint.runStepId, generation: checkpoint.generation,
                                             value: option.value)
        Task {
            do { _ = try await store.reply(request, work: id, requestID: UUID().uuidString) }
            catch { store.notices.post(Notice(error.localizedDescription)) }
        }
    }

    private func list(_ shown: [WorkId]) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            ForEach(Array(shown.enumerated()), id: \.offset) { position, id in
                Button {
                    index = position
                    listOpen = false
                } label: {
                    Text(verbatim: slipText(id)).font(Typography.meta).lineLimit(1)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .buttonStyle(.plain)
            }
        }
        .padding(Spacing.sm)
        .frame(width: 320)
    }

    private func tabButton(_ value: Tab, _ title: String) -> some View {
        let count = ids(value).count
        return Button { tab = value } label: {
            HStack(spacing: Spacing.xs) {
                Text(verbatim: title)
                Text(verbatim: "\(count)").font(Typography.metaMono)
            }
            .font(Typography.meta)
            .foregroundStyle(tab == value ? palette.text : palette.textSecondary)
        }
        .buttonStyle(.plain)
    }
}
