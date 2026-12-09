import Foundation
import Testing
import Loopflow
@testable import LoopflowMac

struct LoopflowDeepLinkTests {
    @Test func fileCoordinatesSurviveRepositoryWindowDelivery() throws {
        let link = try JSONDecoder().decode(WorkLink.self, from: Data("""
        {
          "label": "LOO-42", "url": "loopflow://loopflow/task/LOO-42?path=a%20b.swift&line=42",
          "markdown": "", "fallback_argv": [], "conversation": "unknown", "conversation_reason": null,
          "route": {"host": "desktop", "reason": "desktop"},
          "target": {"kind": "task", "repo_path": "/peer/repo", "repo_id": "repo_id", "task": "LOO-42",
                     "task_id": "id", "session": null, "execution_machine": "home_peer",
                     "path": "a b.swift", "line": 42}
        }
        """.utf8))
        let delivered = try #require(LinkedWork(link)?.with(repo: "/mac/repo"))
        guard case .task(let task) = delivered else {
            Issue.record("Expected the Task’s Files pane.")
            return
        }
        #expect(task.repo == "/mac/repo")
        #expect(task.machine == "home_peer")
        #expect(task.file == "a b.swift")
        #expect(task.line == 42)
        #expect(!task.conversation)
    }
}
