import Foundation
import Observation

@MainActor
@Observable
public final class HarnessCatalogStore {
    public typealias Load = @MainActor (_ refresh: Bool) async throws -> HarnessCatalog
    static let shared = HarnessCatalogStore()

    private(set) var readings: [String: Reading<HarnessCatalog>] = [:]
    private(set) var loading: Set<String> = []
    @ObservationIgnored private var fetchedAt: [String: ContinuousClock.Instant] = [:]

    func load(_ machine: String, refresh: Bool = false, using read: @escaping Load) async {
        let expired = fetchedAt[machine].map { $0.duration(to: .now) >= .seconds(300) } ?? false
        if !refresh, !expired, readings[machine]?.current != nil { return }
        guard loading.insert(machine).inserted else { return }
        // Keep the lookup alive when its first picker is dismissed.
        await Task {
            defer { loading.remove(machine) }
            do {
                readings[machine] = .available(try await read(refresh || expired))
                fetchedAt[machine] = .now
            } catch {
                readings[machine] = (readings[machine] ?? .loading).failed(error.localizedDescription)
            }
        }.value
    }
}
