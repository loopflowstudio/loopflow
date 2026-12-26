import Loopflow
import LoopflowDesign
import SwiftUI

struct WorkPagesView: View {
    let store: WorkStore
    let files: WorkspaceAddress
    let work: WorkId
    let query: RegistryQuery
    let comments: ReviewComments
    let target: ViewAddress.Target

    static func baseURL(machine: String, local: String?, directory: String, path: String) -> URL? {
        guard machine == local, directory.hasPrefix("/") else { return nil }
        return URL(fileURLWithPath: directory).appending(path: path)
    }

    private var requested: Binding<String?> {
        Binding(get: {
            if case .page(_, _, let path) = target { return path }
            return nil
        }, set: { path in
            let target = path.map { ViewAddress.Target.page(machineId: files.machine, workspace: files.workspace, path: $0) }
            store.navigate(to: .init(place: store.canvas, target: target ?? .pages))
        })
    }

    var body: some View {
        let checkpoints = store.projection.states[work]?.first { $0.machine == files.machine }?.value.checkpoints ?? []
        if let workspace = store.projection.workspace(files.place)?.value {
            CompanionPages(query: query, address: files, checkpoints: checkpoints, requested: requested,
                           offline: store.isLive(files.machine) ? nil : store.machineFreshness(files.machine)) { path, html in
                let base = Self.baseURL(machine: files.machine, local: store.localMachineId,
                                        directory: workspace.path, path: path)
                let bridge = html.contains(ReviewPageBridge.stamp)
                    ? TaskHTMLBridge(comments: comments, path: path, localDirectoryOverride: {
                        if base != nil { return nil }
                        return try await query.repositoryPath(workspace.repository.rawValue)
                    }) : nil
                TaskHTMLView(html: html, baseURL: base, bridge: bridge) { url in
                    store.openDeepLink(url, using: query)
                }
            }
            .padding(Spacing.sm)
        } else { StateView("No Workspace yet") }
    }
}
