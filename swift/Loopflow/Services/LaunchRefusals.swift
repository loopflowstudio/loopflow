import Foundation
import Observation

/// A refusal belongs to one Task. Repairing a registration helps every Task using it.
@MainActor @Observable
public final class LaunchRefusals {
    private struct Entry {
        let refusal: CheckoutRefusal
        var failure: String?
    }

    private var entries: [WorkId: Entry] = [:]
    public private(set) var reconnecting = false

    public init() {}

    /// True when the inline callout takes the place of a Notice.
    public func take(_ error: any Error, for work: WorkId) -> Bool {
        guard let refusal = (error as? ServerError)?.checkoutRefusal else { return false }
        entries[work] = Entry(refusal: refusal)
        return true
    }

    public func dismiss(_ work: WorkId) {
        entries[work] = nil
    }

    public func active(for work: WorkId, in machines: [String: MachineReport]) -> CheckoutRefusal? {
        guard let refusal = entries[work]?.refusal else { return nil }
        let report = refusal.machine.flatMap { machines[$0] }
        return report?.liveRegistration(refusal.repository)?.standing == .current ? nil : refusal
    }

    public func failure(for work: WorkId) -> String? {
        entries[work]?.failure
    }

    /// Recheck the selected path against the latest reading before sending the move.
    public func reconnect(_ work: WorkId, at path: String, in machines: [String: MachineReport],
                          relocate: (WorkId, String, String) async throws -> Void) async -> Bool {
        guard !reconnecting, let refusal = entries[work]?.refusal, let machine = refusal.machine,
              let registration = machines[machine]?.liveRegistration(refusal.repository),
              registration.standing == .checkoutMissing, registration.foundAt.contains(path) else { return false }
        reconnecting = true
        defer { reconnecting = false }
        entries[work]?.failure = nil
        do {
            try await relocate(refusal.repository, path, machine)
            entries = entries.filter { _, entry in
                entry.refusal.machine != machine || entry.refusal.repository != refusal.repository
            }
            return true
        } catch {
            if entries[work]?.refusal == refusal {
                entries[work]?.failure = (error as? ServerError)?.message ?? error.localizedDescription
            }
            return false
        }
    }
}
