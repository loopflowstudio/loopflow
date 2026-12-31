#if os(macOS)
import LoopflowDesign
import AppKit
import SwiftUI

@MainActor
struct TranscriptScroll {
    private let markers = NSHashTable<MarkerView>.weakObjects()

    private final class MarkerView: NSView {
        weak var table: NSHashTable<MarkerView>?
        var target: ChatTimelineTarget?
        var unmounting: ((SessionChatModel.SavedViewport?) -> Void)?

        override func hitTest(_ point: NSPoint) -> NSView? { nil }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            // SwiftUI can dismantle rows before the stack. Keep their frames
            // available until AppKit actually detaches them.
            if window == nil { table?.remove(self) }
            else { table?.add(self) }
        }
    }

    func marker(for target: ChatTimelineTarget? = nil,
                unmounting: ((SessionChatModel.SavedViewport?) -> Void)? = nil) -> some View {
        Marker(scroll: self, target: target, unmounting: unmounting)
    }

    private struct Marker: NSViewRepresentable {
        let scroll: TranscriptScroll
        let target: ChatTimelineTarget?
        let unmounting: ((SessionChatModel.SavedViewport?) -> Void)?

        func makeCoordinator() -> TranscriptScroll { scroll }

        func makeNSView(context: Context) -> MarkerView {
            let view = MarkerView()
            view.table = scroll.markers
            return view
        }

        func updateNSView(_ view: MarkerView, context: Context) {
            view.target = target
            view.unmounting = unmounting
        }

        static func dismantleNSView(_ view: MarkerView, coordinator: TranscriptScroll) {
            guard let unmounting = view.unmounting, let scroll = view.enclosingScrollView,
                  !coordinator.hasOtherWindow(excluding: scroll) else { return }
            unmounting(coordinator.viewport(in: scroll))
        }
    }

    private func hasOtherWindow(excluding scroll: NSScrollView) -> Bool {
        markers.allObjects.contains {
            $0.window != nil && $0.window !== scroll.window && $0.enclosingScrollView != nil
        }
    }

    func viewport(in scroll: NSScrollView) -> SessionChatModel.SavedViewport? {
        let clip = scroll.contentView
        // The topmost visible row has the largest distance from its top to the clip's top.
        return markers.allObjects.lazy.compactMap { view -> SessionChatModel.SavedViewport? in
            guard view.enclosingScrollView === scroll, let target = view.target else { return nil }
            let row = view.convert(view.bounds, to: clip)
            guard clip.bounds.intersects(row) else { return nil }
            let deltaY = clip.isFlipped ? clip.bounds.minY - row.minY : row.maxY - clip.bounds.maxY
            return .init(target: target, deltaY: deltaY)
        }.max { $0.deltaY < $1.deltaY }
    }

    func scrollView(in window: NSWindow) -> NSScrollView? {
        markers.allObjects.first { $0.window === window }?.enclosingScrollView
    }
}

extension SessionChatModel {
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
#else
import SwiftUI

struct TranscriptScroll {
    func marker(for target: ChatTimelineTarget? = nil,
                unmounting: ((SessionChatModel.SavedViewport?) -> Void)? = nil) -> some View { EmptyView() }
}
#endif
