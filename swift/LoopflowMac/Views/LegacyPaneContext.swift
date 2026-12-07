import Foundation
import Loopflow
import SwiftUI

extension WorkModel {
    /// The legacy Work window supplies planning and navigation. Pane rendering
    /// reads these closures on demand, so each pane observes only what it uses.
    func paneContext(in workspace: SessionsWorkspace, sessions: SessionsStore) -> PaneContext {
        PaneContext(
            notices: { self.navigation.notices },
            isOpening: { self.conversationIsOpening(workspace) },
            openConversation: { await self.openConversation(in: workspace, store: sessions) },
            savedReason: { self.showsSavedWork ? WorkCache.savedReason : nil },
            startOffer: {
                guard let id = workspace.key.taskId, let task = self.task(id: id)?.task,
                      task.awaitsStart else { return nil }
                return AnyView(TaskStartOffer(model: self, task: task))
            },
            task: { self.task(id: $0)?.task },
            taskSessions: { self.taskSessionInventory($0) },
            chatWorkItems: { self.roadmap.value?.tasks.items ?? [] },
            chatCommands: { pane in
                guard let workspaces = self.workspaceRegistry else { return [] }
                return DesktopAction.chatCommands(in: DesktopActionContext(model: self, workspaces: workspaces,
                    workspace: workspace, pane: pane))
            },
            graph: { self.taskWork[$0].value?.graph },
            taskContent: { id, location in
                AnyView(self.taskPane(id, location: location, sessions: sessions))
            },
            graphLog: { id, location, openFiles in
                AnyView(GraphProcessLog(model: self, taskId: id, location: location,
                                       query: sessions.query, openFiles: openFiles))
            },
            sessionChanged: { id in
                if let key = workspace.key.legacy,
                   self.workspaceKey(for: self.selection, repository: key.repository) == key {
                    self.navigation.selectedSessionId = id
                }
            },
            openWorkLink: { url in
                guard let open = self.openResolvedWorkLink else {
                    throw RegistryQueryError("This window cannot open Work links.")
                }
                let resolved = try await sessions.query.workLink(url)
                try await open(resolved)
            },
            sessionOpenMetrics: { (self.repoPath, self.liveSessionCount) },
            source: .window(ObjectIdentifier(self))
        )
    }

    @ViewBuilder
    private func taskPane(_ id: String, location: WorkspaceIdentity?, sessions: SessionsStore) -> some View {
        if let task = task(id: id)?.task {
            ScrollView {
                VStack(alignment: .leading, spacing: Spacing.md) {
                    Text(task.task.title).font(Typography.textStrong)
                    TaskPlanningFactsView(task: task)
                    TaskWorkflowHeader(model: self, task: task, work: taskWork[id])
                    MarkdownBlocks(source: task.task.description).equatable()
                    HeadlessTaskSessions(model: self, task: task)
                    TaskWorkView(model: self, task: task)
                    GraphProcessLog(model: self, taskId: id, location: location,
                                    query: sessions.query, showsPosition: false)
                }.padding(Spacing.md)
            }.textSelection(.enabled)
        } else { EmptyState(title: "Task is unavailable") }
    }
}
