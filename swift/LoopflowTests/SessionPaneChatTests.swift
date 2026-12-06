#if os(macOS)
import AppKit
import Foundation
import SwiftUI
import Testing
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

    @Test func keyboardAndDesktopActionToggleTheSessionFromCompanionPanes() throws {
        let workspaces = SessionsWorkspaceRegistry(localMachineId: location.machineId, opensUnvisitedWork: false)
        let workspace = workspaces.workspace(for: .init(repository: "repo", kind: .task, id: "task"),
                                             title: "Task", location: location)
        let model = WorkModel(query: RegistryQuery { _, _ in throw RegistryQueryError("No loading at toggle time") })
        let store = workspace.multiplexer
        store.load(sessionId: "chat-\(UUID())", location: location)
        let session = try #require(store.sessionPane)
        let key = try #require(SessionTranscriptKey(pane: session, workspace: workspace))
        let transcripts = SessionTranscriptRegistry.shared

        #expect(transcripts.mode(for: key) == .tui)
        try workspace.toggleShell()
        let shell = try #require(store.shellPane)
        #expect(store.focusedPane == shell)
        let context = DesktopActionContext(model: model, workspaces: workspaces, workspace: workspace, pane: shell)
        let (action, args) = try #require(DesktopAction.binding(characters: "G", modifiers: [.command, .shift], context: context))
        #expect(action.name == "toggle-chat")
        #expect(try action.perform(context.with(args: args)).pane == session.id)
        #expect(transcripts.mode(for: key) == .chat)
        #expect(store.focusedPane == shell)
        #expect(transcripts.store(for: key) == nil)

        let addressed = DesktopActionContext(model: model, workspaces: workspaces, workspace: workspace, pane: session)
        #expect(try DesktopAction.named("toggle-chat").perform(addressed).pane == session.id)
        #expect(transcripts.mode(for: key) == .tui)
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

    @Test func chatRendersBeforeTerminalAdmissionAndKeepsItsModelInTUI() throws {
        let workspace = SessionsWorkspace(key: .init(repository: "repo", kind: .task, id: "task"),
            title: "Task", location: location, localMachineId: location.machineId, opensUnvisitedWork: false)
        let query = RegistryQuery { _, _ in throw RegistryQueryError("Rendering cannot open work") }
        let sessions = workspace.sessionStore(repoPath: location.worktree, query: query)
        let id = "chat-\(UUID())"
        let record = try session(id, at: location)
        sessions.reconcile([record])
        workspace.multiplexer.load(sessionId: id, location: location)
        let pane = try #require(workspace.multiplexer.sessionPane)
        let key = try #require(SessionTranscriptKey(pane: pane, workspace: workspace))
        let transcripts = SessionTranscriptRegistry.shared
        let notices = NoticeCenter()
        let context = PaneContext(notices: { notices }, savedReason: { "Saved on this Mac" })
        let view = SessionPaneView(pane: pane, isFocused: true, sessions: sessions, workspace: workspace,
            context: context, onFocus: { _, _ in })

        #expect(!workspace.canOpenTerminals)
        _ = try view.inspect().find(text: "Saved on this Mac")
        #expect(try view.inspect().findAll(SessionChatView.self).isEmpty)
        #expect(transcripts.store(for: key) == nil)

        transcripts.setMode(.chat, for: key)
        let transcript = transcripts.open(key, in: sessions)
        transcript.model.draft = "An unsent message"
        _ = try view.inspect().find(SessionChatView.self)
        #expect(try view.inspect().findAll(ConversationPlaceholder.self).isEmpty)
        #expect(try view.inspect().findAll(GhosttyTerminalView.self).isEmpty)

        transcripts.setMode(.tui, for: key)
        _ = try view.inspect().find(ConversationPlaceholder.self)
        _ = try view.inspect().find(SessionChatView.self)
        transcripts.setMode(.chat, for: key)
        #expect(transcripts.store(for: key)?.model === transcript.model)
        #expect(transcript.model.draft == "An unsent message")
    }

    @Test func returningToTUIWithoutASurfaceOffersExplicitOpen() throws {
        let workspace = SessionsWorkspace(key: .init(repository: "repo", kind: .task, id: "task"),
            title: "Task", location: location, localMachineId: location.machineId)
        let query = RegistryQuery { _, _ in throw RegistryQueryError("Only Open may prepare a terminal") }
        let sessions = workspace.sessionStore(repoPath: location.worktree, query: query)
        let record = try session("chat-\(UUID())", at: location)
        sessions.reconcile([record])
        sessions.adoptPreparation(record)
        workspace.multiplexer.load(sessionId: record.id, location: location)
        let pane = try #require(workspace.multiplexer.sessionPane)
        let key = try #require(SessionTranscriptKey(pane: pane, workspace: workspace))
        let transcripts = SessionTranscriptRegistry.shared
        transcripts.setMode(.chat, for: key)
        let transcript = transcripts.open(key, in: sessions)
        transcript.model.apply(.available(ChatTranscript(source: .read)))
        let notices = NoticeCenter()
        let view = SessionPaneView(pane: pane, isFocused: true, sessions: sessions, workspace: workspace,
            context: PaneContext(notices: { notices }), onFocus: { _, _ in })

        let prompt = "Approve the command"
        for state in [ProgramStatusState.working, .blocked, .idle] {
            sessions.reconcile([try session(record.id, at: location, status: .init(seen: true, records: [
                .init(state: state, id: nil, kind: nil, progress: nil, app: nil, title: nil, msg: prompt),
            ]))])
            let chat = try view.inspect().find(SessionChatView.self).actualView().inspect()
            if state == .blocked {
                _ = try chat.find(text: "Waiting in terminal")
                _ = try chat.find(text: "Blocked · \(prompt)")
                try chat.find(button: "Open TUI").tap()
                _ = try view.inspect().find(text: "Not running here")
                _ = try view.inspect().find(button: "Open here")
                #expect(try view.inspect().findAll(GhosttyTerminalView.self).isEmpty)
                transcripts.setMode(.chat, for: key)
            } else {
                #expect(chat.findAll(where: { (try? $0.text().string()) == "Waiting in terminal" }).isEmpty)
            }
        }
    }

    private func session(_ id: String, at location: WorkspaceIdentity, status: ProgramStatusRecords? = nil) throws -> SessionRecord {
        var wire = try loadFixture("session.json")
        wire["id"] = id
        wire["workspace"] = ["machine_id": location.machineId, "worktree": location.worktree,
                              "task_id": "task", "unavailable": NSNull()]
        wire["open_argv"] = ["/bin/cat"]
        if let status {
            wire["program_status"] = try JSONSerialization.jsonObject(with: JSONEncoder().encode(status))
        }
        return try JSONDecoder().decode(SessionRecord.self, from: JSONSerialization.data(withJSONObject: wire))
    }

    #if canImport(GhosttyKit)
    @Test(.requiresDisplay)
    func hostedChatKeepsScrollAndThePooledTerminalWithoutTakingShellFocus() async throws {
        _ = NSApplication.shared
        GhosttyManager.shared.initialize()
        let location = WorkspaceIdentity(machineId: location.machineId, worktree: NSTemporaryDirectory())
        let workspace = SessionsWorkspace(key: .init(repository: "repo", kind: .task, id: "task"),
            title: "Task", location: location, localMachineId: location.machineId)
        let store = workspace.multiplexer
        let record = try session("native-chat-\(UUID())", at: location)
        let task = workspace.key.taskId
        let query = RegistryQuery(subscribeRead: { read in
            #expect(read == .sessionTranscript(id: record.id, task: task, before: nil))
            let (lines, continuation) = AsyncThrowingStream<Data, any Error>.makeStream()
            return LineSubscription(lines: lines, checkpoint: { _ in }, cancel: { continuation.finish() },
                                    unreadable: { nil })
        }) { argv, _ in
            Issue.record("Unexpected CLI invocation: \(argv)")
            throw CancellationError()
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
            terminal.destroySurface()
            shell.destroySurface()
        }
        let surface = try #require(terminal.surface)
        try await window.settle { window.firstResponder === terminal && shell.window === window }
        try await waitForTerminal(terminal, timeout: .seconds(3)) { terminal.connectionAcceptsInput }
        #expect(terminal.surface == surface)

        window.terminalFocus.removeAll()
        transcripts.setMode(.chat, for: key)
        try await window.settle {
            terminal.window == nil && window.descendants(SessionPanePeekMonitor.TrackingView.self).count == 1
                && transcripts.store(for: key) != nil
        }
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
        try await window.settle { timeline() != nil }
        let scroll = try #require(timeline())
        #expect(window.terminalFocus.isEmpty)
        let size = ghostty_surface_size(surface)
        let shellWidth = shell.frame.width
        window.setContentSize(CGSize(width: 1080, height: 660))
        try await window.settle { shell.frame.width > shellWidth }
        #expect(terminal.window == nil)
        #expect(ghostty_surface_size(surface).width_px == size.width_px)
        #expect(ghostty_surface_size(surface).height_px == size.height_px)

        let readingResponder = try #require(window.firstResponder)
        let monitor = try #require(window.descendants(SessionPanePeekMonitor.TrackingView.self).first)
        let editor = NSTextView(frame: CGRect(x: 0, y: 0, width: 100, height: 30))
        window.contentView?.addSubview(editor)
        try #require(window.makeFirstResponder(editor))
        // AppKit runs local monitors for synthetic events but won't deliver
        // unconsumed typing to a window that hasn't been ordered onscreen.
        let backtick = try terminalKeyEvent("`", 0x32, windowNumber: window.windowNumber)
        let typing = try #require(monitor.handle(backtick, in: window))
        editor.keyDown(with: typing)
        #expect(editor.string == "`")
        #expect(terminal.window == nil)
        editor.removeFromSuperview()
        try #require(window.makeFirstResponder(readingResponder))
        let modified = try terminalKeyEvent("~", 0x32, .shift, windowNumber: window.windowNumber)
        #expect(monitor.handle(modified, in: window) === modified)

        let repeatKey = try terminalKeyEvent("`", 0x32, repeating: true, windowNumber: window.windowNumber)
        let keyUp = try terminalKeyEvent("`", 0x32, type: .keyUp, windowNumber: window.windowNumber)
        #expect(monitor.handle(repeatKey, in: window) == nil)
        #expect(monitor.handle(keyUp, in: window) === keyUp)

        scroll.contentView.scroll(to: NSPoint(x: 0, y: 300))
        let readingOffset = scroll.contentView.bounds.minY
        #expect(readingOffset > 0)

        try window.backtick()
        try await window.settle { terminal.window === window }
        #expect(!terminal.acceptsFirstResponder)
        #expect(window.firstResponder === readingResponder)
        #expect(terminal.surface == surface)
        #expect(scroll.window === window)
        #expect(monitor.handle(repeatKey, in: window) == nil)
        try window.backtick(.keyUp)
        try await window.settle { terminal.window == nil }
        #expect(scroll.contentView.bounds.minY == readingOffset)
        #expect(window.terminalFocus.isEmpty)

        try window.backtick()
        try await window.settle { terminal.window === window }
        NotificationCenter.default.post(name: NSWindow.didResignKeyNotification, object: window)
        try await window.settle { terminal.window == nil }
        #expect(window.terminalFocus.isEmpty)

        try window.backtick()
        try await window.settle { terminal.window === window }
        store.setFocusedPane(shellPane.id)
        try await window.settle { terminal.window == nil && window.firstResponder === shell }
        #expect(window.terminalFocus == [shellID])
        try window.backtick(.keyUp)
        store.setFocusedPane(pane.id)
        try await window.settle { window.firstResponder !== shell }
        #expect(terminal.window == nil)

        transcripts.setMode(.tui, for: key)
        try await window.settle { terminal.window === window && window.firstResponder === terminal }
        #expect(terminal.surface == surface)
        #expect(workspace.surfaces.view(for: sessionID) === terminal)
        #expect(scroll.window === window)
        terminal.keyDown(with: try terminalKeyEvent("x", 7, windowNumber: window.windowNumber))
        try await waitForTerminal(terminal, timeout: .seconds(3)) { terminalViewport(terminal).contains("x") }
        #expect(!terminalViewport(terminal).contains("`"))
        transcripts.setMode(.chat, for: key)
        try await window.settle { terminal.window == nil }
        #expect(timeline() === scroll)
        #expect(scroll.contentView.bounds.minY == readingOffset)
        #expect(chat.draft == "An unsent message")
        #expect(transcripts.store(for: key)?.model === chat)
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
        var terminalFocus: [TerminalIdentity] = []

        override func makeFirstResponder(_ responder: NSResponder?) -> Bool {
            let accepted = super.makeFirstResponder(responder)
            if accepted, let terminal = responder as? GhosttyMetalView, firstResponder === terminal {
                terminalFocus.append(terminal.terminal)
            }
            return accepted
        }

        func backtick(_ type: NSEvent.EventType = .keyDown) throws {
            NSApp.sendEvent(try terminalKeyEvent("`", 0x32, type: type, windowNumber: windowNumber))
        }

        func settle(at location: SourceLocation = #_sourceLocation, until ready: () -> Bool) async throws {
            try await eventually("hosted pane layout", timeout: .seconds(3), at: location) {
                contentView?.layoutSubtreeIfNeeded()
                layoutIfNeeded()
                return ready()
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
