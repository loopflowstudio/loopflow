#if os(macOS)
import AppKit
import Foundation
import SwiftUI
import Testing
import ViewInspector
@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct SessionPaneChatTests {
    private let location = WorkspaceIdentity(machineId: "chat-fixture", worktree: "/fixture/task")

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
        defer { transcripts.prune(keeping: [], previouslyKnown: [key]) }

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
        var wire = try loadFixture("session.json")
        wire["id"] = id
        wire["state"] = "unknown"
        wire["workspace"] = ["machine_id": location.machineId, "worktree": location.worktree,
                              "task_id": "task", "unavailable": NSNull()]
        let record = try JSONDecoder().decode(SessionRecord.self, from: JSONSerialization.data(withJSONObject: wire))
        sessions.reconcile([record])
        workspace.multiplexer.load(sessionId: id, location: location)
        let pane = try #require(workspace.multiplexer.sessionPane)
        let key = try #require(SessionTranscriptKey(pane: pane, workspace: workspace))
        let transcripts = SessionTranscriptRegistry.shared
        defer { transcripts.prune(keeping: [], previouslyKnown: [key]) }
        let view = SessionPaneView(pane: pane, isFocused: true, sessions: sessions, workspace: workspace,
            model: WorkModel(query: query, repoPath: sessions.repoPath), onFocus: { _, _ in })

        #expect(!workspace.canOpenTerminals)
        _ = try view.inspect().find(ConversationPlaceholder.self)
        #expect(try view.inspect().findAll(SessionChatView.self).isEmpty)
        #expect(transcripts.store(for: key) == nil)

        transcripts.setMode(.chat, for: key)
        let transcript = transcripts.open(key) {
            SessionTranscriptStore(sessionID: id, directory: sessions.repoPath, query: query)
        }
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
}
#endif
