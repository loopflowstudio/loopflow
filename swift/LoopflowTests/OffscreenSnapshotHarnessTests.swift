#if os(macOS)
import AppKit
import SwiftUI
import Testing
@testable import Loopflow
@testable import LoopflowMac

private let snapshotOutputDirectory = ProcessInfo.processInfo.environment["LOOPFLOW_SNAPSHOT_OUTPUT_DIR"]

@MainActor
@Suite("Offscreen UI snapshots")
struct OffscreenSnapshotHarnessTests {
    private enum Scene: String, Sendable {
        case atlas = "LoopflowMac.AtlasView"
        case navigator = "LoopflowMac.WorkNavigator + LoopflowMac.WorkSurfaceView"
        case chat = "Loopflow.SessionChatView"
        case pane = "LoopflowMac.SessionPaneView"
        case taskRows = "Loopflow.TaskRow + Loopflow.TaskWorkflowControls + Loopflow.StateView"
    }

    private struct Surface: Sendable {
        let group: String
        let name: String
        let scene: Scene
        let viewports: [(name: String, width: Int, height: Int)]

        var id: String { "\(group)-\(name)" }

        static let compact = [(name: "compact", width: 390, height: 844)]
        static let atlas = Surface(group: "desktop", name: "atlas", scene: .atlas,
                                   viewports: [("narrow", 900, 720), ("wide", 1440, 900)])
        static let mobileChat = Surface(group: "mobile", name: "chat", scene: .chat, viewports: compact)
        static let all = [
            atlas,
            Surface(group: "desktop", name: "navigator", scene: .navigator,
                    viewports: [("narrow", 900, 720), ("wide", 1440, 900)]),
            Surface(group: "desktop", name: "chat", scene: .chat,
                    viewports: [("narrow", 520, 720), ("wide", 960, 720)]),
            Surface(group: "desktop", name: "pane", scene: .pane,
                    viewports: [("narrow", 520, 720), ("wide", 960, 720)]),
            mobileChat,
            Surface(group: "mobile", name: "task-rows", scene: .taskRows, viewports: compact)
        ]
    }

    private struct Snapshot: Codable {
        let file: String
        let surface: String
        let group: String
        let view: String
        let host: String
        let theme: String
        let width: Int
        let height: Int
    }

    private static let defaultThemes = "Loopflow Dark,Loopflow Light,Terracotta"

    @Test(.enabled(if: snapshotOutputDirectory != nil))
    func captureRequestedSnapshots() async throws {
        let environment = ProcessInfo.processInfo.environment
        let output = try #require(snapshotOutputDirectory)
        let themes = try resolveThemes(environment["LOOPFLOW_SNAPSHOT_THEMES"] ?? Self.defaultThemes)
        try await capture(in: URL(fileURLWithPath: output, isDirectory: true), themes: themes)
    }

    @Test(arguments: [Surface.mobileChat, Surface.atlas])
    private func writesDetailedTwoTimesPNGInEachTheme(surface: Surface) async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }

        let themes = try resolveThemes(Self.defaultThemes)
        try await capture(in: directory, themes: themes, surfaces: [surface])
        let manifest = try Data(contentsOf: directory.appendingPathComponent("manifest.json"))
        let snapshots = try JSONDecoder().decode([Snapshot].self, from: manifest)
        let expected = surface.viewports.flatMap { viewport in themes.map { (viewport, $0.name) } }
        #expect(snapshots.map(\.theme) == expected.map(\.1))
        var backgrounds: [String: Set<NSColor>] = [:]
        for (snapshot, (viewport, _)) in zip(snapshots, expected) {
            let png = try Data(contentsOf: directory.appendingPathComponent(snapshot.file))
            #expect(png.starts(with: [137, 80, 78, 71, 13, 10, 26, 10]))
            let bitmap = try #require(NSBitmapImageRep(data: png))
            #expect(bitmap.pixelsWide == viewport.width * 2 && bitmap.pixelsHigh == viewport.height * 2)
            #expect(snapshot.width == bitmap.pixelsWide && snapshot.height == bitmap.pixelsHigh)
            backgrounds[viewport.name, default: []].insert(try #require(bitmap.colorAt(x: 20, y: 1000)))
            let colors = Set(stride(from: 0, to: bitmap.pixelsHigh, by: 11).flatMap { y in
                stride(from: 0, to: bitmap.pixelsWide, by: 11).compactMap { bitmap.colorAt(x: $0, y: y) }
            })
            #expect(colors.count > 16)
        }
        #expect(surface.viewports.allSatisfy { backgrounds[$0.name]?.count == themes.count })
    }

    private func resolveThemes(_ names: String) throws -> [ThemeDefinition] {
        let available = ThemeDefinition.builtins
        let names = names.components(separatedBy: ",").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
        var seen = Set<String>()
        return try names.filter { seen.insert($0).inserted }.map { name in
            let theme = available.first { $0.name == name }
            return try #require(theme, "Unknown bundled theme '\(name)'. Choose from \(available.map(\.name).joined(separator: ", ")).")
        }
    }

    private func capture(in directory: URL, themes: [ThemeDefinition], surfaces: [Surface] = Surface.all) async throws {
        bootstrapLoopflowApp()
        let cacheDirectory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: cacheDirectory) }
        let fixtures = try await Fixtures(atlasCacheDirectory: cacheDirectory)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        var snapshots: [Snapshot] = []
        for surface in surfaces {
            for viewport in surface.viewports {
                for theme in themes {
                    let name = theme.name.lowercased().replacingOccurrences(of: " ", with: "-")
                    let file = "\(surface.id)-\(viewport.name)-\(name).png"
                    let size = NSSize(width: viewport.width, height: viewport.height)
                    let bitmap = try render(fixtures.view(for: surface.scene), size: size, theme: theme)
                    let png = try #require(bitmap.representation(using: .png, properties: [:]))
                    try png.write(to: directory.appendingPathComponent(file), options: .atomic)
                    snapshots.append(Snapshot(file: file, surface: surface.id, group: surface.group,
                                              view: surface.scene.rawValue, host: "appkit", theme: theme.name,
                                              width: bitmap.pixelsWide, height: bitmap.pixelsHigh))
                }
            }
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        try encoder.encode(snapshots).write(to: directory.appendingPathComponent("manifest.json"), options: .atomic)
    }

    private func render<V: View>(_ view: V, size: NSSize, theme: ThemeDefinition) throws -> NSBitmapImageRep {
        let host = NSHostingView(rootView: view
            .frame(width: size.width, height: size.height)
            .background(theme.palette.background)
            .environment(\.theme, theme)
            .environment(\.palette, theme.palette)
            .environment(\.colorScheme, theme.colorScheme))
        host.appearance = NSAppearance(named: theme.isDark ? .darkAqua : .aqua)
        host.frame = NSRect(origin: .zero, size: size)
        host.layoutSubtreeIfNeeded()

        let bitmap = try #require(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(size.width * 2), pixelsHigh: Int(size.height * 2),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: 0, bitsPerPixel: 0
        ))
        bitmap.size = size
        host.cacheDisplay(in: host.bounds, to: bitmap)
        return bitmap
    }

    @MainActor
    private struct Fixtures {
        let roadmap: RoadmapSnapshot
        let tasks: [RoadmapTask]
        let work: TaskOverview
        let workActivity: WorkActivitySnapshot
        let repository: String
        let active: RoadmapTask
        let pane: SessionPaneView
        let atlas: AtlasStore

        init(atlasCacheDirectory: URL) async throws {
            let fixture = try AtlasFixtureTransport()
            let snapshot = await fixture.snapshot()
            let openWork = try #require(snapshot.work?.works.first(where: { $0.title == "Delivery" }))
            _ = try await fixture.setWorkOpen(openWork.id, open: true, requestID: UUID().uuidString)
            try seedAtlasCache(await fixture.snapshot(), in: atlasCacheDirectory)
            atlas = AtlasStore(transport: fixture, directory: atlasCacheDirectory)

            let decoder = JSONDecoder()
            roadmap = try decoder.decode(RoadmapSnapshot.self, from: loadFixtureData("roadmap_snapshot.json"))
            tasks = roadmap.tasks.items.filter { !$0.isCompleted }
            active = try #require(tasks.first { $0.lifecycle == .moving })
            repository = try #require(roadmap.waves.first?.wave.repo)
            work = try decoder.decode(TaskOverview.self, from: loadFixtureData("task_work.json"))
            workActivity = try WorkFixture.emptyWorkActivity()

            let checkout = URL(fileURLWithPath: #filePath)
                .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().path
            let location = WorkspaceIdentity(machineId: "snapshot-machine", worktree: checkout)
            let workspaces = SessionsWorkspaceRegistry(localMachineId: location.machineId, opensUnvisitedWork: false)
            let key = WorkWorkspaceKey(repository: repository, kind: .task, id: active.id)
            let workspace = workspaces.workspace(for: key, title: active.task.title, location: location)
            let query = RegistryQuery { _, _ in throw RegistryQueryError("Snapshots read only from fixtures") }
            let sessions = workspace.sessionStore(repoPath: location.worktree, query: query)
            var wire = try loadFixture("session.json")
            wire["id"] = "chat-snapshot-\(UUID())"
            wire["title"] = "Roadmap review"
            wire["provider"] = "agy"
            wire["cwd"] = location.worktree
            wire["workspace"] = ["machine_id": location.machineId, "worktree": location.worktree,
                                 "task_id": active.id, "unavailable": NSNull()]
            wire["program_status"] = ["seen": true, "records": [["state": "idle"]]]
            let record = try decoder.decode(SessionRecord.self, from: JSONSerialization.data(withJSONObject: wire))
            sessions.reconcile([record])
            workspace.multiplexer.load(sessionId: record.id, location: location)
            let state = try #require(workspace.multiplexer.sessionPane)
            let transcriptKey = try #require(SessionTranscriptKey(pane: state, workspace: workspace))
            let transcripts = SessionTranscriptRegistry.shared
            transcripts.setMode(.chat, for: transcriptKey)
            transcripts.open(transcriptKey, in: sessions).model.apply(.available(Self.chatTranscript(running: false)))
            let notices = NoticeCenter()
            pane = SessionPaneView(pane: state, isFocused: true, sessions: sessions, workspace: workspace,
                                   context: PaneContext(notices: { notices }), onFocus: { _, _ in })
        }

        @ViewBuilder
        func view(for scene: Scene) -> some View {
            switch scene {
            case .atlas: AtlasView(store: atlas, deck: AtlasTerminalDeckStore())
            case .navigator: desktopNavigator()
            case .chat: chat()
            case .pane: pane.environment(\.paneWindowVisible, false)
            case .taskRows: mobileTaskRows()
            }
        }

        private func desktopNavigator() -> some View {
            WaveOrigin.remember(origin: repository)
            let model = WorkModel(query: RegistryQuery { _, _ in
                throw RegistryQueryError("Snapshots read only from fixtures")
            }, repoPath: repository, cache: nil)
            model.applyFixture(
                roadmap: .available(roadmap),
                waves: .available(roadmap.waves.map { $0.wave.toWave() }),
                workActivity: .available(workActivity),
                repos: [PortfolioRepo(path: repository, error: nil)],
                fixed: true
            )
            let plan = fixtureViewPlan(owner: .init(repository: repository, kind: .repository, id: repository),
                members: tasks.map { task in
                    WorkViewPlan.Content(work: .init(repository: repository, kind: .task, id: task.id),
                        title: task.task.title, states: Array(task.selectionStates) + [.working],
                        identifier: task.task.identifier, workingGroup: .active, graphStep: nil,
                        primarySession: nil, location: nil, argv: nil, unavailable: [], openChildren: nil)
                })
            model.applyTaskList(plan, wave: nil, reason: "")
            model.select(.task(id: active.id))
            return HStack(spacing: 0) {
                WorkNavigator(model: model, onOpenSession: { _ in })
                    .frame(width: 290)
                Divider()
                WorkSurfaceView(model: model)
            }
        }

        private func chat() -> some View {
            let model = SessionChatModel()
            model.apply(.available(Self.chatTranscript(running: true)))
            return SessionChatView(model: model, actions: SessionChatActions(
                steer: { _, _, _ in throw SessionChatModel.SteerRejected("Snapshots cannot send") },
                loadEarlier: {}, loadMore: { _ in }, retry: {}, openReference: { _ in }
            ))
        }

        private static func chatTranscript(running: Bool) -> ChatTranscript {
            let conversation = ChatConversation(harness: "agy", agentSessionID: "snapshot-chat")
            func turn(_ offset: Int, state: ChatTurn.State = .ended, _ contents: [ChatItem.Content]) -> ChatTurn {
                let items = contents.enumerated().map { index, content in
                    ChatItem(key: ChatItemKey(sourceGen: "snapshot", recordLocator: String(offset + index), partOrdinal: 0),
                             content: content)
                }
                return ChatTurn(key: items.first?.key, conversation: conversation, state: state, items: items)
            }
            func command(_ text: String, status: ChatItem.ToolStatus = .completed, output: String? = nil) -> ChatItem.Content {
                .tool(name: "run_command", effect: .runs, status: status, subject: .init(kind: .command, text: text),
                      input: nil, output: output.map { ChatText($0) }, duration: nil)
            }
            func read(_ path: String) -> ChatItem.Content {
                .tool(name: "view_file", effect: .reads, status: .completed, subject: .init(kind: .file, text: path),
                      input: nil, output: nil, duration: nil)
            }
            return ChatTranscript(source: .read,
                session: TranscriptSession(interactive: true, title: "Roadmap review", skill: nil, endedAt: nil),
                turns: [
                    turn(0, [
                        .request(from: .person, body: ChatText("Where does the roadmap get its Task status?")),
                        .thought(body: ChatText("Trace the status from the roadmap to the sidebar.")),
                        command("git status --short"),
                        .tool(name: "manage_task", effect: .other, status: .completed,
                              input: nil, output: nil, duration: nil),
                        read("swift/Loopflow/Models/WaveWorkMap.swift"),
                        read("swift/LoopflowMac/Views/WorkNavigator.swift"),
                        .tool(name: "replace_file_content", effect: .edits, status: .completed,
                              subject: .init(kind: .file, text: "docs/surfaces.md"),
                              input: nil, output: nil, duration: nil),
                        .message(body: ChatText("""
                        ### Sidebar rows

                        See `docs/surfaces.md` for how the sidebar shows a Task’s lifecycle and the reason it needs attention.

                        ```swift
                        let rows = model.sidebarRows
                        ```
                        """))
                    ]),
                    turn(10, state: running ? .running : .ended, [
                        .request(from: .person, body: ChatText("Check what happens when the Task is waiting.")),
                        command("swift test --filter SidebarStatus", status: .failed,
                                output: "No tests matched SidebarStatus."),
                        command("swift test --filter TaskRowStatusTests", status: running ? .running : .completed)
                    ])
                ])
        }

        private func mobileTaskRows() -> some View {
            VStack(alignment: .leading, spacing: Spacing.lg) {
                ForEach(tasks) { task in
                    let program: TaskRowStatus? = switch task.id {
                    case active.id: .program(.working)
                    case "issue-available": .program(.idle)
                    default: nil
                    }
                    TaskRow(id: task.id, title: task.task.title, identifier: task.task.identifier,
                            status: TaskRowStatus(task: task, program: program), auto: task.selectionStates.contains(.auto)) {
                        EmptyView()
                    }
                }
                TaskWorkflowControls(task: active, actions: TaskActions(work: work, row: active, execution: nil),
                    pending: nil, run: { _, _ in }, pause: {}, toggleAuto: {}, complete: {})
                Divider()
                StateView("No sessions yet", sentence: "Start a conversation to work through this Task.")
            }
            .padding(Spacing.lg)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        }
    }
}
#endif
