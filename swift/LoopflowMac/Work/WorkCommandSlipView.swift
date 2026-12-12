import LoopflowDesign
import Loopflow
import SwiftUI

/// One line at the top of the Command Bar: the Work that waits on the person,
/// or the Work that is moving, with a step control to walk the list.
struct WorkCommandSlipView: View {
    enum Tab: Hashable { case waiting, working }

    let store: WorkStore

    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @State private var tab = Tab.waiting
    @State private var index = 0

    private var projection: WorkTreeProjection { store.projection }
    private func ids(_ tab: Tab) -> [WorkId] { tab == .waiting ? projection.attentionOrder : projection.workingOrder }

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
                if tab == .waiting, let report = projection.checkpoint(for: id) {
                    ForEach(Array(report.value.options.prefix(9).enumerated()), id: \.offset) { number, option in
                        KeycapButton("\(number + 1)", option.label) {
                            answer(report, option, for: id)
                        }
                    }
                }
                if shown.count > 1 {
                    Button { index = (position + 1) % shown.count } label: {
                        Image(systemName: "chevron.right")
                    }
                    .buttonStyle(LoopflowButtonStyle(.quiet))
                    .accessibilityLabel("Next")
                    Button { listOpen.toggle() } label: {
                        Image(systemName: "chevron.up")
                    }
                    .buttonStyle(LoopflowButtonStyle(.quiet))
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

    private func answer(_ report: WorkTreeProjection.Report<Checkpoint>, _ option: CheckpointOption, for id: WorkId) {
        let request = CheckpointReplyRequest(runStepId: report.value.runStepId, generation: report.value.generation,
                                             value: option.value)
        Task {
            do { _ = try await store.reply(request, work: id, machine: report.machine, requestID: UUID().uuidString) }
            catch { store.notices.post(Notice(error.localizedDescription)) }
        }
    }

    private func list(_ shown: [WorkId]) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            ForEach(Array(shown.enumerated()), id: \.offset) { position, id in
                SidebarRow(title: slipText(id), selected: position == index) {
                    index = position
                    listOpen = false
                }
            }
        }
        .padding(Spacing.sm)
        .frame(width: 320)
    }

    private func tabButton(_ value: Tab, _ title: String) -> some View {
        let count = ids(value).count
        return FilterChip(title, count: count, countColor: value == .waiting ? palette.warning : nil,
                          selected: tab == value) {
            tab = value
        }
    }
}
