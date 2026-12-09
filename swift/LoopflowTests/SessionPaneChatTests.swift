#if os(macOS)
import AppKit
import Darwin
import Foundation
import SwiftUI
import Synchronization
import Testing
import UniformTypeIdentifiers
import ViewInspector
#if canImport(GhosttyKit)
import GhosttyKit
#endif
@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct SessionPaneChatTests {
    private let location = WorkspaceIdentity(machineId: "chat-fixture", worktree: "/fixture/task")

    @Test func taskChatKeepsItsKeyWhenTheTaskMoves() throws {
        let workspace = SessionsWorkspace(key: .init(repository: "repo", kind: .task, id: "task"),
            title: "Task", location: location, localMachineId: location.machineId)
        let moved = WorkspaceIdentity(machineId: "mini", worktree: "/mini/task")
        let first = PaneState(content: .session(id: "chat", location: location))
        let second = PaneState(content: .session(id: "chat", location: moved))
        let key = try #require(SessionTranscriptKey(pane: first, workspace: workspace))
        #expect(key.task == workspace.key.taskId)
        #expect(key == SessionTranscriptKey(pane: second, workspace: workspace))
    }

    @Test func taskPaneStartsWithAWakeNoticeWhenTheOwnerIsRemote() throws {
        let workspace = SessionsWorkspace(key: .init(repository: "repo", kind: .task, id: "task"),
            title: "Task", location: location, localMachineId: location.machineId)
        workspace.follow(owner: "home_remote")
        let record = try session("chat-\(UUID())", at: location)
        let query = RegistryQuery { _, _ in throw CancellationError() }
        let sessions = workspace.sessionStore(repoPath: location.worktree, query: query)
        sessions.reconcile([record])
        workspace.multiplexer.load(sessionId: record.id, location: location)
        let pane = try #require(workspace.multiplexer.sessionPane)
        let key = try #require(SessionTranscriptKey(pane: pane, workspace: workspace))
        #expect(key.machineId == nil)
        let notices = NoticeCenter()
        let view = SessionPaneView(pane: pane, isFocused: true, sessions: sessions, workspace: workspace,
                                   context: PaneContext(notices: { notices }), onFocus: { _, _ in })
        _ = try view.inspect().find(text: "Waking Machine…")
    }

    @Test func keyboardAndDesktopActionToggleTheSessionFromCompanionPanes() async throws {
        let workspaces = SessionsWorkspaceRegistry(localMachineId: location.machineId, opensUnvisitedWork: false)
        let workspace = workspaces.workspace(for: .init(repository: "repo", kind: .task, id: "task"),
                                             title: "Task", location: location)
        let record = try session("chat-\(UUID())", at: location)
        let query = RegistryQuery { args, _ in
            #expect(args == ["session", "resume", record.id, "--prepare", "--json"])
            return String(decoding: try JSONEncoder().encode(record), as: UTF8.self)
        }
        let model = WorkModel(query: query)
        let sessions = workspaces.sessionStore(repository: "repo", repoPath: location.worktree, query: query)
        sessions.reconcile([record])
        let store = workspace.multiplexer
        store.load(sessionId: record.id, location: location)
        let session = try #require(store.sessionPane)
        let key = try #require(SessionTranscriptKey(pane: session, workspace: workspace))

        #expect(sessions.sessionMode(key, in: session) == .chat)
        try workspace.toggleShell()
        let shell = try #require(store.shellPane)
        #expect(store.focusedPane == shell)
        let context = DesktopActionContext(model: model, workspaces: workspaces, workspace: workspace, pane: shell)
        let (action, args) = try #require(DesktopAction.binding(characters: "G", modifiers: [.command, .shift], context: context))
        #expect(action.name == "toggle-chat")
        #expect(try action.perform(context.with(args: args)).pane == session.id)
        try await eventually { sessions.sessions.first?.state == .prepared }
        #expect(sessions.sessionMode(key, in: session) == .tui)
        #expect(store.focusedPane == shell)

        let addressed = DesktopActionContext(model: model, workspaces: workspaces, workspace: workspace, pane: session)
        #expect(try DesktopAction.named("toggle-chat").perform(addressed).pane == session.id)
        #expect(sessions.sessionMode(key, in: session) == .chat)
        #expect(sessions.sessions.first?.state == .pending)
    }

    @Test func restoredHeadlessPanesStayInChatWithoutPreparingATerminal() async throws {
        let workspaces = SessionsWorkspaceRegistry(localMachineId: location.machineId)
        let task = WorkWorkspaceKey(repository: "repo", kind: .task, id: "task")
        let workspace = workspaces.open(task, title: "Task", location: location)
        let query = RegistryQuery { args, _ in
            Issue.record("A headless pane asked for \(args)")
            throw CancellationError()
        }
        let sessions = workspace.sessionStore(repoPath: location.worktree, query: query)
        let interactive = try session("interactive-\(UUID())", at: location)
        let running = TaskSession(id: "run-\(UUID())", title: "Implement", interactive: false,
                                  graphLfProcessId: nil, completedAt: nil)
        let ended = TaskSession(id: "run-\(UUID())", title: "Review", interactive: false,
                                graphLfProcessId: nil, completedAt: 1)
        let saved = MultiplexerStore(layout: .split(.vertical,
            first: .leaf(PaneState(id: "running", content: .session(id: running.id, location: location))),
            second: .leaf(PaneState(id: "ended", content: .session(id: ended.id, location: location))), ratio: 0.5))
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let layouts = PaneLayoutStore(directory: directory)
        try layouts.save(saved.paneLayout(files: nil, drafts: []), machineId: location.machineId, work: task)
        workspace.startPersistence(layouts: layouts, query: query) { workspaces.continueOpenings() }
        workspaces.openWarmConversations(store: sessions)
        #expect(workspaces.preparationCount == 0)
        try await eventually { !workspace.isLoadingSavedLayout }
        // The layout can arrive before task.get. An unclassified ID is not
        // permission to prepare a terminal.
        workspaces.openWarmConversations(store: sessions)
        #expect(workspaces.preparationCount == 0)
        let inventory = [running, ended]
        workspaces.taskSessionInventory = { _ in inventory }
        workspaces.continueOpenings()
        await workspaces.openConversation(in: workspace, store: sessions)
        #expect(workspaces.preparationCount == 0)
        #expect(sessions.sessions.isEmpty)

        let notices = NoticeCenter()
        let context = PaneContext(notices: { notices }, taskSessions: { _ in inventory })
        let transcripts = SessionTranscriptRegistry.shared
        for pane in workspace.multiplexer.layout.allPanes {
            let key = try #require(SessionTranscriptKey(pane: pane, workspace: workspace))
            let model = await transcripts.open(key, in: sessions).model
            let endedHere = key.sessionId == ended.id
            let session = TranscriptSession(interactive: false, title: endedHere ? "Review" : "Implement",
                skill: endedHere ? "review" : "implement", endedAt: endedHere ? ended.completedAt.map(UnixSeconds.init(rawValue:)) : nil,
                    harness: nil, model: nil, modelSwitch: nil)
            model.apply(.available(ChatTranscript(source: .noConversation, session: session)))
            let view = SessionPaneView(pane: pane, isFocused: true, sessions: sessions, workspace: workspace,
                                       context: context, onFocus: { _, _ in })
            let inspected = try view.inspect()
            let chat = try inspected.find(SessionChatView.self).actualView()
            #expect(chat.model === model)
            #expect(chat.actions.openTerminal == nil)
            if endedHere {
                _ = try chat.inspect().find(text: "Ended · read-only")
            } else {
                _ = try chat.inspect().find(ChatComposerControls.self)
            }
            let strip = try inspected.find(viewWithAccessibilityIdentifier: "pane-strip-\(pane.id)")
            _ = try strip.find(text: endedHere ? "review · Review" : "implement · Implement")
            #expect(strip.findAll(ChatHeaderControls.self).isEmpty)
            #expect(try chat.inspect().findAll(ChatHeaderControls.self).isEmpty)
            for identifier in ["session-view-mode", "pane-refresh-session", "pane-reset-session"] {
                #expect(throws: (any Error).self) { try inspected.find(viewWithAccessibilityIdentifier: identifier) }
            }
            #expect(inspected.findAll(SessionPaneHandoffMonitor.self).isEmpty)
            #expect(inspected.findAll(GhosttyTerminalView.self).isEmpty)
            #expect(inspected.findAll(ConversationPlaceholder.self).isEmpty)
        }

        // Replacing the ended pane must leave the running one alone, and the
        // existing interactive preparation must retain its TUI.
        sessions.reconcile([interactive])
        sessions.adoptPreparation(interactive)
        let endedPane = try #require(workspace.multiplexer.pane(forSessionId: ended.id))
        workspace.showSession(interactive.id, at: location, replacing: endedPane)
        #expect(workspace.multiplexer.layout.pane(for: endedPane.id)?.sessionId == interactive.id)
        #expect(workspace.multiplexer.pane(forSessionId: running.id) != nil)
        let pane = try #require(workspace.multiplexer.pane(forSessionId: interactive.id))
        let view = SessionPaneView(pane: pane, isFocused: true, sessions: sessions, workspace: workspace,
                                   context: context, onFocus: { _, _ in })
        _ = try view.inspect().find(viewWithAccessibilityIdentifier: "session-view-mode")
        _ = try view.inspect().find(GhosttyTerminalView.self)
        await sessions.select(interactive.id)
    }

    @Test func fileReferencesKeepTheLocusAndUseTerminalLinkValidation() throws {
        let file = SessionPaneView.chatFile("docs/a #100%.md", line: 21, at: location, localMachine: "other-machine")
        #expect(file == .file(.init(path: "/fixture/task/docs/a #100%.md", host: nil, lines: 21...21)))
        for path in ["../outside.md", "nested/../outside.md", "unsafe\u{202E}.md", "unsafe\n.md"] {
            #expect(SessionPaneView.chatFile(path, line: nil, at: location, localMachine: location.machineId).refusal != nil)
        }
        #expect(SessionPaneView.chatFile("~/note.md", line: nil, at: location, localMachine: "other-machine").refusal != nil)
        #expect(SessionPaneView.chatFile("~/note.md", line: nil, at: location, localMachine: location.machineId)
            == .file(.init(path: NSHomeDirectory() + "/note.md", host: nil, lines: nil)))
    }

    @Test func chatOpensWithoutATerminalAndKeepsItsDraftAfterTUI() async throws {
        let workspace = SessionsWorkspace(key: .init(repository: "repo", kind: .task, id: "task"),
            title: "Task", location: location, localMachineId: location.machineId, opensUnvisitedWork: false)
        let closed = try session("chat-\(UUID())", at: location, state: .closed)
        let calls = Mutex<[[String]]>([])
        let resume = AsyncStream<Void>.makeStream()
        defer { resume.continuation.finish() }
        let query = RegistryQuery { args, _ in
            calls.withLock { $0.append(args) }
            for await _ in resume.stream { break }
            return String(decoding: try JSONEncoder().encode(closed), as: UTF8.self)
        }
        // Use the repository store, where the Work window's viewer lives.
        let sessions = SessionsStore(repoPath: location.worktree, query: query)
        sessions.reconcile([closed])
        workspace.multiplexer.load(sessionId: closed.id, location: location)
        let pane = try #require(workspace.multiplexer.sessionPane)
        let key = try #require(SessionTranscriptKey(pane: pane, workspace: workspace))
        let transcripts = SessionTranscriptRegistry.shared
        let transcript = await transcripts.open(key, in: sessions)
        transcript.model.draft = "An unsent message"
        let notices = NoticeCenter()
        let view = SessionPaneView(pane: pane, isFocused: true, sessions: sessions, workspace: workspace,
            context: PaneContext(notices: { notices }), onFocus: { _, _ in })

        #expect(transcripts.mode(for: key) == nil)
        #expect(!workspace.canOpenTerminals)
        _ = try view.inspect().find(ChatComposerControls.self)
        #expect(try view.inspect().findAll(ConversationPlaceholder.self).isEmpty)
        #expect(try view.inspect().findAll(GhosttyTerminalView.self).isEmpty)
        #expect(try view.inspect().findAll(ChatHeaderControls.self).isEmpty)
        #expect(calls.withLock { $0 }.isEmpty)

        try view.inspect().find(viewWithAccessibilityIdentifier: "session-mode-tui").button().tap()
        try await eventually { !calls.withLock { $0 }.isEmpty }
        #expect(calls.withLock { $0 } == [["session", "resume", closed.id, "--prepare", "--json"]])
        _ = try view.inspect().find(SessionOpeningView.self)
        #expect(try view.inspect().findAll(ChatComposerControls.self).isEmpty)

        resume.continuation.finish()
        try await eventually { sessions.sessions.first?.state == .prepared }
        _ = try view.inspect().find(GhosttyTerminalView.self)
        #expect(try view.inspect().findAll(ChatComposerControls.self).isEmpty)

        let agent = TranscriptSession(interactive: true, title: closed.title, skill: nil, endedAt: nil,
                                      harness: "pi", model: "anthropic/sonnet", modelSwitch: .liveModelSwitch)
        transcript.model.apply(.available(ChatTranscript(source: .read, session: agent)))
        let dock = try view.inspect().find(viewWithAccessibilityIdentifier: "terminal-model-dock")
        #expect(try dock.fixedHeight() == 28)
        _ = try dock.find(viewWithAccessibilityIdentifier: "harness-model-switcher").find(text: "anthropic/sonnet")

        try view.inspect().find(viewWithAccessibilityIdentifier: "session-mode-chat").button().tap()
        let chat = try view.inspect().find(SessionChatView.self).actualView()
        _ = try chat.inspect().find(ChatComposerControls.self)
        #expect(chat.model === transcript.model)
        #expect(chat.model.draft == "An unsent message")
        #expect(try view.inspect().findAll(HarnessModelSwitcherView.self).count == 1)
        #expect(sessions.sessions.first?.state == .pending)
        #expect(transcripts.mode(for: key) == .chat)
    }

    @Test func returningToChatDiscardsAnInFlightTerminalPreparation() async throws {
        let record = try session("late-\(UUID())", at: location)
        let answer = AsyncStream<Void>.makeStream()
        defer { answer.continuation.finish() }
        let query = RegistryQuery { _, _ in
            for await _ in answer.stream { break }
            return String(decoding: try JSONEncoder().encode(record), as: UTF8.self)
        }
        let workspace = SessionsWorkspace(key: .init(repository: "repo", kind: .task, id: "task"),
            title: "Task", location: location, localMachineId: location.machineId)
        let sessions = workspace.sessionStore(repoPath: location.worktree, query: query)
        sessions.reconcile([record])
        workspace.multiplexer.load(sessionId: record.id, location: location)
        let pane = try #require(workspace.multiplexer.sessionPane)
        let key = try #require(SessionTranscriptKey(pane: pane, workspace: workspace))
        SessionTranscriptRegistry.shared.setMode(.tui, for: key)

        let opening = Task { await sessions.select(record.id) }
        try await eventually { sessions.sessions.first?.state == .opening }
        sessions.showSessionMode(.chat, in: pane, workspace: workspace)
        answer.continuation.finish()
        await opening.value

        #expect(sessions.sessions.first?.state == .pending)
        #expect(sessions.sessions.first?.surface == nil)
        #expect(SessionTranscriptRegistry.shared.mode(for: key) == .chat)
    }

    @Test(arguments: [false, true])
    func offscreenPrefetchWaitsForVisibilityAndRestoresOnlySavedTUI(savedTUI: Bool) async throws {
        let record = try session("prefetched-\(UUID())", at: location, state: .closed)
        let key = WorkWorkspaceKey(repository: "repo", kind: .wave, id: "wave")
        let resumes = Mutex(0)
        let query = RegistryQuery { args, _ in
            if args == ["session", "resume", record.id, "--prepare", "--json"] {
                resumes.withLock { $0 += 1 }
            } else {
                #expect(args == ["session", "resume", "--work", key.id, "--prepare", "--json"])
            }
            return String(decoding: try JSONEncoder().encode(record), as: UTF8.self)
        }
        let registry = SessionsWorkspaceRegistry(localMachineId: location.machineId)
        let sessions = SessionsStore(repoPath: location.worktree, query: query, surfaces: registry.surfaces)
        registry.prefetchPrimary(key, title: "Wave", location: location)
        let workspace = try #require(registry.retained(key))
        #expect(registry.visibleWork.isEmpty)

        registry.openWarmConversations(store: sessions)
        try await eventually { registry.preparationCount == 0 }
        let pane = try #require(workspace.multiplexer.pane(forSessionId: record.id))
        let transcript = try #require(SessionTranscriptKey(pane: pane, workspace: workspace))
        if savedTUI { SessionTranscriptRegistry.shared.setMode(.tui, for: transcript) }
        #expect(sessions.sessions.first?.state == .pending)
        #expect(resumes.withLock { $0 } == 0)

        registry.present(open: [key], shown: [key])
        if savedTUI {
            try await eventually { sessions.sessions.first?.state == .prepared }
            #expect(sessions.sessionMode(transcript, in: pane) == .tui)
            #expect(resumes.withLock { $0 } == 1)
        } else {
            #expect(sessions.sessions.first?.state == .pending)
            #expect(sessions.sessionMode(transcript, in: pane) == .chat)
            #expect(resumes.withLock { $0 } == 0)
        }
    }

    @Test func hiddenWorkDetachesAndRestoresOnlyItsSavedTUI() async throws {
        let record = try session("hidden-\(UUID())", at: location)
        let calls = Mutex(0)
        let query = RegistryQuery { args, _ in
            #expect(args == ["session", "resume", record.id, "--prepare", "--json"])
            calls.withLock { $0 += 1 }
            return String(decoding: try JSONEncoder().encode(record), as: UTF8.self)
        }
        let registry = SessionsWorkspaceRegistry(localMachineId: location.machineId)
        let first = WorkWorkspaceKey(repository: "repo", kind: .task, id: "first")
        let second = WorkWorkspaceKey(repository: "repo", kind: .task, id: "second")
        let workspace = registry.open(first, title: "First", location: location)
        let other = registry.workspace(for: second, title: "Second", location: location)
        other.multiplexer.load(sessionId: "other", location: location)
        let sessions = SessionsStore(repoPath: location.worktree, query: query, surfaces: registry.surfaces)
        sessions.reconcile([record])
        sessions.adoptPreparation(record)
        workspace.multiplexer.load(sessionId: record.id, location: location)
        let pane = try #require(workspace.multiplexer.sessionPane)
        let key = try #require(SessionTranscriptKey(pane: pane, workspace: workspace))
        let transcripts = SessionTranscriptRegistry.shared
        let transcript = await transcripts.open(key, in: sessions)
        transcript.model.draft = "Keep this message"
        registry.openWarmConversations(store: sessions)

        registry.present(open: [second], shown: [second])
        #expect(workspace.presented, "Warm Work retains its workspace")
        #expect(sessions.sessions.first?.state == .pending)
        #expect(transcripts.mode(for: key) == .tui)
        #expect(calls.withLock { $0 } == 0)

        registry.present(open: [first], shown: [first])
        try await eventually { sessions.sessions.first?.state == .prepared }
        #expect(calls.withLock { $0 } == 1)

        sessions.showSessionMode(.chat, in: pane, workspace: workspace)
        registry.present(open: [second], shown: [second])
        registry.present(open: [first], shown: [first])
        #expect(transcripts.mode(for: key) == .chat)
        #expect(transcript.model.draft == "Keep this message")
        #expect(sessions.sessions.first?.state == .pending)
        #expect(calls.withLock { $0 } == 1)
    }

    @Test(arguments: [false, true])
    func taskChatReadsBeforeSendingAnExplicitSessionSteer(dormant: Bool) async throws {
        let workspace = SessionsWorkspace(key: .init(repository: "repo", kind: .task, id: "task"),
            title: dormant ? "Auto Task" : "Closed child", location: location, localMachineId: location.machineId)
        let closed = try session("chat-\(UUID())", at: location, state: .closed)
        let task = workspace.key.taskId
        let pages = try #require(try loadFixture("session_transcript.json")["pages"] as? [[String: Any]])
        var page = pages[dormant ? 1 : 0]
        page["session_id"] = closed.id
        let tail = RawJSON(try JSONSerialization.data(withJSONObject: page))
        let receipt = RawJSON(try loadFixtureData("task_steer_receipt.json"))
        let writes = Mutex<[ServedWrite]>([])
        let query = RegistryQuery(serve: { read in
            guard read == .sessionTranscript(id: closed.id, task: task, before: nil) else {
                throw CancellationError()
            }
            return ReadOutput(tail)
        }, change: { write, _ in
            writes.withLock { $0.append(write) }
            return ServerAnswer(result: receipt, revisions: nil)
        }) { argv, _ in
            Issue.record("Chat tried to launch a terminal: \(argv)")
            throw CancellationError()
        }
        let sessions = SessionsStore(repoPath: location.worktree, query: query)
        sessions.reconcile([closed])
        workspace.multiplexer.load(sessionId: closed.id, location: location)
        let pane = try #require(workspace.multiplexer.sessionPane)
        let key = try #require(SessionTranscriptKey(pane: pane, workspace: workspace))
        let transcript = await SessionTranscriptRegistry.shared.open(key, in: sessions)
        let host = UUID()
        transcript.activate(host)
        defer { transcript.deactivate(host) }
        try await eventually { transcript.model.reading.current != nil }
        #expect(transcript.model.reading.value?.source == (dormant ? .read : .noConversation))
        #expect(transcript.model.latestKey != nil || !dormant)
        let notices = NoticeCenter()
        let view = SessionPaneView(pane: pane, isFocused: true, sessions: sessions, workspace: workspace,
            context: PaneContext(notices: { notices }), onFocus: { _, _ in })
        let chat = try view.inspect().find(SessionChatView.self).actualView()
        _ = try chat.inspect().find(ChatComposerControls.self)
        #expect(writes.withLock { $0 }.isEmpty)
        #expect(try view.inspect().findAll(GhosttyTerminalView.self).isEmpty)

        chat.model.draft = "Check the retry budget"
        await chat.model.submit(using: chat.actions.steer)
        #expect(writes.withLock { $0 } == [.sessionSteer(directory: location.worktree, session: closed.id,
            wave: nil, task: task, message: "Check the retry budget", delivery: .immediate)])
        #expect(sessions.sessions.first?.state == .pending)
        #expect(sessions.localTerminal(for: closed) == nil)
    }

    @Test func waitingInTerminalOpensTUIAndKeepsConnectionFailureVisible() async throws {
        let workspace = SessionsWorkspace(key: .init(repository: "repo", kind: .task, id: "task"),
            title: "Task", location: location, localMachineId: location.machineId)
        let calls = Mutex(0)
        let query = RegistryQuery { args, _ in
            #expect(args.prefix(2) == ["session", "resume"])
            calls.withLock { $0 += 1 }
            throw RegistryQueryError("Terminal unavailable")
        }
        let sessions = workspace.sessionStore(repoPath: location.worktree, query: query)
        let prompt = "Approve the command"
        let record = try session("chat-\(UUID())", at: location, status: .init(seen: true, records: [
            .init(state: .blocked, id: nil, kind: nil, progress: nil, app: nil, title: nil, msg: prompt),
        ]))
        sessions.reconcile([record])
        workspace.multiplexer.load(sessionId: record.id, location: location)
        let pane = try #require(workspace.multiplexer.sessionPane)
        let key = try #require(SessionTranscriptKey(pane: pane, workspace: workspace))
        let transcript = await SessionTranscriptRegistry.shared.open(key, in: sessions)
        transcript.model.apply(.available(ChatTranscript(source: .read)))
        let notices = NoticeCenter()
        let view = SessionPaneView(pane: pane, isFocused: true, sessions: sessions, workspace: workspace,
            context: PaneContext(notices: { notices }), onFocus: { _, _ in })

        _ = try view.inspect().find(text: "Waiting in terminal")
        try view.inspect().find(button: "Open TUI").tap()
        try await eventually { sessions.sessions.first?.error == "Terminal unavailable" }
        #expect(calls.withLock { $0 } == 1)
        _ = try view.inspect().find(text: "Session failed to open")
        #expect(try view.inspect().findAll(ChatComposerControls.self).isEmpty)
    }

    private func session(_ id: String, at location: WorkspaceIdentity, status: ProgramStatusRecords? = nil,
                         state: SessionState? = nil) throws -> SessionRecord {
        var wire = try loadFixture("session.json")
        wire["id"] = id
        wire["workspace"] = ["machine_id": location.machineId, "worktree": location.worktree,
                              "task_id": "task", "unavailable": NSNull()]
        wire["open_argv"] = ["/bin/cat"]
        if let state { wire["state"] = state.rawValue }
        if let status {
            wire["program_status"] = try JSONSerialization.jsonObject(with: JSONEncoder().encode(status))
        }
        return try JSONDecoder().decode(SessionRecord.self, from: JSONSerialization.data(withJSONObject: wire))
    }

    private func chatFixture(at checkout: WorkspaceIdentity? = nil, query: RegistryQuery,
                             workItems: [RoadmapTask] = [], kind: WorkWorkspaceKey.Kind = .task) async throws
        -> (SessionPaneView, SessionChatModel, SessionsWorkspace, SessionsWorkspaceRegistry, WorkModel) {
        let checkout = checkout ?? location
        let workspaces = SessionsWorkspaceRegistry(localMachineId: location.machineId, opensUnvisitedWork: false)
        let key = WorkWorkspaceKey(repository: "repo", kind: kind, id: kind == .repository ? "repo" : "task")
        let workspace = workspaces.workspace(for: key, title: "Task", location: checkout)
        let model = WorkModel(query: query)
        model.bindWorkspaces(workspaces, repository: key.repository)
        let sessions = workspaces.sessionStore(repository: key.repository, repoPath: checkout.worktree, query: query)
        let record = try session("chat-\(UUID())", at: checkout)
        sessions.reconcile([record])
        workspace.multiplexer.load(sessionId: record.id, location: checkout)
        let pane = try #require(workspace.multiplexer.sessionPane)
        let transcriptKey = try #require(SessionTranscriptKey(pane: pane, workspace: workspace))
        let transcripts = SessionTranscriptRegistry.shared
        transcripts.setMode(.chat, for: transcriptKey)
        let transcript = await transcripts.open(transcriptKey, in: sessions)
        var context = model.paneContext(in: workspace, sessions: sessions)
        if !workItems.isEmpty { context.chatWorkItems = { workItems } }
        let view = SessionPaneView(pane: pane, isFocused: true, sessions: sessions, workspace: workspace,
                                   context: context, onFocus: { _, _ in })
        return (view, transcript.model, workspace, workspaces, model)
    }

    @Test(arguments: [WorkWorkspaceKey.Kind.task, .repository])
    func remoteImageDropWaitsForWakeAndUsesTheSessionRoute(kind: WorkWorkspaceKey.Kind) async throws {
        let remote = WorkspaceIdentity(machineId: "mini", worktree: location.worktree)
        let path = ".lf/scratch/attachments/Camera-Roll-a1b2c3d4.png"
        let operations = Mutex<[ServerOperation]>([])
        let query = RegistryQuery(operate: { operation in
            operations.withLock { $0.append(operation) }
            return RawJSON(try JSONEncoder().encode(SessionImageSaved(path: path, byteCount: 192)))
        }) { _, _ in throw CancellationError() }
        let (view, model, workspace, _, _) = try await chatFixture(at: remote, query: query, kind: kind)
        let pane = try #require(workspace.multiplexer.sessionPane)
        let key = try #require(SessionTranscriptKey(pane: pane, workspace: workspace))
        let composer = try view.inspect().find(ChatComposerControls.self).actualView()
        let tiff = try ChatCraftTests.imageData(.tiff)
        let provider = NSItemProvider(item: tiff as NSData, typeIdentifier: UTType.tiff.identifier)
        provider.suggestedName = "Camera Roll.tiff"

        model.beginWaking()
        #expect(composer.dropImages([provider]))
        try await eventually { !model.isAttachingImage }
        _ = try composer.inspect().find(text: "Wait for the Machine to wake before attaching images.")
        #expect(operations.withLock { $0 }.isEmpty)
        #expect(model.composerDraft.attachments.isEmpty)

        model.stopWaitingForMachine()
        #expect(composer.dropImages([provider]))
        _ = try composer.inspect().find(text: "Attaching image…")
        try await eventually { !model.isAttachingImage }
        #expect(model.imageError == nil)
        #expect(model.composerDraft.attachments == [.image(path: path, byteCount: 192)])
        let writes = operations.withLock { $0 }
        #expect(writes.count == 1)
        guard case let .sessionImageSave(session, task, machine, name, contentBase64) = writes.first else {
            Issue.record("Expected a Session image upload")
            return
        }
        #expect(session == key.sessionId)
        #expect(task == workspace.key.taskId)
        #expect(machine == (kind == .task ? nil : remote.machineId))
        #expect(name == "Camera Roll")
        let contents = try #require(Data(base64Encoded: contentBase64))
        #expect(contents.starts(with: [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]))
    }

    @Test func shellUsesTheSessionCheckoutAndRefusesTheSamePathOnAnotherMachine() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("chat-shell-\(UUID())")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let query = RegistryQuery { _, _ in throw RegistryQueryError("Shell doesn't steer") }
        let local = WorkspaceIdentity(machineId: location.machineId, worktree: root.path)
        let (view, chat, workspace, _, _) = try await chatFixture(at: local, query: query)
        let command = #"pwd -P"#
        chat.draft = "!" + command
        let sharedView = try view.inspect().find(SessionChatView.self).actualView()
        let previousRun = try #require(sharedView.actions.runShell)
        #expect(try !view.inspect().find(button: "Run").isDisabled())
        let output = try await previousRun(command)
        let physicalPath = try #require(realpath(root.path, nil))
        defer { free(physicalPath) }
        #expect(output == .shell(command: command, output: String(cString: physicalPath) + "\n",
                                 exitCode: 0, truncated: false))
        #expect(chat.submissions.isEmpty)

        _ = workspace.follow(owner: "mini")
        chat.draft = "!" + command
        _ = try view.inspect().find(text: "Checkout is on mini. Use the Shell tab (⌃`).")
        #expect(try view.inspect().find(button: "Run").isDisabled())
        await #expect(throws: RegistryQueryError.self) { try await previousRun(command) }
        #expect(chat.draft == "!" + command)

        let remote = WorkspaceIdentity(machineId: "studio", worktree: root.path)
        let (remoteView, remoteChat, _, _, _) = try await chatFixture(at: remote, query: query)
        remoteChat.draft = "!"
        _ = try remoteView.inspect().find(text: "Checkout is on studio. Use the Shell tab (⌃`).")
        #expect(try remoteView.inspect().find(button: "Run").isDisabled())
    }

    #if canImport(GhosttyKit)
    @Test func browserTabKeysAndReloadLeaveTheChatComposerTyping() async throws {
        _ = NSApplication.shared
        let (view, chat, workspace, workspaces, model) = try await chatFixture(
            query: RegistryQuery { _, _ in throw RegistryQueryError("Fixture only") })
        let store = workspace.multiplexer
        let firstURL = try #require(URL(string: "https://first.invalid"))
        let secondURL = try #require(URL(string: "https://second.invalid"))
        let first = try #require(BrowserTab.page(firstURL))
        let second = try #require(BrowserTab.page(secondURL))
        let html = "<title>Background</title><input autofocus>"
        let local = try #require(URL(string: "data:text/html;base64," + Data(html.utf8).base64EncodedString()))
        let firstPage = workspace.pages.view(for: first.id, url: local)
        let secondPage = workspace.pages.view(for: second.id, url: local)
        store.showBrowser(first, location: location, focus: false)
        store.showBrowser(second, focus: false)
        store.showBrowser(first, focus: false)

        let window = KeyWindow(contentRect: CGRect(x: 0, y: 0, width: 880, height: 540),
                               styleMask: .titled, backing: .buffered, defer: false)
        window.contentView = NSHostingView(rootView: WorkspacePanesView(workspace: workspace, isFocused: true,
            sessions: view.sessions, context: view.context, onFocus: { pane, _ in store.setFocusedPane(pane) }))
        defer { window.contentView = nil }
        let monitor = DesktopActionMonitor(context: {
            DesktopActionContext(model: model, workspaces: workspaces, workspace: workspace, pane: store.focusedPane)
        }, failed: { Issue.record($0) }).makeCoordinator()
        func press(_ characters: String, _ code: UInt16, _ modifiers: NSEvent.ModifierFlags) throws -> Bool {
            monitor.handle(try terminalKeyEvent(characters, code, modifiers), in: window)
        }

        try await window.settle {
            window.descendants(ChatComposerInputMac.Editor.self).first != nil && firstPage.window === window
        }
        let composer = try #require(window.descendants(ChatComposerInputMac.Editor.self).first)
        try #require(window.makeFirstResponder(composer))
        #expect(try press("\u{F703}", 124, [.command, .control]))
        try await window.settle { secondPage.window === window && secondPage.title == "Background" }
        #expect(store.browserPane?.content.selectedTabID == second.id)
        #expect(composer.window === window)
        #expect(window.firstResponder === composer)
        #expect(!secondPage.acceptsFirstResponder)
        secondPage.reload()
        try await window.settle { !secondPage.isLoading }
        #expect(window.firstResponder === composer)
        composer.keyDown(with: try terminalKeyEvent("x", 7, windowNumber: window.windowNumber))
        #expect(chat.draft == "x")

        #expect(try press("\u{F702}", 123, [.command, .control]))
        try await window.settle { firstPage.window === window }
        #expect(window.firstResponder === composer)
        #expect(try press("\u{F702}", 123, [.command, .control]))
        #expect(store.browserPane?.content.selectedBrowserTab == .files && workspace.browserPage == .files)
        #expect(try press("\u{F702}", 123, [.command, .control]))
        #expect(workspace.browserPage == .changes)
        #expect(try press("\u{F703}", 124, [.command, .control]))
        #expect(workspace.browserPage == .files)
        #expect(try press("\u{F703}", 124, [.command, .control]))
        try await window.settle { firstPage.window === window }
        #expect(window.firstResponder === composer)
        #expect(try press("l", 37, [.command, .option]))
        try await window.settle { window.firstResponder === firstPage }
        #expect(store.focusedPane.kind == .browser)
        #expect(try press("l", 37, [.command, .option]))
        try await window.settle { store.focusedPane.kind == .session && window.firstResponder !== firstPage }

        let point = firstPage.convert(CGPoint(x: 25, y: 25), to: nil)
        let click = try #require(NSEvent.mouseEvent(with: .leftMouseDown, location: point, modifierFlags: [],
            timestamp: 0, windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1))
        firstPage.mouseDown(with: click)
        #expect(store.focusedPane.kind == .browser)
        #expect(window.firstResponder === firstPage)
    }

    @Test(.requiresDisplay, .timeLimit(.minutes(1)))
    func renderedTaskHTMLAutofocusAndReloadLeaveExistingEditorAlone() async throws {
        _ = NSApplication.shared
        let window = KeyWindow(contentRect: CGRect(x: 0, y: 0, width: 720, height: 430),
                               styleMask: .titled, backing: .buffered, defer: false)
        let root = try #require(window.contentView)
        let editor = NSTextView(frame: CGRect(x: 0, y: 0, width: 300, height: 400))
        root.addSubview(editor)
        try #require(window.makeFirstResponder(editor))
        let (loads, completed) = AsyncStream<Void>.makeStream()
        var nextLoad = loads.makeAsyncIterator()
        func page(_ title: String) -> TaskHTMLView {
            TaskHTMLView(html: """
                <title>\(title)</title><input autofocus><input id="scripted">
                <script>window.focus(); document.querySelector("#scripted").focus();</script>
                """,
                         baseURL: nil, ready: { completed.yield(()) })
        }
        let host = NSHostingView(rootView: page("First"))
        host.frame = CGRect(x: 350, y: 0, width: 365, height: 400)
        root.addSubview(host)
        defer {
            completed.finish()
            window.orderOut(nil)
            window.contentView = nil
        }
        window.orderFront(nil)
        window.layoutIfNeeded()
        try #require(await nextLoad.next() != nil)
        #expect(window.firstResponder === editor)
        host.rootView = page("Updated")
        window.layoutIfNeeded()
        try #require(await nextLoad.next() != nil)
        #expect(window.firstResponder === editor)
        editor.keyDown(with: try terminalKeyEvent("x", 7, windowNumber: window.windowNumber))
        #expect(editor.string == "x")
    }

    @Test func hostedChatKeysShareTheRegistryAndLeaveTextAndOtherPanesAlone() async throws {
        _ = NSApplication.shared
        NSApp.accessibilitySetValue(true, forAttribute: NSAccessibility.Attribute(rawValue: "AXEnhancedUserInterface"))
        let defaults = UserDefaults.standard
        let activityKey = UserDefaults.chatActivityKey
        let previousActivity = defaults.object(forKey: activityKey)
        defaults.set(ChatActivity.grouped.rawValue, forKey: activityKey)
        defer { defaults.set(previousActivity, forKey: activityKey) }
        let fixture = try await chatFixture(query: RegistryQuery { _, _ in throw RegistryQueryError("Fixture only") })
        let (view, chat, workspace, workspaces, model) = fixture
        let reply = ChatItem(key: .init(sourceGen: "keys", recordLocator: "1", partOrdinal: 0),
                             content: .message(body: ChatText("Read the keyboard fixture")))
        let turn = ChatTurn(key: reply.key, conversation: .init(harness: "codex", agentSessionID: "keys"),
                            state: .ended, items: [reply])
        let older = (1...30).map { index in
            let item = ChatItem(key: .init(sourceGen: "older-keys", recordLocator: String(index), partOrdinal: 0),
                                content: .message(body: ChatText("Earlier reply \(index)")))
            return ChatTurn(key: item.key, conversation: turn.conversation, state: .ended, items: [item])
        }
        chat.apply(.available(ChatTranscript(source: .read, turns: older + [turn])))
        let window = KeyWindow(contentRect: CGRect(x: 0, y: 0, width: 680, height: 540),
                               styleMask: .titled, backing: .buffered, defer: false)
        window.contentView = NSHostingView(rootView: view)
        defer { window.contentView = nil }
        func context() -> DesktopActionContext {
            DesktopActionContext(model: model, workspaces: workspaces, workspace: workspace, pane: workspace.multiplexer.focusedPane)
        }
        let monitor = DesktopActionMonitor(context: context, failed: { Issue.record($0) }).makeCoordinator()
        func press(_ text: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = []) throws -> Bool {
            let event = try terminalKeyEvent(text, code, flags, windowNumber: window.windowNumber)
            if monitor.handle(event, in: window) { return true }
            if let editor = window.firstResponder as? ChatComposerInputMac.Editor { editor.keyDown(with: event) }
            return false
        }
        func editor() -> ChatComposerInputMac.Editor? { window.descendants(ChatComposerInputMac.Editor.self).first }
        try await window.settle { editor() != nil }
        let composer = try #require(editor())
        let stream = try #require(window.firstResponder)
        #expect(try press("?", 44, .shift))
        #expect(chat.commandListOpen)
        _ = try press("j", 38)
        #expect(chat.focusedTurn == nil)
        let available = DesktopAction.all.filter { $0.name.hasPrefix("chat-") && $0.available(context()) }
        #expect(available.count == 11)
        let chatView = try view.inspect().find(SessionChatView.self).actualView()
        let commands = chatView.actions.commands()
        #expect(commands.map(\.id) == available.map(\.name))
        #expect(commands.map(\.keys) == available.map { $0.keys.map(\.display).joined(separator: " / ") })
        #expect(try !press("k", 40, .command))  // Navigate keeps ⌘K.
        try await window.settle { window.firstResponder is NSTextView && window.firstResponder !== composer }
        #expect(try press("\u{1B}", 53))
        try await window.settle { window.firstResponder === stream }
        #expect(!chat.commandListOpen)
        func timeline(in host: NSWindow) -> NSScrollView? {
            chat.transcriptScroll.scrollView(in: host)
        }
        // A Session reading can feed more than one host. Paging uses the event's window.
        let other = KeyWindow(contentRect: window.frame, styleMask: .titled, backing: .buffered, defer: false)
        other.contentView = NSHostingView(rootView: chatView)
        defer { other.contentView = nil }
        try await other.settle { timeline(in: other) != nil }
        let otherScroll = try #require(timeline(in: other))
        let otherOffset = otherScroll.contentView.bounds.origin.y
        let scroll = try #require(timeline(in: window))
        let latest = scroll.contentView.bounds.origin.y
        #expect(try press("\u{F72C}", 116))
        #expect(scroll.contentView.bounds.origin.y != latest)
        #expect(otherScroll.contentView.bounds.origin.y == otherOffset)
        // Both offscreen windows report themselves as key. Only the primary host
        // should mount the shared model's Find field and request keyboard focus.
        other.contentView = NSView()
        #expect(!chat.isFollowingLatest)
        #expect(try press("\u{F729}", 115))
        let oldest = scroll.contentView.bounds.origin.y
        #expect(oldest != latest)
        #expect(try press("\u{F72D}", 121))
        #expect(scroll.contentView.bounds.origin.y != oldest)
        #expect(try press("\u{F72B}", 119))
        #expect(chat.isFollowingLatest)
        #expect(try press("k", 40))
        #expect(chat.focusedTurn == reply.key)
        #expect(try press("k", 40))
        #expect(chat.focusedTurn == older.last?.key)
        #expect(try press("j", 38))
        #expect(chat.focusedTurn == reply.key)
        #expect(try press("c", 8))
        #expect(chat.composerDraft.attachments == [.quote(text: "Read the keyboard fixture", source: reply.key)])
        #expect(try press("/", 44))
        try await window.settle { window.firstResponder === composer }
        #expect(try !press("v", 9))
        #expect(chat.draft == "v" && chat.activity == .grouped)
        #expect(try !press("?", 44, .shift))
        #expect(chat.draft == "v?" && !chat.commandListOpen)
        #expect(try press("D", 2, [.command, .shift]))
        #expect(defaults.string(forKey: activityKey) == ChatActivity.full.rawValue)
        try await window.settle { chat.activity == .full }
        #expect(try press("s", 1, .command))
        #expect(chat.draft.isEmpty && chat.stash?.attachments.count == 1)
        #expect(try press("s", 1, .command))
        #expect(chat.draft == "v?" && chat.composerDraft.attachments.count == 1)
        #expect(try press("f", 3, .command))
        #expect(chat.find != nil)
        _ = try press("s", 1, .command)
        #expect(chat.draft == "v?")
        try await window.settle { window.firstResponder is NSTextView && window.firstResponder !== composer }
        #expect(try press("s", 1, .command))
        #expect(chat.draft == "v?")
        chat.citation = ChatCitationSelection(source: reply.key, text: "keyboard")
        #expect(try press("\u{1B}", 53))
        try await window.settle { window.firstResponder === composer }
        #expect(chat.find == nil && chat.citation != nil)
        _ = try press("\u{1B}", 53)
        #expect(chat.citation == nil && window.firstResponder === composer)
        _ = try press("\u{1B}", 53)
        #expect(window.firstResponder !== composer && chat.focusedTurn == reply.key)
        #expect(try press("\u{1B}", 53))
        #expect(chat.focusedTurn == nil)

        chat.jumpToLatest()
        func replyField() -> NSTextField? {
            window.descendants(NSTextField.self).first { $0.stringValue == "Read the keyboard fixture" }
        }
        try await window.settle {
            window.renderForAccessibility()
            return replyField() != nil
        }
        let replyText = try #require(replyField())
        replyText.selectText(nil)
        let selection = try #require(replyText.currentEditor() as? NSTextView)
        selection.setSelectedRange(NSRange(location: 9, length: 8))
        try await window.settle { chat.citation?.text == "keyboard" }
        #expect(try press("\u{1B}", 53))
        #expect(chat.citation == nil)

        let terminal = GhosttyMetalView(terminal: .session("other", machineId: location.machineId))
        other.contentView?.addSubview(terminal)
        try #require(other.makeFirstResponder(terminal))
        #expect(try !monitor.handle(terminalKeyEvent("v", 9), in: other))
        #expect(chat.activity == .full)
        try workspace.toggleShell()
        #expect(workspace.multiplexer.focusedPane.content.kind == .shell)
        #expect(DesktopAction.chatCommands(in: context()).isEmpty)
        #expect(try !press("v", 9))
        #expect(try !press("f", 3, .command))
        #expect(try !press("s", 1, .command))
        let filesPane = try #require(workspace.multiplexer.showBrowser(.files, location: location))
        let files = try workspace.files(for: filesPane.content, task: nil, query: RegistryQuery { _, _ in
            throw RegistryQueryError("Fixture only")
        })
        files.selectFile("Read.swift")
        workspace.multiplexer.setFocusedPane(filesPane.id)
        #expect(try press("f", 3, .command))
        #expect(files.find != nil && chat.find == nil)
        #expect(try !press("s", 1, .command)) // Leave the file's local save shortcut alone.
    }

    @Test func paneEventsRequireTheKeyWindowWithoutASheet() throws {
        _ = NSApplication.shared
        let frame = CGRect(x: 0, y: 0, width: 400, height: 260)
        let window = KeyWindow(contentRect: frame, styleMask: .titled, backing: .buffered, defer: false)
        let overlay = NSWindow(contentRect: frame, styleMask: .titled, backing: .buffered, defer: false)
        let monitor = SessionPaneHandoffMonitor.TrackingView()
        try #require(window.contentView).addSubview(monitor)
        defer { monitor.removeFromSuperview() }
        var handoffs = 0
        monitor.onHandoff = { handoffs += 1; return true }
        let handoff = try terminalKeyEvent("h", 4)

        #expect(!overlay.acceptsPaneEvent(from: overlay))
        #expect(!window.acceptsPaneEvent(from: nil))
        #expect(monitor.handle(handoff, from: overlay) === handoff)
        window.sheetCover = overlay
        #expect(monitor.handle(handoff, from: window) === handoff)
        #expect(handoffs == 0)
        window.sheetCover = nil
        #expect(monitor.handle(handoff, from: window) == nil)
        #expect(handoffs == 1)
    }

    @Test(.requiresDisplay, arguments: [false, true])
    func sheetDismissalKeepsTheReadingOrEditingResponder(editing: Bool) async throws {
        _ = NSApplication.shared
        let frame = CGRect(x: -1000, y: -1000, width: 400, height: 260)
        let window = KeyWindow(contentRect: frame, styleMask: .titled, backing: .buffered, defer: false)
        let overlay = NSWindow(contentRect: frame, styleMask: .titled, backing: .buffered, defer: false)
        final class ReadingResponder: NSView {
            override var acceptsFirstResponder: Bool { true }
        }
        let stream = ReadingResponder()
        let editor = NSTextView(frame: CGRect(origin: .zero, size: frame.size))
        window.contentView?.addSubview(stream)
        window.contentView?.addSubview(editor)
        defer {
            overlay.orderOut(nil)
            window.orderOut(nil)
        }
        window.orderFront(nil)
        try #require(window.makeFirstResponder(editing ? editor : stream))
        let previous = try #require(window.firstResponder)
        window.beginSheet(overlay, completionHandler: nil)
        defer { if window.attachedSheet === overlay { window.endSheet(overlay) } }
        try await window.settle { window.attachedSheet === overlay }
        window.endSheet(overlay)
        try await window.settle { window.attachedSheet == nil && window.firstResponder === previous }
    }

    @Test func handoffKeyOnlyWritesContinuityWhenChatHasReadingFocus() async throws {
        _ = NSApplication.shared
        let operations = Mutex<[ServerOperation]>([])
        let query = RegistryQuery(operate: { operation in
            operations.withLock { $0.append(operation) }
            guard case .sessionReadingHandoff(let session, _, _, _, _, _, _) = operation else {
                throw RegistryQueryError("Unexpected operation")
            }
            return RawJSON(Data("""
                {"session_id":"\(session)","draft":null,"handoff":null,"machine_id":null,"claimed_draft_revision":null}
                """.utf8))
        }, subscribeRead: { read in
            let (lines, output) = AsyncThrowingStream<Data, any Error>.makeStream()
            if case .sessionContinuity(let session, _, _) = read {
                output.yield(Data("""
                    {"answers":null,"unavailable":null,"body":{"session_id":"\(session)","draft":null,"handoff":null,"machine_id":null,"claimed_draft_revision":null},"read_at":null}
                    """.utf8))
            }
            return LineSubscription(lines: lines, checkpoint: { _ in }, cancel: { output.finish() }, unreadable: { nil })
        }) { _, _ in throw RegistryQueryError("Unexpected CLI invocation") }
        let (view, chat, workspace, _, _) = try await chatFixture(query: query)
        let window = KeyWindow(contentRect: CGRect(x: 0, y: 0, width: 680, height: 540),
                               styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = NSHostingView(rootView: view)
        defer { window.contentView = nil }
        let key = ChatItemKey(sourceGen: "keys", recordLocator: "1", partOrdinal: 0)
        let item = ChatItem(key: key, content: .message(body: ChatText("Read on your phone")))
        let turn = ChatTurn(key: key, conversation: .init(harness: "codex", agentSessionID: "keys"),
                            state: .ended, items: [item])
        chat.apply(.available(ChatTranscript(source: .read, turns: [turn])))
        try await window.settle { chat.canHandoffReading }
        let monitor = try #require(window.descendants(SessionPaneHandoffMonitor.TrackingView.self).first)
        let editor = try #require(window.descendants(ChatComposerInputMac.Editor.self).first)
        let h = try terminalKeyEvent("h", 4, windowNumber: window.windowNumber)
        try #require(window.makeFirstResponder(editor))
        #expect(monitor.handle(h, from: window) === h)
        #expect(operations.withLock { $0 }.isEmpty)
        try #require(window.makeFirstResponder(nil))
        let modified = try terminalKeyEvent("h", 4, .command, windowNumber: window.windowNumber)
        #expect(monitor.handle(modified, from: window) === modified)
        chat.openCommandList()
        #expect(monitor.handle(h, from: window) === h)
        chat.closeCommandList()
        try #require(monitor.handle(h, from: window) == nil)
        try await window.settle { chat.continuityNotice != nil }
        #expect(chat.continuityNotice == "Reading position saved for iPhone. This Session keeps running here.")
        let pane = try #require(workspace.multiplexer.sessionPane)
        let transcript = try #require(SessionTranscriptKey(pane: pane, workspace: workspace))
        let writes = operations.withLock { $0 }
        #expect(writes.count == 1)
        if case .sessionReadingHandoff(let session, let task, let seat, let cursor, _, _, _) = writes.first {
            #expect(session == transcript.sessionId && task == transcript.task)
            #expect(seat.device == "Mac" && cursor == key)
        } else { Issue.record("Expected only the reading handoff write") }
        #expect(SessionTranscriptRegistry.shared.mode(for: transcript) == .chat)
        #expect(window.terminalFocus.isEmpty)
    }

    @Test func paneOffersRemoteTaskFilesAndRoadmapReferences() async throws {
        let needles = Mutex<[String?]>([])
        let query = RegistryQuery(serve: { read in
            guard case .taskFilesFind("task", let needle, nil) = read else { throw RegistryQueryError("Fixture only") }
            needles.withLock { $0.append(needle) }
            if needle == nil {
                return ReadOutput(#"{"paths":["Other.swift"],"scratch":[],"latest_scratch_page":null,"truncated":true}"#)
            }
            return ReadOutput(#"{"paths":["Sources/Chat.swift","Sources/ComposerChat.swift"],"scratch":[],"latest_scratch_page":null,"truncated":false}"#)
        }) { _, _ in throw RegistryQueryError("Fixture only") }
        let roadmap = try JSONDecoder().decode(RoadmapSnapshot.self, from: loadFixtureData("roadmap_snapshot.json"))
        let remote = WorkspaceIdentity(machineId: "mini", worktree: location.worktree)
        let (view, _, _, _, _) = try await chatFixture(at: remote, query: query, workItems: roadmap.tasks.items)
        let sharedView = try view.inspect().find(SessionChatView.self).actualView()
        let complete = try #require(sharedView.actions.completions)
        func firstCandidate(for text: String) async throws -> String? {
            let trigger = try #require(ChatCompletionTrigger(in: text, caret: text.utf16.count))
            return await complete(trigger).candidates.first?.token
        }
        #expect(try await firstCandidate(for: "@Ch") == "@Sources/Chat.swift")
        #expect(try await firstCandidate(for: "#89") == "#899")
        #expect(try await firstCandidate(for: "#W2-13") == "#W2-131")
        let skill = try #require(ChatCompletionTrigger(in: "$debug", caret: 6))
        #expect(await complete(skill) == ChatCompletions([], note: "Skill completion needs a local checkout."))
        #expect(needles.withLock { $0 } == [nil, "Ch"])
    }

    @Test(.requiresDisplay)
    func hostedChatKeepsDraftAndReadingPlaceWhenTheViewerDetaches() async throws {
        _ = NSApplication.shared
        GhosttyManager.shared.initialize()
        let location = WorkspaceIdentity(machineId: location.machineId, worktree: NSTemporaryDirectory())
        let workspace = SessionsWorkspace(key: .init(repository: "repo", kind: .task, id: "task"),
            title: "Task", location: location, localMachineId: location.machineId)
        let store = workspace.multiplexer
        let record = try session("native-chat-\(UUID())", at: location)
        let task = try #require(workspace.key.taskId)
        let query = RegistryQuery(subscribeRead: { read in
            #expect(read == .sessionTranscript(id: record.id, task: task, before: nil)
                    || read == .sessionContinuity(session: record.id, task: task))
            let (lines, continuation) = AsyncThrowingStream<Data, any Error>.makeStream()
            return LineSubscription(lines: lines, checkpoint: { _ in }, cancel: { continuation.finish() },
                                    unreadable: { nil })
        }) { argv, _ in
            #expect(argv == ["session", "resume", record.id, "--task", task, "--prepare", "--json"])
            return String(decoding: try JSONEncoder().encode(record), as: UTF8.self)
        }
        let sessions = workspace.sessionStore(repoPath: location.worktree, query: query)
        let notices = NoticeCenter()
        sessions.reconcile([record])
        sessions.adoptPreparation(record)
        store.load(sessionId: record.id, location: location)
        let pane = try #require(store.sessionPane)
        let shellPane = try #require(store.newShell(location: location, focus: false))
        let sessionID = try #require(pane.terminal)
        let shellID = try #require(shellPane.terminal)
        let key = try #require(SessionTranscriptKey(pane: pane, workspace: workspace))
        let transcripts = SessionTranscriptRegistry.shared
        let terminal = workspace.surfaces.view(for: sessionID)
        let shell = workspace.surfaces.view(for: shellID)
        terminal.frame.size = CGSize(width: 480, height: 480)
        terminal.command = echoingSessionRelay
        terminal.workingDirectory = location.worktree
        terminal.createSurface(manager: GhosttyManager.shared)
        // Use the real shell mount with a disposable cat, without asking the local Machine to open a shell.
        let window = KeyWindow(contentRect: CGRect(x: 0, y: 0, width: 960, height: 640),
                               styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = NSHostingView(rootView: HostedPanes(
            pane: pane, shellPaneID: shellPane.id, shellID: shellID, sessions: sessions, workspace: workspace,
            context: PaneContext(notices: { notices })
        ).transaction { $0.disablesAnimations = true })
        defer {
            window.contentView = nil
            workspace.surfaces.release(sessionID)
            shell.destroySurface()
        }
        try await window.settle { window.firstResponder === terminal && shell.window === window }
        try await waitForTerminal(terminal, timeout: .seconds(3)) { terminal.connectionAcceptsInput }

        window.terminalFocus.removeAll()
        sessions.showSessionMode(.chat, in: pane, workspace: workspace)
        try await window.settle {
            terminal.window == nil && transcripts.store(for: key) != nil
        }
        #expect(!workspace.surfaces.hasSurface(sessionID))
        await workspace.surfaces.retirement(of: sessionID)?.value
        #expect(terminal.surface == nil)
        let chat = try #require(transcripts.store(for: key)?.model)
        let items = (0..<80).map { index in
            ChatItem(key: .init(sourceGen: "native", recordLocator: String(index), partOrdinal: 0),
                     content: .message(body: ChatText("Transcript row \(index)")))
        }
        let turn = ChatTurn(key: items.first?.key, conversation: .init(harness: "codex", agentSessionID: record.id),
                            state: .ended, items: items)
        chat.apply(.available(ChatTranscript(source: .read, turns: [turn])))
        chat.draft = "An unsent message"
        chat.setFollowingLatest(false)
        func timeline() -> NSScrollView? {
            window.descendants(NSScrollView.self).first { ($0.documentView?.frame.height ?? 0) > 700 }
        }
        try await window.settle {
            timeline() != nil && chat.lastVisibleKey != nil && !window.descendants(ChatComposerInputMac.Editor.self).isEmpty
        }
        let scroll = try #require(timeline())
        #expect(window.terminalFocus.isEmpty)
        let latestVisibleKey = chat.lastVisibleKey
        scroll.contentView.scroll(to: NSPoint(x: 0, y: 300))
        try await window.settle { chat.lastVisibleKey != latestVisibleKey }
        let readingKey = try #require(chat.lastVisibleKey)
        #expect(scroll.contentView.bounds.minY > 0)

        sessions.showSessionMode(.tui, in: pane, workspace: workspace)
        let replacement = workspace.surfaces.view(for: sessionID)
        try await window.settle { replacement.window === window && window.firstResponder === replacement }
        #expect(replacement !== terminal)
        #expect(replacement.surface != nil)
        #expect(window.descendants(ChatComposerInputMac.Editor.self).isEmpty)

        window.terminalFocus.removeAll()
        sessions.showSessionMode(.chat, in: pane, workspace: workspace)
        #expect(chat.continuityScrollTarget == chat.timeline.rowContaining(readingKey)?.id)
        try await window.settle {
            replacement.window == nil && !window.descendants(ChatComposerInputMac.Editor.self).isEmpty
                && chat.continuityScrollTarget == nil
        }
        #expect(!chat.isFollowingLatest)
        #expect(window.terminalFocus.isEmpty)
        #expect(chat.draft == "An unsent message")
        #expect(transcripts.store(for: key)?.model === chat)
        await workspace.surfaces.retirement(of: sessionID)?.value
    }

    private struct HostedPanes: View {
        let pane: PaneState
        let shellPaneID: String
        let shellID: TerminalIdentity
        let sessions: SessionsStore
        let workspace: SessionsWorkspace
        let context: PaneContext

        var body: some View {
            let store = workspace.multiplexer
            HStack {
                SessionPaneView(pane: pane, isFocused: store.focusedPaneId == pane.id,
                    sessions: sessions, workspace: workspace, context: context,
                    onFocus: { id, _ in store.setFocusedPane(id) })
                GhosttyTerminalView(workingDirectory: NSTemporaryDirectory(), argv: ["/bin/cat"],
                    terminal: shellID, surfacePool: sessions.surfaces,
                    isFocused: store.focusedPaneId == shellPaneID, onFocus: { store.setFocusedPane(shellPaneID) })
            }
        }
    }

    private final class KeyWindow: NSWindow {
        // Use the native responder chain and dispatch path without activating over another app.
        override var isKeyWindow: Bool { true }
        override var attachedSheet: NSWindow? { sheetCover ?? super.attachedSheet }
        var sheetCover: NSWindow?
        var terminalFocus: [TerminalIdentity] = []

        override func makeFirstResponder(_ responder: NSResponder?) -> Bool {
            let accepted = super.makeFirstResponder(responder)
            if accepted, let terminal = responder as? GhosttyMetalView, firstResponder === terminal {
                terminalFocus.append(terminal.terminal)
            }
            return accepted
        }

        func settle(at location: SourceLocation = #_sourceLocation, until ready: () -> Bool) async throws {
            try await eventually("hosted pane layout", timeout: .seconds(3), at: location) {
                contentView?.layoutSubtreeIfNeeded()
                layoutIfNeeded()
                return ready()
            }
        }

        func renderForAccessibility() {
            if let contentView, let bitmap = contentView.bitmapImageRepForCachingDisplay(in: contentView.bounds) {
                contentView.cacheDisplay(in: contentView.bounds, to: bitmap)
            }
        }

        func descendants<T: NSView>(_ type: T.Type) -> [T] {
            func matching(_ view: NSView) -> [T] {
                ((view as? T).map { [$0] } ?? []) + view.subviews.flatMap(matching)
            }
            return contentView.map(matching) ?? []
        }
    }
    #endif
}
#endif
