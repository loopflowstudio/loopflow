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
        let notice = Notice(terminalLink: url) { opened = $0 }
        #expect(notice.text == name)
        #expect(opened == nil)
        notice.action?.perform()
        #expect(opened == url)
    }
}
