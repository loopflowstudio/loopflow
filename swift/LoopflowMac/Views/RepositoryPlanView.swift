import Loopflow
import SwiftUI

/// The repository's tracker and its hub's pending records.
struct RepositoryPlanView: View {
    let reading: Reading<RepositoryPlan>

    @Environment(\.palette) private var palette

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            if let plan = reading.value {
                Text(plan.line)
                if plan.tracker != nil, let carriers = plan.plan { Text(carriers.line) }
                if let hub = plan.plan?.hub {
                    deliveryDetails(hub)
                }
            } else if reading.isLoading {
                Text("Reading how the plan travels…")
            }
        }
        .font(Typography.text)
        .foregroundStyle(palette.textSecondary)
        .textSelection(.enabled)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityIdentifier("repository-plan")
    }

    /// A carrier's unsent records, why it did not take them, and why this
    /// Machine could not write what it brought.
    @ViewBuilder
    private func deliveryDetails(_ hub: HubCarrier) -> some View {
        ForEach(hub.records, id: \.self) { Text($0) }
        if hub.unsent > hub.records.count {
            Text("and \(hub.unsent - hub.records.count) more")
        }
        if let error = hub.error { FailureLine("Not sent.", machine: error) }
        if let notTaken = hub.notTaken { Text(notTaken.reason) }
    }
}
