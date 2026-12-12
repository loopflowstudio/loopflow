import Loopflow
import SwiftUI

struct WorkCheckoutBrowserView: View {
    let companion: WorkCompanion
    let branch: String
    let machineLabel: String
    @State var change: String?
    @Environment(\.dismiss) private var dismiss
    @Environment(\.interfaceDensity) private var density
    @Environment(\.palette) private var palette

    private var browser: WorkCheckoutBrowser { companion.files }
    private var changes: WorkChangesReading { companion.changes }
    private var isFiles: Bool { companion.view == .files }
    private var showFile: Bool { browser.file != nil }

    var body: some View {
        let listing = browser.listingRequest
        let preview = browser.previewRequest
        let cursor = browser.pageCursor
        let comparison = changes.request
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
        .task(id: isFiles ? listing : nil) {
            if isFiles, let listing { await browser.readDirectory(listing) }
        }
        .task(id: preview) { if let preview { await browser.readFile(preview) } }
        .task(id: cursor) { if let cursor, let listing { await browser.readMore(cursor, for: listing) } }
        .task(id: isFiles ? nil : comparison) {
            if !isFiles, let comparison { await changes.readChanges(comparison) }
        }
    }

    private var header: some View {
        HStack(spacing: Spacing.sm) {
            SectionHeading(branch, detail: machineLabel)
                .lineLimit(1)
            SegmentedSwitch(items: [.init(.files, "Files"), .init(.changes(.branch), "Changes")],
                            selection: companion.view, compact: true) { view in
                companion.show(view)
                change = nil
                browser.select(file: nil)
            }
            Button("Refresh", systemImage: "arrow.clockwise") { reload() }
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

    @ViewBuilder private var list: some View {
        VStack(alignment: .leading, spacing: 0) {
            if isFiles {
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
            }
            if isFiles {
                if let page = browser.listing.current {
                    if page.entries.isEmpty && page.nextCursor == nil {
                        StateView("This folder is empty")
                    } else {
                        directoryRows(page)
                    }
                } else if let message = browser.listing.failure {
                    failure("Files unavailable", message)
                } else {
                    loading
                }
            } else if let files = changes.listing.current {
                if files.isEmpty {
                    StateView("No changes", sentence: "The checkout matches the Work’s base.")
                } else {
                    changeRows(files)
                }
            } else if let message = changes.listing.failure {
                failure("Changes unavailable", message)
            } else {
                loading
            }
        }
        .frame(maxHeight: .infinity, alignment: .top)
        .id(companion.view)
    }

    private func directoryRows(_ page: TaskDirectory) -> some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(page.entries) { entry in
                    SidebarRow(title: name(entry.path), selected: browser.file == entry.path,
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

    private func changeRows(_ files: [TaskChangedFile]) -> some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(files) { file in
                    SidebarRow(title: name(file.path), subtitle: changeLocation(file),
                               selected: change == file.path,
                               action: {
                                   change = file.path
                                   browser.select(file: nil)
                               },
                               trailing: {
                                   if let lines = file.lines {
                                       Text("+\(lines.added) −\(lines.removed)")
                                           .font(Typography.metaMono)
                                           .foregroundStyle(palette.textSecondary)
                                   }
                               })
                    .help(file.oldPath.map { "\($0) → \(file.path)" } ?? file.path)
                }
            }
            .padding(.horizontal, Spacing.xs)
        }
    }

    private func name(_ path: String) -> String { (path as NSString).lastPathComponent }

    private func changeLocation(_ file: TaskChangedFile) -> String? {
        if let old = file.oldPath { return "From \(old)" }
        let parent = (file.path as NSString).deletingLastPathComponent
        return parent.isEmpty ? nil : parent
    }

    @ViewBuilder private var reader: some View {
        if let path = isFiles ? browser.file : change {
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: Spacing.sm) {
                    Text(verbatim: path)
                        .font(Typography.metaMono)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .help(path)
                    Spacer()
                    if !isFiles {
                        Button(showFile ? "Back to diff" : "Whole file") {
                            browser.select(file: showFile ? nil : path)
                        }
                            .buttonStyle(LoopflowButtonStyle(.quiet))
                    }
                }
                .padding(.horizontal, Spacing.lg)
                .frame(minHeight: density.rowHeight)
                Divider()
                if isFiles || showFile {
                    fileContent
                } else if let request = changes.request {
                    patchContent(path, for: request)
                        .task(id: request) { await changes.readPatch(path, for: request) }
                }
            }
            .id(path)
        } else {
            StateView(isFiles ? "Select a file" : "Select a change")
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

    @ViewBuilder private func patchContent(_ path: String, for request: WorkChangesReading.Request) -> some View {
        if let patch = changes.patches[path]?.current {
            if patch.binary {
                StateView("Binary file")
            } else if let file = patch.file, !file.blocks.isEmpty || patch.truncated {
                ScrollView {
                    VStack(alignment: .leading, spacing: Spacing.sm) {
                        if patch.truncated {
                            Text("Patch preview is truncated").foregroundStyle(palette.warning)
                        }
                        ReviewFileView(file: file, before: patch.before, after: patch.after,
                                       showsHeader: false)
                            .textSelection(.enabled)
                    }
                    .padding(Spacing.lg)
                }
            } else if patch.truncated {
                StateView("Patch preview is truncated")
            } else if let oldPath = changes.listing.current?.first(where: { $0.path == path })?.oldPath {
                StateView("Renamed from \(oldPath)")
            } else {
                StateView("No text changes")
            }
        } else if let message = changes.patches[path]?.failure {
            StateView("Preview unavailable", sentence: message) {
                Button("Retry") { Task { await changes.retryPatch(path, for: request) } }
                    .buttonStyle(LoopflowButtonStyle(.quiet))
            }
        } else {
            loading
        }
    }

    private func reload() {
        if isFiles || showFile { browser.reload() }
        if !isFiles { changes.reload() }
    }

    private var loading: some View {
        ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func failure(_ title: String, _ message: String) -> some View {
        StateView(title, sentence: message) {
            Button("Retry") { reload() }
                .buttonStyle(LoopflowButtonStyle(.quiet))
        }
    }
}
