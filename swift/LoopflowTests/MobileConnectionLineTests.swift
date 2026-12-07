import Loopflow
import LoopflowMobile
import Testing

@MainActor
struct MobileConnectionLineTests {
    @Test func onlyADisconnectedLinkHasALineAndItUsesTheVisibleReading() {
        #expect(MobileConnectionLine(link: .connected, asOf: "As of 10:00:00") == nil)
        let chat = MobileConnectionLine(link: .blip, asOf: "Was working as of 10:00:00")
        #expect(chat?.text == "Reconnecting · Was working as of 10:00:00")
        #expect(chat?.offersRetry == false)
        let list = MobileConnectionLine(link: .away, asOf: "As of 09:55:00")
        #expect(list?.text == PendingChanges.awayText + " · As of 09:55:00")
        #expect(list?.offersRetry == true)
        #expect(MobileConnectionLine(link: .blip, asOf: nil)?.text == "Reconnecting")
    }
}
