import Foundation
import Loopflow
import LoopflowMobile
import Testing

func transcriptWithDirectories(_ directories: String...) -> ChatTranscript {
    let tools = directories.enumerated().map { index, directory in
        ChatItem(key: .init(sourceGen: "test", recordLocator: String(index), partOrdinal: 0),
                 content: .tool(name: "bash", effect: .runs, status: .completed, input: nil, output: nil,
                                duration: nil, workingDirectory: directory))
    }
    let turn = ChatTurn(key: tools.first?.key, conversation: .init(harness: "claude", agentSessionID: "test"),
                        state: .ended, items: tools)
    return ChatTranscript(source: .read, turns: [turn])
}

struct SessionLinksTests {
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

    @MainActor @Test func pullRequestReferencesLeaveDirectlyOrExplainWhyTheyCannot() throws {
        let notices = NoticeCenter()
        var opened: [URL] = []
        let links = MobileLinks(notices: notices, files: .unavailable("No Workspace yet."),
                                openWork: { _ in Issue.record("Unexpected navigation") }, leave: { opened.append($0) })
        links.openPullRequest(42, beside: "https://github.com/team/repo/pull/1")
        #expect(notices.current == nil)
        #expect(opened.map(\.absoluteString) == ["https://github.com/team/repo/pull/42"])

        links.openPullRequest(43, beside: "slack://github.com/team/repo/pull/1")
        let notice = try #require(notices.current)
        #expect(notice.key == "link")
        #expect(notice.text == "No pull request link is available for #43.")
        #expect(notice.action == nil)
        #expect(opened.count == 1)
    }

    @MainActor @Test func workAndFilesStayInAppAndRefusalsHaveNoAction() throws {
        let notices = NoticeCenter()
        var work: [URL] = []
        let sheet = MobileSheetStack()
        let links = MobileLinks(notices: notices, files: .workspace(checkout: "/repo", sheet: sheet),
                                openWork: { work.append($0) }, leave: { _ in Issue.record("Unexpected system open") })
        let url = try #require(URL(string: "loopflow://open/task/LOO-1"))
        links.open(.init(url: url))
        links.open(.init(path: "/repo/README.md", line: 8))
        #expect(sheet.pages == [.fileReference(.init(path: "README.md", line: 8))])
        links.open(.init(target: "src/parser.rs:12"))
        #expect(notices.current == nil)
        for (target, reason) in [
            ("slack://channel", "App link blocked · slack://channel"),
            ("https://user@example.com", "Invalid web link."),
            ("mailto:?subject=Review", "Invalid mail link."),
            ("mailto://example.com/team", "Invalid mail link."),
            ("file:///Applications/Calculator.app", "This file reference is outside the Workspace."),
        ] {
            links.open(.init(target: target))
            #expect(notices.current?.text == reason)
            #expect(notices.current?.action == nil)
        }
        #expect(work == [url])
        #expect(sheet.pages == [
            .fileReference(.init(path: "README.md", line: 8)),
            .fileReference(.init(path: "src/parser.rs", line: 12)),
        ])
    }

    @MainActor @Test func terminalFilesCarryOrderedCheckoutPathsToTheSheet() {
        let sheet = MobileSheetStack()
        let notices = NoticeCenter()
        let links = MobileLinks(notices: notices, files: .workspace(checkout: "/repo", sheet: sheet),
                                openWork: { _ in Issue.record("Unexpected navigation") },
                                leave: { _ in Issue.record("Unexpected system open") })
        links.open(.init(target: "../AGENTS.md:12", directories: ["/repo/swift"]))
        links.open(.init(target: "../../outside.txt", directories: ["/repo/swift"]))
        #expect(notices.current?.text == "This file reference is outside the Workspace.")
        #expect(sheet.pages == [.fileReference(.init(path: "AGENTS.md", line: 12))])
        let target = "Loopflow/Foo.swift:42"
        links.open(.init(target: target, transcript: transcriptWithDirectories("rust", "/repo/swift"),
                         reportedDirectory: "/repo"))
        #expect(sheet.top == .fileReference(.init(path: "swift/Loopflow/Foo.swift",
            fallbacks: ["rust/Loopflow/Foo.swift", "Loopflow/Foo.swift"], line: 42)))
        links.open(.init(target: target, directories: ["/repo-other/swift"]))
        #expect(sheet.top == .fileReference(.init(path: "Loopflow/Foo.swift", line: 42)))
    }

    @MainActor @Test func siblingPagesUseTheReviewOpenerEvenWhenFilesAreUnavailable() {
        let notices = NoticeCenter()
        let sheet = MobileSheetStack()
        let links = MobileLinks(notices: notices, files: .workspace(checkout: "/co", sheet: sheet),
                                openWork: { _ in Issue.record("Unexpected Work link") },
                                leave: { _ in Issue.record("Unexpected system open") })
        let sibling = TerminalHyperlink.page(path: "topics.html", fragment: "topic:7")
        let review = links.withFiles(.unavailable("Open this page’s Work to view files."))
        let open = review.reviewHandler { sheet.push(.reviewPage(path: $0, fragment: $1)) }
        open(.page(path: "map.html", fragment: "node:work"))
        let map = MobileSheetStack.Page.reviewPage(path: "map.html", fragment: "node:work")
        sheet.replace(map, with: .reviewPage(path: "map.html", fragment: "node:run"))
        open(sibling)
        #expect(sheet.top == .reviewPage(path: "topics.html", fragment: "topic:7"))
        open(.page(path: "topics.html", fragment: "topic:8"))
        sheet.replace(map, with: .reviewPage(path: "map.html"))
        #expect(sheet.top == .reviewPage(path: "topics.html", fragment: "topic:8"))
        #expect(sheet.top?.withoutFragment == .reviewPage(path: "topics.html"))
        #expect(notices.current == nil)
        sheet.pop()
        #expect(sheet.top == .reviewPage(path: "map.html", fragment: "node:run"))
        sheet.replace(map, with: .reviewPage(path: "map.html"))
        #expect(sheet.pages == [.reviewPage(path: "map.html")])
        links.open(sibling)
        #expect(sheet.top == .fileReference(.init(path: "topics.html")))
        links.withFiles(.unavailable(ReviewLanding.filesUnavailable)).open(sibling)
        #expect(notices.current?.text == ReviewLanding.filesUnavailable)
    }

    @MainActor @Test func retainedPagesOnlyChangeFileHandling() throws {
        let notices = NoticeCenter()
        let sheet = MobileSheetStack()
        var opened: [URL] = []
        var work: URL?
        let links = MobileLinks(notices: notices, files: .workspace(checkout: "/co", sheet: sheet),
                                openWork: { work = $0 }, leave: { opened.append($0) })
        let retained = links.withFiles(.unavailable(ReviewLanding.filesUnavailable))
        retained.open(.init(target: "/co/file.txt"))
        #expect(sheet.pages.isEmpty)
        #expect(notices.current?.text == ReviewLanding.filesUnavailable)
        let deepLink = try #require(URL(string: "loopflow://open/task/LOO-1"))
        retained.open(.init(url: deepLink))
        #expect(work == deepLink)
        let web = try #require(URL(string: "https://example.com"))
        retained.open(.init(url: web))
        #expect(opened.isEmpty)
        notices.current?.action?.perform()
        #expect(opened == [web])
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
