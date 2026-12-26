import Foundation
import Loopflow
import LoopflowMobile
import Testing

struct HyperlinkDestinationTests {
    @Test func filesStayInTheTaskCheckout() {
        func route(_ target: String, checkout: String? = "/work/task/") -> HyperlinkDestination {
            HyperlinkDestination(TerminalHyperlink(target: target), checkout: checkout)
        }
        #expect(route("file://machine/work/task/doc%20set/guide#L12-L15") == .file(path: "doc set/guide", line: 12))
        #expect(route("/work/task/./src/file") == .file(path: "src/file", line: nil))
        #expect(route("/work/task-old/file") == .refuse(HyperlinkDestination.outsideWorkspace))
        #expect(route("/work/task/file", checkout: nil) == .refuse(HyperlinkDestination.outsideWorkspace))
        #expect(HyperlinkDestination.relativePath("src/./file", checkout: nil) == "src/file")
        #expect(HyperlinkDestination.relativePath("../file", checkout: "/work") == nil)
        #expect(HyperlinkDestination.relativePath("~/file", checkout: "/work") == nil)
    }

    @Test(arguments: [
        ("https://github.com/team/repo/pull/42?tab=files#L1", "github.com/team/repo/pull/42"),
        ("http://localhost:8080/", "localhost:8080"),
        ("https://xn--bcher-kva.example/", "xn--bcher-kva.example"),
        ("mailto:team@example.com?subject=Review", "team@example.com"),
    ])
    func confirmationNamesTheDestinationAndKeepsTheFullURL(_ target: String, _ name: String) throws {
        let url = try #require(URL(string: target))
        #expect(HyperlinkDestination(TerminalHyperlink(target: target), checkout: nil) == .leave(url))
        #expect(HyperlinkDestination.shown(url) == name)
    }

    @Test func workLinksStayInAppAndOtherSchemesAreRefused() throws {
        let work = try #require(URL(string: "loopflow://open/task/LOO-1"))
        #expect(HyperlinkDestination(.init(target: work.absoluteString), checkout: nil) == .work(work))
        #expect(HyperlinkDestination(.init(target: "slack://channel"), checkout: nil) ==
                .refuse("Terminal links cannot start apps. Open it yourself: slack://channel"))
        #expect(HyperlinkDestination(.init(target: "https://user@example.com"), checkout: nil) ==
                .refuse("Invalid web link."))
    }
}
