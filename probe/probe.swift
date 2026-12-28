import AppKit
import SwiftUI

struct Mark: TextAttribute {}

struct RectsKey: PreferenceKey {
    static let defaultValue: [CGRect] = []
    static func reduce(value: inout [CGRect], nextValue: () -> [CGRect]) { value += nextValue() }
}

@MainActor var layoutReport: [String] = []

struct Probe: View {
    let width: CGFloat
    let selectable: Bool
    var attributed: AttributedString {
        var s = AttributedString("The quick brown fox jumps over ")
        var code = AttributedString("some_inline_code(with: arguments)")
        code.backgroundColor = .red
        code.font = .system(size: 12, design: .monospaced)
        s += code
        s += AttributedString(" and then keeps running along the river bank until the line wraps twice or more, ")
        var hit = AttributedString("needle")
        hit.backgroundColor = .blue
        s += hit
        s += AttributedString(" in the haystack.")
        return s
    }
    var ink: AttributedString { var s = attributed; s.backgroundColor = nil; return s }
    var twin: AttributedString { var s = attributed; s.foregroundColor = .clear; return s }
    var body: some View {
        let text = Text(ink).font(.system(size: 13)).lineSpacing(4.5)
        let under = Text(twin).font(.system(size: 13)).lineSpacing(4.5).textSelection(.disabled)
            .allowsHitTesting(false).accessibilityHidden(true)
        Group { if selectable { text.textSelection(.enabled).background { under } } else { text.textSelection(.disabled).background { under } } }
            .overlayPreferenceValue(Text.LayoutKey.self) { layouts in
                GeometryReader { proxy in
                    let _ = report(layouts, proxy)
                    Color.clear
                }
            }
            .frame(width: width, alignment: .leading)
            .padding(10)
            .background(Color.white)
    }
    func report(_ layouts: [Text.LayoutKey.AnchoredLayout], _ proxy: GeometryProxy) {
        var out = "selectable=\(selectable) width=\(width) layouts=\(layouts.count)"
        for l in layouts {
            let origin = proxy[l.origin]
            out += " origin=\(origin) lines=\(l.layout.count)"
            for line in l.layout {
                var chars = 0
                for run in line { chars += run.count }
                out += " [\(Int(line.typographicBounds.rect.minY)):\(chars)]"
            }
        }
        layoutReport.append(out)
    }
}

@MainActor func dump(_ view: NSView, _ depth: Int = 0, into: inout [String]) {
    into.append(String(repeating: "  ", count: depth) + String(describing: type(of: view)) + " \(view.frame)")
    for sub in view.subviews { dump(sub, depth + 1, into: &into) }
}

@MainActor func findTextViews(_ view: NSView) -> [NSTextView] {
    (view as? NSTextView).map { [$0] } ?? [] + view.subviews.flatMap(findTextViews)
}

@MainActor func bitmap(_ view: NSView) -> NSBitmapImageRep {
    let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds)!
    view.cacheDisplay(in: view.bounds, to: rep)
    return rep
}

@MainActor func count(_ rep: NSBitmapImageRep, _ test: (NSColor) -> Bool) -> Int {
    var n = 0
    for y in 0..<rep.pixelsHigh { for x in 0..<rep.pixelsWide {
        if let c = rep.colorAt(x: x, y: y)?.usingColorSpace(.sRGB), test(c) { n += 1 }
    } }
    return n
}

final class ActiveApp: NSApplication {
    override var isActive: Bool { true }
    override var keyWindow: NSWindow? { windows.first { $0 is KeyWindow } }
    override var mainWindow: NSWindow? { keyWindow }
}

// Reports key without taking focus from whatever is frontmost.
final class KeyWindow: NSWindow {
    override var isKeyWindow: Bool { true }
    override var isMainWindow: Bool { true }
}

@MainActor func inkExtents(_ rep: NSBitmapImageRep) -> String {
    var out: [String] = []
    var y = 0
    while y < rep.pixelsHigh {
        var lo = Int.max, hi = -1
        for x in 0..<rep.pixelsWide {
            if let c = rep.colorAt(x: x, y: y)?.usingColorSpace(.sRGB), c.redComponent < 0.25, c.greenComponent < 0.25, c.blueComponent < 0.25 { lo = min(lo, x); hi = max(hi, x) }
        }
        if hi >= 0 { out.append("\(y):\(lo)-\(hi)") }
        y += 8
    }
    return out.joined(separator: " ")
}

@MainActor func run() {
    let app = ActiveApp.shared
    let W = CGFloat(Double(CommandLine.arguments[6])!)
    let token = NotificationCenter.default.addObserver(forName: NSTextView.didChangeSelectionNotification, object: nil, queue: nil) { note in
        MainActor.assumeIsolated {
            guard let tv = note.object as? NSTextView else { return }
            let fill = NSColor(srgbRed: 0, green: 0.8, blue: 0, alpha: 0.35)
            if tv.selectedTextAttributes[.backgroundColor] as? NSColor != fill { tv.selectedTextAttributes = [.backgroundColor: fill] }
        }
    }
    _ = token
    app.setActivationPolicy(.accessory)
    for selectable in [false, true] {
        let host = NSHostingView(rootView: Probe(width: W, selectable: selectable))
        let window = KeyWindow(contentRect: NSRect(x: -3000, y: -3000, width: W + 40, height: 300),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = host
        window.orderFrontRegardless()
        host.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date().addingTimeInterval(0.4))
        var tree: [String] = []
        dump(host, into: &tree)
        print("--- selectable=\(selectable)")
        print(tree.joined(separator: "\n"))
        let rep = bitmap(host)
        try? rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: CommandLine.arguments[1] + "/sel\(selectable)-before.png"))
        print("ink:", inkExtents(rep))
        print("red px:", count(rep) { $0.redComponent > 0.8 && $0.greenComponent < 0.4 && $0.blueComponent < 0.4 },
              "blue px:", count(rep) { $0.blueComponent > 0.8 && $0.redComponent < 0.4 && $0.greenComponent < 0.4 })
        if selectable {
            // Drag across the text to select.
            let start = NSPoint(x: CGFloat(Double(CommandLine.arguments[2])!), y: host.bounds.height - CGFloat(Double(CommandLine.arguments[3])!)), end = NSPoint(x: CGFloat(Double(CommandLine.arguments[4])!), y: host.bounds.height - CGFloat(Double(CommandLine.arguments[5])!))
            func event(_ type: NSEvent.EventType, _ p: NSPoint) -> NSEvent {
                NSEvent.mouseEvent(with: type, location: host.convert(p, to: nil), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                   windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)!
            }
            window.makeKey()
            NotificationCenter.default.post(name: NSWindow.didBecomeKeyNotification, object: window)
            NotificationCenter.default.post(name: NSApplication.didBecomeActiveNotification, object: NSApp)
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) { window.postEvent(event(.leftMouseDragged, NSPoint(x: (start.x + end.x) / 2, y: (start.y + end.y) / 2)), atStart: false) }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.4) { window.postEvent(event(.leftMouseDragged, end), atStart: false) }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) { window.postEvent(event(.leftMouseUp, end), atStart: false) }
            window.sendEvent(event(.leftMouseDown, start))
            RunLoop.main.run(until: Date().addingTimeInterval(1.0))
            var tree2: [String] = []
            dump(host, into: &tree2)
            print("--- after drag")
            print(tree2.joined(separator: "\n"))
            for tv in findTextViews(host) {
                print("textview selected:", tv.selectedRanges, "tk2:", tv.textLayoutManager != nil, "attrs:", tv.selectedTextAttributes.keys.map(\.rawValue))
            }
            let rep2 = bitmap(host)
            try? rep2.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: CommandLine.arguments[1] + "/seltrue-after.png"))
            var seen: [String: Int] = [:]
            for y in 0..<rep2.pixelsHigh { for x in 0..<rep2.pixelsWide {
                if let c = rep2.colorAt(x: x, y: y)?.usingColorSpace(.sRGB) {
                    let k = "\(Int(c.redComponent*255)),\(Int(c.greenComponent*255)),\(Int(c.blueComponent*255))"
                    seen[k, default: 0] += 1 } } }
            print("top colors:", seen.sorted { $0.value > $1.value }.prefix(6).map { "\($0.key)x\($0.value)" })
            for tv in findTextViews(host) {
                print("firstResponder is tv:", window.firstResponder === tv, "fr:", window.firstResponder.map { String(describing: type(of: $0)) } ?? "nil")
                func layers(_ v: NSView) { if String(describing: type(of: v)).contains("Selection") { print(" ", type(of: v), v.layer?.backgroundColor as Any, v.layer?.sublayers?.map { ($0.backgroundColor, $0.opacity) } as Any) }; v.subviews.forEach(layers) }
                layers(tv)
            }
            print("key:", window.isKeyWindow, "active:", NSApp.isActive)
            print("ink:", inkExtents(rep2))
            print("red px:", count(rep2) { $0.redComponent > 0.8 && $0.greenComponent < 0.4 && $0.blueComponent < 0.4 },
                  "blue px:", count(rep2) { $0.blueComponent > 0.8 && $0.redComponent < 0.4 && $0.greenComponent < 0.4 })
        }
        window.close()
    }
    print(layoutReport.joined(separator: "\n"))
}

@main struct Main { static func main() { MainActor.assumeIsolated { run() } } }
