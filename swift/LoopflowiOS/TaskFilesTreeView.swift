import LoopflowDesign
import Loopflow
import LoopflowMobile
import SwiftUI

/// One directory of the Task's checkout: folders open the next level, files
/// open as they stand, changed or not.
struct TaskFilesTreeView: View {
    let tree: TaskFilesTree
    let path: String
    let open: (MobileSheetStack.Page) -> Void
    @Environment(\.theme) private var theme

    var body: some View {
        Group {
            if tree.notStarted {
                StateView("No Workspace yet") {
                    Button("Retry") { Task { await tree.load(path) } }.buttonStyle(LoopflowButtonStyle())
                }
            } else {
                switch tree.listings[path] {
                case nil: ProgressView()
                case .loading: ProgressView()
                case .failed(let message):
                    StateView("Files unavailable", sentence: message) {
                        Button("Retry") { Task { await tree.load(path) } }.buttonStyle(LoopflowButtonStyle())
                    }
                case .value(let listing) where listing.entries.isEmpty && tree.unavailable == nil:
                    StateView("Empty folder")
                case .value(let listing):
                    list(listing)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(theme.palette.stage)
        .task { if tree.listings[path] == nil { await tree.load(path) } }
    }

    private func list(_ listing: TaskFilesTree.Listing) -> some View {
        List {
            if let unavailable = tree.unavailable {
                Text("\(unavailable) · as of \(listing.receivedAt.formatted())")
                    .font(Typography.meta)
                    .foregroundStyle(theme.palette.warning)
                    .listRowBackground(theme.palette.stage)
            }
            ForEach(listing.entries) { entry in
                Button {
                    open(entry.kind == .directory ? .directory(path: entry.path) : .file(path: entry.path))
                } label: {
                    Label((entry.path as NSString).lastPathComponent,
                          systemImage: entry.kind == .directory ? "folder" : "doc")
                        .font(Typography.text)
                        .foregroundStyle(theme.palette.text)
                }
                .listRowBackground(theme.palette.stage)
            }
            if listing.nextCursor != nil {
                Button("Show more") { Task { await tree.more(path) } }
                    .listRowBackground(theme.palette.stage)
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .refreshable { await tree.load(path) }
    }
}
