import AppKit
let paths = CommandLine.arguments.dropFirst(5)
let target = CommandLine.arguments[1]
let columns = Int(CommandLine.arguments[2])!
let w = Int(CommandLine.arguments[3])!
let h = Int(CommandLine.arguments[4])!
let rows = (paths.count + columns - 1) / columns
let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: w*columns, pixelsHigh: h*rows, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha:true, isPlanar:false, colorSpaceName: .deviceRGB, bytesPerRow:0,bitsPerPixel:0)!
NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep:rep)!
for (i,path) in paths.enumerated() {
    let img = NSImage(contentsOfFile:path)!
    let frame = NSRect(x:w*(i%columns),y:h*(rows-1-i/columns),width:w,height:h)
    let scale = CGFloat(w)/img.size.width
    let y: CGFloat = path.contains("search-") || path.contains("repository-") ? img.size.height - CGFloat(h)/scale : (img.size.height - CGFloat(h)/scale)/2
    img.draw(in:frame,from:NSRect(x:0,y:y,width:img.size.width,height:CGFloat(h)/scale),operation:.copy,fraction:1)
}
try rep.representation(using:.png,properties:[:])!.write(to:URL(fileURLWithPath:target))
