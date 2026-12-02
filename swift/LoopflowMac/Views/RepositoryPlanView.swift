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
                    standing(hub.standing)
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
    private func standing(_ standing: CarrierStanding) -> some View {
        ForEach(standing.records, id: \.self) { Text($0) }
        if standing.unsent > standing.records.count {
            Text("and \(standing.unsent - standing.records.count) more")
        }
        if let error = standing.error { FailureLine("Not sent.", machine: error) }
        if let notTaken = standing.notTaken { Text(notTaken.reason) }
    }
}
