#if os(macOS)
import Foundation
import Loopflow
import Synchronization
import Testing
@testable import LoopflowMac

@Suite("Terminal links")
struct TerminalHyperlinkTests {
    @Test(arguments: ["https://example.com/pr#discussion", "http://localhost:8080/", "mailto:team@example.com?subject=Review"])
    func webAndMailLinksOpenInTheDefaultApp(_ target: String) throws {
        #expect(TerminalHyperlink(target: target) == .defaultApp(try #require(URL(string: target))))
    }

    @Test func externalSchemesRequireConfirmation() throws {
        let url = try #require(URL(string: "slack://channel?id=C123"))
        #expect(TerminalHyperlink(target: url.absoluteString) == .externalScheme(url))
    }

    @Test(arguments: [
        "", "https:relative", "//tmp/file", "/tmp/../file", "/tmp/file#other", "scripts/test.py#L12",
        "https://example.com/\u{202e}test", "https://example.com/%E2%80%AEtest",
        "https://example.com/%00", "https://example.com/%zz", "https://user@example.com",
        "file:relative", "file:///tmp/%2e%2e/note", "file:///tmp/note#other", "file:///tmp/note#L0", "file:///tmp/note#L+1",
        "file:///tmp/note#L12-", "file:///tmp/note#L12-L0", "file:///tmp/note#L20-L12",
        "file:///tmp/note#L\(Int.max)", "loopflow://repo/task/%00",
    ])
    func invalidTargetsAreRefused(_ target: String) {
        guard case .refused = TerminalHyperlink(target: target) else {
            Issue.record("Opened an invalid terminal target")
            return
        }
    }

    @Test(arguments: [
        "loopflow://open/task/LOO-1", "loopflow://my%20repo/wave/my%20wave",
        "loopflow://repo?session=a%2Bb%26c&machine=home_11111111111111111111111111111111",
        "loopflow://update", "loopflow://open?repo=/tmp", "LOOPFLOW://SESSIONS",
        "loopflow://repo/task/LOO-1#fragment",
    ])
    func workAddressesGoOnlyToTheWorkLinkr(_ target: String) throws {
        #expect(TerminalHyperlink(target: target) == .work(try #require(URL(string: target))))
    }

    @Test func checkoutFileLinksKeepTheirLineAndHostname() {
        let link = TerminalHyperlink(target: "file://WORKSTATION.local/tmp/check%20out/scripts/test.py#L12")
        guard case .file(let file) = link else {
            Issue.record("Expected a file link")
            return
        }
        #expect(file.path == "/tmp/check out/scripts/test.py")
        #expect(file.lines == 12...12)
        #expect(file.isLocal(hostName: "workstation.local"))
        #expect(!file.isLocal(hostName: "another.local"))
        #expect(TerminalHyperlink(target: "/tmp/file#L12") ==
                .file(.init(path: "/tmp/file", host: nil, lines: 12...12)))
        #expect(TerminalHyperlink(target: "file:///tmp/file#L12-L20") ==
                .file(.init(path: "/tmp/file", host: nil, lines: 12...20)))
        #expect(TerminalHyperlink(target: "/tmp/file#L12-20") ==
                .file(.init(path: "/tmp/file", host: nil, lines: 12...20)))
    }

    @MainActor private func localLink(to url: URL) async throws -> TerminalHyperlink.File.Destination {
        let file = TerminalHyperlink.File(path: url.path, host: nil, lines: nil)
        let query = RegistryQuery { _, _ in throw RegistryQueryError("Unexpected server read.") }
        return try await file.destination(from: .init(machineId: "local", worktree: ""), localMachine: "local",
                                          files: nil, query: query)
    }

    @Test @MainActor func localDocumentsOpenAfterResolvingSymlinks() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let document = root.appendingPathComponent("notes.txt")
        try Data("Notes".utf8).write(to: document)
        let shortcut = root.appendingPathComponent("shortcut.txt")
        try FileManager.default.createSymbolicLink(at: shortcut, withDestinationURL: document)
        #expect(try await localLink(to: shortcut) == .document(document.resolvingSymlinksInPath()))
        #expect(try await localLink(to: root) == .document(root.resolvingSymlinksInPath()))
    }

    @Test @MainActor func localFileLinksRefuseLaunchers() async throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let app = root.appendingPathComponent("Example.app")
        try manager.createDirectory(at: app, withIntermediateDirectories: false)
        let alias = root.appendingPathComponent("app-alias")
        try manager.createSymbolicLink(at: alias, withDestinationURL: app)
        try Data("echo test".utf8).write(to: root.appendingPathComponent("test.command"))
        try Data().write(to: root.appendingPathComponent("launcher.jar"))
        let profile = root.appendingPathComponent("Profile.terminal")
        try Data("<plist/>".utf8).write(to: profile)
        let profileLink = root.appendingPathComponent("profile-link")
        try manager.createSymbolicLink(at: profileLink, withDestinationURL: profile)
        try Data("#!/bin/sh\n".utf8).write(to: root.appendingPathComponent("script"))
        let executable = root.appendingPathComponent("executable.txt")
        try Data("test".utf8).write(to: executable)
        try manager.setAttributes([.posixPermissions: 0o755], ofItemAtPath: executable.path)
        for name in ["app-alias", "test.command", "launcher.jar", "Profile.terminal", "profile-link", "script", "executable.txt"] {
            await #expect(throws: TerminalHyperlink.File.OpenError.unsafe) {
                try await localLink(to: root.appendingPathComponent(name))
            }
        }
        await #expect(throws: TerminalHyperlink.File.OpenError.missing) {
            try await localLink(to: root.appendingPathComponent("missing.txt"))
        }
    }

    @Test @MainActor func localPaneRoutesFromItsTasksCurrentCheckout() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let checkout = root.appendingPathComponent("checkout")
        let folder = checkout.appendingPathComponent("folder")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let script = checkout.appendingPathComponent("test.py")
        let notes = checkout.appendingPathComponent("notes.txt")
        let outside = root.appendingPathComponent("outside.txt")
        for url in [script, notes, outside] { try Data("text".utf8).write(to: url) }
        let shortcut = root.appendingPathComponent("link")
        try FileManager.default.createSymbolicLink(at: shortcut, withDestinationURL: checkout)

        let pane = WorkspaceIdentity(machineId: "local", worktree: shortcut.path)
        let active = SessionsWorkspace.FilesPlace(taskId: "task", machine: nil, label: nil, cwd: checkout.path)
        let moved = SessionsWorkspace.FilesPlace(taskId: "task", machine: "peer", label: nil, cwd: checkout.path)
        let query = RegistryQuery { _, _ in throw RegistryQueryError("Local file links need no remote read.") }
        func open(_ url: URL, from pane: WorkspaceIdentity = pane, files: SessionsWorkspace.FilesPlace? = active,
                  host: String? = nil) async throws -> TerminalHyperlink.File.Destination {
            try await TerminalHyperlink.File(path: url.path, host: host, lines: 42...42)
                .destination(from: pane, localMachine: "local", files: files, query: query)
        }

        #expect(try await open(shortcut.appendingPathComponent("test.py")) == .checkout(path: "test.py"))
        #expect(try await open(folder) == .document(folder.resolvingSymlinksInPath()))
        #expect(try await open(checkout) == .document(checkout.resolvingSymlinksInPath()))
        #expect(try await open(outside) == .document(outside.resolvingSymlinksInPath()))
        #expect(try await open(notes, files: nil) == .document(notes.resolvingSymlinksInPath()))
        #expect(try await open(notes, files: moved) == .document(notes.resolvingSymlinksInPath()))
        #expect(try await open(notes, from: .init(machineId: "local", worktree: root.path)) == .document(notes.resolvingSymlinksInPath()))
        #expect(try await open(notes, from: .init(machineId: "local", worktree: "")) == .checkout(path: "notes.txt"))
        await #expect(throws: TerminalHyperlink.File.OpenError.unsafe) { try await open(script, files: moved) }
        await #expect(throws: TerminalHyperlink.File.OpenError.missing) { try await open(checkout.appendingPathComponent("missing")) }
        await #expect(throws: TerminalHyperlink.File.OpenError.anotherMachine) { try await open(notes, host: "another.invalid") }
    }

    @Test @MainActor func remotePaneReadsFilesOnTheTaskMachine() async throws {
        let active = SessionsWorkspace.FilesPlace(taskId: "task", machine: "peer", label: nil, cwd: "/peer/checkout")
        let pane = WorkspaceIdentity(machineId: "peer", worktree: active.cwd)
        let query = RegistryQuery(serve: { operation in
            switch operation {
            case .taskFile(issue: "task", path: "script.py", at: nil, maxBytes: nil):
                return Self.fileReply("script.py")
            case .taskFile(issue: "task", path: "folder", at: nil, maxBytes: nil):
                throw ServerError(code: "invalid", message: "Task file \"folder\" is a directory.",
                                  data: .object(["reason": .string("directory")]))
            case .taskFile(issue: "task", path: "missing", at: nil, maxBytes: nil):
                return Self.fileReply("missing", missing: true)
            case .taskFile(issue: "task", path: "offline", at: nil, maxBytes: nil):
                throw RegistryQueryError("Peer unavailable.")
            default:
                Issue.record("Unexpected read: \(operation)")
                throw RegistryQueryError("Unexpected read.")
            }
        }) { _, _ in throw RegistryQueryError("Unexpected CLI read.") }

        func open(_ path: String, from pane: WorkspaceIdentity = pane, files: SessionsWorkspace.FilesPlace? = active)
            async throws -> TerminalHyperlink.File.Destination {
            try await TerminalHyperlink.File(path: path, host: "peer.example", lines: 42...42)
                .destination(from: pane, localMachine: "local", files: files, query: query)
        }

        guard case .checkout(let path, let snapshot) = try await open("/peer/checkout/script.py") else {
            Issue.record("Expected a checkout file")
            return
        }
        #expect(path == "script.py")
        #expect(snapshot?.content == "text")
        await #expect(throws: TerminalHyperlink.File.OpenError.remoteDirectory) { try await open("/peer/checkout/folder") }
        await #expect(throws: TerminalHyperlink.File.OpenError.remoteDirectory) { try await open("/peer/checkout") }
        await #expect(throws: TerminalHyperlink.File.OpenError.missing) { try await open("/peer/checkout/missing") }
        await #expect(throws: TerminalHyperlink.File.OpenError.anotherMachine) { try await open("/peer/checkout-next/file") }
        await #expect(throws: TerminalHyperlink.File.OpenError.anotherMachine) { try await open("/peer/checkout/script.py", files: nil) }
        await #expect(throws: TerminalHyperlink.File.OpenError.anotherMachine) {
            try await open("/peer/checkout/script.py", from: .init(machineId: "old-peer", worktree: active.cwd))
        }
        await #expect(throws: TerminalHyperlink.File.OpenError.anotherMachine) {
            try await open("/peer/checkout/script.py", from: .init(machineId: "peer", worktree: "/peer/old"))
        }
        await #expect(throws: RegistryQueryError.self) { try await open("/peer/checkout/offline") }
    }

    @Test @MainActor func remoteShellUsesTheCheckoutFilesReadFromTheOwner() throws {
        let workspace = SessionsWorkspace(key: .init(repository: "repo", kind: .task, id: "task"),
                                          title: "Task", location: nil, localMachineId: "local")
        let query = RegistryQuery { _, _ in throw RegistryQueryError("Placing Files needs no read.") }
        let unnamed = WorkspaceIdentity(machineId: "peer", worktree: "")
        #expect(try workspace.filesPlace(taskId: "task", task: nil, location: unnamed).cwd == "")

        let files = workspace.files(at: .init(taskId: "task", machine: "peer", label: nil, cwd: "/peer/checkout"), query: query)
        #expect(try workspace.filesPlace(taskId: "task", task: nil, location: unnamed).cwd == "/peer/checkout")
        let elsewhere = WorkspaceIdentity(machineId: "other", worktree: "")
        let moved = try workspace.filesPlace(taskId: "task", task: nil, location: elsewhere)
        workspace.follow(moved)
        #expect(files.machine == elsewhere.machineId)
        #expect(files.cwd.isEmpty)
    }

    @Test(arguments: [false, true], [false, true]) @MainActor
    func terminalFileOpensBesideTheSession(fromTile: Bool, sessionZoomed: Bool) async throws {
        let checkout = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: checkout, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: checkout) }
        let file = checkout.appendingPathComponent("notes.md")
        try Data("text".utf8).write(to: file)

        let location = WorkspaceIdentity(machineId: "local", worktree: checkout.path)
        let workspace = SessionsWorkspace(key: .init(repository: "repo", kind: .task, id: "task"),
                                          title: "Task", location: location, localMachineId: "local")
        let query = RegistryQuery { _, _ in throw RegistryQueryError("Opening the pane needs no server read.") }
        let sessions = workspace.sessionStore(repoPath: checkout.path, query: query)
        let session = try #require(workspace.multiplexer.sessionPane)
        if sessionZoomed { workspace.multiplexer.setZoom(session.id, enabled: true) }
        let model = WorkModel(query: query)
        model.selectWorkingTasksDashboard()
        let key = try #require(workspace.key.legacy)
        let enter: (() -> Void)? = fromTile ? { model.enterTile(key, origin: nil) } : nil
        let pane = SessionPaneView(pane: session, isFocused: true, sessions: sessions,
                                   workspace: workspace, context: model.paneContext(in: workspace, sessions: sessions), onFocus: { _, _ in }, onEnter: enter)
        await pane.openTerminalLink(.file(.init(path: file.path, host: nil, lines: 42...45)), at: location)
        #expect(model.navigation.notices.current == nil)

        let browser = try #require(workspace.multiplexer.browserPane)
        let work = try #require(key.reference)
        if fromTile { #expect(model.navigation.destination == .entered(from: .workingTasks, work: work)) }
        #expect(workspace.multiplexer.isVisible(session))
        #expect(workspace.multiplexer.isVisible(browser))
        #expect(workspace.multiplexer.focusedPaneId == session.id)
        #expect(browser.content.selectedBrowserTab == .files)
        let files = try workspace.files(for: browser.content, task: nil, query: query)
        #expect(files.selection == "notes.md")
        #expect(files.mode == .read)
        #expect(files.visit?.line == 42)
        #expect(files.visit?.highlight == .lines(42...45))
        #expect(files.visit?.showsSource == true)
    }

    @Test @MainActor func remoteFileLinkOpensWithOneReadAndCanStillRefresh() async throws {
        let location = WorkspaceIdentity(machineId: "peer", worktree: "/peer/checkout")
        let workspace = SessionsWorkspace(key: .init(repository: "repo", kind: .task, id: "task"),
                                          title: "Task", location: location, localMachineId: "local")
        let reads = Mutex(0)
        let query = RegistryQuery(serve: { operation in
            guard operation == .taskFile(issue: "task", path: "notes.md", at: nil) else {
                throw RegistryQueryError("Unexpected read.")
            }
            reads.withLock { $0 += 1 }
            return Self.fileReply("notes.md")
        }) { _, _ in throw RegistryQueryError("Unexpected CLI read.") }
        let model = WorkModel(query: query)
        let sessions = workspace.sessionStore(repoPath: "/repo", query: query)
        let pane = SessionPaneView(pane: try #require(workspace.multiplexer.sessionPane), isFocused: true, sessions: sessions,
                                   workspace: workspace, context: model.paneContext(in: workspace, sessions: sessions), onFocus: { _, _ in })

        let link = TerminalHyperlink(target: "file://peer.example/peer/checkout/notes.md#L42")
        await pane.openTerminalLink(link, at: location)
        #expect(model.navigation.notices.current == nil)
        let browser = try #require(workspace.multiplexer.browserPane)
        let files = try workspace.files(for: browser.content, task: nil, query: query)
        #expect(files.selectedDocument?.text == "text")
        #expect(files.visit?.line == 42)
        await files.loadSelection()
        #expect(reads.withLock { $0 } == 1)
        await files.loadFile()
        #expect(reads.withLock { $0 } == 2)

        // The same link in an already-open file leaves no read to skip on remount.
        await pane.openTerminalLink(link, at: location)
        #expect(model.navigation.notices.current == nil)
        files.endPresentation()
        await files.loadSelection()
        #expect(reads.withLock { $0 } == 4)
    }

    @Test @MainActor func aTaskMoveDuringTheRemoteLookupLeavesFilesClosed() async throws {
        let original = WorkspaceIdentity(machineId: "peer", worktree: "/peer/checkout")
        let replacement = WorkspaceIdentity(machineId: "new-peer", worktree: "/another/checkout")
        let workspace = SessionsWorkspace(key: .init(repository: "repo", kind: .task, id: "task"),
                                          title: "Task", location: original, localMachineId: "local")
        let query = RegistryQuery(serve: { operation in
            guard operation == .taskFile(issue: "task", path: "notes.md", at: nil) else {
                throw RegistryQueryError("Unexpected read.")
            }
            await MainActor.run { workspace.location = replacement }
            return Self.fileReply("notes.md")
        }) { _, _ in throw RegistryQueryError("Unexpected CLI read.") }
        let shell = try #require(try workspace.newShell())
        let model = WorkModel(query: query)
        let sessions = workspace.sessionStore(repoPath: "/repo", query: query)
        let pane = SessionPaneView(pane: shell, isFocused: true, sessions: sessions,
                                   workspace: workspace, context: model.paneContext(in: workspace, sessions: sessions), onFocus: { _, _ in })

        let link = TerminalHyperlink(target: "file://peer.example/peer/checkout/notes.md#L42")
        await pane.openTerminalLink(link, at: original)
        #expect(workspace.multiplexer.browserPane?.content.selectedBrowserTab == nil)
        #expect(model.navigation.notices.current?.text == "The Task’s checkout moved before the file could open.")
    }

    private static func fileReply(_ path: String, missing: Bool = false) -> ReadOutput {
        let state = missing ? "missing" : "text"
        let content = missing ? "null" : #""text""#
        let size = missing ? 0 : 4
        return ReadOutput(#"{"path":"\#(path)","recoveries":[],"issue_identifier":"LOO-1","task_id":"task","content":\#(content),"data":null,"state":"\#(state)","revision":null,"read_only_reason":null,"size_bytes":\#(size)}"#)
    }

    @Test @MainActor func terminalWorkLinksOpenResolvedWorkAndReportUnknownTargetsInTheNoticeBar() async throws {
        let links = try JSONDecoder().decode([WorkLink].self, from: loadFixtureData("work_links.json"))
        let work = try #require(links.first)
        let reply = String(decoding: try JSONEncoder().encode([work]), as: UTF8.self)
        let query = RegistryQuery(serve: { read in
            if read == .workLinkResolve(directory: "/", url: work.url) { return ReadOutput(reply) }
            if read == .workLinkResolve(directory: "/", url: "loopflow://open?view=tasks") {
                throw RegistryQueryError("Unknown Work link query `view`")
            }
            if read == .workLinkResolve(directory: "/", url: "loopflow://loopflow/task/LOO-1#fragment") {
                throw RegistryQueryError("Work links do not accept a fragment")
            }
            throw RegistryQueryError("No Task matches that Work link.")
        }) { _, _ in throw RegistryQueryError("Unexpected CLI read.") }
        let location = WorkspaceIdentity(machineId: "local", worktree: "/repo")
        let workspace = SessionsWorkspace(key: .init(repository: "repo", kind: .repository, id: "repo"),
                                          title: "Repository", location: location, localMachineId: "local")
        let model = WorkModel(query: query)
        var opened: [WorkLink] = []
        model.openResolvedWorkLink = { opened.append($0) }
        let sessions = workspace.sessionStore(repoPath: "/repo", query: query)
        let pane = SessionPaneView(pane: workspace.multiplexer.focusedPane, isFocused: true, sessions: sessions,
                                   workspace: workspace, context: model.paneContext(in: workspace, sessions: sessions), onFocus: { _, _ in })

        await pane.openTerminalLink(TerminalHyperlink(target: work.url), at: location)
        #expect(opened == [work])
        #expect(model.navigation.notices.current == nil)
        for (url, expected) in [
            ("loopflow://loopflow/task/missing", "No Task matches that Work link."),
            ("loopflow://open?view=tasks", "Unknown Work link query `view`"),
            ("loopflow://loopflow/task/LOO-1#fragment", "Work links do not accept a fragment"),
        ] {
            await pane.openTerminalLink(TerminalHyperlink(target: url), at: location)
            #expect(model.navigation.notices.current?.text == expected)
        }
    }
}
#endif
