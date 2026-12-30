import AppKit
let paths = Array(CommandLine.arguments.dropFirst())
let columns = min(6,paths.count)
let width = 320
let height = 712
let size = NSSize(width: width * columns, height: height * ((paths.count + columns - 1) / columns))
let canvas = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(size.width), pixelsHigh: Int(size.height),
                              bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
                              bytesPerRow: 0, bitsPerPixel: 0)!
NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: canvas)
NSColor.darkGray.setFill()
NSRect(origin: .zero, size: size).fill()
for (index, path) in paths.enumerated() {
    let source = NSImage(contentsOfFile: path)!
    let scale = min(CGFloat(width - 4)/source.size.width, CGFloat(height - 4)/source.size.height)
    let box = NSRect(x: CGFloat(index % columns * width) + 2, y: size.height - CGFloat((index / columns + 1)*height) + 2,
                     width: source.size.width * scale, height: source.size.height * scale)
    source.draw(in: box)
}
try canvas.representation(using: .png, properties: [:])!.write(to:URL(fileURLWithPath:".lf/scratch/compress-comparison.png"))
