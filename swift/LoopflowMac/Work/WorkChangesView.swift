import Loopflow
import SwiftUI

struct WorkChangesView: View {
    let changes: WorkChangesReading
    let comments: ReviewComments?
    let sent: [(ReviewComment, Date)]
    let canNote: Bool
    let showBranch: () -> Void
    let openFile: (String) -> Void

    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density

    var body: some View {
        let request = changes.request
        GeometryReader { geometry in
            let wide = geometry.size.width >= 560
            ScrollViewReader { proxy in
                VStack(spacing: 0) {
                    rangeRow(files: wide ? [] : changes.listing.current ?? []) { path in
                        proxy.scrollTo(path, anchor: .top)
                    }
                    Divider()
                    if let files = changes.listing.current, let request {
                        if files.isEmpty {
                            StateView(changes.range == .branch ? "No changes" : "No changes in this turn")
                        } else {
                            HStack(spacing: 0) {
                                if wide {
                                    fileRail(files) { proxy.scrollTo($0, anchor: .top) }
                                        .frame(width: 176)
                                        .background(palette.desk)
                                    Divider()
                                }
                                stream(files, request: request)
                            }
                        }
                    } else if let message = changes.listing.failure {
                        StateView("Changes unavailable", sentence: message) {
                            Button("Retry", action: changes.reload).buttonStyle(LoopflowButtonStyle(.quiet))
                        }
                    } else {
                        ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
                    }
                }
            }
        }
        .task(id: request) { if let request { await changes.readChanges(request) } }
    }

    private func rangeRow(files: [TaskChangedFile], jump: @escaping (String) -> Void) -> some View {
        HStack(spacing: Spacing.xs) {
            Text(changes.range == .branch ? "Branch changes" : "Turn changes")
                .font(Typography.meta)
                .foregroundStyle(palette.textSecondary)
                .lineLimit(1)
            if case .turn = changes.range {
                Button("Whole branch", action: showBranch)
                    .buttonStyle(LoopflowButtonStyle(.quiet))
                    .fixedSize()
            }
            Spacer(minLength: 0)
            if !files.isEmpty {
                DropdownMenu(files.count == 1 ? "1 file" : "\(files.count) files") {
                    ForEach(files) { file in
                        Button(file.path) { jump(file.path) }
                    }
                }
            }
            Button("Refresh", systemImage: "arrow.clockwise", action: changes.reload)
                .labelStyle(.iconOnly)
                .buttonStyle(LoopflowButtonStyle(.quiet))
                .help("Refresh changes")
        }
        .padding(.horizontal, Spacing.sm)
        .frame(height: density.slipHeight)
    }

    private func fileRail(_ files: [TaskChangedFile], jump: @escaping (String) -> Void) -> some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(files.indices, id: \.self) { index in
                    let file = files[index]
                    let path = file.path as NSString
                    let parent = path.deletingLastPathComponent
                    SidebarRow(title: path.lastPathComponent, subtitle: parent.isEmpty ? nil : parent,
                               selected: false, action: { jump(file.path) }, trailing: { counts(file) })
                        .help(file.path)
                }
            }
            .padding(Spacing.xs)
        }
    }

    private func stream(_ files: [TaskChangedFile], request: WorkChangesReading.Request) -> some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: Spacing.lg) {
                ForEach(files) { file in
                    VStack(alignment: .leading, spacing: Spacing.xs) {
                        HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
                            SectionHeading(file.path)
                                .lineLimit(1)
                                .truncationMode(.middle)
                                .help(file.path)
                                .accessibilityAddTraits(.isHeader)
                            counts(file)
                            Spacer(minLength: 0)
                            Button("Whole file") { openFile(file.path) }
                                .buttonStyle(LoopflowButtonStyle(.quiet))
                                .fixedSize()
                                .help("Read the file from the working checkout")
                        }
                        if let oldPath = file.oldPath {
                            Text("Renamed from \(oldPath)")
                                .font(Typography.metaMono)
                                .foregroundStyle(palette.textSecondary)
                        }
                        patch(file.path, request: request)
                    }
                    .id(file.path)
                    .task(id: request) { await changes.readPatch(file.path, for: request) }
                }
            }
            .padding(Spacing.sm)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .modifier(WorkScrollOffset(offset: changes.scrollOffset) { offset in
            changes.noteScroll(offset, for: request)
        })
    }

    @ViewBuilder private func counts(_ file: TaskChangedFile) -> some View {
        if let lines = file.lines {
            Text("+\(lines.added) −\(lines.removed)")
                .font(Typography.metaMono)
                .foregroundStyle(palette.textSecondary)
                .fixedSize()
        }
    }

    @ViewBuilder private func patch(_ path: String, request: WorkChangesReading.Request) -> some View {
        if let patch = changes.patches[path]?.current {
            if patch.truncated {
                Text("Patch preview is truncated").foregroundStyle(palette.warning)
            }
            if patch.binary {
                Text("Binary file")
            } else if let file = patch.file, !file.blocks.isEmpty {
                ReviewFileView(file: file, before: patch.before, after: patch.after,
                               comments: comments, sent: sent, canNote: canNote, showsHeader: false)
            } else if !patch.truncated {
                Text("No text changes")
            }
        } else if let message = changes.patches[path]?.failure {
            Text(message)
            Button("Retry") { Task { await changes.retryPatch(path, for: request) } }
                .buttonStyle(LoopflowButtonStyle(.quiet))
        } else {
            ProgressView("Loading diff…")
                .controlSize(.small)
                .frame(minHeight: 130, alignment: .topLeading)
        }
    }
}
