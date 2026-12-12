import Foundation
import Testing
@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct WorkPanesTests {
    private let a = WorkPanes.Address(machine: "laptop", id: "session")
    private let b = WorkPanes.Address(machine: "studio", id: "session")
    private let c = WorkPanes.Address(machine: "studio", id: "other")

    @Test func hiddenPaneCanBeRestoredAndSurvivesItsNeighborLeaving() {
        let panes = WorkPanes(a)
        panes.openBeside(b, from: a)
        panes.hide(a)
        #expect(panes.visible == [b] && panes.focused == b)
        panes.hide(b)
        #expect(panes.visible == [b])
        panes.focus(a)
        #expect(panes.visible == [a, b] && panes.focused == a)
        panes.hide(a)
        panes.reconcile([a, c])
        #expect(panes.visible == [a] && panes.focused == a)
    }

    @Test func zoomRestoresFocusAndSwitchingReplacesOnlyTheFocusedSession() {
        let panes = WorkPanes(a)
        panes.reconcile([a, b, c])
        #expect(panes.visible == [a])
        panes.openBeside(b, from: a)
        panes.ratio = 0.64
        panes.focus(a)
        panes.toggleZoom(b)
        #expect(panes.visible == [b] && panes.focused == b)
        panes.toggleZoom(b)
        #expect(panes.visible == [a, b] && panes.focused == a)
        panes.show(c)
        panes.reconcile([a, b, c])
        #expect(panes.visible == [c, b] && panes.focused == c && panes.ratio == 0.64)
        panes.reconcile([a, b])
        #expect(panes.visible == [b] && panes.focused == b)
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
