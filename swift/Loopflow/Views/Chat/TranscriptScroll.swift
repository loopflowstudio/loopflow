#if os(macOS)
import AppKit
import SwiftUI

struct TranscriptScroll: NSViewRepresentable {
    private let markers = NSHashTable<NSView>.weakObjects()

    func makeNSView(context: Context) -> NSView { NSView() }
    func updateNSView(_ view: NSView, context: Context) { markers.add(view) }

    func scrollView(in window: NSWindow?) -> NSScrollView? {
        guard let window else { return nil }
        return markers.allObjects.first { $0.window === window }?.enclosingScrollView
    }
}

extension SessionChatModel {
    /// AppKit sends paging keys to the pane's reading responder, not its sibling scroll view.
    public func scrollTranscript(for key: NSEvent.SpecialKey?, in window: NSWindow?) -> Bool {
        guard let scroll = transcriptScroll.scrollView(in: window) else { return false }
        let clip = scroll.contentView
        var bounds = clip.bounds
        let start = clip.documentRect.minY
        let end = max(start, clip.documentRect.maxY - bounds.height)
        let readingDown: CGFloat = clip.isFlipped ? 1 : -1
        switch key {
        case .pageUp: bounds.origin.y -= readingDown * bounds.height
        case .pageDown: bounds.origin.y += readingDown * bounds.height
        case .home: bounds.origin.y = clip.isFlipped ? start : end
        case .end: bounds.origin.y = clip.isFlipped ? end : start
        default: return false
        }
        let origin = clip.constrainBoundsRect(bounds).origin
        let latest = clip.isFlipped ? end : start
        setFollowingLatest(abs(origin.y - latest) <= Spacing.lg)
        clip.scroll(to: origin)
        scroll.reflectScrolledClipView(clip)
        return true
    }
}
#else
import SwiftUI

struct TranscriptScroll: View {
    var body: some View { EmptyView() }
}
#endif
