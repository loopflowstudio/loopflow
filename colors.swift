import AppKit
for file in CommandLine.arguments.dropFirst(){
 let rep = NSBitmapImageRep(data:try Data(contentsOf:URL(fileURLWithPath:file)))!
 var counts = [String:Int]()
 for y in stride(from:0,to:rep.pixelsHigh,by:4) {
 for x in stride(from:0,to:rep.pixelsWide,by:4) {
 let c = rep.colorAt(x:x,y:y)!.usingColorSpace(.sRGB)!
 let key = [c.redComponent,c.greenComponent,c.blueComponent].map{ String(format:"%02X", Int(($0*255).rounded())) }.joined()
 counts[key,default:0]+=1
 }}
 print(file,counts.sorted{$0.value>$1.value}.prefix(6))
}
