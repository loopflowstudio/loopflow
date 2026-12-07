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
    private enum Scene: String {
        case navigator = "LoopflowMac.WorkNavigator + LoopflowMac.WorkSurfaceView"
        case chat = "Loopflow.SessionChatView"
        case taskRows = "Loopflow.TaskRow + Loopflow.TaskWorkflowControls + Loopflow.StateView"
    }

    private struct Surface {
        let group: String
        let name: String
        let scene: Scene
        let viewports: [(name: String, width: Int, height: Int)]

        var id: String { "\(group)-\(name)" }

        static let compact = [(name: "compact", width: 390, height: 844)]
        static let mobileChat = Surface(group: "mobile", name: "chat", scene: .chat, viewports: compact)
        static let all = [
            Surface(group: "desktop", name: "navigator", scene: .navigator,
                    viewports: [("narrow", 900, 720), ("wide", 1440, 900)]),
            Surface(group: "desktop", name: "chat", scene: .chat,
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
    func captureRequestedSnapshots() throws {
        let environment = ProcessInfo.processInfo.environment
        let output = try #require(snapshotOutputDirectory)
        let themes = try resolveThemes(environment["LOOPFLOW_SNAPSHOT_THEMES"] ?? Self.defaultThemes)
        try capture(in: URL(fileURLWithPath: output, isDirectory: true), themes: themes)
    }

    @Test func writesDetailedTwoTimesPNGInEachTheme() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }

        let themes = try resolveThemes(Self.defaultThemes)
        try capture(in: directory, themes: themes, surfaces: [.mobileChat])
        let manifest = try Data(contentsOf: directory.appendingPathComponent("manifest.json"))
        let snapshots = try JSONDecoder().decode([Snapshot].self, from: manifest)
        #expect(snapshots.map(\.theme) == themes.map(\.name))
        var backgrounds = Set<NSColor>()
        for snapshot in snapshots {
            let png = try Data(contentsOf: directory.appendingPathComponent(snapshot.file))
            #expect(png.starts(with: [137, 80, 78, 71, 13, 10, 26, 10]))
            let bitmap = try #require(NSBitmapImageRep(data: png))
            #expect(bitmap.pixelsWide == 780 && bitmap.pixelsHigh == 1688)
            #expect(snapshot.width == bitmap.pixelsWide && snapshot.height == bitmap.pixelsHigh)
            backgrounds.insert(try #require(bitmap.colorAt(x: 20, y: 1000)))
            let colors = Set(stride(from: 0, to: bitmap.pixelsHigh, by: 11).flatMap { y in
                stride(from: 0, to: bitmap.pixelsWide, by: 11).compactMap { bitmap.colorAt(x: $0, y: y) }
            })
            #expect(colors.count > 16)
        }
        #expect(backgrounds.count == themes.count)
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

    private func capture(in directory: URL, themes: [ThemeDefinition], surfaces: [Surface] = Surface.all) throws {
        bootstrapLoopflowApp()
        let fixtures = try Fixtures()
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

        init() throws {
            let decoder = JSONDecoder()
            roadmap = try decoder.decode(RoadmapSnapshot.self, from: loadFixtureData("roadmap_snapshot.json"))
            tasks = roadmap.tasks.items.filter { !$0.isCompleted }
            active = try #require(tasks.first { $0.lifecycle == .moving })
            repository = try #require(roadmap.waves.first?.wave.repo)
            work = try decoder.decode(TaskOverview.self, from: loadFixtureData("task_work.json"))
            workActivity = try WorkFixture.emptyWorkActivity()
        }

        @ViewBuilder
        func view(for scene: Scene) -> some View {
            switch scene {
            case .navigator: desktopNavigator()
            case .chat: chat()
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
            let conversation = ChatConversation(harness: "codex", agentSessionID: "snapshot-chat")
            func turn(_ offset: Int, _ contents: [ChatItem.Content]) -> ChatTurn {
                let items = contents.enumerated().map { index, content in
                    ChatItem(key: ChatItemKey(sourceGen: "snapshot", recordLocator: String(offset + index), partOrdinal: 0),
                             content: content)
                }
                return ChatTurn(key: items.first?.key, conversation: conversation, state: .ended, items: items)
            }
            model.apply(.available(ChatTranscript(source: .read,
                session: TranscriptSession(interactive: true, title: "Roadmap review", skill: nil, endedAt: nil),
                turns: [
                    turn(0, [
                        .request(from: .person, body: ChatText("Where does the roadmap get its Task status?")),
                        .tool(name: "Read", effect: .reads, status: .completed,
                              input: ChatText("swift/Loopflow/Models/WaveWorkMap.swift"), output: nil,
                              duration: .milliseconds(120)),
                        .message(body: ChatText("The roadmap carries each Task’s lifecycle and the current condition. The row shows the reason when a Task needs attention."))
                    ]),
                    turn(10, [
                        .request(from: .person, body: ChatText("Show me what the sidebar reads.")),
                        .message(body: ChatText("""
                        ### Sidebar rows

                        [WorkNavigator.swift](swift/LoopflowMac/Views/WorkNavigator.swift) reads the current selection and its working Tasks.

                        ```swift
                        let rows = model.sidebarRows
                        ```
                        """))
                    ])
                ])))
            return SessionChatView(model: model, actions: SessionChatActions(
                steer: { _, _, _ in throw SessionChatModel.SteerRejected("Snapshots cannot send") },
                loadEarlier: {}, loadMore: { _ in }, retry: {}, openReference: { _ in }
            ))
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
