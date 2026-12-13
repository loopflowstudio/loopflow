import Loopflow
import LoopflowDesign
import SwiftUI

struct WorkFilesView: View {
    let store: WorkStore
    let query: RegistryQuery
    let machine: String
    let workspace: WorkspaceId
    let path: String
    let line: Int?
    let revision: String?
    let focused: Bool
    let destinationSwitcher: AnyView?
    let toggleZoom: (() -> Void)?
    private enum Reading {
        case loading
        case source([Substring])
        case unavailable(String)
        case failed(String)
    }

    @State private var reading: Reading = .loading
    @State private var attempt = 0

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            PaneHeader(label: "Files", focused: focused, titleControl: AnyView(
                HStack(spacing: Spacing.sm) {
                    destinationSwitcher
                    Text(verbatim: path).lineLimit(1).truncationMode(.middle)
                }
            )) {
                RexIconButton("doc.text", "Show Brief") {
                    store.navigate(to: .init(place: store.canvas), focus: .page)
                }
                if let toggleZoom {
                    RexIconButton(store.preferences.zoomed ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right",
                                  store.preferences.zoomed ? "Restore panes (⇧⌘↩)" : "Zoom Files (⇧⌘↩)", action: toggleZoom)
                }
            }
            reader.simultaneousGesture(TapGesture().onEnded { store.noteFocus(.page, on: store.canvas) })
        }
        .task(id: attempt) {
            reading = .loading
            do {
                let snapshot = try await query.workspaceFile(workspace, machine: machine, path: path,
                                                             at: revision, maxBytes: 1_048_576)
                try Task.checkCancellation()
                if snapshot.state != .text {
                    reading = .unavailable(snapshot.state.title)
                } else if let source = snapshot.content {
                    reading = source.isEmpty ? .unavailable("This file is empty")
                        : .source(source.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline))
                } else {
                    reading = .failed("The Machine returned no text.")
                }
            } catch {
                if !Task.isCancelled { reading = .failed(error.localizedDescription) }
            }
        }
    }

    @ViewBuilder private var reader: some View {
        switch reading {
        case .source(let lines):
            CodeSurface(lines: lines, line: line)
        case .unavailable(let title):
            StateView(title)
        case .failed(let failure):
            StateView("File unavailable", sentence: failure) {
                Button("Retry") { attempt += 1 }
            }
        case .loading:
            StateView("Reading file…")
        }
    }
}
