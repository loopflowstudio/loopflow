import AppKit
func pixels(_ path: String) -> [UInt32] {
    let bitmap = NSBitmapImageRep(data: try! Data(contentsOf:URL(fileURLWithPath:path)))!
    let w = bitmap.pixelsWide, h = bitmap.pixelsHigh
    var bytes = [UInt32](repeating:0,count:w*h)
    bytes.withUnsafeMutableBytes { data in
        let ctx = CGContext(data:data.baseAddress, width:w,height:h,bitsPerComponent:8,bytesPerRow:w*4,space:CGColorSpaceCreateDeviceRGB(),bitmapInfo:CGImageAlphaInfo.premultipliedLast.rawValue)!
        ctx.draw(bitmap.cgImage!,in:CGRect(x:0,y:0,width:w,height:h))
    }
    return bytes
}
for path in CommandLine.arguments.dropFirst() {
    let old = pixels(path.replacingOccurrences(of:"compressed",with:"verified"))
    let new = pixels(path)
    let width = NSBitmapImageRep(data: try! Data(contentsOf:URL(fileURLWithPath:path)))!.pixelsWide
    var box = CGRect.null
    var count = 0
    for i in old.indices where old[i] != new[i] {
        count += 1
        box = box.union(CGRect(x:i%width,y:i/width,width:1,height:1))
    }
    print(path,count,box)
}
