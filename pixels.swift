import AppKit
for file in CommandLine.arguments.dropFirst(){
 let image=NSImage(contentsOfFile:file)!.cgImage(forProposedRect:nil, context:nil,hints:nil)!
 let w=image.width, h=image.height
 let ctx=CGContext(data:nil,width:w,height:h,bitsPerComponent:8,bytesPerRow:w*4,space:CGColorSpace(name: CGColorSpace.sRGB)!,bitmapInfo:CGImageAlphaInfo.premultipliedLast.rawValue)!
 ctx.draw(image,in:CGRect(x:0,y:0,width:w,height:h))
 let p=ctx.data!.assumingMemoryBound(to:UInt8.self)
 var counts = [Int:Int]()
 for i in stride(from:0,to:w*h*4,by:4) {
 let k = Int(p[i])<<16 + Int(p[i+1])<<8 + Int(p[i+2])
 counts[k,default:0]+=1
 }
 print(file,counts.sorted{$0.value>$1.value}.prefix(6).map { String(format:"%06X = %d",$0.key,$0.value) })
}
