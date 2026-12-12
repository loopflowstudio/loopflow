import Foundation
import Testing
@testable import Loopflow
@testable import LoopflowMac

@Suite("Multiplexer store")
@MainActor
struct MultiplexerStoreTests {
    @Test("Hiding a pane keeps it and moves focus; the last visible pane cannot be hidden")
    func hiding() {
        let store = MultiplexerStore(paneId: "a")
        #expect(!store.canHide)
        store.openBeside("b", from: "a")
        store.setCollapsed(paneId: "a", collapsed: true)
        #expect(store.focusedPaneId == "b")
        #expect(!store.canHide)
        #expect(!store.isVisible("a"))
        #expect(store.layout.paneIds == ["a", "b"])
        store.setFocusedPane("a")
        #expect(store.isVisible("a"))
    }

    @Test("Zoom shows one pane and zooming out returns focus")
    func zoom() {
        let store = MultiplexerStore(paneId: "a")
        store.openBeside("b", from: "a")
        store.setFocusedPane("a")
        store.toggleZoom("b")
        #expect(!store.isVisible("a"))
        #expect(store.focusedPaneId == "b")
        store.toggleZoom("b")
        #expect(store.focusedPaneId == "a")
        #expect(store.isVisible("a") && store.isVisible("b"))
    }

    @Test("Pruning nested panes retains surviving axes and ratios")
    func pruningRetainsSurvivingSplits() {
        let left = LayoutNode.split(.horizontal, first: .leaf("a"), second: .leaf("b"), ratio: 0.3)
        let tree = LayoutNode.split(.vertical, first: left, second: .leaf("c"), ratio: 0.7)
        #expect(tree.removing(["absent"]) == tree)
        #expect(tree.removing(["a"]) == .split(.vertical, first: .leaf("b"), second: .leaf("c"), ratio: 0.7))
        #expect(tree.removing(["c"]) == left)
        #expect(tree.removing(["a", "c"]) == .leaf("b"))
        #expect(tree.removing(["a", "b", "c"]) == nil)
    }
}

@Test
func canonical_ids_workspace_keys_decode_canonically_without_changing_paths() throws {
    let raw = Data(#"{"machine_id":"HOME_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","worktree":"/Case/Repo"}"#.utf8)
    let workspace = try JSONDecoder().decode(WorkspaceIdentity.self, from: raw)
    #expect(workspace.machineId == "home_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
    #expect(workspace.worktree == "/Case/Repo")
    let upper = WorkWorkspaceKey(repository: "REPO_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", kind: .task, id: "TASK_BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB")
    let lower = WorkWorkspaceKey(repository: "repo_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", kind: .task, id: "task_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
    #expect(upper == lower)
    #expect([upper: "retained"][lower] == "retained")
    #expect(AgentSessionId(rawValue: "Case-Sensitive") != AgentSessionId(rawValue: "case-sensitive"))
}
