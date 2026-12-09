#if os(macOS) && canImport(GhosttyKit)
import Testing

@testable import Loopflow
@testable import LoopflowMac

extension AtlasDesktopTests {
    @Test func switchingPagesReusesTheTerminalAndItsPaneLayout() throws {
        let deck = AtlasTerminalDeckStore()
        let first = AtlasTreeProjection.SessionAddress(machine: "laptop", id: "first")
        let second = AtlasTreeProjection.SessionAddress(machine: "studio", id: "second")
        let firstPage = AtlasSelection.work(WorkId("first"))
        let secondPage = AtlasSelection.work(WorkId("second"))
        let original = try #require(deck.workspace(for: firstPage, title: "First", sessions: [first, second]))
        let terminal = TerminalIdentity.session(first.id, machineId: first.machine)
        let view = original.surfaces.view(for: terminal)
        let pane = try #require(original.multiplexer.layout.allPanes.last)
        original.multiplexer.setFocusedPane(pane.id)

        let other = try #require(deck.workspace(for: secondPage, title: "Second", sessions: [second]))
        #expect(other.surfaces === original.surfaces)
        deck.setMode(.tui, for: first, model: nil)
        deck.setMode(.chat, for: first, model: nil)
        deck.retain([first, second])
        let returned = try #require(deck.workspace(for: firstPage, title: "First", sessions: [first, second]))
        #expect(returned === original)
        #expect(returned.multiplexer.focusedPaneId == pane.id)
        #expect(returned.surfaces.view(for: terminal) === view)

        deck.retain([second])
        #expect(returned.surfaces.view(for: terminal) !== view)
    }
}
#endif
