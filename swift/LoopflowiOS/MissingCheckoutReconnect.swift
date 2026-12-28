import Loopflow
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
                ReconnectChoices(paths) { path in
                    Task { await model.reconnect(repository.id, at: path) }
                }
                .disabled(model.busy)
            }
            .fixedSize(horizontal: false, vertical: true)
        }
    }
}

extension TaskFeed {
    func checkoutCallout(for work: WorkId) -> MissingCheckoutCallout? {
        MissingCheckoutCallout(for: work, refusals: refusals, machines: { self.checkoutMachines }) { repository, path, machine in
            try await self.client.reconnect(repository, at: path, on: machine)
            let name = self.tree?.scopes.works[repository]?.displayName ?? repository.rawValue
            self.notices.post(Notice("Reconnected \(name)"))
        }
    }
}
