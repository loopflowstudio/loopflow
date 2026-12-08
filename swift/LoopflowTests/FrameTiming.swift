#if os(macOS)
import AppKit

struct FrameTiming {
    let action: Double
    let layoutAndDisplay: Double
    let runLoop: Double

    var total: Double { action + layoutAndDisplay + runLoop }
}

extension NSWindow {
    /// One action and the layout and drawing it causes, in milliseconds.
    @MainActor func measureFrame(_ action: () -> Void) -> Double {
        measureFramePhases(action).total
    }

    @MainActor func measureFramePhases(_ action: () -> Void) -> FrameTiming {
        let start = DispatchTime.now().uptimeNanoseconds
        action()
        let acted = DispatchTime.now().uptimeNanoseconds
        var previous = acted
        var layoutAndDisplay: UInt64 = 0
        var runLoop: UInt64 = 0
        for _ in 0..<3 {
            contentView?.layoutSubtreeIfNeeded()
            layoutIfNeeded()
            displayIfNeeded()
            let displayed = DispatchTime.now().uptimeNanoseconds
            RunLoop.main.run(until: .now)
            let drained = DispatchTime.now().uptimeNanoseconds
            layoutAndDisplay += displayed - previous
            runLoop += drained - displayed
            previous = drained
        }
        return FrameTiming(action: Double(acted - start) / 1_000_000,
                           layoutAndDisplay: Double(layoutAndDisplay) / 1_000_000,
                           runLoop: Double(runLoop) / 1_000_000)
    }
}

extension NSView {
    /// The scroll view with the tallest document: a reader or stream, not a sidebar list.
    @MainActor var tallestScrollView: NSScrollView? {
        var found: [NSScrollView] = []
        func visit(_ view: NSView) {
            if let scroll = view as? NSScrollView { found.append(scroll) }
            view.subviews.forEach(visit)
        }
        visit(self)
        return found.max { ($0.documentView?.frame.height ?? 0) < ($1.documentView?.frame.height ?? 0) }
    }
}
#endif
