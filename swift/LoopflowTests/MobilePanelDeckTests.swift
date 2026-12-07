@testable import Loopflow
import LoopflowMobile
import Testing

@MainActor
struct MobilePanelDeckTests {
    private func task(session: String? = "chat") -> MobileTask {
        MobileTask(.init(work: .init(repository: "repo", kind: .task, id: "task"), title: "Task",
                         states: [.working], identifier: nil, workingGroup: nil, graphStep: nil, primarySession: session,
                         location: nil, argv: nil, unavailable: [], openChildren: nil))
    }

    @Test func aTaskOpensItsConversationOrCheckoutAndWithoutOneTheTrackCannotMove() {
        let deck = MobilePanelDeck()
        deck.drag(deltaX: -300, width: 300)
        deck.rest(on: .checkout)
        #expect(deck.position == -1)
        #expect(deck.resting == .list)
        #expect(!deck.isDragging)

        deck.select(task(session: nil))
        #expect(deck.resting == .checkout)
        deck.select(task())
        #expect(deck.resting == .chat)
    }

    @Test func resizingDuringADragPreservesTravelAlreadyMade() {
        let deck = MobilePanelDeck()
        deck.select(task())
        deck.drag(deltaX: -100, width: 400)
        #expect(deck.position == 0.25)
        deck.drag(deltaX: -40, width: 800)
        #expect(abs(deck.position - 0.30) < 0.0001)
        #expect(!deck.allowsHitTesting(.chat))
        deck.endDrag(predictedRemainingX: -100, width: 800)
        #expect(deck.resting == .checkout)
        #expect(deck.allowsHitTesting(.checkout))
    }

    @Test func listRowsKeepTheirSwipeActionExceptAtTheTrailingEdge() {
        #expect(!MobilePanelDeck.admitsSwipe(from: .list, startX: 200, width: 390, x: -50, y: 4))
        #expect(MobilePanelDeck.admitsSwipe(from: .list, startX: 380, width: 390, x: -50, y: 4))
        #expect(!MobilePanelDeck.admitsSwipe(from: .chat, startX: 390, width: 390, x: 30, y: 70))
        #expect(!MobilePanelDeck.admitsSwipe(from: .checkout, startX: 200, width: 390, x: -50, y: 4))
    }

    @Test func dragClampsAndPredictionCannotSkipAPanel() {
        let deck = MobilePanelDeck()
        deck.select(task())
        deck.rest(on: .list)
        deck.drag(deltaX: -1500, width: 300)
        #expect(deck.position == 1)
        deck.endDrag(predictedRemainingX: -500, width: 300)
        #expect(deck.resting == .chat)
        deck.drag(deltaX: 30, width: 300)
        deck.endDrag(predictedRemainingX: 0, width: 300)
        #expect(deck.resting == .chat)
    }
}
