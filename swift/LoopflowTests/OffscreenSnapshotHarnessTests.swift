#if os(macOS)
import AppKit
import SwiftUI
import Testing
import WebKit
@testable import Loopflow
@testable import LoopflowMac

private let snapshotOutputDirectory = ProcessInfo.processInfo.environment["LOOPFLOW_SNAPSHOT_OUTPUT_DIR"]

@MainActor
@Suite("Offscreen UI snapshots")
struct OffscreenSnapshotHarnessTests {
    private enum Scene: String, Sendable {
        case work = "LoopflowMac.WorkWindowView"
        case workArea = "LoopflowMac.WorkWindowView · Area"
        case chat = "Loopflow.SessionChatView"
        case picker = "Loopflow.HarnessModelPicker"
        case taskRows = "Loopflow.TaskRow + Loopflow.StateView"
        case checkpoint = "Loopflow.SessionChatView · Checkpoint"
        case pageCard = "Loopflow.SessionChatView · Review page"
        case pinnedDiff = "Loopflow.SessionChatView · Pinned range note"
        case provenance = "Loopflow.SessionChatView · Turn provenance"
        case shortcuts = "LoopflowMac.KeyboardShortcutsView"
        case files = "LoopflowMac.WorkWindowView · Files"
        case changes = "LoopflowMac.WorkWindowView · Branch changes"
        case turnChanges = "LoopflowMac.WorkWindowView · Turn changes"
        case reviewPage = "LoopflowMac.WorkWindowView · Full review page"

        var range: WorkChangeRange? {
            switch self {
            case .changes: .branch
            case .turnChanges: .turn(before: "abc", after: "def")
            default: nil
            }
        }
    }

    private struct Surface: Sendable {
        let group: String
        let name: String
        let scene: Scene
        let viewports: [(name: String, width: Int, height: Int)]

        var id: String { "\(group)-\(name)" }

        static let phoneViewport = [(name: "compact", width: 390, height: 844)]
        static let mobileChat = Surface(group: "mobile", name: "chat", scene: .chat, viewports: phoneViewport)
        static let work = Surface(group: "desktop", name: "work", scene: .work,
                                   viewports: [("narrow", 840, 720), ("wide", 1440, 900)])
        static let workArea = Surface(group: "desktop", name: "work-area", scene: .workArea,
                                       viewports: [("wide", 1440, 900)])
        static let checkout = [
            Surface(group: "desktop", name: "files", scene: .files, viewports: work.viewports),
            Surface(group: "desktop", name: "branch-changes", scene: .changes, viewports: work.viewports),
            Surface(group: "desktop", name: "turn-changes", scene: .turnChanges, viewports: work.viewports),
            Surface(group: "desktop", name: "review-page", scene: .reviewPage, viewports: work.viewports),
        ]
        static let cards: [Surface] = [
            (Scene.checkpoint, "checkpoint"), (.pageCard, "page-card"),
            (.pinnedDiff, "pinned-diff"), (.provenance, "provenance"),
        ].flatMap { scene, name in
            [Surface(group: "desktop", name: name, scene: scene, viewports: [("narrow", 520, 720)]),
             Surface(group: "mobile", name: name, scene: scene, viewports: phoneViewport)]
        }
        static let all = [
            work,
            workArea,
            Surface(group: "desktop", name: "chat", scene: .chat,
                    viewports: [("narrow", 520, 720), ("wide", 960, 720)]),
            Surface(group: "desktop", name: "shortcuts", scene: .shortcuts, viewports: [("window", 520, 720)]),
            Surface(group: "desktop", name: "switcher", scene: .picker, viewports: [("popover", 360, 520)]),
            Surface(group: "mobile", name: "switcher", scene: .picker, viewports: phoneViewport),
            mobileChat,
            Surface(group: "mobile", name: "task-rows", scene: .taskRows, viewports: phoneViewport)
        ] + checkout + cards
    }

    private struct Snapshot: Codable {
        let file: String
        let surface: String
        let group: String
        let view: String
        let host: String
        let theme: String
        let density: String
        let width: Int
        let height: Int
    }

    private static let defaultThemes = "Loopflow Dark,Loopflow Light,Terracotta"

    @Test(.enabled(if: snapshotOutputDirectory != nil))
    func captureRequestedSnapshots() async throws {
        let environment = ProcessInfo.processInfo.environment
        let output = try #require(snapshotOutputDirectory)
        let themes = try resolveThemes(environment["LOOPFLOW_SNAPSHOT_THEMES"] ?? Self.defaultThemes)
        let name = environment["LOOPFLOW_SNAPSHOT_DENSITY"] ?? InterfaceDensity.compact.rawValue
        let density = try #require(InterfaceDensity(rawValue: name), "Choose compact or comfortable, got '\(name)'.")
        try await capture(in: URL(fileURLWithPath: output, isDirectory: true), themes: themes, density: density)
    }

    @Test(arguments: [Surface.mobileChat, Surface.work] + Surface.checkout + Surface.cards)
    private func writesDetailedTwoTimesPNGInEachTheme(surface: Surface) async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }

        let themes = try resolveThemes(Self.defaultThemes)
        try await capture(in: directory, themes: themes, density: .compact, surfaces: [surface])
        let manifest = try Data(contentsOf: directory.appendingPathComponent("manifest.json"))
        let snapshots = try JSONDecoder().decode([Snapshot].self, from: manifest)
        #expect(snapshots.allSatisfy { $0.density == InterfaceDensity.compact.rawValue })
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

    private func capture(in directory: URL, themes: [ThemeDefinition], density: InterfaceDensity,
                         surfaces: [Surface] = Surface.all) async throws {
        bootstrapLoopflowApp()
        let fixtures = try await Fixtures()
        let cache = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: cache) }
        var observing: Task<Void, Never>?
        defer { observing?.cancel() }
        let workStore: WorkStore?
        let workAreaStore: WorkStore?
        if surfaces.contains(where: {
            $0.scene == .work || $0.scene == .workArea || $0.scene == .files
                || $0.scene.range != nil || $0.scene == .reviewPage
        }) {
            let fixture = try WorkFixtureTransport()
            let snapshot = await fixture.snapshot()
            let area = try #require(snapshot.work?.works.first { $0.title == "Delivery" })
            let task = try #require(snapshot.work?.works.first { $0.parentId == area.id })
            for work in [area, task] {
                _ = try await fixture.attendWork(work.id, attended: true, requestID: UUID().uuidString)
            }
            try seedWorkCache(await fixture.snapshot(), in: cache)
            let store = WorkStore(transport: fixture, directory: cache)
            store.show(.page(.work(area.id)))
            store.show(.page(.work(task.id)))
            // Live Machines drive the top-bar telemetry, the slip and the Session panes.
            observing = Task { await store.observe() }
            for _ in 0..<100 where !(store.machines.count == 2 && store.machines.keys.allSatisfy(store.isLive)) {
                try await Task.sleep(for: .milliseconds(50))
            }
            workStore = store
            let areaStore = WorkStore(transport: fixture, directory: cache)
            areaStore.show(.page(.work(area.id)))
            let areaObserve = Task { await areaStore.observe() }
            for _ in 0..<100 where !(areaStore.machines.count == 2 && areaStore.machines.keys.allSatisfy(areaStore.isLive)) {
                try await Task.sleep(for: .milliseconds(50))
            }
            areaObserve.cancel()
            workAreaStore = areaStore
        } else {
            workStore = nil
            workAreaStore = nil
        }
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        // Keep the seeded conversation visible while WebKit loads in an AppKit window.
        let query = CheckoutBrowserFixture.query(subscribeRead: { _ in
            let (lines, continuation) = AsyncThrowingStream<Data, any Error>.makeStream()
            return LineSubscription(lines: lines, checkpoint: { _ in },
                                    cancel: { continuation.finish() }, unreadable: { nil })
        })
        let deck = WorkSessionDeckStore(query: query, transcripts: SessionTranscriptRegistry(directory: cache))
        if let workStore { await fixtures.openWorkTranscripts(workStore, deck: deck) }
        var snapshots: [Snapshot] = []
        for surface in surfaces {
            for viewport in surface.viewports {
                for theme in themes {
                    let name = theme.name.lowercased().replacingOccurrences(of: " ", with: "-")
                    let file = "\(surface.id)-\(viewport.name)-\(name).png"
                    let size = NSSize(width: viewport.width, height: viewport.height)
                    let bitmap: NSBitmapImageRep
                    if surface.scene == .files {
                        let store = try #require(workStore)
                        try await Fixtures.prepareFiles(in: store, deck: deck, windowWidth: size.width)
                        bitmap = try render(WorkWindowView(store: store, deck: deck), size: size, theme: theme, density: density)
                    } else if let range = surface.scene.range {
                        let store = try #require(workStore)
                        try await Fixtures.prepareChanges(range, in: store, deck: deck, windowWidth: size.width)
                        bitmap = try render(WorkWindowView(store: store, deck: deck), size: size, theme: theme, density: density)
                    } else if surface.scene == .reviewPage {
                        let store = try #require(workStore)
                        let selection = try #require(store.canvas.selection)
                        let companion = deck.companion(for: selection)
                        companion.follow(try #require(store.projection.checkout(for: selection)))
                        companion.splitRatio = size.width >= 1440 ? 0.46 : 0.62
                        companion.open(.reviewPage(path: CheckoutBrowserFixture.reviewPath), splitWidth: size.width - 220)
                        bitmap = try await renderReviewPage(WorkWindowView(store: store, deck: deck),
                                                            size: size, theme: theme, density: density)
                    } else if let card = try Fixtures.card(for: surface.scene, desktop: surface.group == "desktop") {
                        bitmap = try await renderCard(card, size: size, theme: theme, density: density)
                    } else {
                        bitmap = try render(fixtures.view(for: surface.scene, workStore: workStore, areaStore: workAreaStore, deck: deck),
                                            size: size, theme: theme, density: density)
                    }
                    let png = try #require(bitmap.representation(using: .png, properties: [:]))
                    try png.write(to: directory.appendingPathComponent(file), options: .atomic)
                    snapshots.append(Snapshot(file: file, surface: surface.id, group: surface.group,
                                              view: surface.scene.rawValue, host: "appkit", theme: theme.name,
                                              density: density.rawValue,
                                              width: bitmap.pixelsWide, height: bitmap.pixelsHigh))
                }
            }
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        try encoder.encode(snapshots).write(to: directory.appendingPathComponent("manifest.json"), options: .atomic)
    }

    private func render<V: View>(_ view: V, size: NSSize, theme: ThemeDefinition,
                                 density: InterfaceDensity) throws -> NSBitmapImageRep {
        try snapshot(hostingView(view, size: size, theme: theme, density: density))
    }

    private func renderReviewPage<V: View>(_ view: V, size: NSSize, theme: ThemeDefinition,
                                           density: InterfaceDensity) async throws -> NSBitmapImageRep {
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: .borderless,
                              backing: .buffered, defer: false)
        let host = hostingView(view, size: size, theme: theme, density: density)
        window.contentView = host
        defer { window.contentView = nil }
        try await eventually("embedded review page", timeout: .seconds(5)) {
            window.layoutIfNeeded()
            let web = CheckoutBrowserFixture.reviewWebView(in: host)
            return web?.title == CheckoutBrowserFixture.reviewPath && web?.isLoading == false
        }
        let web = try #require(CheckoutBrowserFixture.reviewWebView(in: host))
        let image = try await web.takeSnapshot(configuration: nil)
        let bitmap = try snapshot(host)
        // The WebKit process draws into its own layers, outside AppKit's view cache.
        var frame = web.convert(web.bounds, to: host)
        if host.isFlipped { frame.origin.y = host.bounds.height - frame.maxY }
        NSGraphicsContext.saveGraphicsState()
        defer { NSGraphicsContext.restoreGraphicsState() }
        NSGraphicsContext.current = try #require(NSGraphicsContext(bitmapImageRep: bitmap))
        image.draw(in: frame)
        return bitmap
    }

    private func hostingView<V: View>(_ view: V, size: NSSize, theme: ThemeDefinition,
                                      density: InterfaceDensity) -> NSView {
        let host = NSHostingView(rootView: view
            .frame(width: size.width, height: size.height)
            .background(theme.palette.background)
            .environment(\.theme, theme)
            .environment(\.palette, theme.palette)
            .environment(\.interfaceDensity, density)
            .environment(\.colorScheme, theme.colorScheme))
        host.appearance = NSAppearance(named: theme.isDark ? .darkAqua : .aqua)
        host.frame = NSRect(origin: .zero, size: size)
        return host
    }

    private func snapshot(_ host: NSView) throws -> NSBitmapImageRep {
        let size = host.bounds.size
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

    private struct CardFixture {
        let view: SessionChatView
        let press: String?
        let visible: String
    }

    private func renderCard(_ fixture: CardFixture, size: NSSize, theme: ThemeDefinition,
                            density: InterfaceDensity) async throws -> NSBitmapImageRep {
        NSApp.accessibilitySetValue(true, forAttribute: NSAccessibility.Attribute(rawValue: "AXEnhancedUserInterface"))
        // An unseen window runs SwiftUI's view tasks and exposes the actual disclosure buttons.
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: .borderless,
                              backing: .buffered, defer: false)
        let host = hostingView(fixture.view, size: size, theme: theme, density: density)
        window.contentView = host
        defer { window.contentView = nil }

        func element(_ label: String, in root: NSObject) -> NSObject? {
            for name in ["accessibilityLabel", "accessibilityValue"] where root.responds(to: NSSelectorFromString(name)) {
                if root.value(forKey: name) as? String == label { return root }
            }
            guard root.responds(to: NSSelectorFromString("accessibilityChildren")),
                  let children = root.value(forKey: "accessibilityChildren") as? [NSObject] else { return nil }
            return children.lazy.compactMap { element(label, in: $0) }.first
        }

        func visible(_ label: String) async throws -> NSObject {
            var found: NSObject?
            try await eventually("snapshot shows \(label)", timeout: .seconds(5)) {
                window.layoutIfNeeded()
                _ = try? snapshot(host)
                found = element(label, in: host)
                return found != nil
            }
            return try #require(found)
        }

        if let label = fixture.press {
            let button = try await visible(label)
            let press = NSSelectorFromString("accessibilityPerformPress")
            try #require(button.responds(to: press))
            button.perform(press)
        }
        _ = try await visible(fixture.visible)
        return try snapshot(host)
    }

    @MainActor
    private struct Fixtures {
        private static let liveTail = [
            "Test Case 'TaskRowStatusTests.testWaiting' started.",
            "Checking the waiting reason on the Task row…",
        ]

        static func prepareFiles(in store: WorkStore, deck: WorkSessionDeckStore, windowWidth: CGFloat) async throws {
            let selection = try #require(store.canvas.selection)
            let checkout = try #require(store.projection.checkout(for: selection))
            let companion = deck.companion(for: selection)
            companion.follow(checkout)
            companion.splitRatio = windowWidth >= 1440 ? 0.46 : 0.62
            companion.open(.files, splitWidth: windowWidth - 220)
            let browser = companion.files
            browser.openFile(CheckoutBrowserFixture.path)
            await browser.readDirectory(try #require(browser.listingRequest))
            await browser.readFile(try #require(browser.previewRequest))
            _ = try #require(browser.content.current)
        }

        static func prepareChanges(_ range: WorkChangeRange, in store: WorkStore, deck: WorkSessionDeckStore,
                                   windowWidth: CGFloat) async throws {
            let selection = try #require(store.canvas.selection)
            let checkout = try #require(store.projection.checkout(for: selection))
            let companion = deck.companion(for: selection)
            companion.follow(checkout)
            companion.splitRatio = windowWidth >= 1440 ? 0.46 : 0.62
            companion.open(.changes(range), splitWidth: windowWidth - 220)
            let changes = companion.changes
            let request = try #require(changes.request)
            await changes.readChanges(request)
            for file in try #require(changes.listing.current) {
                await changes.readPatch(file.path, for: request)
            }
            let comments = deck.reviewComments(for: checkout.work)
            comments.items.removeAll()
            if range == .branch {
                let path = CheckoutBrowserFixture.path
                let file = try #require(changes.patches[path]?.current?.file)
                comments.select(path: path, source: .file(draft: false), line: 4, extend: false)
                comments.select(path: path, source: .file(draft: false), line: 5, extend: true)
                comments.draft = "Keep the handshake with the reconnect."
                comments.add(anchor: try #require(comments.selection).excerpt(in: file))
            }
        }

        // The offscreen render samples the Session panes before SwiftUI's view task runs.
        func openWorkTranscripts(_ workStore: WorkStore, deck: WorkSessionDeckStore) async {
            for address in workStore.projection.retainedSessions {
                let work = workStore.projection.work(for: address)
                let owner = work.flatMap { workStore.projection.work($0)?.owner?.machineId }
                let key = SessionTranscriptKey(machineId: owner == address.machine ? nil : address.machine,
                                               sessionId: address.id, task: work?.rawValue)
                await deck.transcripts.open(key, query: deck.query).model
                    .apply(.available(Self.chatTranscript(running: false)))
            }
        }

        @ViewBuilder
        func view(for scene: Scene, workStore: WorkStore?, areaStore: WorkStore?, deck: WorkSessionDeckStore) throws -> some View {
            switch scene {
            case .work: WorkWindowView(store: try #require(workStore), deck: deck)
            case .workArea: WorkWindowView(store: try #require(areaStore), deck: deck)
            case .chat: try chat()
            case .picker: try picker()
            case .shortcuts: KeyboardShortcutsView()
            case .taskRows: mobileTaskRows()
            case .checkpoint, .pageCard, .pinnedDiff, .provenance, .files, .changes, .turnChanges, .reviewPage: EmptyView()
            }
        }

        static func card(for scene: Scene, desktop: Bool) throws -> CardFixture? {
            let model = SessionChatModel()
            let comments = ReviewComments()
            let conversation = ChatConversation(harness: "pi", agentSessionID: "snapshot-card")
            func item(_ number: Int, _ content: ChatItem.Content) -> ChatItem {
                ChatItem(key: .init(sourceGen: "snapshot", recordLocator: String(number), partOrdinal: 0),
                         content: content)
            }
            let request = item(0, .request(from: .person, body: ChatText("Review the waiting status on the Task row.")))
            func make(_ items: [ChatItem], checkpoint: Checkpoint? = nil, provenance: TranscriptTurnProvenance? = nil,
                      page: TaskFileSnapshot? = nil, interval: SessionTurnDiff? = nil, patch: TaskDiffSnapshot? = nil,
                      press: String? = nil, visible: String) -> CardFixture {
                let turn = ChatTurn(key: request.key, conversation: conversation, state: .ended,
                                    items: items, provenance: provenance)
                let session = TranscriptSession(interactive: true, title: "Roadmap review", skill: nil,
                                                endedAt: nil, harness: "pi", model: "anthropic/opus", modelSwitch: nil)
                model.apply(.available(ChatTranscript(source: .read, session: session, turns: [turn])))
                let actions = SessionChatActions(
                    steer: { _, _, _ in throw CancellationError() },
                    loadEarlier: {}, loadMore: { _ in }, retry: {}, openReference: { _ in },
                    reviewComments: comments,
                    readPage: page.map { file in
                        { path, maxBytes in
                            #expect(path == file.path && maxBytes == 262_144)
                            return file
                        }
                    },
                    openPage: { _ in },
                    readTurnDiffs: interval.map { interval in { [interval] } },
                    readPatch: patch.map { patch in { _, _ in patch } },
                    openChanges: desktop && interval != nil ? { _, _ in } : nil,
                    checkpointReply: { _, _ in throw CancellationError() }
                )
                return CardFixture(view: SessionChatView(model: model, actions: actions, checkpoint: checkpoint),
                                   press: press, visible: visible)
            }

            let decoder = JSONDecoder()
            switch scene {
            case .checkpoint:
                let state = try decoder.decode(MachineState.self, from: loadFixtureData("contract_machine_state.json"))
                let existing = try #require(state.works.first?.checkpoints.first)
                var fields = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(existing)) as? [String: Any])
                fields["addressee"] = ["kind": "person"]
                fields["answer"] = NSNull()
                fields["question"] = "Continue to ship review?"
                fields["options"] = [["value": "continue", "label": "Continue"]]
                let checkpoint = try decoder.decode(Checkpoint.self, from: JSONSerialization.data(withJSONObject: fields))
                model.draft = "Keep the waiting reason beside the title."
                let message = item(1, .message(body: ChatText("The status is visible beside the Task title.")))
                return make([request, message], checkpoint: checkpoint, visible: "Steer instead")

            case .pageCard:
                let path = ".lf/scratch/explore.html"
                let html = ReviewPageBridge.stamp + """
                    {"path":"\(path)","build_id":"snapshot","controls":[{
                        "kind":"choice","id":"status","label":"Where should the reason appear?",
                        "reference":"\(path) Status: ","options":[
                            {"value":"row","label":"Beside the Task title","reply":"Beside the Task title"},
                            {"value":"pane","label":"In the Task detail","reply":"In the Task detail"}
                        ]
                    }]}
                    </script>
                    """
                let file = TaskFileSnapshot(recoveries: [], issueIdentifier: "LOO-1", taskId: "snapshot",
                                            path: path, content: html, data: nil, state: .text,
                                            revision: "snapshot", readOnlyReason: nil, sizeBytes: UInt64(html.utf8.count))
                let page = try #require(ReviewPage.read(file))
                comments.select(["row"], for: try #require(page.controls.first), on: page)
                let command = item(1, .tool(name: "exec", effect: .runs, status: .completed,
                    subject: .init(kind: .command, text: "lf page show \(path)"),
                    input: nil, output: nil, duration: nil))
                return make([request, command], page: file, visible: "Open full page")

            case .pinnedDiff:
                let path = "TaskRow.swift"
                let rawPatch = """
                    diff --git a/TaskRow.swift b/TaskRow.swift
                    --- a/TaskRow.swift
                    +++ b/TaskRow.swift
                    @@ -24,2 +24,3 @@
                    -let subtitle = task.status
                    +let subtitle = task.waitingReason
                    +let color = palette.textSecondary
                     Text(subtitle)
                    """
                let patchData = try JSONSerialization.data(withJSONObject: [
                    "base_commit": "before", "head_commit": "after", "issue_identifier": "LOO-1",
                    "task_id": "snapshot", "path": path, "patch": rawPatch, "binary": false, "truncated": false,
                ])
                let patch = try decoder.decode(TaskDiffSnapshot.self, from: patchData)
                let key = try JSONSerialization.jsonObject(with: JSONEncoder().encode(request.key))
                let intervalData = try JSONSerialization.data(withJSONObject: [
                    "before_oid": "before", "after_oid": "after", "recorded_at": 1796507000,
                    "files": 1, "added": 2, "removed": 1, "missed_reason": NSNull(), "turn": key,
                ])
                let interval = try decoder.decode(SessionTurnDiff.self, from: intervalData)
                let source = ReviewSelection.Source.diff(side: .new, revision: "after")
                comments.select(path: path, source: source, line: 24, extend: false)
                comments.select(path: path, source: source, line: 25, extend: true)
                comments.draft = "Keep the existing color when the Task is waiting."
                comments.add(anchor: ["let subtitle = task.waitingReason", "let color = palette.textSecondary"])
                return make([request], interval: interval, patch: patch,
                            press: ChatTurnDiffCard.summary(interval), visible: "Remove note")

            case .provenance:
                let provenance = TranscriptTurnProvenance.retried(step: "review", reason: "The previous check exited 1.")
                let continued = item(1, .message(body: ChatText("The waiting reason now appears next to the title.")))
                return make([request, continued], provenance: provenance, press: provenance.chatLabel,
                            visible: "review · The previous check exited 1.")

            default:
                return nil
            }
        }

        private func chat() throws -> some View {
            let model = SessionChatModel()
            model.apply(.available(Self.chatTranscript(running: true)))
            model.liveTail = Self.liveTail
            let catalog = try JSONDecoder().decode(HarnessCatalog.self, from: loadFixtureData("harness_models.json"))
            return SessionChatView(model: model, actions: SessionChatActions(
                steer: { _, _, _ in throw SessionChatModel.SteerRejected("Snapshots cannot send") },
                loadEarlier: {}, loadMore: { _ in }, retry: {}, openReference: { _ in },
                modelSwitcher: (machine: "snapshot-machine", load: { _ in catalog },
                                switchAgent: { _, _ in throw SessionChatModel.SteerRejected("Snapshots cannot switch") })
            ))
        }

        private func picker() throws -> some View {
            let catalog = try JSONDecoder().decode(HarnessCatalog.self, from: loadFixtureData("harness_models.json"))
            let session = TranscriptSession(interactive: true, title: "", skill: nil, endedAt: nil,
                                            harness: "pi", model: "anthropic/opus", modelSwitch: .liveModelSwitch)
            return HarnessModelPicker(session: session, busy: false, catalog: .available(catalog), loading: false,
                                      selection: HarnessModelSelection(), close: {}, retry: {}, pick: { _, _ in })
                .padding(Spacing.md)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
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
                session: TranscriptSession(interactive: true, title: "Roadmap review", skill: nil, endedAt: nil,
                    harness: "pi", model: "anthropic/opus", modelSwitch: .liveModelSwitch),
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

                        The [Desktop guide](https://loopflow.studio/docs/surfaces) describes how the sidebar shows a Task’s lifecycle and why it needs attention.

                        ```swift
                        let rows = model.sidebarRows
                        ```
                        """))
                    ]),
                    turn(10, state: running ? .running : .ended, [
                        .request(from: .person, body: ChatText("Check what happens when the Task is waiting.")),
                        .message(body: ChatText("The row shows the waiting reason beside the Task title.")),
                        command("swift test --filter SidebarStatus", status: .failed,
                                output: "No tests matched SidebarStatus."),
                        command("swift test --filter TaskRowStatusTests", status: running ? .running : .completed)
                    ])
                ])
        }

        private func mobileTaskRows() -> some View {
            VStack(alignment: .leading, spacing: Spacing.lg) {
                TaskRow(id: "running", title: "Show why a Task is waiting", identifier: "LOO-1",
                        status: .execution(.running, sentence: nil), auto: true)
                TaskRow(id: "ready", title: "Keep the row's reason on a narrow phone, even when it is long",
                        identifier: "LOO-2", status: .execution(.ready, sentence: nil))
                TaskRow(id: "unavailable", title: "Open a Task another Machine owns", identifier: "LOO-3",
                        status: .unavailable(["Its Machine is unreachable"]))
                Divider()
                StateView("No sessions yet", sentence: "Start a conversation to work through this Task.")
            }
            .padding(Spacing.lg)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        }
    }
}
#endif
