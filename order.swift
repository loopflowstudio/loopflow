import AppKit
let app = NSApplication.shared
func make(_ name: String)->NSWindow {
  let w = NSWindow(contentRect: CGRect(x: 100, y: 100, width: 400, height: 300), styleMask: [.titled, .closable, .miniaturizable], backing: .buffered, defer: false)
  w.isReleasedWhenClosed = false
  w.title = name
  w.animationBehavior = .none
  return w
}
let first = make("first"), second = make("second")
func report(_ label: String) {
  print(label, "isActive",app.isActive, "isKeyWindow", first.isKeyWindow, second.isKeyWindow, "orderedWindows",app.orderedWindows.map{$0.title}, "orderedIndex",first.orderedIndex,second.orderedIndex,"visible", first.isVisible,second.isVisible)
  print("win nos",first.windowNumber,second.windowNumber, NSWindow.windowNumbers(options: []) ?? [])
}
first.makeKeyAndOrderFront(nil)
second.makeKeyAndOrderFront(nil)
report("before")
RunLoop.current.run(until: Date().addingTimeInterval(0.2))
report("after")
first.makeKeyAndOrderFront(nil)
app.activate()
RunLoop.current.run(until: Date().addingTimeInterval(0.2))
report("after active")
first.close()
second.close()
