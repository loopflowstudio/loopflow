import Foundation
import Loopflow
import LoopflowMobile
import Testing

struct SessionLinksTests {
    @Test func filesStayInTheTaskCheckout() {
        typealias Page = MobileSheetStack.Page
        #expect(Page(fileReference: "/work/task/doc set/guide", checkout: "/work/task/", line: 12)
                == .fileReference(path: "doc set/guide", line: 12))
        #expect(Page(fileReference: "/work/task/./src/file", checkout: "/work/task") == .fileReference(path: "src/file"))
        #expect(Page(fileReference: "src/./file", checkout: nil) == .fileReference(path: "src/file"))
        #expect(Page(fileReference: "/work/task-old/file", checkout: "/work/task") == nil)
        #expect(Page(fileReference: "/work/task/file", checkout: nil) == nil)
        #expect(Page(fileReference: "/work/task/file", checkout: "") == nil)
        #expect(Page(fileReference: "/work/task/../file", checkout: "/work/task") == nil)
        #expect(Page(fileReference: "./", checkout: "/work") == nil)
        #expect(Page(fileReference: "src/fi\0le", checkout: "/work") == nil)
        #expect(Page(fileReference: "../file", checkout: "/work") == nil)
        #expect(Page(fileReference: "~/file", checkout: "/work") == nil)
    }

    @Test func diffRowsFollowNewLineNumbersAcrossHunks() {
        let rows = PatchLine.parse("""
            --- a/file
            +++ b/file
            @@ -3,2 +3,2 @@
             context
            -old
            \\ No newline at end of file
            +new
            @@ -20 +25,3 @@
             last
            +addition
            \\ No newline at end of file

            """)
        #expect(rows.map(\.newLine) == [nil, nil, nil, 3, nil, nil, 4, nil, 25, 26, nil, nil])
        #expect(rows.map(\.kind) == [.header, .header, .hunk, .context, .removed, .context,
                                    .added, .hunk, .context, .added, .context, .context])
        let crlf = PatchLine.parse("@@ -1 +1,2 @@\n context\r\n+new\r\n")
        #expect(crlf.map(\.newLine) == [nil, 1, 2, nil])
    }

    @Test(arguments: [
        ("https://github.com/team/repo/pull/42?tab=files#L1", "github.com/team/repo/pull/42"),
        ("http://localhost:8080/", "localhost:8080"),
        ("https://xn--bcher-kva.example/", "xn--bcher-kva.example"),
        ("mailto:team@example.com?subject=Review", "team@example.com"),
    ])
    @MainActor
    func confirmationNamesTheDestinationAndKeepsTheFullURL(_ target: String, _ name: String) throws {
        let url = try #require(URL(string: target))
        var opened: URL?
        let notices = NoticeCenter()
        let links = MobileLinks(notices: notices, files: .unavailable("No Workspace yet."),
                                openWork: { _ in Issue.record("Unexpected navigation") }, leave: { opened = $0 })
        links.open(TerminalHyperlink(url: url))
        let notice = try #require(notices.current)
        #expect(notice.action?.title == "Open link")
        #expect(notice.text == name)
        #expect(opened == nil)
        notice.action?.perform()
        #expect(opened == url)
    }

    @MainActor @Test func workAndFilesStayInAppAndRefusalsHaveNoAction() throws {
        let notices = NoticeCenter()
        var work: [URL] = []
        var pages: [MobileSheetStack.Page] = []
        let links = MobileLinks(notices: notices, files: .workspace(checkout: "/repo") { pages.append($0) },
                                openWork: { work.append($0) }, leave: { _ in Issue.record("Unexpected system open") })
        let url = try #require(URL(string: "loopflow://open/task/LOO-1"))
        links.open(.init(url: url))
        links.open(.init(path: "/repo/README.md", line: 8))
        #expect(notices.current == nil)
        for (target, reason) in [
            ("slack://channel", "App link blocked · slack://channel"),
            ("https://user@example.com", "Invalid web link."),
            ("file:///Applications/Calculator.app", Notice.outsideWorkspace),
        ] {
            links.open(.init(target: target))
            #expect(notices.current?.text == reason)
            #expect(notices.current?.action == nil)
        }
        #expect(work == [url])
        #expect(pages == [.fileReference(path: "README.md", line: 8)])
    }

    @MainActor @Test(arguments: ["No Workspace yet.", "Choose Open Work to view files."])
    func unavailableFilesExplainWhereToGo(_ reason: String) {
        let notices = NoticeCenter()
        let links = MobileLinks(notices: notices, files: .unavailable(reason),
                                openWork: { _ in Issue.record("Unexpected navigation") },
                                leave: { _ in Issue.record("Unexpected system open") })
        links.open(.init(target: "src/parser.rs:12"))
        #expect(notices.current?.text == reason)
        #expect(notices.current?.action == nil)
    }
}
