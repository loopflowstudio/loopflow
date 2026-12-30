#if os(macOS)
import AppKit
import LoopflowDesign
import SwiftUI
import Testing

struct OffscreenSnapshot: Codable {
    let file: String
    let surface: String
    let group: String
    let view: String
    let host: String
    let theme: String
    let density: String
    let width: Int
    let height: Int

    static let outputDirectory = ProcessInfo.processInfo.environment["LOOPFLOW_SNAPSHOT_OUTPUT_DIR"]
    static let scale = 2
    static let windowMetrics = WindowMetrics(topInset: 32, leadingControlsMaxX: 69,
        bottomTrailingCornerRadius: 16, isMergedTitleBar: true)

    static func themes(_ names: String? = nil) throws -> [ThemeDefinition] {
        let available = ThemeDefinition.builtins
        let names = (names ?? "Loopflow Dark,Loopflow Light,Terracotta")
            .split(separator: ",", omittingEmptySubsequences: false)
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
        var seen = Set<String>()
        return try names.filter { seen.insert($0).inserted }.map { name in
            let theme = available.first { $0.name == name }
            return try #require(theme, "Unknown bundled theme '\(name)'. Choose from \(available.map(\.name).joined(separator: ", ")).")
        }
    }

    static func slug(_ name: String) -> String {
        name.lowercased().replacingOccurrences(of: " ", with: "-")
    }

    @MainActor
    static func render(_ view: some View, size: NSSize, theme: ThemeDefinition,
                       density: InterfaceDensity) throws -> NSBitmapImageRep {
        try bitmap(of: host(view, size: size, theme: theme, density: density))
    }

    @MainActor
    static func host(_ view: some View, size: NSSize, theme: ThemeDefinition,
                     density: InterfaceDensity) -> NSView {
        let host = NSHostingView(rootView: themed(view, size: size, theme: theme, density: density))
        host.appearance = NSAppearance(named: theme.isDark ? .darkAqua : .aqua)
        host.frame = NSRect(origin: .zero, size: size)
        return host
    }

    @MainActor
    static func themed(_ view: some View, size: NSSize, theme: ThemeDefinition, density: InterfaceDensity) -> some View {
        view
            .frame(width: size.width, height: size.height)
            .background(theme.palette.definition.background.color)
            .environment(\.windowMetrics, windowMetrics)
            .environment(\.theme, theme)
            .environment(\.palette, theme.palette)
            .environment(\.interfaceDensity, density)
            .environment(\.colorScheme, theme.colorScheme)
    }

    @MainActor
    static func bitmap(of host: NSView) throws -> NSBitmapImageRep {
        let size = host.bounds.size
        host.layoutSubtreeIfNeeded()
        let bitmap = try #require(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(size.width) * scale, pixelsHigh: Int(size.height) * scale,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: 0, bitsPerPixel: 0
        ))
        bitmap.size = size
        host.cacheDisplay(in: host.bounds, to: bitmap)
        return bitmap
    }

    static func write(_ bitmap: NSBitmapImageRep, file: String, surface: String, group: String,
                      view: String, theme: ThemeDefinition, density: InterfaceDensity,
                      in directory: URL) throws -> Self {
        let png = try #require(bitmap.representation(using: .png, properties: [:]))
        try png.write(to: directory.appendingPathComponent(file), options: .atomic)
        return Self(file: file, surface: surface, group: group, view: view, host: "appkit",
                    theme: theme.name, density: density.rawValue, width: bitmap.pixelsWide,
                    height: bitmap.pixelsHigh)
    }

    static func writeManifest(_ snapshots: [Self], in directory: URL) throws {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        try encoder.encode(snapshots).write(to: directory.appendingPathComponent("manifest.json"), options: .atomic)
    }
}
#endif
