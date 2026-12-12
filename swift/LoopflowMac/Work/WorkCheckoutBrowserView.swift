import LoopflowDesign
import Loopflow
import SwiftUI

struct WorkCheckoutBrowserView: View {
    let browser: WorkCheckoutBrowser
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
        .task(id: listing) { await browser.read(listing) }
        .task(id: preview) { if let preview { await browser.read(preview) } }
        .task(id: cursor) { if let cursor { await browser.readMore(cursor) } }
    }

    private var header: some View {
        HStack(spacing: Spacing.sm) {
            SectionHeading(browser.branch, detail: browser.machineLabel)
                .lineLimit(1)
            SegmentedSwitch(items: WorkCheckoutBrowser.Tab.allCases.map { .init($0, $0.rawValue) },
                            selection: browser.tab, compact: true, select: browser.select(tab:))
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

    @ViewBuilder private var list: some View {
        VStack(alignment: .leading, spacing: 0) {
            if browser.tab == .files {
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
            switch browser.listing {
            case .loading:
                loading
            case .failed(let message):
                failure(browser.tab == .files ? "Files unavailable" : "Changes unavailable", message)
            case .value(.files(let page)):
                if page.entries.isEmpty && page.nextCursor == nil {
                    StateView("This folder is empty")
                } else {
                    directoryRows(page)
                }
            case .value(.changes(let changes)):
                if changes.files.isEmpty {
                    StateView("No changes", sentence: "The checkout matches the Work’s base.")
                } else {
                    changeRows(changes.files)
                }
            }
        }
        .frame(maxHeight: .infinity, alignment: .top)
        .id(browser.tab)
    }

    private func directoryRows(_ page: TaskDirectory) -> some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(page.entries) { entry in
                    SidebarRow(title: name(entry.path), selected: browser.preview?.path == entry.path,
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
                               selected: browser.preview?.path == file.path,
                               action: { browser.select(preview: .diff(file.path)) },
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
        if let preview = browser.preview {
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: Spacing.sm) {
                    Text(verbatim: preview.path)
                        .font(Typography.metaMono)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .help(preview.path)
                    Spacer()
                    switch preview {
                    case .diff(let path):
                        Button("Whole file") { browser.select(preview: .file(path)) }
                            .buttonStyle(LoopflowButtonStyle(.quiet))
                    case .file(let path) where browser.tab == .changes:
                        Button("Back to diff") { browser.select(preview: .diff(path)) }
                            .buttonStyle(LoopflowButtonStyle(.quiet))
                    case .file:
                        EmptyView()
                    }
                }
                .padding(.horizontal, Spacing.lg)
                .frame(minHeight: density.rowHeight)
                Divider()
                previewContent
                    .id(preview)
            }
        } else {
            StateView(browser.tab == .files ? "Select a file" : "Select a change")
        }
    }

    @ViewBuilder private var previewContent: some View {
        switch browser.content {
        case .loading:
            loading
        case .failed(let message):
            failure("Preview unavailable", message)
        case .value(.file(let file)):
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
        case .value(.diff(let patch, let lines)):
            if patch.binary {
                StateView("Binary file")
            } else if patch.patch.isEmpty && !patch.truncated {
                StateView("No diff", sentence: "Refresh to check for newer changes.")
            } else {
                patchLines(lines, truncated: patch.truncated)
            }
        }
    }

    private func patchLines(_ lines: [(text: Substring, kind: PatchLineKind)], truncated: Bool) -> some View {
        GeometryReader { viewport in
            ScrollView([.horizontal, .vertical]) {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(lines.indices, id: \.self) { index in
                        let line = lines[index]
                        Text(verbatim: line.text.isEmpty ? " " : String(line.text))
                            .font(Typography.mono)
                            .fixedSize()
                            .padding(.horizontal, Spacing.lg)
                            .frame(minWidth: viewport.size.width, maxWidth: .infinity, alignment: .leading)
                            .background(tint(line.kind))
                    }
                    if truncated {
                        Text("The rest of this diff is too long to show.")
                            .font(Typography.meta)
                            .foregroundStyle(palette.textSecondary)
                            .padding(Spacing.lg)
                    }
                }
                .textSelection(.enabled)
                .padding(.vertical, Spacing.sm)
            }
            .defaultScrollAnchor(.topLeading, for: .alignment)
        }
    }

    private var loading: some View {
        ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func failure(_ title: String, _ message: String) -> some View {
        StateView(title, sentence: message) {
            Button("Retry") { browser.reload() }
                .buttonStyle(LoopflowButtonStyle(.quiet))
        }
    }

    private func tint(_ kind: PatchLineKind) -> Color {
        switch kind {
        case .added: palette.successTone.fill
        case .removed: palette.failureTone.fill
        case .hunk: palette.surfaceMuted
        case .header, .context: .clear
        }
    }
}
