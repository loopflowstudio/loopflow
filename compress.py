from pathlib import Path
base = Path('swift/Loopflow/Views/Chat')
p = base/'SessionChatModel.swift'
s = p.read_text()
s = s[:s.index('    var restoringPlace:')] + '''    var pendingRestore: (place: ChatItemKey, viewport: SavedViewport?)?
''' + s[s.index('    @ObservationIgnored var tuiEntry:'):]
s = s.replace('restoringPlace = place\n        if let place', 'pendingRestore = place.map { ($0, nil) }\n        if let place')
s = s.replace('return restoringPlace ?? lastVisibleKey', 'return pendingRestore?.place ?? lastVisibleKey')
s = s[:s.index('    func chatUnmounted')] + s[s.index('    private func reportReadingPlace'):]
s = s.replace('''        if followHandoff, restoringPlace != nil {
            restoringPlace = handoff?.lastReadKey
            lastSeenKey = restoringPlace
''','''        if followHandoff, let key = handoff?.lastReadKey, let pendingRestore {
            if key != pendingRestore.place { self.pendingRestore = (key, nil) }
            lastSeenKey = key
''')
s = s.replace('if let restoringPlace {\n            return timeline.rowContaining(restoringPlace)?.id', 'if let pendingRestore {\n            return timeline.rowContaining(pendingRestore.place)?.id')
s = s.replace('guard let restoringPlace else { return }\n            lastSeenKey = restoringPlace','guard let pendingRestore else { return }\n            lastSeenKey = pendingRestore.place')
s = s.replace('restoringPlace = nil', 'pendingRestore = nil')
p.write_text(s)
p = base/'SessionChatView.swift'
s = p.read_text().replace('let target = model.chatViewport != nil', 'let viewport = model.pendingRestore?.viewport\n        let target = viewport != nil').replace('let saved = model.chatViewport.flatMap','let saved = viewport.flatMap')
s = s.replace('model.transcriptScroll.marker(for: target)', 'TranscriptScroll.Marker(model: model, target: target)').replace('model.transcriptScroll.marker(unmounting: model.chatUnmounted)', 'TranscriptScroll.Marker(model: model)')
p.write_text(s)
p = base/'TranscriptScroll.swift'
s = p.read_text()
s = s.replace('    private final class MarkerView: NSView {\n        weak var table: NSHashTable<MarkerView>?','    final class MarkerView: NSView {\n        weak var model: SessionChatModel?').replace('        var unmounting: ((SessionChatModel.SavedViewport?) -> Void)?\n','')
s = s.replace('            if window == nil { table?.remove(self) }\n            else { table?.add(self) }','            guard let markers = model?.transcriptScroll.markers else { return }\n            if window == nil { markers.remove(self) }\n            else { markers.add(self) }')
s = s[:s.index('    func marker(')] + '''    struct Marker: NSViewRepresentable {
        let model: SessionChatModel
        var target: ChatTimelineTarget?

        func makeNSView(context: Context) -> MarkerView {
            let view = MarkerView()
            view.model = model
            return view
        }

        func updateNSView(_ view: MarkerView, context: Context) { view.target = target }

        static func dismantleNSView(_ view: MarkerView, coordinator: ()) {
            // Only the stack marker has no row target. Leave any other window in place.
            guard view.target == nil, let model = view.model, let scroll = view.enclosingScrollView,
                  !model.transcriptScroll.hasOtherWindow(excluding: scroll) else { return }
            model.prepareChatRestore(viewport: model.transcriptScroll.viewport(in: scroll))
        }
    }

''' + s[s.index('    private func hasOtherWindow'):]
s = s.replace('    public func terminalReadingMatch()', '''    // A quick switch can unmount the initial tail layout before a pending restore lands.
    fileprivate func prepareChatRestore(viewport: @autoclosure () -> SavedViewport?) {
        guard pendingRestore == nil, let place = detachedReadingPlace else { return }
        pendingRestore = (place, viewport())
    }

    public func terminalReadingMatch()''')
s = s.replace('restoringPlace = key', 'pendingRestore = (key, nil)').replace('restoringPlace = detachedReadingPlace', 'prepareChatRestore(viewport: nil)')
s = s[:s.rindex('    func marker(')] + '''    struct Marker: View {
        let model: SessionChatModel
        var target: ChatTimelineTarget?
        var body: some View { EmptyView() }
    }
}
#endif
'''
p.write_text(s)
p = Path('swift/LoopflowTests/SessionChatViewTests.swift')
s = p.read_text().replace('model.chatViewport', 'model.pendingRestore?.viewport')
p.write_text(s)
