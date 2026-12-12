import Loopflow
import SwiftUI

struct WorkCheckoutBrowserView: View {
    let browser: WorkCheckoutBrowser
    let branch: String
    let machineLabel: String
    @Environment(\.dismiss) private var dismiss
    @Environment(\.interfaceDensity) private var density
    @Environment(\.palette) private var palette

    var body: some View {
        let listing = browser.listingRequest
        let preview = browser.previewRequest
        let cursor = browser.pageCursor
        VStack(spacing: 0) {
            header
            Divider()
            HStack(spacing: 0) {
                list
                    .frame(width: 260)
                    .background(palette.desk)
                Divider()
                reader
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .frame(minWidth: 740, idealWidth: 920, minHeight: 460, idealHeight: 630)
        .background(palette.stage)
        .environment(\.stateTitleUsesSerif, false)
        .task(id: listing) {
            if let listing { await browser.readDirectory(listing) }
        }
        .task(id: preview) { if let preview { await browser.readFile(preview) } }
        .task(id: cursor) { if let cursor, let listing { await browser.readMore(cursor, for: listing) } }
    }

    private var header: some View {
        HStack(spacing: Spacing.sm) {
            SectionHeading(branch, detail: machineLabel)
                .lineLimit(1)
            Button("Refresh", systemImage: "arrow.clockwise") { browser.reload() }
                .labelStyle(.iconOnly)
                .buttonStyle(LoopflowButtonStyle(.quiet))
                .help("Refresh checkout")
            Button("Close") { dismiss() }
                .buttonStyle(LoopflowButtonStyle(.quiet))
                .keyboardShortcut(.cancelAction)
        }
        .padding(.horizontal, Spacing.lg)
        .frame(height: density.stripHeight)
    }

    private var list: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: Spacing.xs) {
                if !browser.directory.isEmpty {
                    Button("Parent folder", systemImage: "arrow.up") { browser.up() }
                        .labelStyle(.iconOnly)
                        .buttonStyle(LoopflowButtonStyle(.quiet))
                        .help("Parent folder")
                }
                let directory = browser.directory.isEmpty ? "." : browser.directory
                Text(verbatim: directory)
                    .font(Typography.metaMono)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .help(directory)
                Spacer(minLength: 0)
            }
            .padding(.horizontal, Spacing.sm)
            .frame(minHeight: density.rowHeight)

            if let page = browser.listing.current {
                if page.entries.isEmpty && page.nextCursor == nil {
                    StateView("This folder is empty")
                } else {
                    directoryRows(page)
                }
            } else if let message = browser.listing.failure {
                StateView("Files unavailable", sentence: message) {
                    Button("Retry") { browser.reload() }.buttonStyle(LoopflowButtonStyle(.quiet))
                }
            } else {
                loading
            }
        }
        .frame(maxHeight: .infinity, alignment: .top)
    }

    private func directoryRows(_ page: TaskDirectory) -> some View {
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
        .id(browser.directory)
    }

    @ViewBuilder private var reader: some View {
        if let path = browser.file {
            VStack(alignment: .leading, spacing: 0) {
                Text(verbatim: path)
                    .font(Typography.metaMono)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .help(path)
                    .padding(.horizontal, Spacing.lg)
                    .frame(minHeight: density.rowHeight)
                Divider()
                fileContent
            }
            .id(path)
        } else {
            StateView("Select a file")
        }
    }

    @ViewBuilder private var fileContent: some View {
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
                }
            } else {
                StateView(file.state.title)
            }
        } else if let message = browser.content.failure {
            StateView("Preview unavailable", sentence: message) {
                Button("Retry") { browser.reload() }.buttonStyle(LoopflowButtonStyle(.quiet))
            }
        } else {
            loading
        }
    }

    private var loading: some View {
        ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
