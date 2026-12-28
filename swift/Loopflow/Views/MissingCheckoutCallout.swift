import LoopflowDesign
import SwiftUI

public struct ReconnectChoices: View {
    private let paths: [String]
    private let reconnect: (String) -> Void

    public init(_ paths: [String], reconnect: @escaping (String) -> Void) {
        self.paths = paths
        self.reconnect = reconnect
    }

    public var body: some View {
        ForEach(paths, id: \.self) { path in
            HStack(spacing: Spacing.xs) {
                if paths.count > 1 {
                    Text(verbatim: path).font(Typography.mono).textSelection(.enabled)
                }
                Spacer(minLength: 0)
                Button("Reconnect") { reconnect(path) }
                    .buttonStyle(LoopflowButtonStyle(.quiet))
                    .fixedSize()
                    .accessibilityLabel(Text(verbatim: "Reconnect \(path)"))
            }
        }
    }
}

public struct MissingCheckoutCallout: View {
    private let work: WorkId
    private let refusals: LaunchRefusals
    private let refusal: CheckoutRefusal
    private let report: MachineReport?
    private let headline: String
    private let openRepositories: (() -> Void)?
    private let reconnect: (String) -> Void

    public init?(for work: WorkId, refusals: LaunchRefusals, machines: @escaping @MainActor () -> [String: MachineReport],
                 localMac: String? = nil, openRepositories: (() -> Void)? = nil,
                 relocate: @escaping @MainActor (WorkId, String, String) async throws -> Void) {
        let fleet = machines()
        guard let refusal = refusals.active(for: work, in: fleet) else { return nil }
        let report = refusal.machine.flatMap { fleet[$0] }
        let name = refusal.machine.map { $0 == localMac ? "this Mac" : report?.label ?? $0 }
        self.work = work
        self.refusals = refusals
        self.refusal = refusal
        self.report = report
        self.headline = name.map { "Checkout missing on \($0)" } ?? "Checkout missing"
        self.openRepositories = openRepositories
        self.reconnect = { path in
            Task {
                let latest = machines()
                guard refusals.active(for: work, in: latest) == refusal else { return }
                _ = await refusals.reconnect(work, at: path, in: latest, relocate: relocate)
            }
        }
    }

    public var body: some View {
        let row = report?.registration(refusal.repository)
        let paths = row?.standing == .checkoutMissing ? row?.foundAt ?? [] : []
        InlineCallout(headline, detail: paths.isEmpty ? nil : row?.sentence,
                      machine: paths.isEmpty ? refusal.message : nil) {
            if let report, !report.stateReach.isLive {
                MetaText(report.stateReach.freshness(observedAt: report.state?.observedAt))
            }
            if let failure = refusals.failure(for: work) {
                Text(verbatim: failure).font(Typography.mono).textSelection(.enabled)
            }
            let choices = ReconnectChoices(paths, reconnect: reconnect)
                .disabled(report?.stateReach.isLive != true || refusals.reconnecting)
            if paths.count > 1 { choices }
            HStack(spacing: Spacing.xs) {
                if paths.count == 1 {
                    choices.fixedSize()
                } else if paths.isEmpty, refusal.machine != nil, let openRepositories {
                    Button("Open Repositories", action: openRepositories)
                }
                Button("Dismiss") { refusals.dismiss(work) }
            }
            .buttonStyle(LoopflowButtonStyle(.quiet))
        }
    }
}
