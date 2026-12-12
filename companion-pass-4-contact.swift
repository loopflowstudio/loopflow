import AppKit

let directory = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
let themes = ["loopflow-dark", "loopflow-light", "terracotta"]
let scenes = ["files", "review-page", "work", "branch-changes", "turn-changes", "chat", "page-card",
              "pinned-diff", "checkpoint", "provenance", "switcher", "work-area"]
let files = try FileManager.default.contentsOfDirectory(atPath: directory.path).sorted()
for scene in scenes {
    let viewports = ["narrow", "wide", "popover"].filter { viewport in
        files.contains("desktop-\(scene)-\(viewport)-loopflow-dark.png")
    }
    guard !viewports.isEmpty else { continue }
    let tile = CGSize(width: 560, height: 430)
    let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(tile.width) * themes.count,
        pixelsHigh: Int(tile.height) * viewports.count, bitsPerSample: 8, samplesPerPixel: 4,
        hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: bitmap)
    for (row, viewport) in viewports.enumerated() {
        for (column, theme) in themes.enumerated() {
            let url = directory.appendingPathComponent("desktop-\(scene)-\(viewport)-\(theme).png")
            guard let image = NSImage(contentsOf: url) else { continue }
            let scale = min(tile.width / image.size.width, tile.height / image.size.height)
            let size = CGSize(width: image.size.width * scale, height: image.size.height * scale)
            let x = CGFloat(column) * tile.width + (tile.width - size.width) / 2
            let y = CGFloat(viewports.count - row - 1) * tile.height + tile.height - size.height
            image.draw(in: CGRect(origin: CGPoint(x: x, y: y), size: size))
        }
    }
    NSGraphicsContext.restoreGraphicsState()
    try bitmap.representation(using: .png, properties: [:])!.write(to: directory.appendingPathComponent("contact-\(scene).png"))
}
