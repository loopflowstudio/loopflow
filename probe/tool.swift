import SwiftUI
import AppKit
import LoopflowDesign
@testable import Loopflow

final class ActiveApp: NSApplication {
    override var isActive: Bool { true }
    override var keyWindow: NSWindow? { windows.first { $0 is KeyWindow } }
    override var mainWindow: NSWindow? { keyWindow }
}
final class KeyWindow: NSWindow {
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { true }
    override var isKeyWindow: Bool { true }
    override var isMainWindow: Bool { true }
}
@MainActor func inspect(_ view: NSView) {
    if let field = view as? NSTextField {
        print("field",field.stringValue,field.convert(field.bounds,to:nil),field.isSelectable)
    }
    if let tv = view as? NSTextView {
        print(tv.drawsBackground, tv.backgroundColor, tv.selectedTextAttributes); print("selection",tv.selectedRange(),(tv.string as NSString).substring(with:tv.selectedRange()),tv.textLayoutManager != nil)
    }
    print(type(of:view), view.frame, view.layer?.backgroundColor as Any, view.layer?.sublayers?.map { (type(of:$0), $0.backgroundColor) } as Any)
    view.subviews.forEach(inspect)
}

@MainActor func run() throws {
    let app = ActiveApp.shared
    app.setActivationPolicy(.accessory)
    LoopflowDesign.bootstrapLoopflowApp()
    let name = CommandLine.arguments[1]
    let theme = ThemeDefinition.builtins.first { $0.name == name }!
    let palette = theme.palette
    print(palette.definition.textSelectionPaint)
    let token = NotificationCenter.default.addObserver(forName: NSTextView.didChangeSelectionNotification, object:nil,queue:nil) { note in
        MainActor.assumeIsolated {
            guard let tv = note.object as? NSTextView else { return }
            let fill = NSColor(palette.definition.textSelectionPaint.color)
            if tv.selectedTextAttributes[.backgroundColor] as? NSColor != fill {
                tv.selectedTextAttributes = [.backgroundColor:fill,.foregroundColor:NSColor(palette.definition.textSelectionInk.color)]
            }
        }
    }
    defer { NotificationCenter.default.removeObserver(token) }
    let model = SessionChatModel()
    let output = "The requested line has a needle inside a haystack."
    let item = ChatItem(key:.init(sourceGen:"test",recordLocator:"1",partOrdinal:0),
                        content:.tool(name:"Read", effect:.reads,status:.completed,input:nil,output:ChatText(output),duration:nil))
    let turn = ChatTurn(key:item.key,conversation:.init(harness:"codex",agentSessionID:"test"),state:.ended,items:[item])
    model.apply(.available(ChatTranscript(source:.read,turns:[turn])))
    model.openFind()
    model.queryFind("needle")
    Task { @MainActor in await model.refreshFind(referencePrefixes: []) }
    RunLoop.main.run(until: Date().addingTimeInterval(0.3))
    let markdown = ChatTimelineRowView(row:model.timeline.rows[0], turn:turn, referencePrefixes:[], loadMore:{_ in},
                                     willToggleDisclosure:{_ in}, model:model, hover:ChatTurnHover(), copyShortcut:nil,
                                     citeShortcut:nil, workItemVisibility:{_,_ in}, linkAction:{_ in OpenURLAction {_ in .handled}})
    let body = markdown.frame(width:197, height:155, alignment:.topLeading).padding(12)
        .background(palette.stage).environment(\.theme,theme).environment(\.palette,palette).environment(\.colorScheme,theme.colorScheme)
    let host = NSHostingView(rootView:body)
    let window = KeyWindow(contentRect:NSRect(x:-3000,y:-3000,width:221,height:179),styleMask:[.titled],backing:.buffered,defer:false)
    window.isReleasedWhenClosed = false
    window.contentView = host
    window.setFrameOrigin(NSPoint(x:-3000,y:-3000))
    window.orderFrontRegardless()
    host.layoutSubtreeIfNeeded()
    RunLoop.main.run(until:Date().addingTimeInterval(0.25))
    func save(_ state:String) throws {
        inspect(host)
        let rep = host.bitmapImageRepForCachingDisplay(in:host.bounds)!
        host.cacheDisplay(in:host.bounds,to:rep)
        print("colors",[(42,31),(154,73),(362,109),(242,109),(42,73)].map { rep.colorAt(x:$0.0,y:$0.1)!.usingColorSpace(.sRGB)! })
        try rep.representation(using:.png,properties:[:])!.write(to:URL(fileURLWithPath:".lf/scratch/probe/tool-\(name)-\(state).png"))
    }
    try save("before")
    func findField(_ view: NSView) -> NSTextField? {
        if let field = view as? NSTextField,field.stringValue == output { return field }
        for child in view.subviews { if let field = findField(child) { return field } }
        return nil
    }
    guard let field = findField(host) else { print("no tool output"); return }
    let f = field.convert(field.bounds,to:nil)
    let start = NSPoint(x:f.minX+3,y:f.maxY-6), end = NSPoint(x:f.maxX-4,y:f.minY+4)
    func event(_ type:NSEvent.EventType,_ p:NSPoint) -> NSEvent {
        NSEvent.mouseEvent(with:type,location:p,modifierFlags:[],timestamp:ProcessInfo.processInfo.systemUptime,windowNumber:window.windowNumber,context:nil,eventNumber:0,clickCount:1,pressure:1)!
    }
    window.makeKey()
    NotificationCenter.default.post(name:NSWindow.didBecomeKeyNotification,object:window)
    NotificationCenter.default.post(name:NSApplication.didBecomeActiveNotification,object:app)
    DispatchQueue.main.asyncAfter(deadline:.now()+0.05) { window.postEvent(event(.leftMouseDragged,NSPoint(x:90,y:f.midY)),atStart:false) }
    DispatchQueue.main.asyncAfter(deadline:.now()+0.1) { window.postEvent(event(.leftMouseDragged,end),atStart:false) }
    DispatchQueue.main.asyncAfter(deadline:.now()+0.2) { window.postEvent(event(.leftMouseUp,end),atStart:false) }
    window.sendEvent(event(.leftMouseDown,start))
    RunLoop.main.run(until:Date().addingTimeInterval(0.55))
    if let tv = window.firstResponder as? NSTextView {
        print("drag",tv.selectedRange(),"active",NSApp.isActive,window.isKeyWindow)
        if tv.selectedRange().length == 0 { tv.setSelectedRange(NSRange(location:0,length:output.utf16.count)) }
        RunLoop.main.run(until:Date().addingTimeInterval(0.25))
    }
    try save("after")
    if let tv = window.firstResponder as? NSTextView {
        // Substitute only the selection fill. Offscreen AppKit paints opaque inactive gray.
        func tint(_ v: NSView) {
            if String(describing:type(of:v)).contains("SelectionLineView") {
                v.layer?.backgroundColor = NSColor(palette.definition.textSelectionPaint.color).cgColor
            }
            v.subviews.forEach(tint)
        }
        tint(tv)
        try save("simulated-tint")
        tv.setSelectedRange(NSRange(location:1,length:6))
        RunLoop.main.run(until:Date().addingTimeInterval(0.2))
        try save("partial")
    }
    window.close()
}
@main struct Main { @MainActor static func main() throws { try run() } }
