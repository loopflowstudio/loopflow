import LoopflowDesign
import LoopflowMobile
import SwiftUI

struct MissingCheckoutReconnect: View {
    let model: MobileTaskCreation
    let repository: MobileRepository
    @Environment(\.theme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            if let error = repository.error {
                Text(verbatim: error)
                    .font(Typography.text)
                    .foregroundStyle(theme.palette.warning)
                    .textSelection(.enabled)
            }
            ForEach(repository.foundAt, id: \.self) { path in
                HStack(spacing: Spacing.xs) {
                    if repository.foundAt.count > 1 {
                        Text(verbatim: path).font(Typography.mono).textSelection(.enabled)
                    }
                    Spacer(minLength: 0)
                    Button("Reconnect") {
                        Task { await model.reconnect(repository.id, at: path) }
                    }
                    .buttonStyle(LoopflowButtonStyle(.quiet))
                    .fixedSize()
                    .accessibilityLabel(Text(verbatim: "Reconnect \(path)"))
                    .disabled(model.busy)
                }
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }
}
