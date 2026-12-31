import AppKit
import SwiftUI

final class MarkerView: NSView {
    var row: Int?
    var onLeave: ((MarkerView) -> Void)?
    override func viewWillMove(toWindow newWindow: NSWindow?) {
        if newWindow == nil, window != nil { onLeave?(self) }
    }
}

@MainActor final class Probe {
    let markers = NSHashTable<MarkerView>.weakObjects()
    var log: [String] = []
    var firstLeave = true
    var recycles = 0
    func viewport(layout: Bool) -> String {
        guard let scroll = markers.allObjects.lazy.first(where: { $0.window != nil && $0.enclosingScrollView != nil })?.enclosingScrollView
        else { return "no-scroll (markers in window: \(markers.allObjects.filter { $0.window != nil }.count)/\(markers.count))" }
        if layout { scroll.layoutSubtreeIfNeeded() }
        let clip = scroll.contentView
        let rows = markers.allObjects.compactMap { v -> (Int, CGFloat)? in
            guard v.enclosingScrollView === scroll, let row = v.row else { return nil }
            let r = v.convert(v.bounds, to: clip)
            guard clip.bounds.intersects(r) else { return nil }
            return (row, clip.isFlipped ? clip.bounds.minY - r.minY : r.maxY - clip.bounds.maxY)
        }
        guard let top = rows.max(by: { $0.1 < $1.1 }) else { return "scroll-but-no-rows origin=\(clip.bounds.origin.y)" }
        return "row \(top.0) delta \(top.1) origin \(clip.bounds.origin.y) visibleRows \(rows.count)"
    }
}

struct Marker: NSViewRepresentable {
    let row: Int?
    let probe: Probe
    func makeNSView(context: Context) -> MarkerView {
        let v = MarkerView(); probe.markers.add(v)
        v.onLeave = { [probe] view in
            if view.row == nil { probe.log.append("background viewWillMove(nil): \(probe.viewport(layout: false))") }
            else if probe.firstLeave { probe.recycles += 1 }
        }
        return v
    }
    func updateNSView(_ v: MarkerView, context: Context) { v.row = row }
    static func dismantleNSView(_ v: MarkerView, coordinator: ()) {
        MainActor.assumeIsolated {
            if v.row == nil { sharedProbe.log.append("background dismantle: window=\(v.window != nil) \(sharedProbe.viewport(layout: false))") }
        }
    }
}

@MainActor enum Shared { static let probe = Probe() }
@MainActor var sharedProbe: Probe { Shared.probe }

@MainActor @Observable final class Flags { var shown = true; var id = 0 }

struct Chat: View {
    let probe: Probe
    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(0..<200, id: \.self) { i in
                    Text("Row \(i)\(i % 4 == 0 ? "\nmore" : "")").padding(6)
                        .background { Marker(row: i, probe: probe) }
                }
            }
            .background { Marker(row: nil, probe: probe) }
        }
        .defaultScrollAnchor(.bottom, for: .initialOffset)
    }
}

struct Root: View {
    let flags: Flags
    let probe: Probe
    let mode: String
    var body: some View {
        Group {
            if mode == "if" {
                if flags.shown { pane }
                else { Text("other") }
            } else {
                pane.id(flags.id)
            }
        }
    }
    var pane: some View {
        VStack { Text("header"); Chat(probe: probe) }
            .onDisappear { probe.log.append("onDisappear: \(probe.viewport(layout: false)) | withLayout: \(probe.viewport(layout: true))") }
    }
}

@MainActor func pump(_ window: NSWindow, _ n: Int = 12) {
    for _ in 0..<n {
        window.contentView?.layoutSubtreeIfNeeded(); window.layoutIfNeeded()
        if let c = window.contentView, let b = c.bitmapImageRepForCachingDisplay(in: c.bounds) { c.cacheDisplay(in: c.bounds, to: b) }
        RunLoop.main.run(until: Date().addingTimeInterval(0.03))
    }
}

@MainActor func run(_ mode: String) {
    let probe = sharedProbe
    probe.log = []; probe.firstLeave = true; probe.recycles = 0
    let flags = Flags()
    let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 680, height: 540), styleMask: .titled, backing: .buffered, defer: false)
    window.contentView = NSHostingView(rootView: Root(flags: flags, probe: probe, mode: mode))
    pump(window)
    if let scroll = probe.markers.allObjects.first(where: { $0.enclosingScrollView != nil })?.enclosingScrollView {
        let clip = scroll.contentView
        var b = clip.bounds; b.origin.y -= (clip.isFlipped ? 1 : -1) * 1234.5
        clip.scroll(to: clip.constrainBoundsRect(b).origin); scroll.reflectScrolledClipView(clip)
    }
    pump(window)
    print("== \(mode) ==")
    print("before: \(probe.viewport(layout: true)) rowRecyclesSoFar=\(probe.recycles)")
    probe.recycles = 0
    if mode == "if" { flags.shown = false } else { flags.id += 1 }
    pump(window)
    probe.log.forEach { print($0) }
    print("row markers leaving during unmount: \(probe.recycles)")
    if mode == "id" { print("after remount: \(probe.viewport(layout: true))") }
    window.contentView = nil
}

@main struct Main { @MainActor static func main() { _ = NSApplication.shared; run("if"); run("id") } }
