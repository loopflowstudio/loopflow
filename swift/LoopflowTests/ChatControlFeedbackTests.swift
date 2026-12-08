import AppKit
import Testing
@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct ChatControlFeedbackTests {
    @Test func movingRestartsDwellAndLeavingCancelsIt() async throws {
        let hints = GhostHintController()
        defer { hints.dismiss() }
        let target = UUID()
        let first = try #require(hints.hover(target, at: .zero))
        #expect(hints.visible == nil)
        #expect(hints.hover(target, at: .zero) == nil)

        let next = try #require(hints.hover(target, at: CGPoint(x: 1, y: 0)))
        await first.value
        #expect(first.isCancelled)
        #expect(hints.visible == nil)
        await next.value
        #expect(hints.visible == target)

        let moved = try #require(hints.hover(target, at: CGPoint(x: 2, y: 0)))
        #expect(hints.visible == nil)
        hints.exit(target)
        await moved.value
        #expect(moved.isCancelled)
        #expect(hints.visible == nil)
    }

    @Test func scrollingHidesTheHintUntilThePointerMoves() async throws {
        let application = NSApplication.shared
        let hints = GhostHintController(delay: .zero)
        defer { hints.dismiss() }
        let target = UUID()
        let queued = try #require(hints.trackPointer(over: target, at: .zero))
        await queued.value
        #expect(hints.visible == target)

        let scroll = try #require(CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1,
                                          wheel1: -12, wheel2: 0, wheel3: 0))
        application.sendEvent(try #require(NSEvent(cgEvent: scroll)))
        #expect(hints.visible == nil)
        #expect(hints.trackPointer(over: target, at: .zero) == nil)

        let moved = try #require(hints.trackPointer(over: target, at: CGPoint(x: 1, y: 0)))
        await moved.value
        #expect(hints.visible == target)
    }

    @Test func paneHintsUseTheBindingForEachDetailsPage() {
        #expect(DesktopAction.shortcut("toggle-chat") == "⇧⌘G")
        #expect(DesktopAction.shortcut("zoom") == "⇧⌘↩")
        #expect(DesktopAction.shortcut("close") == "⌘W")
        #expect(DesktopAction.shortcut("details", args: ["page": "brief"]) == "⌥⌘1")
        #expect(DesktopAction.shortcut("details", args: ["page": "diff"]) == "⌥⌘2")
        #expect(DesktopAction.shortcut("details", args: ["page": "files"]) == "⌥⌘3")
    }

    @Test func bothHapticsRespectEitherReduceMotionSetting() {
        var played: [NSHapticFeedbackManager.FeedbackPattern] = []
        for event in [MacHaptics.paneStageFocused, .submissionConfirmed] {
            event.play(reduceMotion: true, systemReduceMotion: false) { played.append($0) }
            event.play(reduceMotion: false, systemReduceMotion: true) { played.append($0) }
        }
        #expect(played.isEmpty)
        MacHaptics.paneStageFocused.play(reduceMotion: false, systemReduceMotion: false) { played.append($0) }
        MacHaptics.submissionConfirmed.play(reduceMotion: false, systemReduceMotion: false) { played.append($0) }
        #expect(played == [.alignment, .levelChange])
    }

    @Test func onlyAConfirmedSubmitOrResendTriggersSubmissionFeedback() async throws {
        let model = SessionChatModel()
        model.apply(.available(ChatTranscript(source: .read)))
        model.draft = "Check the smaller diff"
        let receipt = ChatSteerReceipt(steerID: "1", sentence: "Saved")
        await model.submit { _, id, _ in
            #expect(model.submissions.first?.id == id)
            #expect(model.submissions.first?.state == .submitting)
            #expect(model.confirmedSubmissionID == nil)
            return receipt
        }
        let first = try #require(model.submissions.first?.id)
        #expect(model.confirmedSubmissionID == first)

        model.apply("Delivered", forSteer: receipt.steerID)
        #expect(model.confirmedSubmissionID == first)
        model.draft = "Continue"
        await model.submit { _, _, _ in throw URLError(.networkConnectionLost) }
        #expect(model.confirmedSubmissionID == first)

        let unconfirmed = try #require(model.submissions.last?.id)
        await model.resend(unconfirmed) { _, id, _ in
            #expect(id == unconfirmed)
            return ChatSteerReceipt(steerID: "2", sentence: "Saved")
        }
        #expect(model.confirmedSubmissionID == unconfirmed)
    }
}
