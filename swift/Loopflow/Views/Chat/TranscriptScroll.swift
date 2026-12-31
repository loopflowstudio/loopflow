#if os(macOS)
import LoopflowDesign
import AppKit
import SwiftUI

struct TranscriptScroll: NSViewRepresentable {
    private let markers = NSHashTable<NSView>.weakObjects()
    private let anchors = NSHashTable<Anchor>.weakObjects()

    private final class Anchor: NSView {
        var target: ChatTimelineTarget?
        override func hitTest(_ point: NSPoint) -> NSView? { nil }
    }

    private struct TargetAnchor: NSViewRepresentable {
        let target: ChatTimelineTarget
        let anchors: NSHashTable<Anchor>

        func makeCoordinator() -> NSHashTable<Anchor> { anchors }

        func makeNSView(context: Context) -> Anchor {
            let view = Anchor()
            anchors.add(view)
            return view
        }

        func updateNSView(_ view: Anchor, context: Context) { view.target = target }

        static func dismantleNSView(_ view: Anchor, coordinator: NSHashTable<Anchor>) {
            coordinator.remove(view)
        }
    }

    func anchor(for target: ChatTimelineTarget) -> some View {
        TargetAnchor(target: target, anchors: anchors)
    }

    fileprivate func frames(in scroll: NSScrollView) -> [(target: ChatTimelineTarget, rect: CGRect)] {
        // Visibility can arrive before AppKit has placed the newly realized views.
        scroll.layoutSubtreeIfNeeded()
        return anchors.allObjects.compactMap { view in
            guard view.enclosingScrollView === scroll, let target = view.target else { return nil }
            return (target, view.convert(view.bounds, to: scroll.contentView))
        }
    }

    func makeNSView(context: Context) -> NSView {
        let marker = NSView()
        markers.add(marker)
        return marker
    }

    func updateNSView(_ view: NSView, context: Context) {}

    func scrollView(in window: NSWindow) -> NSScrollView? {
        markers.allObjects.first { $0.window === window }?.enclosingScrollView
    }

    var mountedScrollView: NSScrollView? {
        if let window = NSApp?.keyWindow, let scroll = scrollView(in: window) { return scroll }
        return markers.allObjects.lazy.first { $0.window != nil && $0.enclosingScrollView != nil }?.enclosingScrollView
    }
}

extension SessionChatModel {
    public func saveChatViewport() {
        chatViewport = nil
        tuiEntry = nil
        guard !isFollowingLatest, let scroll = transcriptScroll.mountedScrollView else { return }
        let clip = scroll.contentView
        let visible = transcriptScroll.frames(in: scroll).filter { clip.bounds.intersects($0.rect) }
        guard let first = visible.min(by: { clip.readingTop($0.rect) < clip.readingTop($1.rect) }) else { return }
        chatViewport = SavedViewport(target: first.target, deltaY: clip.readingTop(clip.bounds) - clip.readingTop(first.rect))
    }

    /// Lazy stacks estimate offscreen heights differently on each mount.
    /// Only the distance into the realized target survives that estimate.
    func takeChatOffset() -> CGFloat? {
        defer { chatViewport = nil }
        guard let chatViewport, let scroll = transcriptScroll.mountedScrollView,
              let frame = transcriptScroll.frames(in: scroll).first(where: { $0.target == chatViewport.target }) else { return nil }
        return scroll.contentView.readingTop(frame.rect) + min(chatViewport.deltaY, frame.rect.height)
    }

    public func terminalReadingMatch() -> ((String) -> Bool)? {
        guard let key = detachedReadingPlace,
              let row = timeline.rowContaining(key) else { return nil }
        let turn = timeline.turns[row.turnIndex]
        let item = turn.items.first { $0.key == key }
        let passage = (item.flatMap(Self.readingText) ?? turn.items.reversed().lazy.compactMap(Self.readingText).first)?
            .split(whereSeparator: \.isNewline).lazy.compactMap(Self.readingLine).first
        guard let passage else { return nil }
        return { viewport in
            viewport.split(whereSeparator: \.isNewline).contains {
                Self.normalizedLine($0).contains(passage)
            }
        }
    }

    public func enteredTerminal(offset: Int, atBottom: Bool) {
        tuiEntry = (offset, atBottom)
    }

    public func returnToChat(offset: Int?, atBottom: Bool, viewport: () -> String?) {
        defer { tuiEntry = nil }
        let stayedPut = tuiEntry.map { $0.offset == offset || ($0.atBottom && atBottom) } ?? false
        if offset != nil, !stayedPut {
            if atBottom {
                jumpToLatest()
                return
            }
            if let text = viewport(), let key = itemMatchingViewport(text) {
                chatViewport = nil
                setFollowingLatest(false)
                restoringPlace = key
                return
            }
        }
        restoringPlace = detachedReadingPlace
    }

    private func itemMatchingViewport(_ text: String) -> ChatItemKey? {
        let lines = text.split(whereSeparator: \.isNewline).compactMap(Self.readingLine)
            .sorted { $0.count > $1.count }.prefix(8)
        guard !lines.isEmpty else { return nil }
        var strongest: (key: ChatItemKey, rank: Int)?
        for turn in timeline.turns.reversed() {
            for item in turn.items.reversed() {
                guard let text = Self.readingText(item) else { continue }
                let rank = text.split(whereSeparator: \.isNewline).lazy.map(Self.normalizedLine).compactMap { line in
                    lines.firstIndex { line.contains($0) }
                }.min()
                if let rank, rank < (strongest?.rank ?? lines.endIndex) {
                    strongest = (item.key, rank)
                    if rank == lines.startIndex { return item.key }
                }
            }
        }
        return strongest?.key
    }

    private static func readingText(_ item: ChatItem) -> String? {
        switch item.content {
        case .message(let body), .request(_, let body): body.text
        default: nil
        }
    }

    private static func readingLine(_ line: Substring) -> String? {
        let normalized = normalizedLine(line).trimmingCharacters(in: CharacterSet.alphanumerics.inverted)
        return normalized.count >= 16 ? String(normalized.prefix(96)) : nil
    }

    private static func normalizedLine(_ line: Substring) -> String {
        line.split(whereSeparator: \.isWhitespace).joined(separator: " ").lowercased()
    }

    /// AppKit sends paging keys to the pane's reading responder, not its sibling scroll view.
    public func scrollTranscript(for key: NSEvent.SpecialKey?, in window: NSWindow?) -> Bool {
        guard let window, let scroll = transcriptScroll.scrollView(in: window) else { return false }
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

private extension NSClipView {
    func readingTop(_ rect: CGRect) -> CGFloat {
        isFlipped ? rect.minY - documentRect.minY : documentRect.maxY - rect.maxY
    }
}
#else
import SwiftUI

struct TranscriptScroll: View {
    var body: some View { EmptyView() }
    func anchor(for target: ChatTimelineTarget) -> some View { EmptyView() }
}

extension SessionChatModel {
    func takeChatOffset() -> CGFloat? { nil }
}
#endif
