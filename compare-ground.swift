import AppKit
let root = URL(filePath: ".lf/scratch/")
let group = CommandLine.arguments[1]
let old = root.appending(path:"before/"+group)
let new = root.appending(path:"screenshots/"+group)
func pngs(_ url: URL) throws -> Set<String> {
    Set(try FileManager.default.contentsOfDirectory(atPath: url.path).filter { $0.hasSuffix(".png") })
}
let files = try pngs(old)
let captured = try pngs(new)
precondition(captured == files)
var changed = 0
for file in files.sorted() {
    try autoreleasepool {
        let a = try Data(contentsOf: old.appending(path:file))
        let b = try Data(contentsOf: new.appending(path:file))
        if a == b { return }
        let x = NSBitmapImageRep(data:a)!, y = NSBitmapImageRep(data:b)!
        precondition(x.size == y.size && x.bitsPerPixel == 32 && y.bitsPerPixel == 32)
        var x1 = x.pixelsWide, y1 = x.pixelsHigh, x2 = 0, y2 = 0, n = 0
        for row in 0..<x.pixelsHigh {
            let left = UnsafeRawPointer(x.bitmapData! + row*x.bytesPerRow).assumingMemoryBound(to: UInt32.self)
            let right = UnsafeRawPointer(y.bitmapData! + row*y.bytesPerRow).assumingMemoryBound(to: UInt32.self)
            if memcmp(left,right,x.pixelsWide*4) == 0 { continue }
            for col in 0..<x.pixelsWide where left[col] != right[col] {
                x1 = min(x1,col)
                y1 = min(y1,row)
                x2 = max(x2,col)
                y2 = max(y2,row)
                n += 1
            }
        }
        if n > 0 {
            changed += 1
            print(file, n, "pixels", x1,y1,x2,y2)
        }
    }
}
print(group, files.count, "renders,", changed, "differ")
