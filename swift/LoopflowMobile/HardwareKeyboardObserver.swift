import Foundation
import GameController
import Observation

@MainActor
@Observable
public final class HardwareKeyboardObserver {
    public private(set) var connected: Bool
    @ObservationIgnored private var tokens: [any NSObjectProtocol] = []
    @ObservationIgnored private let center: NotificationCenter

    public convenience init() {
        self.init(center: .default, probe: { GCKeyboard.coalesced != nil })
    }

    init(center: NotificationCenter, probe: @escaping @MainActor () -> Bool) {
        self.center = center
        connected = probe()
        tokens = [Notification.Name.GCKeyboardDidConnect, .GCKeyboardDidDisconnect].map { name in
            center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.connected = probe() }
            }
        }
    }

    isolated deinit {
        for token in tokens { center.removeObserver(token) }
    }
}
