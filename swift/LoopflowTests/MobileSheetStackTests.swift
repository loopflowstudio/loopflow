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

    @Test func backReturnsToTheLinkingPagesArrivalFragment() {
        let stack = MobileSheetStack()
        stack.present(.reviewPage(path: "map.html", fragment: "node:work"))
        stack.push(.reviewPage(path: "topics.html", fragment: "topic:7"))
        stack.pop()
        #expect(stack.top == .reviewPage(path: "map.html", fragment: "node:work"))
    }

    @Test func aResolvedReferenceReplacesItsPageWithoutAddingABackStep() {
        let stack = MobileSheetStack()
        let reference = MobileSheetStack.Page.fileReference(.init(path: "README.md", line: 12))
        let diff = MobileSheetStack.Page.diff(path: "README.md", line: 12)
        let file = MobileSheetStack.Page.file(path: "README.md", line: 12)
        stack.present(reference)
        stack.replace(.fileReference(.init(path: "README.md", line: 1)), with: .diff(path: "README.md", line: 1))
        #expect(stack.top == reference)
        stack.replace(reference, with: diff)
        #expect(stack.pages == [diff])
        stack.push(file)
        stack.replace(diff, with: file)
        #expect(stack.pages == [diff, file])
        stack.pop()
        stack.replace(diff, with: file)
        #expect(stack.pages == [file])
    }

    @Test func onlyTheTopPageShowsAChildConversation() throws {
        let child = try JSONDecoder().decode(TaskSession.self, from: Data("""
            {"id":"child","title":"Review","interactive":false,"graph_lf_process_id":null,"completed_at":null}
            """.utf8))
        let stack = MobileSheetStack()
        stack.present(.headlessSessions)
        stack.push(.headlessSession(child))
        #expect(stack.shownSession == child)
        stack.push(.fileReference(.init(path: "README.md")))
        #expect(stack.shownSession == nil)
        stack.pop()
        #expect(stack.shownSession == child)
        stack.pop()
        #expect(stack.top == .headlessSessions)
        #expect(stack.shownSession == nil)
    }
}
