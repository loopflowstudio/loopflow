#if os(macOS)
import Foundation
import Testing
@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct WorkCheckoutBrowserTests {
    @Test func browsesPagedFoldersAndReadsSourceFromTheReportedMachine() async throws {
        let calls = CheckoutReadLog()
        let browser = CheckoutBrowserFixture.browser(.files, query: CheckoutBrowserFixture.query { await calls.append($0) })
        await browser.read(browser.listingRequest)
        guard case .value(.files(let root)) = browser.listing else { Issue.record("Expected root directory"); return }
        #expect(root.entries.map(\.path) == ["Sources", "README.md"])
        let next = try #require(root.nextCursor)
        browser.requestMore(next)
        await browser.readMore(next)
        guard case .value(.files(let more)) = browser.listing else { Issue.record("Expected more files"); return }
        #expect(more.entries.map(\.path) == ["Sources", "README.md", "Package.swift"])
        #expect(more.nextCursor == nil)

        browser.open(root.entries[0])
        await browser.read(browser.listingRequest)
        guard case .value(.files(let folder)) = browser.listing else { Issue.record("Expected Sources"); return }
        browser.open(try #require(folder.entries.first))
        await browser.read(try #require(browser.previewRequest))
        guard case .value(.file(let file)) = browser.content else { Issue.record("Expected source"); return }
        #expect(file.content == CheckoutBrowserFixture.source)
        browser.up()
        #expect(browser.directory.isEmpty)
        #expect(browser.preview == nil)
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

    @Test func changesLoadsTheSelectedPatchAndWholeFileFromTheSameMachine() async throws {
        let calls = CheckoutReadLog()
        let browser = CheckoutBrowserFixture.browser(.changes, query: CheckoutBrowserFixture.query { await calls.append($0) })
        await browser.read(browser.listingRequest)
        guard case .value(.changes(let changes)) = browser.listing else { Issue.record("Expected changes"); return }
        #expect(changes.files.map(\.path) == [CheckoutBrowserFixture.path, "README.md"])
        let file = try #require(changes.files.first)
        browser.select(preview: .diff(file.path))
        await browser.read(try #require(browser.previewRequest))
        guard case .value(.diff(_, let lines)) = browser.content else { Issue.record("Expected patch"); return }
        #expect(lines.filter { $0.kind == .added }.count == 2)
        #expect(lines.filter { $0.kind == .removed }.count == 1)

        browser.select(preview: .file(file.path))
        await browser.read(try #require(browser.previewRequest))
        guard case .value(.file(let source)) = browser.content else { Issue.record("Expected whole file"); return }
        #expect(source.content == CheckoutBrowserFixture.source)

        #expect(await calls.reads == [
            .workChanges(work: CheckoutBrowserFixture.work, base: "parent", head: nil,
                         machine: CheckoutBrowserFixture.machine),
            .workDiff(work: CheckoutBrowserFixture.work, path: file.path, base: "parent", head: nil, draft: nil,
                      machine: CheckoutBrowserFixture.machine),
            .workspaceFileRead(CheckoutBrowserFixture.workspace, machine: CheckoutBrowserFixture.machine,
                               path: file.path, at: nil, maxBytes: nil)
        ])
    }

    @Test func ignoresALateFileAfterSwitchingToChangesAndRefreshesAFailedRead() async throws {
        let (started, signal) = AsyncStream.makeStream(of: Void.self)
        let (released, release) = AsyncStream.makeStream(of: Void.self)
        let query = CheckoutBrowserFixture.query { read in
            switch read {
            case .workspaceFileRead:
                signal.yield(())
                for await _ in released { break }
            case .workChanges:
                throw RegistryQueryError("Machine disconnected")
            default: break
            }
        }
        let browser = CheckoutBrowserFixture.browser(.files, query: query)
        browser.select(preview: .file(CheckoutBrowserFixture.path))
        let oldRequest = try #require(browser.previewRequest)
        let oldRead = Task { await browser.read(oldRequest) }
        defer { oldRead.cancel(); signal.finish(); release.finish() }
        for await _ in started { break }

        browser.select(tab: .changes)
        let changesRequest = browser.listingRequest
        await browser.read(changesRequest)
        guard case .failed(let reason) = browser.listing else { Issue.record("Expected failure"); return }
        #expect(reason == "Machine disconnected")

        release.yield(())
        await oldRead.value
        #expect(browser.preview == nil)
        guard case .loading = browser.content else { Issue.record("Stale file escaped into Changes"); return }

        browser.reload()
        #expect(browser.listingRequest != changesRequest)
        guard case .loading = browser.listing else { Issue.record("Expected a fresh read"); return }
    }
}

private actor CheckoutReadLog {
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

    @MainActor
    static func browser(_ tab: WorkCheckoutBrowser.Tab, query: RegistryQuery = query()) -> WorkCheckoutBrowser {
        WorkCheckoutBrowser(workspace: workspace, work: work, machine: machine, machineLabel: "Studio",
                            branch: "fix-transport", tab: tab, query: query)
    }

    static func query(willRead: @escaping @Sendable (ServedRead) async throws -> Void = { _ in }) -> RegistryQuery {
        RegistryQuery(serve: { read in
            try await willRead(read)
            switch read {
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
            case .workspaceFileRead(_, _, path, _, _):
                let file: [String: Any] = [
                    "path": path, "issue_identifier": "Review", "task_id": work.rawValue,
                    "content": source, "state": "text", "recoveries": [], "size_bytes": source.utf8.count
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
            case .workDiff(_, let path, _, _, _, _):
                let patch = """
                    diff --git a/Sources/Transport.swift b/Sources/Transport.swift
                    --- a/Sources/Transport.swift
                    +++ b/Sources/Transport.swift
                    @@ -1,5 +1,6 @@
                     import Foundation

                     func reconnect(to machine: Machine) async throws -> Connection {
                    -    try await machine.connect()
                    +    let connection = try await machine.connect()
                    +    return try await connection.handshake()
                     }
                    """
                let diff: [String: Any] = [
                    "path": path ?? "", "issue_identifier": "Review", "task_id": work.rawValue,
                    "base_commit": "abc", "patch": patch, "binary": false, "truncated": false
                ]
                return ReadOutput(String(decoding: try JSONSerialization.data(withJSONObject: diff), as: UTF8.self))
            default:
                throw RegistryQueryError("Unexpected read \(read)")
            }
        }) { _, _ in throw RegistryQueryError("Unexpected CLI invocation") }
    }
}
#endif
