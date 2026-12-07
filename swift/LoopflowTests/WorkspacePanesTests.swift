#if os(macOS)
import AppKit
import Foundation
import SwiftUI
import Testing
import ViewInspector
@testable import Loopflow
@testable import LoopflowMac

@Suite("Retained workspace panes")
@MainActor
struct WorkspacePanesTests {
    private let location = WorkspaceIdentity(machineId: "fixture", worktree: "/fixture/task-a")

    @Test func focusLightsThePaneAndOnlyTheFocusedPaneHasAnEdge() throws {
        let theme = try #require(ThemeDefinition.builtins.first { $0.name == "Loopflow Dark" })
        let palette = theme.palette
        let renderer = ImageRenderer(content: HStack(spacing: 0) {
            Color.clear.frame(width: 32, height: 32).paneStage(focused: false)
            Color.clear.frame(width: 32, height: 32).paneStage(focused: true)
            VStack(spacing: 0) {
                palette.desk.frame(height: 16)
                palette.stage.frame(height: 16)
            }
            .frame(width: 16)
        }
        .background(palette.desk)
        .environment(\.palette, palette))
        let bitmap = NSBitmapImageRep(cgImage: try #require(renderer.cgImage))

        #expect(bitmap.colorAt(x: 16, y: 8) == bitmap.colorAt(x: 72, y: 8))
        #expect(bitmap.colorAt(x: 48, y: 24) == bitmap.colorAt(x: 72, y: 24))
        #expect(bitmap.colorAt(x: 16, y: 0) == bitmap.colorAt(x: 16, y: 8))
        #expect(bitmap.colorAt(x: 48, y: 0) != bitmap.colorAt(x: 48, y: 8))
        #expect(bitmap.colorAt(x: 32, y: 0) == bitmap.colorAt(x: 16, y: 8))
    }

    private func session(_ id: String, _ fields: [String: Any] = [:]) throws -> SessionRecord {
        var wire = try loadFixture("session.json")
        wire["id"] = id
        wire["primary_scope"] = "task"
        wire["state"] = "unknown"
        wire["workspace"] = ["machine_id": location.machineId, "worktree": location.worktree,
                             "task_id": "task-a", "unavailable": NSNull()]
        wire.merge(fields) { $1 }
        return try JSONDecoder().decode(SessionRecord.self, from: JSONSerialization.data(withJSONObject: wire))
    }

    /// Task A's workspace and its panes view, whose queries all fail.
    private func taskPanes() -> (SessionsWorkspace, WorkspacePanesView) {
        let query = RegistryQuery { _, _ in throw RegistryQueryError("Rendering cannot open work") }
        let workspace = SessionsWorkspace(key: .init(repository: "repo", kind: .task, id: "task-a"),
            title: "Task A", location: location, localMachineId: location.machineId)
        let sessions = workspace.sessionStore(repoPath: location.worktree, query: query)
        let model = WorkModel(query: query, repoPath: location.worktree)
        let view = WorkspacePanesView(workspace: workspace, isFocused: true, sessions: sessions,
            context: model.paneContext(in: workspace, sessions: sessions),
            onFocus: { id, _ in workspace.multiplexer.setFocusedPane(id) })
        return (workspace, view)
    }

    @Test("Contract Work and Workspace can mount split Session panes without a WorkModel")
    func contractWorkspaceMountsSessionPanes() throws {
        let query = RegistryQuery { _, _ in throw RegistryQueryError("Mounting panes does not open work") }
        let key = SessionsWorkspace.Key.atlas(.work(WorkId("scope")))
        let unboundKey = SessionsWorkspace.Key.atlas(.workspace(machineId: location.machineId, id: WorkspaceId(rawValue: "scope")))
        #expect(key != unboundKey)
        let main = try session("main")
        let companion = try session("companion")
        let first = PaneState(id: "first", content: .session(id: main.id, location: location))
        let second = PaneState(id: "second", content: .session(id: companion.id, location: location))
        for key in [key, unboundKey] {
            let workspace = SessionsWorkspace(key: key, title: "Scope", location: location,
                localMachineId: location.machineId, layout: .split(.vertical,
                    first: .leaf(first), second: .leaf(second), ratio: 0.5))
            let sessions = workspace.sessionStore(repoPath: location.worktree, query: query)
            sessions.reconcile([main, companion])
            var selectedSession: String?
            let notices = NoticeCenter()
            let view = WorkspacePanesView(workspace: workspace, isFocused: true, sessions: sessions,
                context: PaneContext(notices: { notices }), onFocus: { pane, session in
                    workspace.multiplexer.setFocusedPane(pane)
                    selectedSession = session
                })
            let rendered = try view.inspect().findAll(SessionPaneView.self)
            #expect(try rendered.map { try $0.actualView().pane } == [first, second])
            try view.inspect().find(viewWithAccessibilityIdentifier: "pane-strip-second").callOnTapGesture()
            #expect(workspace.multiplexer.focusedPane == second)
            #expect(selectedSession == companion.id)
            workspace.closePane(second.id)
            #expect(!workspace.conversationClosed)
            #expect(workspace.multiplexer.visibleLayout?.allPanes == [first])
        }
    }

    @Test("A restored Dev board tile leaves its saved shell unmounted")
    func devBoardRestoresShellWithoutMounting() throws {
        let registry = SessionsWorkspaceRegistry(localMachineId: location.machineId, opensUnvisitedWork: false)
        let workspace = fixtureWork(registry, location)
        let key = fixtureWorkKey(location)
        let saved = MultiplexerStore(taskId: key.id)
        let shell = try #require(saved.newShell(location: location))
        workspace.multiplexer.restore(saved.paneLayout(files: nil, drafts: []), taskId: key.id)
        registry.present(open: [key], shown: [key])
        let query = RegistryQuery { _, _ in throw RegistryQueryError("Rendering cannot open work") }
        let sessions = workspace.sessionStore(repoPath: location.worktree, query: query)
        let model = WorkModel(query: query, repoPath: location.worktree)
        let view = WorkspacePanesView(workspace: workspace, isFocused: true, sessions: sessions,
            context: model.paneContext(in: workspace, sessions: sessions), onFocus: { _, _ in },
            face: workspace.multiplexer.layout.pane(for: shell.id))
        _ = try view.inspect().find(button: "Open shell")
        #expect(try view.inspect().findAll(GhosttyTerminalView.self).isEmpty)
    }

    @Test("A single visible Session keeps Refresh available")
    func singleSessionOffersRefresh() throws {
        let (workspace, view) = taskPanes()
        let record = try session("main")
        view.sessions.reconcile([record])
        workspace.multiplexer.load(sessionId: record.id, location: location)
        #expect(workspace.multiplexer.visibleLayout?.allPanes.count == 1)
        let pane = workspace.multiplexer.focusedPane
        let menu = try view.inspect().find(viewWithAccessibilityIdentifier: "pane-program-\(pane.id)")
            .find(ViewType.Menu.self)
        _ = try menu.find(viewWithAccessibilityIdentifier: "pane-refresh-session").button()
    }

    @Test("Refresh addresses the Task’s repository rather than the last warm repository")
    func recoveryAddressesRestoredTask() async throws {
        let registry = SessionsWorkspaceRegistry(localMachineId: location.machineId)
        let workspace = registry.workspace(for: .init(repository: "repo", kind: .task, id: "task-a"),
            title: "Task A", location: location)
        let record = try session("main")
        let query = RegistryQuery { args, _ in
            guard args == ["session", "resume", "main", "--prepare", "--json"] else {
                throw RegistryQueryError("Unexpected refresh: \(args)")
            }
            return String(decoding: try JSONEncoder().encode(record), as: UTF8.self)
        }
        let store = registry.sessionStore(repository: "repo", repoPath: location.worktree, query: query)
        store.reconcile([record])
        let previous = try #require(store.sessions.first?.launchId)
        let other = registry.sessionStore(repository: "other", repoPath: "/tmp/other", query: query)
        registry.openWarmConversations(store: other)
        workspace.multiplexer.load(sessionId: record.id, location: location)
        let action = try DesktopAction.named("refresh-session")
        _ = try action.perform(DesktopActionContext(model: WorkModel(query: query), workspaces: registry,
            workspace: workspace, pane: workspace.multiplexer.focusedPane))
        let deadline = ContinuousClock.now + .seconds(3)
        while store.sessions.first?.state != .prepared, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(store.sessions.first?.launchId != previous)
        #expect(store.sessions.first?.state == .prepared)
        #expect(other.sessions.isEmpty)
    }

    @Test("Toggling both tools away keeps conversation entry in the session pane")
    func collapsedToolsKeepEntry() throws {
        let (workspace, view) = taskPanes()
        try workspace.toggleShell()
        workspace.toggleBrowser()
        try workspace.toggleShell()
        workspace.toggleBrowser()
        let store = workspace.multiplexer
        #expect(store.visibleLayout?.allPanes.map(\.id) == ["session"])
        #expect(store.shellPane?.content.selectedShell != nil)
        let button = try view.inspect().find(viewWithAccessibilityIdentifier: "open-conversation").button()
        #expect(try button.labelView().text().string() == "Open conversation")
        #expect(view.sessions.sessions.isEmpty)
    }

    @Test("A failed Task conversation shows its reason beside Retry")
    func failedConversationShowsItsReason() throws {
        let (workspace, view) = taskPanes()
        workspace.conversationError = "Conversation launcher unavailable"
        _ = try view.inspect().find(text: "Conversation launcher unavailable")
        let button = try view.inspect().find(viewWithAccessibilityIdentifier: "open-conversation").button()
        #expect(try button.labelView().text().string() == "Retry")
    }

    @Test("Collapsed panes offer Open conversation when the named Session isn't held")
    func collapsedUnheldSessionOffersEntry() throws {
        let (workspace, view) = taskPanes()
        let store = workspace.multiplexer
        store.load(sessionId: "headless-run", location: location)
        let pane = try #require(store.sessionPane)
        store.setCollapsed(paneId: pane.id, collapsed: true)
        #expect(store.visibleLayout == nil)
        _ = try view.inspect().find(viewWithAccessibilityIdentifier: "open-conversation").button()
    }

    @Test("A moved shell puts its folder in the strip when the sidebar is closed")
    func movedTaskStripContext() throws {
        let (workspace, view) = taskPanes()
        let mini = WorkspaceIdentity(machineId: "mini", worktree: "/mini/task-a")
        let store = workspace.multiplexer
        let shell = try #require(store.newShell(location: location))
        store.showBrowser(.files, location: location)
        let files = store.focusedPane
        workspace.location = mini
        func strip(_ pane: String) throws -> SessionPaneView? {
            try view.inspect().findAll(SessionPaneView.self).first { try $0.actualView().pane.id == pane }?.actualView()
        }
        let filesView = try #require(try strip(files.id))
        #expect((try? filesView.inspect().find(viewWithAccessibilityIdentifier: "pane-context-\(files.id)")) == nil)
        let shellView = try #require(try strip(shell.id))
        _ = try shellView.inspect().find(text: "Shell")
        #expect((try? shellView.inspect().find(viewWithAccessibilityIdentifier: "pane-context-\(shell.id)")) == nil)
        var context = shellView.context
        context.showsSidebar = { false }
        let standalone = SessionPaneView(pane: shell, isFocused: false, sessions: view.sessions, workspace: workspace,
                                         context: context, onFocus: { _, _ in })
        _ = try standalone.inspect().find(viewWithAccessibilityIdentifier: "pane-context-\(shell.id)")
    }

    @Test("Rendering borrows Task A while B is selected, retaining Files and caller-owned focus")
    func renderRetainedOwner() async throws {
        var reads = 0
        let query = RegistryQuery { _, _ in
            await MainActor.run { reads += 1 }
            throw RegistryQueryError("Projection must not acquire or prepare work")
        }
        let model = WorkModel(query: query)
        let registry = SessionsWorkspaceRegistry(localMachineId: location.machineId)
        _ = registry.workspace(for: .init(repository: "repo", kind: .task, id: "task-b"),
            title: "Task B", location: nil)
        model.bindWorkspaces(registry, repository: "repo")
        model.select(.task(id: "task-b"))
        let openWork = registry.openWork
        let workspace = registry.workspace(for: .init(repository: "repo", kind: .task, id: "task-a"),
            title: "Task A", location: location)
        let sessions = workspace.sessionStore(repoPath: location.worktree, query: query)
        let primary = try session("primary")
        sessions.reconcile([primary])
        let store = workspace.multiplexer
        store.load(sessionId: primary.id, location: location)
        let primaryPane = store.focusedPane
        store.showBrowser(.files, location: location)
        let pane = store.focusedPane
        let files = try workspace.files(for: pane.content, task: nil, query: query)
        let document = files.document("note.txt")
        document.editor.string = "unfinished Task A draft"
        document.editor.setSelectedRange(NSRange(location: 3, length: 5))
        let layout = store.layout
        var focused: String?
        func view() -> WorkspacePanesView {
            WorkspacePanesView(workspace: workspace, isFocused: false, sessions: sessions,
                context: model.paneContext(in: workspace, sessions: sessions), onFocus: { id, _ in focused = id })
        }
        let rendered = try view().inspect().findAll(SessionPaneView.self)
            .first { try $0.actualView().pane.id == primaryPane.id }?.actualView()
        let primaryView = try #require(rendered)
        #expect(primaryView.workspace === workspace)
        #expect(primaryView.sessions === sessions)
        #expect(!primaryView.isFocused)
        try primaryView.inspect().find(viewWithAccessibilityIdentifier: "pane-strip-\(primaryPane.id)").callOnTapGesture()
        #expect(focused == primaryPane.id)
        #expect(model.selection == .task(id: "task-b"))
        #expect(store.focusedPane == pane)

        store.setZoom(pane.id, enabled: true)
        let zoomed = try view().inspect().find(SessionPaneView.self).actualView()
        #expect(zoomed.pane == pane)
        let renderedFiles = try zoomed.inspect().find(TaskFilesView.self).actualView()
        #expect(renderedFiles.store === files)
        #expect(renderedFiles.store.document("note.txt") === document)
        store.setZoom(pane.id, enabled: false)
        let full = try view().inspect().findAll(SessionPaneView.self)
        #expect(try full.map { try $0.actualView().pane } == store.visibleLayout?.allPanes)
        #expect(store.layout == layout)
        #expect(document.editor.string == "unfinished Task A draft")
        #expect(document.editor.selectedRange() == NSRange(location: 3, length: 5))
        #expect(registry.retained(try #require(workspace.key.legacy)) === workspace)
        #expect(registry.openWork == openWork)
        #expect(sessions.sessions.first?.state == .pending)
        await Task.yield()
        #expect(reads == 0)
    }

    @Test("The existing full-Task consumer keeps pane focus, Session context and controls")
    func fullTaskConsumer() throws {
        let query = RegistryQuery { _, _ in throw RegistryQueryError("Rendering cannot open work") }
        let model = WorkModel(query: query, repoPath: location.worktree)
        let registry = SessionsWorkspaceRegistry(localMachineId: location.machineId)
        let workspace = registry.workspace(for: .init(repository: "repo", kind: .task, id: "task-a"),
            title: "Task A", location: location)
        let other = registry.workspace(for: .init(repository: "repo", kind: .task, id: "task-b"),
            title: "Task B", location: location)
        let view = SessionsContentView(model: model, repoPath: location.worktree,
            workspaces: registry, machineId: location.machineId, repository: "repo", query: query)
        model.select(workspace.key.legacy?.reference)
        workspace.presentation.content = .terminals
        let sessions = registry.sessionStore(repository: "repo", repoPath: location.worktree, query: query)
        let primary = try session("primary")
        sessions.reconcile([primary])
        workspace.multiplexer.load(sessionId: primary.id, location: location)
        let pane = workspace.multiplexer.focusedPane
        let shell = try #require(workspace.multiplexer.newShell(location: location))
        let retained = try view.inspect().findAll(WorkspacePanesView.self)
            .first { try $0.actualView().workspace === workspace }?.actualView()
        let panes = try #require(retained)
        let rendered = try panes.inspect().findAll(SessionPaneView.self)
            .first { try $0.actualView().pane.id == pane.id }?.actualView()
        let primaryView = try #require(rendered)
        #expect(!primaryView.isFocused)
        try primaryView.inspect().find(viewWithAccessibilityIdentifier: "pane-strip-\(pane.id)").callOnTapGesture()
        #expect(model.selection == workspace.key.legacy?.reference)
        #expect(model.navigation.selectedSessionId == primary.id)
        #expect(workspace.multiplexer.focusedPane == pane)
        workspace.stripHover(pane.id).isHovered = true
        let active = try view.inspect().findAll(SessionPaneView.self)
            .first { try $0.actualView().pane.id == pane.id }?.actualView()
        let activeView = try #require(active)
        #expect(activeView.isFocused)
        #expect(other.multiplexer.sessionPane?.sessionId == nil)
        try activeView.inspect().find(viewWithAccessibilityIdentifier: "pane-hide").button().tap()
        #expect(workspace.multiplexer.collapsedPaneIds.contains(pane.id))
        #expect(workspace.multiplexer.layout.pane(for: shell.id) == shell)
        #expect(sessions.sessions.first?.id == primary.id)
    }

    /// The DTO fixture's finished Task, owned as recorded or by nobody.
    private func finishedRoadmap(owned: Bool) throws -> RoadmapSnapshot {
        let path = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("tests/fixtures/dto/roadmap_snapshot.json")
        var planning = try #require(JSONSerialization.jsonObject(with: Data(contentsOf: path)) as? [String: Any])
        var inventory = try #require(planning["tasks"] as? [String: Any])
        var tasks = try #require(inventory["items"] as? [[String: Any]])
        let index = try #require(tasks.firstIndex { ($0["task"] as? [String: Any])?["id"] as? String == "issue-later" })
        var runtime = try #require(tasks[index]["runtime"] as? [String: Any])
        if !owned { runtime["owner"] = NSNull() }
        tasks[index]["runtime"] = runtime
        inventory["items"] = tasks
        planning["tasks"] = inventory
        return try JSONDecoder().decode(RoadmapSnapshot.self, from: JSONSerialization.data(withJSONObject: planning))
    }

    /// The Sessions surface with the finished fixture Task selected; nothing may open work.
    private func finishedTaskSurface(owned: Bool) throws
        -> (view: SessionsContentView, registry: SessionsWorkspaceRegistry, workspace: SessionsWorkspace,
            task: RoadmapTask, query: RegistryQuery) {
        let query = RegistryQuery { _, _ in throw RegistryQueryError("Rendering cannot open work") }
        let snapshot = try finishedRoadmap(owned: owned)
        let task = try #require(snapshot.tasks.items.first { $0.id == "issue-later" })
        let model = WorkModel(query: query, repoPath: task.task.repo)
        model.applyFixture(roadmap: .available(snapshot), waves: .available([]), workActivity: .loading, repos: [])
        let registry = SessionsWorkspaceRegistry(localMachineId: location.machineId)
        let workspace = registry.workspace(for: .init(repository: "repo", kind: .task, id: task.id),
            title: task.task.title, location: location)
        let view = SessionsContentView(model: model, repoPath: task.task.repo,
            workspaces: registry, machineId: location.machineId, repository: "repo", query: query)
        model.select(.task(id: task.id))
        #expect(registry.selectedWork == workspace.key.legacy)
        return (view, registry, workspace, task, query)
    }

    @Test("A finished Task nobody owns shows its conversation in visible panes once presented")
    func finishedUnownedTaskRevealsIntoPanes() throws {
        let (view, registry, workspace, task, query) = try finishedTaskSurface(owned: false)
        #expect(task.isCompleted && task.runtime?.owner == nil && !task.opensConversationAutomatically)
        #expect(throws: (any Error).self) { try view.inspect().find(WorkspacePanesView.self) }
        let history = try session("history")
        registry.sessionStore(repository: "repo", repoPath: task.task.repo, query: query).reconcile([history])
        registry.presentSession(history, in: workspace)
        let panes = try view.inspect().find(WorkspacePanesView.self).actualView()
        #expect(panes.workspace === workspace)
        #expect(workspace.multiplexer.sessionPane?.sessionId == history.id)
    }

    @Test("A finished Task without history shows its record, never a Start or Open placeholder")
    func finishedOwnedTaskWithoutHistoryShowsRecord() throws {
        let (view, _, workspace, task, _) = try finishedTaskSurface(owned: true)
        #expect(task.isCompleted && task.runtime?.owner != nil && !task.awaitsStart)
        #expect(workspace.presentation.content != .terminals)
        _ = try view.inspect().find(viewWithAccessibilityIdentifier: "loopflow-detail-task")
        #expect(throws: (any Error).self) { try view.inspect().find(WorkspacePanesView.self) }
        #expect(throws: (any Error).self) { try view.inspect().find(TaskStartOffer.self) }
        #expect(throws: (any Error).self) { try view.inspect().find(viewWithAccessibilityIdentifier: "open-conversation") }
    }

    @Test(arguments: [
        ("started", "New conversation"),
        ("resumed", "Resumed in a new process"),
    ])
    func sessionStripShowsWorkTitleWithoutTransitionHeader(kind: String, header: String) throws {
        let (workspace, view) = taskPanes()
        let transition: [String: Any] = [
            "kind": kind, "from_provider_session": kind == "resumed" ? "thread" as Any : NSNull(),
            "to_provider_session": "thread", "from_agent_process": NSNull(),
            "to_agent_process": "55555555-5555-4555-8555-555555555555",
            "original_running": NSNull(), "seed": NSNull(), "observed_at": 1794100000,
        ]
        let record = try session("primary", ["provider": "claude", "transition": transition])
        view.sessions.reconcile([record])
        workspace.multiplexer.load(sessionId: record.id, location: location)
        let pane = workspace.multiplexer.focusedPane
        let program = try view.inspect().find(viewWithAccessibilityIdentifier: "pane-program-\(pane.id)")
            .find(ViewType.Menu.self).labelView()
        #expect(try program.text().string() == "Task A")
        #expect(throws: (any Error).self) { try program.find(text: "Claude") }
        #expect(throws: (any Error).self) { try view.inspect().find(text: header) }
    }

    @Test func openingSessionShowsCenteredSpinnerWhenEmpty() throws {
        let delayed = SessionOpeningView(screen: nil)
        #expect(throws: (any Error).self) { try delayed.inspect().find(ViewType.ProgressView.self) }

        let view = SessionOpeningView(screen: nil, spinnerDelay: .zero)
        let spinner = try view.inspect().find(ViewType.ProgressView.self)
        #expect(try spinner.accessibilityLabel().string() == "Opening session")
        #expect(throws: (any Error).self) { try view.inspect().find(text: "Opening… Input paused.") }
    }

    @Test func openingSessionKeepsRetainedScreenClearOfSpinner() throws {
        let view = SessionOpeningView(screen: "Last terminal line", spinnerDelay: .zero)
        _ = try view.inspect().find(text: "Last terminal line")
        #expect(throws: (any Error).self) { try view.inspect().find(ViewType.ProgressView.self) }
        #expect(throws: (any Error).self) { try view.inspect().find(text: "Opening… Input paused.") }
    }

    @Test func openingSessionShowsOneSpinnerAtATime() async throws {
        let request = AsyncStream<Void>.makeStream()
        let response = AsyncStream<Void>.makeStream()
        defer { request.continuation.finish(); response.continuation.finish() }
        let query = RegistryQuery { _, _ in
            request.continuation.yield(())
            for await _ in response.stream { break }
            throw CancellationError()
        }
        let workspace = SessionsWorkspace(key: .init(repository: "repo", kind: .task, id: "task-a"),
            title: "Task A", location: location, localMachineId: location.machineId)
        let sessions = workspace.sessionStore(repoPath: location.worktree, query: query)
        let record = try session("opening-\(UUID())")
        sessions.reconcile([record])
        workspace.multiplexer.load(sessionId: record.id, location: location)
        let pane = try #require(workspace.multiplexer.sessionPane)
        let terminal = try #require(pane.terminal)
        let view = SessionPaneView(pane: pane, isFocused: true, sessions: sessions, workspace: workspace,
                                   context: PaneContext(notices: { NoticeCenter() }), onFocus: { _, _ in })
        let opening = Task { await sessions.select(record.id) }
        for await _ in request.stream { break }
        let stripID = "pane-opening-session"
        #expect(throws: (any Error).self) { try view.inspect().find(viewWithAccessibilityIdentifier: stripID) }
        #expect(try view.inspect().find(SessionOpeningView.self).actualView().screen == nil)

        sessions.noteSurfaceClosed(terminal, output: "Previous output")
        let spinner = try view.inspect().find(viewWithAccessibilityIdentifier: stripID)
        #expect(try spinner.accessibilityLabel().string() == "Opening session")
        let retained = try view.inspect().find(SessionOpeningView.self).actualView()
        #expect(retained.screen == "Previous output")
        #expect(try retained.inspect().findAll(ViewType.ProgressView.self).isEmpty)
        response.continuation.finish()
        await opening.value
    }

    @Test("Every Task pane hides on hover and the header's Show… restores it")
    func hoverHideAndShow() throws {
        let query = RegistryQuery { _, _ in throw RegistryQueryError("Rendering cannot open work") }
        let model = WorkModel(query: query, repoPath: location.worktree)
        let workspace = SessionsWorkspace(key: .init(repository: "repo", kind: .task, id: "task-a"),
            title: "Task A", location: location, localMachineId: location.machineId)
        let sessions = workspace.sessionStore(repoPath: location.worktree, query: query)
        try workspace.toggleShell()
        let store = workspace.multiplexer
        let shell = try #require(store.shellPane)
        let browser = try #require(store.browserPane)
        // Tools start hidden; Show… lists them as `lf desktop state` does.
        #expect(ShowHiddenMenu(workspace: workspace).items.map(\.title) == ["Browser"])
        // An unfocused pane offers Hide on hover too.
        let session = try #require(store.sessionPane)
        #expect(store.focusedPaneId == shell.id)
        workspace.stripHover(session.id).isHovered = true
        let view = SessionPaneView(pane: session, isFocused: false, sessions: sessions, workspace: workspace,
                                   context: model.paneContext(in: workspace, sessions: sessions), onFocus: { _, _ in })
        try view.inspect().find(viewWithAccessibilityIdentifier: "pane-hide").button().tap()
        #expect(store.collapsedPaneIds == [session.id, browser.id])
        let menu = ShowHiddenMenu(workspace: workspace)
        #expect(menu.items.map(\.title) == ["Session", "Browser"])
        try menu.inspect().find(viewWithAccessibilityIdentifier: "show-pane-\(session.id)").button().tap()
        try ShowHiddenMenu(workspace: workspace).inspect()
            .find(viewWithAccessibilityIdentifier: "show-pane-\(browser.id)").button().tap()
        #expect(store.collapsedPaneIds.isEmpty)
        // Nothing hidden: the header has no Show… menu.
        #expect(throws: (any Error).self) {
            try ShowHiddenMenu(workspace: workspace).inspect().find(viewWithAccessibilityIdentifier: "show-hidden-panes")
        }
    }
}
#endif
