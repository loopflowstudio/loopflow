#if os(macOS)
import AppKit
import Foundation
import Testing
import WebKit
@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct WorkCheckoutBrowserTests {
    @Test func browsesPagedFoldersAndReadsSourceFromTheReportedMachine() async throws {
        let calls = CheckoutReadLog()
        let browser = CheckoutBrowserFixture.companion(.files, query: CheckoutBrowserFixture.query { await calls.append($0) }).files
        await browser.readDirectory(try #require(browser.listingRequest))
        let root = try #require(browser.listing.current)
        #expect(root.entries.map(\.path) == ["Sources", "README.md"])
        let next = try #require(root.nextCursor)
        browser.requestMore(next)
        await browser.readMore(next, for: try #require(browser.listingRequest))
        let more = try #require(browser.listing.current)
        #expect(more.entries.map(\.path) == ["Sources", "README.md", "Package.swift"])
        #expect(more.nextCursor == nil)

        browser.open(root.entries[0])
        await browser.readDirectory(try #require(browser.listingRequest))
        let folder = try #require(browser.listing.current)
        browser.open(try #require(folder.entries.first))
        await browser.readFile(try #require(browser.previewRequest))
        let file = try #require(browser.content.current)
        #expect(file.content == CheckoutBrowserFixture.source)
        browser.up()
        #expect(browser.directory.isEmpty)
        #expect(browser.file == nil)
        #expect(await calls.reads == [
            .workspaceFilesLs(CheckoutBrowserFixture.workspace, machine: CheckoutBrowserFixture.machine,
                              path: ".", cursor: nil, showIgnored: false),
            .workspaceFilesLs(CheckoutBrowserFixture.workspace, machine: CheckoutBrowserFixture.machine,
                              path: ".", cursor: "next", showIgnored: false),
            .workspaceFilesLs(CheckoutBrowserFixture.workspace, machine: CheckoutBrowserFixture.machine,
                              path: "Sources", cursor: nil, showIgnored: false),
            .workspaceFileRead(CheckoutBrowserFixture.workspace, machine: CheckoutBrowserFixture.machine,
                               path: CheckoutBrowserFixture.path, at: nil, maxBytes: nil)
        ])
    }

    @Test func dropsALateReadWhenReturningToTheSamePath() async throws {
        let (started, signal) = AsyncStream.makeStream(of: Void.self)
        let (released, release) = AsyncStream.makeStream(of: Void.self)
        let query = CheckoutBrowserFixture.query { read in
            if case .workspaceFileRead = read {
                signal.yield(())
                for await _ in released { break }
            }
        }
        let browser = CheckoutBrowserFixture.companion(.files, query: query).files
        browser.openFile(CheckoutBrowserFixture.path)
        let oldRequest = try #require(browser.previewRequest)
        let oldRead = Task { await browser.readFile(oldRequest) }
        defer { oldRead.cancel(); signal.finish(); release.finish() }
        for await _ in started { break }

        browser.openFile("README.md")
        browser.openFile(CheckoutBrowserFixture.path)
        release.yield(())
        await oldRead.value
        #expect(browser.previewRequest != oldRequest)
        #expect(browser.content.isLoading)
    }

    @Test func openingASourcePathKeepsTheParentAndRestoresBothScrollPositions() throws {
        let fixture = CheckoutBrowserFixture.self
        let companion = fixture.companion(.changes(.branch))
        let browser = companion.files
        browser.openFile(fixture.path)
        companion.show(.files)
        #expect(browser.directory == "Sources")
        #expect(browser.file == fixture.path)
        let directory = try #require(browser.listingRequest)
        let file = try #require(browser.previewRequest)
        let offset = CGPoint(x: 70, y: 150)
        browser.noteDirectoryScroll(200, for: directory)
        browser.noteFileScroll(offset, for: file)

        companion.show(.changes(.branch))
        companion.show(.files)
        browser.reload()
        browser.noteDirectoryScroll(0, for: directory)
        browser.noteFileScroll(.zero, for: file)
        #expect(browser.directoryOffset == 200)
        #expect(browser.fileOffset == offset)
        #expect(browser.previewRequest?.path == fixture.path)

        browser.closeFile()
        #expect(browser.directory == "Sources")
        #expect(browser.file == nil)
        #expect(browser.directoryOffset == 200)
        companion.follow(nil)
        #expect(companion.view == .page)
        #expect(browser.directoryOffset == 0)
        #expect(browser.fileOffset == .zero)
    }
}

actor CheckoutReadLog {
    private(set) var reads: [ServedRead] = []
    func append(_ read: ServedRead) { reads.append(read) }
}

enum CheckoutBrowserFixture {
    static let workspace = WorkspaceId(rawValue: "ws_review")
    static let work = WorkId("work_review")
    static let machine = "home_studio"
    static let path = "Sources/Transport.swift"

    static let source = """
        import Foundation

        func reconnect(to machine: Machine) async throws -> Connection {
            let connection = try await machine.connect()
            return try await connection.handshake()
        }
        """

    static let checkout = WorkCheckout(machine: machine, workspace: workspace, work: work)
    static let reviewPath = ".lf/scratch/ship-review.html"
    static let secondReviewPath = ".lf/scratch/tech-map.HTML"

    static func reviewHTML(_ path: String) -> String {
        """
        <!doctype html>
        <title>\(path)</title>
        <meta name="viewport" content="width=device-width, initial-scale=1">
        <style>
        :root { color-scheme: light dark; font: 16px system-ui; }
        body { padding: 20px; margin: 0; min-height: 1800px; }
        h1 { font: 30px Georgia, serif; margin: 0 0 12px; }
        button, input { font: inherit; }
        </style>
        \(ReviewPageBridge.stamp)
        {"path":"\(path)","build_id":"review","controls":[{"kind":"choice","id":"delivery",
         "label":"What should happen after this review?","reference":"\(path) Delivery: ",
         "options":[{"value":"keep","label":"Keep this change","reply":"Keep this change"}]}]}
        </script>
        <h1>Ship review</h1>
        <p>Check the reconnect before merging.</p>
        <button onclick="choose()">Keep this change</button>
        <p><input autofocus aria-label="Review note"></p>
        <script>
        const bridge = window.webkit?.messageHandlers?.loopflow;
        document.querySelector('input').focus();
        async function choose() {
          await bridge.postMessage({type:'sync', build_id:'review',
            state:{choices:{delivery:{value:'keep'}}},
            items:['\(path) Delivery: Keep this change']});
        }
        bridge?.postMessage({type:'ready', build_id:'review'});
        </script>
        """
    }

    @MainActor
    static func reviewWebView(in root: NSView) -> WKWebView? {
        (root as? WKWebView) ?? root.subviews.lazy.compactMap { reviewWebView(in: $0) }.first
    }

    @MainActor
    static func companion(_ view: WorkCompanionView, query: RegistryQuery = query()) -> WorkCompanion {
        let companion = WorkCompanion(query: query)
        companion.follow(checkout)
        companion.show(view)
        return companion
    }

    static func query(willRead: @escaping @Sendable (ServedRead) async throws -> Void = { _ in },
                      turnDiffSession: String? = nil,
                      subscribeRead: (@Sendable (ServedRead) -> LineSubscription)? = nil,
                      change: @escaping @Sendable (ServedWrite, String) async throws -> ServerAnswer = { _, _ in
                          throw RegistryQueryError("Unexpected write")
                      }) -> RegistryQuery {
        RegistryQuery(serve: { read in
            try await willRead(read)
            switch read {
            case .sessionTranscript(let session, _, _, _) where session == turnDiffSession:
                return ReadOutput(#"""
                    {"session_id":"\#(session)","session":{"interactive":true,"title":"Record one Run","skill":null,
                      "ended_at":null,"harness":"codex","model":null,"model_switch":null},"conversation":null}
                    """#)
            case .sessionTurnDiffs(let session, _, _) where session == turnDiffSession:
                return ReadOutput("""
                    [{"before_oid":"abc","after_oid":"def","recorded_at":1796507000,
                      "files":2,"added":3,"removed":1,"missed_reason":null,"turn":null}]
                    """)
            case .sessionTurnDiffs:
                return ReadOutput("[]")
            case .workspaceFilesLs(_, _, ".", nil, _):
                return ReadOutput("""
                    {"path":"","next_cursor":"next","entries":[{"path":"Sources","kind":"directory"},
                    {"path":"README.md","kind":"file"}]}
                    """)
            case .workspaceFilesLs(_, _, ".", "next", _):
                return ReadOutput("""
                    {"path":"","next_cursor":null,"entries":[{"path":"README.md","kind":"file"},
                    {"path":"Package.swift","kind":"file"}]}
                    """)
            case .workspaceFilesLs(_, _, "Sources", nil, _):
                return ReadOutput("""
                    {"path":"Sources","next_cursor":null,"entries":[{"path":"Sources/Transport.swift","kind":"file"},
                    {"path":"Sources/Welcome.swift","kind":"file"}]}
                    """)
            case .workspaceFilesFind(_, _, nil, 0):
                return ReadOutput("""
                    {"paths":[],"scratch":[".lf/scratch/notes.md",".lf/scratch/ship-review.page.html",
                        "\(reviewPath)","\(secondReviewPath)",".lf/scratch/source.PAGE.HTML"],
                     "latest_scratch_page":"\(reviewPath)","truncated":true}
                    """)
            case .workspaceFileRead(_, _, let path, _, _):
                let content = [reviewPath, secondReviewPath].contains(path) ? reviewHTML(path) : source
                let file: [String: Any] = [
                    "path": path, "issue_identifier": "Review", "task_id": work.rawValue,
                    "content": content, "state": "text", "recoveries": [], "size_bytes": content.utf8.count
                ]
                return ReadOutput(String(decoding: try JSONSerialization.data(withJSONObject: file), as: UTF8.self))
            case .workChanges:
                return ReadOutput("""
                    {"issue_identifier":"Review","task_id":"work_review","base_commit":"abc","head_commit":"def",
                    "commits":[],"scratch":[],"scratch_truncated":false,"files":[
                    {"path":"Sources/Transport.swift","old_path":null,"committed":false,"staged":false,
                    "unstaged":true,"untracked":false,"changes":1,"lines":{"added":2,"removed":1}},
                    {"path":"README.md","old_path":null,"committed":false,"staged":false,
                    "unstaged":true,"untracked":false,"changes":1,"lines":{"added":1,"removed":0}}]}
                    """)
            case .workDiff(_, let path, let base, let head, _, _):
                let name = path ?? Self.path
                let patch = if name == "README.md" {
                    """
                    diff --git a/README.md b/README.md
                    --- a/README.md
                    +++ b/README.md
                    @@ -1,2 +1,3 @@
                     # Transport
                    +
                     Connections resume after a handshake.
                    """
                } else {
                    """
                    diff --git a/\(name) b/\(name)
                    --- a/\(name)
                    +++ b/\(name)
                    @@ -1,5 +1,6 @@
                     import Foundation
                    \u{20}
                     func reconnect(to machine: Machine) async throws -> Connection {
                    -    try await machine.connect()
                    +    let connection = try await machine.connect()
                    +    return try await connection.handshake()
                     }
                    """
                }
                var diff: [String: Any] = [
                    "path": path ?? "", "issue_identifier": "Review", "task_id": work.rawValue,
                    "base_commit": base == "parent" ? "abc" : base, "patch": patch, "binary": false, "truncated": false
                ]
                diff["head_commit"] = head
                return ReadOutput(String(decoding: try JSONSerialization.data(withJSONObject: diff), as: UTF8.self))
            default:
                throw RegistryQueryError("Unexpected read \(read)")
            }
        }, change: change, subscribeRead: subscribeRead)
    }
}
#endif
