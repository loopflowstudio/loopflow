import AppKit
for d in ["before","screenshots"] {
 for mode in ["agents","agents-expanded"] {
  let f=".lf/scratch/\(d)/desktop/desktop-work-\(mode)-wide-loopflow-dark.png"
  let bmp=NSBitmapImageRep(data:try Data(contentsOf:URL(filePath:f)))!
  print(f)
  for (x,y) in [(100,900),(1300,1250),(2100,1250),(2200,850),(1980,270),(1980,880)] {
    print(x,y,bmp.colorAt(x:x,y:y)!.description)
  }
 }
}
