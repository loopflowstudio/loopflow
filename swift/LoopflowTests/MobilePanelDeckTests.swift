@testable import Loopflow
@testable import LoopflowMobile
import Testing

@MainActor
struct MobilePanelDeckTests {
    private func task(session: String? = "chat") -> MobileTask {
        var row = MobileTask(MobileTaskRow(id: WorkId("task_1"), title: "Task"))
        row.primarySession = session
        return row
    }

    @Test func aTaskOpensItsConversationOrCompanionAndWithoutOneTheTrackCannotMove() {
        let deck = MobilePanelDeck()
        deck.drag(deltaX: -300, width: 300)
        deck.rest(on: .companion)
        #expect(deck.position == -1)
        #expect(deck.resting == .list)
        #expect(!deck.isDragging)

        deck.select(task(session: nil))
        #expect(deck.resting == .companion)
        deck.select(task())
        #expect(deck.resting == .chat)
    }

    @Test func everySwitcherJumpUnfoldsAgentsAndRequestsPositioning() {
        let deck = MobilePanelDeck()
        deck.agentsExpanded = true
        #expect(deck.agentsJump == 0)
        deck.agentsExpanded = false
        deck.jumpToAgents()
        #expect(deck.agentsExpanded)
        #expect(deck.agentsJump == 1)
        deck.jumpToAgents()
        #expect(deck.agentsJump == 2)
    }

    @Test func homeStartsOnWaitingAndModesStayWithTheirWork() {
        let deck = MobilePanelDeck()
        #expect(deck.homePage == .waiting)
        deck.select(task())
        #expect(deck.homePage == .work)
        deck.mode = .workflow
        deck.select(MobileTask(MobileTaskRow(id: WorkId("other"), title: "Other")))
        #expect(deck.mode == .brief)
        deck.select(task())
        #expect(deck.mode == .workflow)
    }

    @Test func repositoryShowsOverviewForHiddenModesAndRestoresReview() {
        let deck = MobilePanelDeck()
        let repository = MobileTask(MobileTaskRow(id: WorkId("repo_studio"), title: "Studio"))
        deck.select(repository)
        deck.mode = .files
        #expect(deck.mode == .brief)
        deck.mode = .review
        deck.select(task())
        deck.mode = .changes
        deck.select(repository)
        #expect(deck.mode == .review)
        deck.select(task())
        #expect(deck.mode == .changes)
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
        #expect(deck.resting == .companion)
        #expect(deck.allowsHitTesting(.companion))
    }

    @Test func listRowsKeepTheirSwipeActionExceptAtTheTrailingEdge() {
        #expect(!MobilePanelDeck.admitsSwipe(from: .list, startX: 200, width: 390, x: -50, y: 4))
        #expect(MobilePanelDeck.admitsSwipe(from: .list, startX: 380, width: 390, x: -50, y: 4))
        #expect(!MobilePanelDeck.admitsSwipe(from: .chat, startX: 390, width: 390, x: 30, y: 70))
        #expect(!MobilePanelDeck.admitsSwipe(from: .companion, startX: 200, width: 390, x: -50, y: 4))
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
