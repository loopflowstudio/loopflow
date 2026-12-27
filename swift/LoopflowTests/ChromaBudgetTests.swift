#if os(macOS)
import AppKit
import LoopflowDesign
import SwiftUI
import Testing
@testable import LoopflowMac

@MainActor
struct ChromaBudgetTests {
    @Test func repositoryHeaderStaysNeutralInEveryTheme() throws {
        LoopflowDesign.bootstrapLoopflowApp()
        let size = CGSize(width: 244, height: 32)
        for theme in ThemeDefinition.builtins {
            let view = ScopeHeader("loopflow", isRepository: true, selected: true) { Text("All repositories") }
                .background(theme.palette.desk)
            let bitmap = try OffscreenSnapshot.render(view, size: size, theme: theme, density: .compact)
            let budget = ChromaBudget(theme.palette.definition)
            let excess = try budget.firstExcess(in: bitmap, region: CGRect(origin: .zero, size: size))
            #expect(excess == nil, "\(theme.name) unexpected color at \(String(describing: excess))")
        }
    }

    @Test(arguments: ["Loopflow Dark", "Loopflow Light", "Terracotta"], [false, true])
    func workChromeKeepsColorInsideSemanticMarks(theme name: String, scoped: Bool) async throws {
        LoopflowDesign.bootstrapLoopflowApp()
        let theme = try #require(OffscreenSnapshot.themes(name).first)
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            #expect(WorkHealthSummary(machines: workWindow.store.machines).machineCount == 0)
            #expect(workWindow.store.projection.waiting.count == 1)
            if scoped {
                let tree = workWindow.store.projection
                let task = try #require(tree.workID(for: workWindow.canvas))
                let parent = try #require(tree.scopeParent(of: task))
                workWindow.setScope(parent)
            } else {
                try await fixture.seedSidebarUsage()
            }
            let view = WorkWindowView(window: workWindow)
            let size = WorkWindowViewport.narrow.size
            let capture = try FrameCapture(view, size: size, theme: theme, density: .compact)
            let sidebar = try capture.rect(.sidebar)
            let header = try capture.rect(.header)
            let budget = ChromaBudget(theme.palette.definition)
            let warning = try #require(capture.anchors[.warningMark]).filter { !$0.isEmpty }
            let working = capture.anchors[.workingMark] ?? []
            try #require(warning.contains { header.contains($0) })
            try #require(warning.contains { sidebar.contains($0) })
            if scoped {
                try #require(working.contains { sidebar.contains($0) })
            } else {
                // Repository count, parent dot and parent count.
                try #require(warning.count { sidebar.contains($0) } >= 3)
            }
            #expect(capture.anchors[.failureMark] == nil)

            for mark in warning where header.contains(mark) || sidebar.contains(mark) {
                #expect(try budget.firstExcess(in: capture.bitmap, region: mark) != nil)
            }
            for mark in working where sidebar.contains(mark) {
                #expect(try budget.firstExcess(in: capture.bitmap, region: mark) == nil)
            }
            for region in [header, sidebar] {
                let excess = try budget.firstExcess(in: capture.bitmap, region: region, excluding: warning)
                #expect(excess == nil, "\(name) unexpected color at \(String(describing: excess)) in \(region)")
            }

            let stripe = CGRect(x: sidebar.minX + 4, y: sidebar.minY + 48, width: 2, height: 16)
            let injected = try OffscreenSnapshot.render(view.overlay(alignment: .topLeading) {
                theme.palette.warning
                    .frame(width: stripe.width, height: stripe.height)
                    .offset(x: stripe.minX, y: stripe.minY)
            }, size: size, theme: theme, density: .compact)
            let excess = try #require(try budget.firstExcess(in: injected, region: sidebar, excluding: warning))
            #expect(stripe.contains(excess), "\(name) expected the injected stripe at \(excess)")
        }
    }
}

private struct ChromaBudget {
    // Channel differences remove brightness. Neutral paint and its antialiasing may
    // blend theme inks with the desk, well, borders, or selection under them.
    let differences: [ClosedRange<Double>]

    init(_ palette: PaletteDefinition) {
        let neutral = [
            palette.desk, palette.stage, palette.surface, palette.surfaceMuted, palette.surfaceElement,
            palette.border, palette.borderStrong, palette.borderActive,
            palette.text, palette.textSecondary, palette.textTertiary,
            palette.desk.mixed(with: palette.selectionFill.rgb, amount: palette.selectionFill.opacity),
        ].map { Self.chroma($0.channels[0], $0.channels[1], $0.channels[2]) }
        let tolerance = 8.0 / 255
        differences = (0..<3).map { axis in
            let values = neutral.map { $0[axis] }
            return (values.min()! - tolerance)...(values.max()! + tolerance)
        }
    }

    private static func chroma(_ r: Double, _ g: Double, _ b: Double) -> [Double] {
        [r - g, g - b, b - r]
    }

    func firstExcess(in bitmap: NSBitmapImageRep, region: CGRect, excluding masks: [CGRect] = []) throws -> CGPoint? {
        let scale = CGFloat(OffscreenSnapshot.scale)
        let device = CGAffineTransform(scaleX: scale, y: scale)
        let sample = region.applying(device).insetBy(dx: 1, dy: 1)
        let excluded = masks.map { $0.applying(device).insetBy(dx: -1, dy: -1) }
        try #require(sample.width > 0 && sample.height > 0)
        try #require(CGRect(x: 0, y: 0, width: bitmap.pixelsWide, height: bitmap.pixelsHigh).contains(sample))
        try #require(bitmap.bitsPerPixel == 32 && !bitmap.isPlanar)
        let bytes = UnsafeRawPointer(try #require(bitmap.bitmapData))
        // Desk and fill paint repeats across thousands of pixels. Convert each
        // distinct pixel to sRGB once instead of allocating an NSColor per pixel.
        var neutralPixels: Set<UInt32> = []
        for y in Int(ceil(sample.minY))..<Int(floor(sample.maxY)) {
            for x in Int(ceil(sample.minX))..<Int(floor(sample.maxX)) {
                let point = CGPoint(x: Double(x) + 0.5, y: Double(y) + 0.5)
                if excluded.contains(where: { $0.contains(point) }) { continue }
                let offset = y * bitmap.bytesPerRow + x * MemoryLayout<UInt32>.size
                let key = bytes.loadUnaligned(fromByteOffset: offset, as: UInt32.self)
                if neutralPixels.contains(key) { continue }
                let pixel = try #require(bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
                let channels = Self.chroma(pixel.redComponent, pixel.greenComponent, pixel.blueComponent)
                if zip(differences, channels).contains(where: { !$0.contains($1) }) {
                    return CGPoint(x: point.x / scale, y: point.y / scale)
                }
                neutralPixels.insert(key)
            }
        }
        return nil
    }
}
#endif
