from pathlib import Path
chat=Path("swift/Loopflow/Views/Chat")
p=chat/"TranscriptScroll.swift"
s=p.read_text()
a=s.index('        var target:')
b=s.index('        let clip = scroll.contentView')
s=s[:a]+'''        weak var table: NSHashTable<MarkerView>?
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

    var viewport: SessionChatModel.SavedViewport? {
        guard let scroll = mountedScrollView else { return nil }
        scroll.layoutSubtreeIfNeeded()
        return viewport(in: scroll)
    }

    private func viewport(in scroll: NSScrollView) -> SessionChatModel.SavedViewport? {
'''+s[b:]
a=s.index('    public func saveChatViewport()')
b=s.index('    public func terminalReadingMatch',a)
s=s[:a]+s[b:]
s=s.replace('func marker(for target: ChatTimelineTarget? = nil) -> some View { EmptyView() }','''func marker(for target: ChatTimelineTarget? = nil,
                unmounting: ((SessionChatModel.SavedViewport?) -> Void)? = nil) -> some View { EmptyView() }''')
p.write_text(s)
p=chat/"SessionChatModel.swift"
s=p.read_text().replace('    var restoringPlace: ChatItemKey?\n','''    var restoringPlace: ChatItemKey? {
        didSet { if restoringPlace != oldValue { chatViewport = nil } }
    }
''').replace('        chatViewport = nil\n','')
s=s.replace('    private func reportReadingPlace()', '''    func chatUnmounted(at viewport: SavedViewport?) {
        guard let place = detachedReadingPlace else { return }
        restoringPlace = place
        chatViewport = viewport
    }

    private func reportReadingPlace()''')
p.write_text(s)
p=chat/"SessionChatView.swift"
p.write_text(p.read_text().replace('model.transcriptScroll.marker()','model.transcriptScroll.marker(unmounting: model.chatUnmounted)').replace('                model.chatViewport = nil\n',''))
p=Path('swift/LoopflowMac/Work/WorkSessionDeckView.swift')
p.write_text(p.read_text().replace('''            if let model {
                model.saveChatViewport()
                surfaces.enterTerminal(address.terminal, from: model)
            }''','''            if let model { surfaces.enterTerminal(address.terminal, from: model) }'''))
p=Path('swift/LoopflowTests/SessionChatViewTests.swift')
s=p.read_text()
a=s.index('        let window = host(SessionChatView(model: model, actions: actions(readPatch: readPatch), session: endedSession))',s.index('func findAndFocusReturn'))
b=s.index('        defer { window.contentView',a)
s=s[:a]+'''        let mode = ChatMount.Mode()
        mode.showingChat = true
        let window = host(ChatMount(mode: mode, model: model, actions: actions(readPatch: readPatch), session: endedSession))
'''+s[b:]
s=s.replace('''        model.saveChatViewport()
        try #require(model.chatViewport?.target == .diff(interval.id))
        window.contentView = nil
        model.enteredTerminal(offset: 12, atBottom: false)
        model.returnToChat(offset: 12, atBottom: false) { nil }''','''        _ = window.measureFrame { mode.showingChat = false }
        try #require(model.chatViewport?.target == .diff(interval.id))''')
s=s.replace('''        let actions: SessionChatActions

        var body: some View {
            if mode.showingChat { SessionChatView(model: model, actions: actions).id(mode.identity) }''','''        let actions: SessionChatActions
        var session: TranscriptSession?

        var body: some View {
            if mode.showingChat { SessionChatView(model: model, actions: actions, session: session).id(mode.identity) }''')
p.write_text(s)
