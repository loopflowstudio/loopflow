import Foundation
import Loopflow
import LoopflowMobile
import Testing

@MainActor
struct MobileSheetStackTests {
    @Test func backPopsOnePageAndCloseClearsTheStack() {
        let stack = MobileSheetStack()
        stack.present(.diff(path: "src/main.rs"))
        stack.push(.file(path: "src/main.rs"))
        #expect(stack.top == .file(path: "src/main.rs"))
        #expect(stack.canGoBack)
        stack.pop()
        #expect(stack.top == .diff(path: "src/main.rs"))
        #expect(!stack.canGoBack)
        stack.dismissAll()
        #expect(stack.top == nil)
    }

    @Test func aResolvedReferenceReplacesItsPageWithoutAddingABackStep() {
        let stack = MobileSheetStack()
        stack.present(.fileReference(path: "README.md"))
        stack.resolveFileReference("a different file", changed: true)
        #expect(stack.top == .fileReference(path: "README.md"))
        stack.resolveFileReference("README.md", changed: true)
        #expect(stack.pages == [.diff(path: "README.md")])
        stack.push(.file(path: "README.md"))
        stack.pop()
        #expect(stack.top == .diff(path: "README.md"))
    }

    @Test func onlyTheTopPageShowsAChildConversation() throws {
        let child = try JSONDecoder().decode(TaskSession.self, from: Data("""
            {"id":"child","title":"Review","interactive":false,"graph_lf_process_id":null,"completed_at":null}
            """.utf8))
        let stack = MobileSheetStack()
        stack.present(.headlessSessions)
        stack.push(.headlessSession(child))
        #expect(stack.shownSession == child)
        stack.push(.fileReference(path: "README.md"))
        #expect(stack.shownSession == nil)
        stack.pop()
        #expect(stack.shownSession == child)
        stack.pop()
        #expect(stack.top == .headlessSessions)
        #expect(stack.shownSession == nil)
    }
}
