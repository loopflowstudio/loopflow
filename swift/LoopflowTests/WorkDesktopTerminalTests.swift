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
        let original = try #require(deck.workspace(for: firstPage, title: "First", sessions: [first, second]))
        let terminal = TerminalIdentity.session(first.id, machineId: first.machine)
        let view = original.surfaces.view(for: terminal)
        let shared = TerminalIdentity.session(second.id, machineId: second.machine)
        let sharedView = original.surfaces.view(for: shared)
        deck.retain([first, second])
        let pane = try #require(original.multiplexer.layout.allPanes.last)
        original.multiplexer.setFocusedPane(pane.id)

        let other = try #require(deck.workspace(for: secondPage, title: "Second", sessions: [second]))
        #expect(other.surfaces === original.surfaces)
        deck.retain([second])
        #expect(other.surfaces.view(for: shared) === sharedView)

        // Page-only layout keeps both workspaces but owns no viewer.
        deck.retain([])
        #expect(other.surfaces.view(for: shared) !== sharedView)

        deck.setMode(.tui, for: first, model: nil)
        deck.setMode(.chat, for: first, model: nil)
        deck.retain([first, second])
        let returned = try #require(deck.workspace(for: firstPage, title: "First", sessions: [first, second]))
        #expect(returned === original)
        #expect(returned.multiplexer.focusedPaneId == pane.id)
        #expect(returned.surfaces.view(for: terminal) !== view)
    }
}
#endif
