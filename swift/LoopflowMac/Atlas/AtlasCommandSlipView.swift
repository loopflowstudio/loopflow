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
                Button { store.show(.page(.work(id))) } label: {
                    Text(verbatim: projection.title(for: .work(id)))
                        .font(Typography.meta)
                        .foregroundStyle(palette.text)
                        .lineLimit(1)
                }
                .buttonStyle(.plain)
                Spacer(minLength: 0)
                if shown.count > 1 {
                    Button { index = (position + 1) % shown.count } label: { Text(verbatim: "›") }
                        .buttonStyle(.plain)
                        .foregroundStyle(palette.textSecondary)
                        .accessibilityLabel("Next")
                }
            } else {
                Spacer(minLength: 0)
            }
        }
        .padding(.horizontal, density.columnInset)
        .frame(height: density.slipHeight)
        .onChange(of: tab) { index = 0 }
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
