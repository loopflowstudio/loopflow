import Loopflow
import LoopflowDesign
import LoopflowMobile
import SwiftUI

struct MissingCheckoutReconnect: View {
    let model: MobileTaskCreation
    let repository: MobileRepository
    let live: Bool
    @Environment(\.theme) private var theme

    var body: some View {
        let registration = repository.registration
        VStack(alignment: .leading, spacing: Spacing.xs) {
            Text(verbatim: registration.sentence)
                .font(Typography.text)
                .foregroundStyle(theme.palette.warning)
                .textSelection(.enabled)
            ReconnectChoices(registration.foundAt) { path in
                Task { await model.reconnect(repository.id, at: path) }
            }
            .disabled(!live || model.busy)
        }
        .fixedSize(horizontal: false, vertical: true)
    }
}

extension WorkFeed {
    func checkoutCallout(for work: WorkId) -> MissingCheckoutCallout? {
        MissingCheckoutCallout(for: work, refusals: ready.refusals,
                               report: { self.machines[$0] }, machineName: machineName) { repository, path, machine in
            try await self.client.reconnect(repository, at: path, on: machine)
            let name = self.tree?.scopes.works[repository]?.displayName ?? repository.rawValue
            self.notices.post(Notice("Reconnected \(name)"))
        }
    }
}
