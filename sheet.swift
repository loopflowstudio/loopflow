import AppKit
let files = CommandLine.arguments.dropFirst(2)
let w = 148, h = 322
let sheet = NSImage(size:NSSize(width:3*w, height:((files.count+2)/3)*h))
sheet.lockFocus()
for (i, file) in files.enumerated() {
    let img = NSImage(contentsOfFile:file)!
    let scale = min(CGFloat(w)/img.size.width, CGFloat(h)/img.size.height)
    let width = img.size.width*scale
    img.draw(in:NSRect(x:CGFloat(i%3*w)+(CGFloat(w)-width)/2, y:sheet.size.height-CGFloat((i/3+1)*h), width:width,height:img.size.height*scale))
}
sheet.unlockFocus()
let png = NSBitmapImageRep(data:sheet.tiffRepresentation!)!.representation(using:.png,properties:[:])!
try png.write(to:URL(fileURLWithPath:CommandLine.arguments[1]))
