    @Test func workHistoryRestoresTheChatOffsetAfterRestartingTheRead() async throws {
        final class VisibleWindow: NSWindow {
            override var occlusionState: NSWindow.OcclusionState { .visible }
        }

        let session = "session_work_fixture"
        let tail = try page(items: (1...75).map { message($0, "Reading passage \($0)") }, sessionID: session)
        let query = registry(serve: { read in
            guard case .sessionTranscript(session, _, _, _) = read else { throw RegistryQueryError("Unexpected read") }
            return ReadOutput(tail)
        })
        try await withLiveFixture(query: query) { workWindow, _ in
            let projection = workWindow.store.projection
            let studio = try #require(workWindow.store.machines.first { $0.value.name == "Studio Mac" }?.key)
            let address = WorkTreeProjection.SessionAddress(machine: studio, id: session)
            let work = try #require(projection.work(for: address))
            let other = try #require(projection.waiting.first?.work)
            let key = workWindow.deck.transcriptKey(for: address, in: projection)
            let model = await workWindow.deck.transcripts.open(key, query: query).model
            workWindow.navigate(to: .init(place: .work(work)), focus: .terminal(address))
            let window = VisibleWindow(contentRect: CGRect(x: 0, y: 0, width: 1100, height: 720),
                                       styleMask: .borderless, backing: .buffered, defer: false)
            window.contentView = NSHostingView(rootView: WorkWindowView(window: workWindow))
            defer { window.contentView = nil }

            func viewport() -> SessionChatModel.SavedViewport? {
                model.transcriptScroll.scrollView(in: window).flatMap(model.transcriptScroll.viewport)
            }
            try await eventually("live Chat", timeout: .seconds(3)) {
                window.layoutIfNeeded()
                return model.reading.current != nil && model.lastVisibleKey == self.key(75)
            }
            try #require(model.scrollTranscript(for: .pageUp, in: window))
            try await eventually("earlier passage", timeout: .seconds(3)) {
                window.layoutIfNeeded()
                return model.lastVisibleKey != nil && model.lastVisibleKey != model.latestKey
            }
            let original = try #require(viewport())
            workWindow.navigate(to: .init(place: .work(other)))
            try await eventually("last Chat host removed", timeout: .seconds(3)) {
                window.layoutIfNeeded()
                return model.reading.current == nil && viewport() == nil
            }
            workWindow.step(.back)
            try await eventually("same line in refreshed Chat", timeout: .seconds(3), showing: {
                "Expected \(original), got \(String(describing: viewport()))"
            }) {
                window.layoutIfNeeded()
                guard model.reading.current != nil, let current = viewport() else { return false }
                return current.target == original.target && abs(current.deltaY - original.deltaY) <= 0.5
            }
        }
    }

