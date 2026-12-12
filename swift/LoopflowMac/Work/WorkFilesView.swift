import Loopflow
import SwiftUI

struct WorkFilesView: View {
    let browser: WorkCheckoutBrowser
    @Environment(\.interfaceDensity) private var density
    @Environment(\.palette) private var palette

    var body: some View {
        let listing = browser.listingRequest
        let preview = browser.previewRequest
        let cursor = browser.pageCursor
        GeometryReader { geometry in
            if geometry.size.width >= 560 {
                HStack(spacing: 0) {
                    list
                        .frame(width: 176)
                        .background(palette.desk)
                    Divider()
                    reader(drilled: false)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            } else if preview != nil {
                reader(drilled: true)
            } else {
                list
            }
        }
        .environment(\.stateTitleUsesSerif, false)
        .task(id: listing) { if let listing { await browser.readDirectory(listing) } }
        .task(id: preview) { if let preview { await browser.readFile(preview) } }
        .task(id: cursor) { if let cursor, let listing { await browser.readMore(cursor, for: listing) } }
    }

    private var list: some View {
        VStack(alignment: .leading, spacing: 0) {
            pathRow(browser.directory.isEmpty ? "." : browser.directory) {
                if !browser.directory.isEmpty {
                    iconButton("Parent folder", image: "arrow.up", action: browser.up)
                }
            }
            Divider()
            if let page = browser.listing.current, let request = browser.listingRequest {
                if page.entries.isEmpty && page.nextCursor == nil {
                    StateView("This folder is empty")
                } else {
                    directoryRows(page, request: request)
                }
            } else if let message = browser.listing.failure {
                StateView("Files unavailable", sentence: message) {
                    Button("Retry", action: browser.reloadDirectory).buttonStyle(LoopflowButtonStyle(.quiet))
                }
            } else {
                loading
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }

    private func directoryRows(_ page: TaskDirectory, request: WorkCheckoutBrowser.Request) -> some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(page.entries) { entry in
                    SidebarRow(title: (entry.path as NSString).lastPathComponent, selected: browser.file == entry.path,
                               action: { browser.open(entry) }, leading: {
                        Image(systemName: entry.kind == .directory ? "folder" : entry.kind == .symlink ? "link" : "doc")
                            .font(Typography.meta)
                            .foregroundStyle(palette.textSecondary)
                    })
                    .help(entry.path)
                }
                if let error = browser.pageError {
                    Text(error).font(Typography.meta).foregroundStyle(palette.textSecondary).padding(Spacing.sm)
                }
                if let cursor = page.nextCursor {
                    Button(browser.pageError == nil ? "Load more" : "Retry page") { browser.requestMore(cursor) }
                        .buttonStyle(LoopflowButtonStyle(.quiet))
                        .disabled(browser.pageCursor != nil)
                        .padding(Spacing.sm)
                }
            }
            .padding(.horizontal, Spacing.xs)
        }
        .modifier(WorkScrollOffset(offset: browser.directoryOffset) { offset in
            browser.noteDirectoryScroll(offset, for: request)
        })
        .id(request.path)
    }

    @ViewBuilder private func reader(drilled: Bool) -> some View {
        if let request = browser.previewRequest {
            VStack(alignment: .leading, spacing: 0) {
                pathRow(request.path, refresh: drilled) {
                    if drilled {
                        iconButton("Back to folder", image: "chevron.left", action: browser.closeFile)
                    }
                }
                Divider()
                fileContent(for: request)
            }
            .id(request.path)
        } else {
            StateView("Select a file")
        }
    }

    private func pathRow(_ path: String, refresh: Bool = true, @ViewBuilder leading: () -> some View) -> some View {
        HStack(spacing: Spacing.xs) {
            leading()
            Text(verbatim: path)
                .font(Typography.metaMono)
                .foregroundStyle(palette.textSecondary)
                .lineLimit(1)
                .truncationMode(.middle)
                .help(path)
            Spacer(minLength: 0)
            if refresh {
                iconButton("Refresh files", image: "arrow.clockwise", action: browser.reload)
            }
        }
        .padding(.horizontal, Spacing.sm)
        .frame(height: density.rowHeight)
    }

    private func iconButton(_ title: String, image: String, action: @escaping () -> Void) -> some View {
        Button(title, systemImage: image, action: action)
            .labelStyle(.iconOnly)
            .buttonStyle(LoopflowButtonStyle(.quiet))
            .help(title)
    }

    @ViewBuilder private func fileContent(for request: WorkCheckoutBrowser.Request) -> some View {
        if let file = browser.content.current {
            if let source = file.content {
                if source.isEmpty {
                    StateView("This file is empty")
                } else {
                    ScrollView([.horizontal, .vertical]) {
                        Text(verbatim: source)
                            .font(Typography.mono)
                            .textSelection(.enabled)
                            .fixedSize()
                            .padding(Spacing.lg)
                    }
                    .defaultScrollAnchor(.topLeading, for: .alignment)
                    .modifier(WorkScrollOffset(point: browser.fileOffset) { offset in
                        browser.noteFileScroll(offset, for: request)
                    })
                }
            } else {
                StateView(file.state.title)
            }
        } else if let message = browser.content.failure {
            StateView("File unavailable", sentence: message) {
                Button("Retry", action: browser.reloadFile).buttonStyle(LoopflowButtonStyle(.quiet))
            }
        } else {
            loading
        }
    }

    private var loading: some View {
        ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
