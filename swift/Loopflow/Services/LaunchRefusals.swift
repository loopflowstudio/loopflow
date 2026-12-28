import Foundation
import Observation

/// A refusal belongs to one Task. Repairing a registration helps every Task using it.
@MainActor @Observable
public final class LaunchRefusals {
    struct Entry {
        let refusal: CheckoutRefusal
        var failure: String?
    }

    private(set) var entries: [WorkId: Entry] = [:]
    private(set) var reconnecting = false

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

    /// Both the refusal and the available paths can change while the button is on screen.
    func reconnect(_ refusal: CheckoutRefusal, for work: WorkId, at path: String,
                   report: (String) -> MachineReport?,
                   relocate: (WorkId, String, String) async throws -> Void) async {
        guard !reconnecting, entries[work]?.refusal == refusal, let machine = refusal.machine,
              let latest = report(machine), latest.stateReach.isLive,
              latest.registration(refusal.repository)?.reconnectPaths.contains(path) == true else { return }
        reconnecting = true
        defer { reconnecting = false }
        entries[work]?.failure = nil
        do {
            try await relocate(refusal.repository, path, machine)
            entries = entries.filter { _, entry in
                entry.refusal.machine != machine || entry.refusal.repository != refusal.repository
            }
        } catch {
            if entries[work]?.refusal == refusal {
                entries[work]?.failure = (error as? ServerError)?.message ?? error.localizedDescription
            }
        }
    }
}

extension RepositoryRegistration {
    var reconnectPaths: [String] { standing == .checkoutMissing ? foundAt : [] }
}
