import Combine
import Foundation
import GameController
import Observation

@MainActor
@Observable
public final class HardwareKeyboardObserver {
    public private(set) var connected: Bool
    @ObservationIgnored private var observers: [AnyCancellable] = []

    public convenience init() {
        self.init(center: .default, probe: { GCKeyboard.coalesced != nil })
    }

    init(center: NotificationCenter, probe: @escaping @MainActor () -> Bool) {
        connected = probe()
        observers = [Notification.Name.GCKeyboardDidConnect, .GCKeyboardDidDisconnect].map { name in
            let token = center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.connected = probe() }
            }
            return AnyCancellable { center.removeObserver(token) }
        }
    }
}
