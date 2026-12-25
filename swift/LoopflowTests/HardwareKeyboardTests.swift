import Foundation
import GameController
import Testing
@testable import LoopflowMobile

@MainActor
struct HardwareKeyboardTests {
    @Test func noticesRecheckWhetherAHardwareKeyboardIsAvailable() {
        let center = NotificationCenter()
        var present = false
        let observer = HardwareKeyboardObserver(center: center, probe: { present })
        #expect(!observer.connected)
        present = true
        center.post(name: .GCKeyboardDidConnect, object: nil)
        #expect(observer.connected)
        center.post(name: .GCKeyboardDidDisconnect, object: nil)
        #expect(observer.connected) // A different keyboard is still coalesced.
        present = false
        center.post(name: .GCKeyboardDidDisconnect, object: nil)
        #expect(!observer.connected)
    }
}
