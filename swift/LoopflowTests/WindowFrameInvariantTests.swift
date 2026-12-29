#if os(macOS)
import AppKit
@testable import LoopflowDesign
import SwiftUI
import Testing
@testable import LoopflowMac

@MainActor
@Suite("Work window frame invariants")
struct WindowFrameInvariantTests {
    @Test(arguments: InterfaceDensity.allCases)
    func agentsDrawerUsesNoSpaceWhenEmptyAndScrollsAfterFiveRows(_ density: InterfaceDensity) {
        func height(_ count: Int, expanded: Bool) -> CGFloat {
            let drawer = AgentsDrawer(Array(0..<count), id: \.self, facts: [.init("\(count) working")],
                                    expanded: .constant(expanded)) { index in
                AgentRow("Task \(index)", mark: .hollow, sentence: "Running tests on Desktop.",
                         harness: "Antigravity · gemini-4-neon-high", machine: "Studio Mac") {}
            }
            return NSHostingView(rootView: drawer.environment(\.interfaceDensity, density).frame(width: 400)).fittingSize.height
        }
        let header = density.rowHeight + Mark.hairline
        #expect(height(0, expanded: true) == 0)
        #expect(height(30, expanded: false) == header)
        #expect(height(2, expanded: true) == header + 2 * density.rowHeight)
        #expect(height(30, expanded: true) == header + 5 * density.rowHeight)
    }

    @Test func repositoriesClearTheTitleBarWithOnlyOneStage() async throws {
        LoopflowDesign.bootstrapLoopflowApp()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let transport = try WorkFixtureTransport()
        await transport.reportUsage(try PortfolioFixture.usage())
        let work = WorkStore(transport: transport, directory: directory,
                             snapshot: try PortfolioFixture(largeCatalog: false).snapshot, localMachineId: "desk")
        let store = RepositoriesStore(work: work)
        await store.refresh()
        let view = RepositoriesWindowView(store: store, settings: .constant(.init()))
        for width in [1180, 820] {
            let size = CGSize(width: width, height: 720)
            let frame = try FrameCapture(view, size: size, theme: .dark, density: .compact)
            let stage = try frame.rect(.stage)
            let header = try frame.rect(.header)
            #expect(header.height == OffscreenSnapshot.windowMetrics.topInset)
            #expect(stage.minX == Spacing.gutter)
            #expect(stage.maxY == size.height - Spacing.gutter)
            if width == 1180 {
                #expect(stage.minY == header.maxY)
                #expect(try frame.guttersMatch(stage: stage, checkLeading: true))
            } else {
                #expect(stage.minY > header.maxY)
                #expect(stage.maxX == size.width - Spacing.gutter)
            }
        }
    }

    @Test func fullScreenIgnoresTransientTitlebarAndTrafficLights() {
        let merged: NSWindow.StyleMask = [.titled, .fullSizeContentView]
        let windowed = WindowChrome(styleMask: merged, titlebarHeight: 40, zoomButtonMaxX: 69)
        #expect(windowed.topInset == 40 && windowed.leadingControlsMaxX == 69)
        for height: CGFloat in [0, 40] {
            let full = WindowChrome(styleMask: merged.union(.fullScreen), titlebarHeight: height,
                                    zoomButtonMaxX: height == 0 ? nil : 69)
            #expect(full.isMergedTitleBar)
            #expect(full.topInset == 32 && full.leadingControlsMaxX == 0)
        }
    }

    @Test(.timeLimit(.minutes(1)), arguments: [false, true])
    func workWindowKeepsItsFrameInEveryState(lowDisk: Bool) async throws {
        LoopflowDesign.bootstrapLoopflowApp()
        for failure in [nil, "Stream closed."] {
            try await WorkWindowSnapshotFixture.use(lowDisk: lowDisk, workListFailure: failure) { fixture in
                let workWindow = try #require(fixture.page)
                let health = WorkHealthSummary(machines: workWindow.store.machines)
                #expect(health.machineCount == (lowDisk ? 2 : 0))
                switch WorkTopBarView(window: workWindow).location {
                case .runningHead(let crumbs, _):
                    #expect(failure == nil)
                    #expect(crumbs.first?.title == "All repositories")
                case .alert(let message):
                    #expect(message == failure.map { "Work list unavailable · \($0)" })
                }

                for collapsed in [false, true] {
                    if collapsed { WorkAction.sidebar.perform(workWindow) }
                    for density in InterfaceDensity.allCases {
                        for viewport in WorkWindowViewport.allCases {
                            let view = WorkWindowView(window: workWindow)
                            let name = "lowDisk=\(lowDisk), alert=\(failure != nil), collapsed=\(collapsed), \(density), \(viewport)"
                            let frame = try FrameCapture(view, size: viewport.size, theme: .dark, density: density)
                            let header = try frame.rect(.header)
                            let stages = try #require(frame.anchors[.stage])
                            let split = collapsed || viewport == .wide
                            try #require(stages.count == (split ? 2 : 1), "Unexpected pane count in \(name)")
                            let stage = stages.reduce(CGRect.null) { $0.union($1) }
                            let firstStageY = stage.minY
                            #expect(header.height == OffscreenSnapshot.windowMetrics.topInset, "\(name)")
                            #expect(firstStageY == header.maxY, "\(name)")
                            #expect(stage.maxX == viewport.size.width - Spacing.gutter, "\(name)")
                            #expect(try frame.guttersMatch(stage: stage, checkLeading: collapsed), "\(name)")
                            if split {
                                let brief = try #require(stages.max { $0.minX < $1.minX })
                                let sessionEdge = try #require(stages.map(\.maxX).filter { $0 <= brief.minX }.max())
                                let splitGutter = CGRect(x: sessionEdge, y: firstStageY,
                                                         width: brief.minX - sessionEdge, height: brief.height)
                                #expect(splitGutter.width == Spacing.gutter, "\(name)")
                                #expect(try frame.matchesDesk(in: splitGutter), "Session and Brief: \(name)")
                            }
                            if collapsed {
                                let toggle = try frame.rect(.sidebarToggle)
                                #expect(frame.anchors[.sidebarFirstControl] == nil, "\(name)")
                                #expect(toggle.minX >= OffscreenSnapshot.windowMetrics.leadingControlsMaxX + Spacing.sm, "\(name)")
                                #expect(header.contains(toggle), "\(name)")
                            } else {
                                let control = try frame.rect(.sidebarFirstControl)
                                #expect(control.minY == firstStageY, "\(name)")
                                let sidebarGutter = CGRect(x: stage.minX - Spacing.gutter, y: firstStageY,
                                                           width: Spacing.gutter, height: stage.height)
                                #expect(try frame.matchesDesk(in: sidebarGutter), "Sidebar: \(name)")
                                let toggle = try frame.rect(.sidebarToggle)
                                #expect(toggle.minX >= OffscreenSnapshot.windowMetrics.leadingControlsMaxX + Spacing.sm, "\(name)")
                                #expect(toggle.maxX < header.minX && toggle.maxY <= header.maxY, "\(name)")
                            }
                        }
                    }
                }
            }
        }
    }

    @Test func scopeHeaderMeetsTheStageAtBothDensities() async throws {
        LoopflowDesign.bootstrapLoopflowApp()
        try await WorkWindowSnapshotFixture.use(stage: .live) { fixture in
            let workWindow = try #require(fixture.page)
            let task = try #require(workWindow.store.projection.workID(for: workWindow.canvas))
            let parent = try #require(workWindow.store.projection.scopeParent(of: task))
            let repo = try #require(workWindow.store.projection.scopeParent(of: parent))
            for scope in [repo, parent, task] {
                workWindow.setScope(scope)
                for density in InterfaceDensity.allCases {
                    let view = WorkWindowView(window: workWindow)
                    let frame = try FrameCapture(view, size: WorkWindowViewport.narrow.size, theme: .dark, density: density)
                    let control = try frame.rect(.sidebarFirstControl)
                    let stage = try #require(frame.anchors[.stage]?.first)
                    #expect(control.minY == stage.minY)
                    let toggle = try frame.rect(.sidebarToggle)
                    #expect(toggle.minX >= OffscreenSnapshot.windowMetrics.leadingControlsMaxX + Spacing.sm)
                    #expect(toggle.maxY <= control.minY)
                }
            }
        }
    }

    @Test func shellSpansBothPanesAndParksWithoutLeavingAStage() async throws {
        LoopflowDesign.bootstrapLoopflowApp()
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            workWindow.companion(for: workWindow.canvas).checkout = workWindow.store.projection.checkouts(for: workWindow.canvas).first
            let window = WorkWindowView(window: workWindow)
            @MainActor func stages(_ viewport: WorkWindowViewport) throws -> [CGRect] {
                let frame = try FrameCapture(window, size: viewport.size, theme: .dark, density: .compact)
                let panes = try #require(frame.anchors[.stage])
                let control = try frame.rect(.sidebarFirstControl)
                #expect(control.minY == panes.map(\.minY).min())
                return panes.sorted { $0.minY < $1.minY }
            }
            WorkAction.shell.perform(workWindow)
            let panes = try stages(.wide)
            try #require(panes.count == 3)
            let top = panes[0].union(panes[1])
            #expect(panes[2].minY - top.maxY == Spacing.gutter)
            #expect(panes[2].minX == top.minX && panes[2].width == top.width)
            #expect(try stages(.narrow).count == 1)
            WorkAction.zoom.perform(workWindow)
            #expect(try stages(.wide).count == 1)
            WorkAction.zoom.perform(workWindow)
            WorkAction.shell.perform(workWindow)
            #expect(try stages(.wide).count == 2)
        }
    }

    @Test func openBesideSharesTheSessionStageAndKeepsItsGutter() async throws {
        LoopflowDesign.bootstrapLoopflowApp()
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            let selection = try #require(workWindow.canvas.selection)
            let sessions = workWindow.store.projection.chatSessions(for: selection)
            let panes = try #require(workWindow.deck.existingPanes(for: selection))
            let other = try #require(sessions.first { $0 != panes.focused })
            let window = WorkWindowView(window: workWindow)
            @MainActor func capture() throws -> FrameCapture {
                try FrameCapture(window, size: WorkWindowViewport.wide.size, theme: .dark, density: .compact)
            }
            let single = try capture()
            let resting = try #require(single.anchors[.stage]?.sorted { $0.minX < $1.minX })
            try #require(resting.count == 2)
            panes.openBeside(other, from: panes.focused)
            let split = try capture()
            let stages = try #require(split.anchors[.stage]?.sorted { $0.minX < $1.minX })
            try #require(stages.count == 3)
            #expect(stages[0].union(stages[1]) == resting[0])
            #expect(abs(stages[0].width - stages[1].width) <= 1)
            #expect(stages[1].minX - stages[0].maxX == Spacing.gutter)
            #expect(stages[2] == resting[1])
        }
    }

    @Test(arguments: ["Loopflow Dark", "Loopflow Light", "Terracotta"])
    func straightGuttersMatchDeskAndHeaderMeetsTheStage(theme name: String) throws {
        LoopflowDesign.bootstrapLoopflowApp()
        let theme = try #require(OffscreenSnapshot.themes(name).first)
        let size = CGSize(width: 400, height: 300)
        let original = try FrameCapture(GutterSpecimen(), size: size, theme: theme, density: .compact)
        let extraStrip = try FrameCapture(GutterSpecimen(headerGap: Spacing.xs),
                                          size: size, theme: theme, density: .compact)
        let paintedGutter = try FrameCapture(GutterSpecimen(paintRightGutter: true),
                                              size: size, theme: theme, density: .compact)
        #expect(try original.headerGap == 0)
        #expect(try original.guttersMatch(stage: original.rect(.stage), checkLeading: true))
        // A desk-colored strip passes the color check. It still has measurable height.
        #expect(try extraStrip.guttersMatch(stage: extraStrip.rect(.stage), checkLeading: true))
        #expect(try extraStrip.headerGap == Spacing.xs)
        #expect(try paintedGutter.headerGap == 0)
        #expect(try !paintedGutter.guttersMatch(stage: paintedGutter.rect(.stage), checkLeading: true))
    }
}

private struct GutterSpecimen: View {
    var headerGap: CGFloat = 0
    var paintRightGutter = false
    @Environment(\.palette) private var palette

    var body: some View {
        WindowScaffold(sidebarVisible: false, header: WindowHeader(
            location: .runningHead([.init("work", "Work")], title: "Record one Run"),
            navigation: .init(sidebarCollapsed: true, canGoBack: false, canGoForward: false),
            perform: { _ in }, openCrumb: { _ in }) {
                EmptyView()
            }) {
            EmptyView()
        } canvas: {
            VStack(spacing: 0) {
                if headerGap > 0 { Color.clear.frame(height: headerGap).ground(\.desk) }
                Pane(isFocused: true) { Color.clear }
            }
        }
        .overlay(alignment: .trailing) {
            if paintRightGutter { palette.warning.frame(width: Spacing.gutter) }
        }
    }
}

// Resolves every published anchor in the render's top-left coordinate space.
@MainActor
struct FrameCapture {
    let anchors: [FrameAnchor: [CGRect]]
    let bitmap: NSBitmapImageRep

    init(_ view: some View, size: CGSize, theme: ThemeDefinition, density: InterfaceDensity) throws {
        let probe = AnchorProbe()
        let measured = view.overlayPreferenceValue(FrameAnchorKey.self) { anchors in
            GeometryReader { proxy in
                AnchorReader(frames: anchors.mapValues { $0.map { proxy[$0] } }, probe: probe)
                    .allowsHitTesting(false)
            }
        }
        bitmap = try OffscreenSnapshot.render(measured, size: size, theme: theme, density: density)
        anchors = probe.frames
    }

    func rect(_ kind: FrameAnchor) throws -> CGRect {
        let matches = anchors[kind] ?? []
        try #require(matches.count == 1, "Expected one \(kind) anchor, got \(anchors)")
        let bounds = try #require(matches.first)
        try #require(!bounds.isEmpty, "Empty \(kind) anchor")
        return bounds
    }

    var headerGap: CGFloat {
        get throws { try rect(.stage).minY - rect(.header).maxY }
    }

    private func pixel(x: Int, y: Int) throws -> NSColor {
        try #require(bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
    }

    func guttersMatch(stage: CGRect, checkLeading: Bool) throws -> Bool {
        let header = try rect(.header)
        let corner = OffscreenSnapshot.windowMetrics.bottomTrailingCornerRadius
        let right = CGRect(x: stage.maxX, y: stage.minY + corner,
                           width: Spacing.gutter, height: stage.height - 2 * corner)
        let bottom = CGRect(x: stage.minX + corner, y: stage.maxY,
                            width: stage.width - 2 * corner, height: Spacing.gutter)
        let gap = CGRect(x: stage.minX + corner, y: header.maxY,
                         width: stage.width - 2 * corner, height: max(0, stage.minY - header.maxY))
        var gutters = [right, bottom, gap]
        if checkLeading {
            gutters.append(CGRect(x: stage.minX - Spacing.gutter, y: stage.minY + corner,
                                  width: Spacing.gutter, height: stage.height - 2 * corner))
        }
        return try gutters.filter { !$0.isEmpty }.allSatisfy { try matchesDesk(in: $0) }
    }

    func matchesDesk(in gutter: CGRect) throws -> Bool {
        let header = try rect(.header)
        let scale = CGFloat(OffscreenSnapshot.scale)
        let desk = try pixel(x: Int(header.minX * scale) + 1, y: 1)
        // Omit one device pixel along the sampled rectangle's boundary.
        let pixels = CGRect(x: gutter.minX * scale, y: gutter.minY * scale,
                            width: gutter.width * scale, height: gutter.height * scale).insetBy(dx: 1, dy: 1)
        let minX = Int(ceil(pixels.minX)), maxX = Int(floor(pixels.maxX))
        let minY = Int(ceil(pixels.minY)), maxY = Int(floor(pixels.maxY))
        try #require(minX >= 0 && minY >= 0 && minX < maxX && minY < maxY
                     && maxX <= bitmap.pixelsWide && maxY <= bitmap.pixelsHigh,
                     "Gutter \(gutter) outside \(bitmap.size)")
        for y in minY..<maxY {
            for x in minX..<maxX {
                let actual = try pixel(x: x, y: y)
                let error = max(abs(actual.redComponent - desk.redComponent),
                                abs(actual.greenComponent - desk.greenComponent),
                                abs(actual.blueComponent - desk.blueComponent))
                if error > 1.0 / 255 || actual.alphaComponent < 1 { return false }
            }
        }
        return true
    }
}

@MainActor
private final class AnchorProbe {
    var frames: [FrameAnchor: [CGRect]] = [:]
}

private struct AnchorReader: NSViewRepresentable {
    let frames: [FrameAnchor: [CGRect]]
    let probe: AnchorProbe

    func makeNSView(context: Context) -> NSView { NSView() }

    func updateNSView(_ nsView: NSView, context: Context) {
        probe.frames = frames
    }
}
#endif
