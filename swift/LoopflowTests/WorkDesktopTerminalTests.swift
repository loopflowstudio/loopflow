#if os(macOS) && canImport(GhosttyKit)
import Testing

@testable import Loopflow
@testable import LoopflowMac

extension WorkDesktopTests {
    @Test func switchingPagesDetachesHiddenTerminalsButKeepsPaneLayout() throws {
        let deck = WorkSessionDeckStore()
        let first = WorkTreeProjection.SessionAddress(machine: "laptop", id: "first")
        let second = WorkTreeProjection.SessionAddress(machine: "studio", id: "second")
        let firstPage = WorkPageSelection.work(WorkId("first"))
        let secondPage = WorkPageSelection.work(WorkId("second"))
        let original = try #require(deck.panes(for: firstPage, sessions: [first, second]))
        original.openBeside(second, from: first)
        let terminal = TerminalIdentity.session(first.id, machineId: first.machine)
        let view = deck.surfaces.view(for: terminal)
        let shared = TerminalIdentity.session(second.id, machineId: second.machine)
        let sharedView = deck.surfaces.view(for: shared)
        deck.retain([first, second])

        _ = try #require(deck.panes(for: secondPage, sessions: [second]))
        deck.retain([second])
        #expect(deck.surfaces.view(for: shared) === sharedView)

        // Page-only layout keeps both workspaces but owns no viewer.
        deck.retain([])
        #expect(deck.surfaces.view(for: shared) !== sharedView)

        deck.setMode(.tui, for: first, model: nil)
        deck.setMode(.chat, for: first, model: nil)
        deck.retain([first, second])
        let returned = try #require(deck.panes(for: firstPage, sessions: [first, second]))
        #expect(returned === original)
        #expect(returned.focused == second)
        #expect(deck.surfaces.view(for: terminal) !== view)
    }
}
#endif
