import LoopflowDesign
import LoopflowMobile
import SwiftUI

struct MissingCheckoutReconnect: View {
    let model: MobileTaskCreation
    let repository: MobileRepository
    @Environment(\.theme) private var theme

    var body: some View {
        if case .unavailable(let message, let paths) = repository.checkout {
            VStack(alignment: .leading, spacing: Spacing.xs) {
                Text(verbatim: message)
                    .font(Typography.text)
                    .foregroundStyle(theme.palette.warning)
                    .textSelection(.enabled)
                ForEach(paths, id: \.self) { path in
                    HStack(spacing: Spacing.xs) {
                        if paths.count > 1 {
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
}
