import Loopflow
import LoopflowMobile
import SwiftUI

/// One directory of the Task's checkout: folders open the next level, files
/// open as they stand, changed or not.
struct TaskFilesTreeView: View {
    let client: RemoteMobileClient
    let task: MobileTask
    let tree: TaskFilesTree
    let path: String
    @Environment(\.theme) private var theme

    var body: some View {
        Group {
            if tree.notStarted {
                StateView("Not started", sentence: "The Task has no checkout yet. Files appear once it starts.")
            } else {
                switch tree.listings[path] {
                case nil: ProgressView()
                case .loading: ProgressView()
                case .failed(let message):
                    StateView("Couldn’t load", sentence: message) {
                        Button("Try again") { Task { await tree.load(path) } }.buttonStyle(LoopflowButtonStyle(.accent))
                    }
                case .value(let listing) where listing.entries.isEmpty:
                    StateView("Empty folder")
                case .value(let listing):
                    list(listing)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(theme.palette.background)
        .task { if tree.listings[path] == nil { await tree.load(path) } }
    }

    private func list(_ listing: TaskFilesTree.Listing) -> some View {
        List {
            if let unavailable = tree.unavailable {
                Text(unavailable)
                    .font(Typography.meta)
                    .foregroundStyle(theme.palette.warning)
                    .listRowBackground(theme.palette.background)
            }
            ForEach(listing.entries) { entry in
                NavigationLink {
                    if entry.kind == .directory {
                        TaskFilesTreeView(client: client, task: task, tree: tree, path: entry.path)
                            .navigationTitle((entry.path as NSString).lastPathComponent)
                            .navigationBarTitleDisplayMode(.inline)
                    } else {
                        TaskFileView(client: client, task: task, path: entry.path)
                    }
                } label: {
                    Label((entry.path as NSString).lastPathComponent,
                          systemImage: entry.kind == .directory ? "folder" : "doc")
                        .font(Typography.text)
                        .foregroundStyle(theme.palette.text)
                }
                .listRowBackground(theme.palette.background)
            }
            if listing.nextCursor != nil {
                Button("Show more") { Task { await tree.more(path) } }
                    .listRowBackground(theme.palette.background)
            }
        }
        .listStyle(.plain)
        .refreshable { await tree.load(path) }
    }
}
