import Loopflow
import LoopflowDesign
import SwiftUI

struct WorkPagesView: View {
    let window: WorkWindow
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
            window.navigate(to: .init(place: window.canvas, target: target ?? .pages))
        })
    }

    var body: some View {
        let checkpoints = window.store.projection.states[work]?.first { $0.machine == files.machine }?.value.checkpoints ?? []
        if let workspace = window.store.projection.workspace(files.place)?.value {
            CompanionPages(query: query, address: files, checkpoints: checkpoints, requested: requested,
                           offline: window.store.isLive(files.machine) ? nil : window.store.machineFreshness(files.machine)) { path, html in
                let base = Self.baseURL(machine: files.machine, local: window.store.localMachineId,
                                        directory: workspace.path, path: path)
                let bridge = html.contains(ReviewPageBridge.stamp)
                    ? TaskHTMLBridge(comments: comments, path: path, localDirectoryOverride: {
                        if base != nil { return nil }
                        return try await query.repositoryPath(workspace.repository.rawValue)
                    }) : nil
                TaskHTMLView(html: html, baseURL: base, bridge: bridge) { url in
                    window.openDeepLink(url, using: query)
                }
            }
            .padding(Spacing.sm)
        } else { StateView("No Workspace yet") }
    }
}
