import SwiftUI
import Testing
import ViewInspector
import WebKit

@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct WorkDesktopTests {
    @FocusState private var filterFocused: Bool

    @Test func outlinerPagesDoNotOpenWorkAndClosingHandsBackToTheOpenParent() async throws {
        try await withLiveFixture { store, _ in
            let matches = store.projection.entries(.all, search: "record-run")
            #expect(matches.map(\.work.title) == ["My Work", "Studio", "Delivery", "Record one Run"])
            #expect(matches.map(\.depth) == [0, 1, 2, 3])
            let task = try #require(matches.last)
            #expect(store.projection.entries(.all, search: task.id.rawValue).map(\.id) == matches.map(\.id))
            #expect(store.projection.entries(.ready, search: "Delivery").map(\.id) == matches.map(\.id))
            let area = try #require(store.projection.ancestors(of: task.id).first)
            let row = WorkRow(store: store, entry: task)
            let sidebar = WorkSidebarView(store: store)
            let ready = WorkOutlinerView(store: store, ready: true, filterFocused: $filterFocused)
            let sentence = "Land the checked head?"
            try row.inspect().find(button: "Page").tap()
            #expect(store.canvas == .page(.work(task.id)))
            #expect(store.attendedWork.isEmpty)
            #expect(store.selectedAttendedWork == nil)
            _ = try sidebar.inspect().find(text: "Nothing attended.")

            let deck = WorkSessionDeckStore()
            @MainActor func pane(_ selection: WorkPageSelection) -> WorkCompanionPane {
                let companion = deck.companion(for: selection)
                return WorkCompanionPane(store: store, selection: selection, companion: companion,
                                         deck: deck, open: companion.show)
            }
            let taskPage = pane(.work(task.id))
            _ = try taskPage.inspect().find(text: "Land the checked head?")
            _ = try taskPage.inspect().find(text: "Stacked on delivery")
            try taskPage.inspect().find(button: "Delivery").tap()
            #expect(store.canvas == .page(.work(area.id)))
            let areaPage = pane(.work(area.id))
            _ = try areaPage.inspect().find(text: "Children")
            try areaPage.inspect().find(button: "Attend").tap()
            _ = try areaPage.inspect().find(text: "Reporting here")
            _ = try sidebar.inspect().find(text: "Delivery")
            _ = try sidebar.inspect().find(text: "Studio")

            try row.inspect().find(button: "Attend").tap()
            #expect(store.selectedAttendedWork == task.id)
            #expect(store.sidebarEntries.map(\.depth) == [0, 1, 2, 3])
            #expect(store.readyCount == 1)
            let attention = try #require(store.sidebarEntries.last?.attention)
            #expect(attention.value == .reply(sentence: "Waiting for review."))
            #expect(throws: (any Error).self) { try sidebar.inspect().find(text: "Checkpoint") }
            _ = try ready.inspect().find(text: sentence)
            try await awaitWorkChange { store.canSetAttended(task.id) && store.projection.states[task.id]?.contains { $0.value.attended } == true }
            try taskPage.inspect().find(button: "Unattend").tap()
            #expect(store.canvas == .page(.work(area.id)))
            #expect(store.selectedAttendedWork == area.id)
            #expect(store.attendedWork == [area.id])
            #expect(throws: (any Error).self) { try sidebar.inspect().find(text: "Record one Run") }
            #expect(store.readyCount == 1)
            _ = try sidebar.inspect().find(text: "1")
            _ = try areaPage.inspect().find(text: sentence)
            store.show(.ready)
            #expect(store.canvas == .ready)
            #expect(store.selectedAttendedWork == nil)
            _ = try ready.inspect().find(text: task.work.title)
            _ = try ready.inspect().find(text: sentence)
            WorkAction.allWork.perform(store)
            #expect(store.canvas == .allWork)
        }
    }

    @Test func openingChangesAndReviewPagesKeepsTheComposerAndSharesNotes() async throws {
        try await withLiveFixture { store, _ in
            let work = try #require(store.projection.ready.keys.first)
            let selection = WorkPageSelection.work(work)
            let checkout = try #require(store.projection.checkout(for: selection))
            let address = try #require(store.projection.chatSessions(for: selection).first { $0.machine == checkout.machine })
            let range = WorkChangeRange.turn(before: "abc", after: "def")
            let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            defer { try? FileManager.default.removeItem(at: directory) }
            let query = CheckoutBrowserFixture.query(turnDiffSession: address.id, change: { write, _ in
                guard case .steerSend(let target, let body, _, let workID, _) = write else {
                    throw RegistryQueryError("Unexpected write: \(write)")
                }
                #expect(target == .session(sessionId: address.id))
                #expect(workID == work.rawValue)
                #expect(body.contains("Check the reconnect."))
                #expect(body.contains("`Sources/Transport.swift:L4-5` (after, def) Keep the handshake here."))
                return ServerAnswer(result: RawJSON(Data("""
                    {"identifier":null,"steer_id":"saved-note","delivery":
                      {"reached":"here","runs_on":null,"sentence":"Saved","sessions":[]}}
                    """.utf8)), revisions: nil)
            })
            let deck = WorkSessionDeckStore(query: query, transcripts: SessionTranscriptRegistry(directory: directory))
            let companion = deck.companion(for: selection)
            companion.layout = .session
            let presentation = try #require(deck.presentation(for: address, reading: nil, in: store.projection))
            let transcript = await deck.transcripts.open(presentation.key, query: query)
            // The linked transcript can publish its live page while the test window is offscreen.
            let transcriptHost = UUID()
            transcript.activate(transcriptHost, as: .terminal)
            defer { transcript.deactivate(transcriptHost) }
            let model = transcript.model
            try await awaitWorkChange { model.lastReadSucceeded }
            model.steerInstead(of: store.projection.checkpoint(for: work)?.value)
            store.show(.page(selection))

            NSApplication.shared.accessibilitySetValue(true, forAttribute: .init(rawValue: "AXEnhancedUserInterface"))
            let host = NSHostingView(rootView: WorkWindowView(store: store, deck: deck))
            let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1440, height: 720),
                                  styleMask: .titled, backing: .buffered, defer: false)
            window.contentView = host
            defer { window.contentView = nil }

            @MainActor func waitFor(_ label: String) async throws -> NSObject {
                try await eventually(label, timeout: .seconds(5)) {
                    window.layoutIfNeeded()
                    host.displayIfNeeded()
                    return self.axElement(label, in: host) != nil
                }
                return try #require(axElement(label, in: host))
            }
            @MainActor func press(_ element: NSObject) throws {
                let selector = NSSelectorFromString("accessibilityPerformPress")
                try #require(element.responds(to: selector))
                element.perform(selector)
            }

            let button = try await waitFor("Open in Changes")
            model.focusComposer()
            try await eventually("native focus in the Chat editor", timeout: .seconds(5)) {
                window.layoutIfNeeded()
                return SessionChatModel.isComposerResponder(window.firstResponder)
            }
            let editor = try #require(window.firstResponder as? NSTextView)
            try press(button)
            _ = try await waitFor(CheckoutBrowserFixture.path)
            #expect(window.firstResponder === editor)
            #expect(companion.layout == .both)
            #expect(companion.view == .changes(range))
            #expect(companion.checkout == checkout)

            let path = CheckoutBrowserFixture.path
            let comments = deck.reviewComments(for: work)
            let source = ReviewSelection.Source.diff(side: .new, revision: "def")
            comments.select(path: path, source: source, line: 4, extend: false)
            comments.select(path: path, source: source, line: 5, extend: true)
            comments.draft = "Keep the handshake here."
            try press(try await waitFor("Pin note"))
            #expect(comments.items.first?.anchor.count == 2)

            editor.insertText("Check the reconnect.", replacementRange: NSRange(location: 0, length: 0))
            editor.keyDown(with: try terminalKeyEvent("\r", 36))
            try await eventually("saved line note", timeout: .seconds(5), showing: {
                "fresh transcript: \(model.lastReadSucceeded), submission: \(String(describing: model.submissions.last?.state))"
            }) { model.sentLineNotes.count == 1 }
            let saved = try #require(model.sentLineNotes.first?.1)
            _ = try await waitFor("Sent \(saved.formatted(date: .omitted, time: .shortened))")
            #expect(comments.items.isEmpty)
            #expect(companion.view == .changes(range))
            try press(try await waitFor("Whole branch"))
            _ = try await waitFor("Branch changes")
            #expect(companion.view == .changes(.branch))

            let pagePath = CheckoutBrowserFixture.reviewPath
            let command = ChatItem(key: .init(sourceGen: "review", recordLocator: "1", partOrdinal: 0),
                content: .tool(name: "exec", effect: .runs, status: .completed,
                    subject: .init(kind: .command, text: "lf page show \(pagePath)"),
                    input: nil, output: nil, duration: nil))
            let turn = ChatTurn(key: command.key, conversation: .init(harness: "codex", agentSessionID: "review"),
                                state: .ended, items: [command])
            model.apply(.available(ChatTranscript(source: .read, session: model.session, turns: [turn])))
            let openPage = try await waitFor("Open full page")
            model.focusComposer()
            try await eventually("composer focus before opening the review page", timeout: .seconds(5)) {
                window.layoutIfNeeded()
                return window.firstResponder === editor
            }
            try press(openPage)
            @MainActor func waitForPage(_ path: String) async throws -> WKWebView {
                try await eventually("HTML document \(path)", timeout: .seconds(5)) {
                    window.layoutIfNeeded()
                    let web = CheckoutBrowserFixture.reviewWebView(in: host)
                    return web?.title == path && web?.isLoading == false
                }
                return try #require(CheckoutBrowserFixture.reviewWebView(in: host))
            }
            let web = try await waitForPage(pagePath)
            #expect(window.firstResponder === editor)
            #expect(window.attachedSheet == nil)
            #expect(companion.view == .reviewPage(path: pagePath))
            _ = try await web.callAsyncJavaScript("await choose()", arguments: [:], in: nil, contentWorld: .page)
            #expect(comments.items.first?.isPage(pagePath) == true)
            #expect(comments.items.count == 1)
            let scrolled = try await web.evaluateJavaScript("window.scrollTo(0, 240); window.scrollY") as? Double ?? 0
            try #require(scrolled >= 200)
            // Unordered WebViews can scroll the DOM without publishing native geometry.
            // Record the observed offset to exercise companion retention across remount.
            companion.noteScroll(CGPoint(x: 0, y: scrolled), for: try #require(companion.pageRequest))

            let secondPath = CheckoutBrowserFixture.secondReviewPath
            #expect(axElement("Review pages", in: host) != nil || axElement("Companion views", in: host) != nil)
            // AppKit presents the picker in a separate window. Exercise its checkout read
            // and selection here while keeping the Work window offscreen.
            await companion.discoverPages(for: checkout)
            #expect(companion.availablePages.current?.contains(secondPath) == true)
            companion.show(.reviewPage(path: secondPath))
            let second = try await waitForPage(secondPath)
            #expect(second !== web)
            _ = try await second.callAsyncJavaScript("await choose()", arguments: [:], in: nil, contentWorld: .page)
            #expect(comments.items.contains { $0.isPage(secondPath) })
            try press(try await waitFor("Close tech-map.HTML"))
            _ = try await waitFor("Branch changes")
            #expect(companion.view == .changes(.branch))

            try press(try await waitFor("Open full page"))
            let reopened = try await waitForPage(pagePath)
            #expect(reopened !== web)
            let reopenedPage = try #require(companion.pageRequest?.identity)
            #expect(abs(companion.savedOffset(for: reopenedPage).y - scrolled) < 1)
            companion.closePage()

            window.setContentSize(NSSize(width: 840, height: 720))
            try press(try await waitFor("Whole file"))
            _ = try await waitFor(path)
            try await eventually("source from the Work checkout", timeout: .seconds(5)) {
                companion.files.content.current?.content == CheckoutBrowserFixture.source
            }
            #expect(companion.view == .files)
            #expect(companion.files.file == path)
            #expect(window.attachedSheet == nil)
            try press(try await waitFor("Back to folder"))
            try press(try await waitFor("Transport.swift"))
            _ = try await waitFor(path)
            window.setContentSize(NSSize(width: 1440, height: 720))
            _ = try await waitFor("Welcome.swift")
            try press(try await waitFor("Changes"))
            _ = try await waitFor("Branch changes")

            let panes = try #require(deck.existingPanes(for: selection))
            let other = try #require(panes.multiplexer.layout.paneIds.first { $0 != panes.multiplexer.focusedPaneId })
            panes.multiplexer.setFocusedPane(other)
            #expect(companion.checkout == checkout)
            companion.layout = .session
            store.show(.allWork)
            store.step(.back)
            _ = try await waitFor("Open full page")
            #expect(companion.layout == .session)
            #expect(axElement("Branch changes", in: host) == nil)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func workPageShowsProofAndRefreshesOnExecutionChange() async throws {
        try await withLiveFixture { store, fixture in
            let work = try #require(store.projection.ready.keys.first)
            let ancestors = store.projection.ancestors(of: work)
            let area = try #require(ancestors.first)
            try #require(await store.attend(area.id)?.value == true)
            try await awaitWorkChange { store.projection.states[area.id]?.contains(where: \.value.attended) == true }
            for node in ancestors {
                let page = WorkDetailView(store: store, selection: .work(node.id))
                #expect(throws: (any Error).self) {
                    try page.inspect().find(viewWithAccessibilityIdentifier: "proof-of-work")
                }
            }

            NSApplication.shared.accessibilitySetValue(true, forAttribute: .init(rawValue: "AXEnhancedUserInterface"))
            let frame = NSRect(x: 0, y: 0, width: 700, height: 800)
            let page = WorkDetailView(store: store, selection: .work(work))
            let host = NSHostingView(rootView: page)
            let window = NSWindow(contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
            window.contentView = host
            defer { window.contentView = nil }

            @MainActor func waitForProof(_ label: String) async throws {
                try await eventually(label, timeout: .seconds(5)) {
                    window.layoutIfNeeded()
                    host.displayIfNeeded()
                    return showsAXText(label, in: host)
                }
            }

            try await waitForProof("Proof-of-work receipts · 1 command")
            await fixture.setWorkProof(nil, for: work)
            let unbound = try #require(store.projection.unboundSessions.first)
            try await store.bind(.session(machineId: unbound.machine, id: unbound.value.id), to: work)
            try await waitForProof("No verification commands recorded")
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func readyCanvasKeepsWireSentencesAndProviderReports() async throws {
        try await withFixture { store, fixture in
            #expect(store.readyCount == 1)
            store.show(.ready)
            #expect(store.canvas == .ready)
            let ready = WorkOutlinerView(store: store, ready: true, filterFocused: $filterFocused)
            let content = try ready.inspect()
            _ = try content.find(text: "Waiting for review.")
            _ = try content.find(text: "Land the checked head?")
            let labels = content.findAll(ViewType.Text.self).compactMap { try? $0.string() }
            #expect(labels.filter { $0 == "claude: Rate limit. Retrying at 12:25." }.count == 2)
            #expect(!labels.contains { $0.contains("Explore the fixture") || $0.contains("Needs you") })
            let strip = try WorkFreshnessStrip(store: store).inspect().findAll(ViewType.Text.self)
                .compactMap { try? $0.string() }
            #expect(strip.contains { $0.hasPrefix("Laptop · as of ") })
            #expect(strip.filter { $0 == "Disk is low: 1.7 GB free." }.count == 2)

            try await withThrowingTaskGroup(of: Void.self) { group in
                group.addTask { await store.observe() }
                defer { group.cancelAll() }
                let studio = try #require(store.machines.first { $0.value.label == "Studio Mac" }?.key)
                let laptop = try #require(store.machines.first { $0.value.label == "Laptop" }?.key)
                #expect(store.projection.entries(.active).isEmpty)
                try await awaitWorkChange {
                        store.machines.values.allSatisfy { $0.stateReach.isLive }
                }
                let active = store.projection.entries(.active).map(\.work.title)
                #expect(active.contains("Fixture Work 4"))
                await fixture.disconnect(studio)
                try await awaitWorkChange {
                    if case .unreachable = store.machines[studio]?.stateReach { return true }
                    return false
                }
                let freshness = try WorkFreshnessStrip(store: store).inspect().findAll(ViewType.Text.self)
                    .compactMap { try? $0.string() }
                #expect(freshness.contains { $0.hasPrefix("Studio Mac · as of ") && $0.contains("unreachable:") })
                #expect(!freshness.contains { $0.hasPrefix("Laptop · ") })
                #expect(!freshness.contains { $0.contains("stopped") })
                await fixture.disconnect(laptop)
                try await awaitWorkChange { !store.isLive(laptop) }
                #expect(store.readyCount == 1)
                _ = try ready.inspect().find(text: "Land the checked head?")
            }
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func onlyLiveUnboundResourcesCanBindAndTheFeedMovesThemUnderWork() async throws {
        try await withFixture { store, _ in
            let report = try #require(store.projection.unboundSessions.first)
            let machine = report.machine
            let session = WorkPageSelection.session(machineId: machine, id: report.value.id)
            let task = try #require(store.projection.ready.keys.first)
            let page = WorkDetailView(store: store, selection: session)
            let unboundButton = try page.inspect().find(button: "Bind to Work…")
            #expect(unboundButton.isDisabled())
            _ = try page.inspect().find(text: "Explore the fixture")
            #expect(throws: (any Error).self) { try page.inspect().find(text: "Children") }
            await #expect(throws: (any Error).self) { try await store.bind(session, to: task) }
            store.show(.page(session))
            let cached = try #require(store.projection.unboundWorkspaces.first)
            let cachedWorkspace = WorkPageSelection.workspace(machineId: cached.machine, id: cached.value.id)
            let cachedPage = WorkDetailView(store: store, selection: cachedWorkspace)
            #expect(try cachedPage.inspect().find(button: "Sync").isDisabled())
            await #expect(throws: (any Error).self) { try await store.perform(.sync, on: cachedWorkspace) }

            try await withThrowingTaskGroup(of: Void.self) { group in
                group.addTask { await store.observe() }
                defer { group.cancelAll() }
                try await awaitWorkChange { store.canBind(session) }
                #expect(try !page.inspect().find(button: "Bind to Work…").isDisabled())
                try await store.bind(session, to: task)
                try await awaitWorkChange { store.projection.workID(for: session) == task }
                #expect(store.canvas == .page(.work(task)))
                #expect(!store.canBind(session))
                store.step(.back)
                #expect(store.canvas == .page(session))
                #expect(throws: (any Error).self) { try page.inspect().find(button: "Bind to Work…") }
                store.step(.forward)
                let taskPage = WorkDetailView(store: store, selection: .work(task))
                _ = try taskPage.inspect().find(text: "Explore the fixture")

                let workspace = try #require(store.projection.unboundWorkspaces.first { $0.value.landing?.state == .blocked })
                let workspaceMachine = workspace.machine
                let resource = WorkPageSelection.workspace(machineId: workspaceMachine, id: workspace.value.id)
                let workspacePage = WorkDetailView(store: store, selection: resource)
                _ = try workspacePage.inspect().find(text: workspace.value.path)
                try await awaitWorkChange { store.canBind(resource) }
                try await store.bind(resource, to: task)
                try await awaitWorkChange {
                    store.projection.workspace(resource)?.value.workId == task
                }
                #expect(!store.projection.unboundWorkspaces.contains { $0.value.id == workspace.value.id })
                #expect(store.projection.ready[task]?.contains { $0.machine == workspaceMachine } == true)
                _ = try taskPage.inspect().find(text: workspace.value.path)

                let state = try #require(store.projection.states[task]?.first { $0.machine == machine })
                let position = WorkTreeProjection.RunPosition(machine: machine, status: try #require(state.value.primaryRun))
                await store.readRun(at: position)
                let run = try #require(store.runReading(at: position)?.value)
                #expect(run.steps.map(\.name) == ["verify", "review", "review"])
                #expect(run.steps.last?.id == run.status.currentStepId)
                #expect(run.steps[1].id != run.status.currentStepId)
                let detail = try await store.detail(for: task)
                let planning = try WorkPlanningFacets(store: store, detail: detail).inspect()
                _ = try planning.find(text: "Use the existing checkout.")
                #expect(planning.findAll(ViewType.Text.self).compactMap { try? $0.string() }.contains { $0.hasSuffix(" · —") })
            }
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func remountingRunRowReusesItsReadUntilTheRunAdvances() async throws {
        try await withLiveFixture { store, fixture in
            let work = try #require(store.projection.ready.keys.first)
            let checkpoint = try #require(store.projection.checkpoint(for: work))
            let machine = checkpoint.machine
            @MainActor func report() throws -> WorkTreeProjection.Report<WorkExecution> {
                try #require(store.projection.states[work]?.first { $0.machine == machine })
            }
            @MainActor @ViewBuilder
            func row(_ report: WorkTreeProjection.Report<WorkExecution>?) -> some View {
                if let report {
                    WorkRunRead(store: store, report: report) { run in
                        Text(run?.steps.last?.state.rawValue ?? "Not read")
                    }
                }
            }
            let before = try report()
            let waiting = WorkTreeProjection.RunPosition(machine: machine, status: try #require(before.value.primaryRun))
            #expect(try row(before).inspect().find(text: "Not read").string() == "Not read")
            let host = NSHostingView(rootView: row(before))
            host.frame.size = CGSize(width: 240, height: 48)
            host.layoutSubtreeIfNeeded()
            try await awaitWorkChange { store.runReading(at: waiting)?.value != nil }
            #expect(await fixture.runReadCount == 1)
            #expect(store.runReadCounts.requests == 1)

            host.rootView = row(nil)
            host.layoutSubtreeIfNeeded()
            host.rootView = row(before)
            host.layoutSubtreeIfNeeded()
            #expect(try host.rootView.inspect().find(text: "waiting").string() == "waiting")
            // Check the request path even if SwiftUI has yet to schedule the new row's task.
            let cacheHits = store.runReadCounts.cacheHits
            await store.readRun(at: waiting)
            #expect(store.runReadCounts.cacheHits == cacheHits + 1)
            #expect(await fixture.runReadCount == 1)
            #expect(store.runReadCounts.requests == 1)

            let stop = checkpoint.value
            _ = try await store.reply(CheckpointReplyRequest(runStepId: stop.runStepId,
                generation: stop.generation, value: "hold"), work: work, machine: machine)
            try await awaitWorkChange {
                store.projection.states[work]?.first { $0.machine == machine }?.value.primaryRun?.state == .ended
            }
            let after = try report()
            let ended = WorkTreeProjection.RunPosition(machine: machine, status: try #require(after.value.primaryRun))
            #expect(ended.status.id == waiting.status.id)
            #expect(store.runReading(at: waiting) == nil)
            #expect(try row(after).inspect().find(text: "Not read").string() == "Not read")
            host.rootView = row(after)
            host.layoutSubtreeIfNeeded()
            try await awaitWorkChange { store.runReading(at: ended)?.value != nil }
            #expect(try host.rootView.inspect().find(text: "succeeded").string() == "succeeded")
            #expect(await fixture.runReadCount == 2)
            #expect(store.runReadCounts.requests == 2)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func checkpointDraftKeepsItsGenerationAndNamesTheWinningAnswer() async throws {
        try await withLiveFixture { store, _ in
            let work = try #require(store.projection.ready.keys.first)
            let report = try #require(store.projection.checkpoint(for: work))
            let machine = report.machine
            let line = WorkInputLineView(store: store, selection: .work(work))
            _ = try line.inspect().find(text: "Checkpoint · Land the checked head?")
            _ = try line.inspect().find(button: "Steer instead")

            let winner = WorkComposer()
            let losingDraft = WorkComposer()
            let target = WorkInputTarget.checkpoint(work: work, machine: machine, stop: report.value)
            winner.edit("hold", to: target)
            losingDraft.edit("land", to: target)
            await winner.submit(to: store)
            let accepted = try #require(winner.receipt)
            _ = try WorkInputReceiptView(receipt: accepted, canRetract: true, retract: {})
                .inspect().find(text: "Accepted · hold")
            try await awaitWorkChange { store.projection.checkpoint(for: work) == nil && store.readyCount == 0 }
            _ = try line.inspect().find(button: "Steer")

            await losingDraft.submit(to: store)
            let lost = try #require(losingDraft.receipt)
            _ = try WorkInputReceiptView(receipt: lost, canRetract: true, retract: {})
                .inspect().find(text: "Already answered · hold by you from \(machine)")
            #expect(losingDraft.steer == nil)
            #expect(losingDraft.draft == "land")
            #expect(losingDraft.draftTarget == target)
            let invalidGeneration = CheckpointReplyRequest(runStepId: report.value.runStepId,
                generation: report.value.generation + 1, value: "land")
            await #expect(throws: (any Error).self) { try await store.reply(invalidGeneration, work: work, machine: machine) }
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func replyIsVisibleWhileSendingAndARefusedCheckpointRestoresItsDraft() async throws {
        let send = ReplySend()
        let notices = NoticeCenter()
        let (requests, requested) = AsyncStream<String>.makeStream()
        let (refusals, refuse) = AsyncStream<ServerError>.makeStream()
        defer { refuse.finish() }
        let sending = Task {
            await send.send("hold", notices: notices) { requestID in
                requested.yield(requestID)
                var errors = refusals.makeAsyncIterator()
                throw try #require(await errors.next())
            }
        }
        defer { sending.cancel() }
        var records = requests.makeAsyncIterator()
        #expect(try #require(await records.next()).isEmpty == false)
        let receipt = try #require(send.receipt)
        _ = try WorkInputReceiptView(receipt: receipt, canRetract: false, retract: {})
            .inspect().find(text: "Sending · hold")
        refuse.yield(ServerError(code: "conflict", message: "The Run moved on.", data: .null))
        #expect(await sending.value)
        #expect(!send.isSending)
        #expect(notices.current?.text == "The Run moved on.")

        try await withLiveFixture { store, fixture in
            let work = try #require(store.projection.ready.keys.first)
            let checkpoint = try #require(store.projection.checkpoint(for: work))
            let machine = checkpoint.machine
            let target = WorkInputTarget.checkpoint(work: work, machine: machine, stop: checkpoint.value)
            let selection = WorkPageSelection.work(work)
            store.show(.page(selection))
            let composer = store.composer(for: selection)
            composer.edit("hold", to: target)
            await fixture.disconnect(machine)
            let submission = Task { await composer.submit(to: store) }
            store.show(.ready)
            await submission.value
            #expect(store.canvas == .ready)
            #expect(store.notices.current?.text.contains("offline") == true)
            #expect(store.composer(for: .work(WorkId("other"))).draft.isEmpty)
            store.show(.page(selection))
            let restored = store.composer(for: selection)
            #expect(restored.draft == "hold")
            #expect(restored.draftTarget == target)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func subtreeSteerPreviewsBothMachinesAndRetractsBeforeClaim() async throws {
        try await withLiveFixture { store, fixture in
            let work = try #require(store.projection.ready.keys.first)
            let area = try #require(store.projection.ancestors(of: work).first)
            let line = WorkInputLineView(store: store, selection: .work(area.id))
            _ = try line.inspect().find(text: "Steer Delivery")
            _ = try line.inspect().find(text: "Laptop (1) · Studio Mac (2)")
            let composer = WorkComposer()
            composer.edit("Summarize the checked head.", to: .steer(.work(workId: area.id), title: area.title, machine: nil))
            await composer.submit(to: store)
            let saved = try #require(composer.savedSteer)
            let observer = Task { await composer.trackSteer(saved.steerID, from: store) }
            defer { observer.cancel() }
            try await awaitWorkChange { composer.steer != nil }
            let sent = try #require(composer.steer)
            #expect(sent.deliveries.count == 3)
            #expect(sent.deliveries.allSatisfy { $0.sentence == "Saved for its next turn." })
            let receipt = try #require(composer.receipt)
            let controls = WorkInputReceiptView(receipt: receipt, canRetract: true, retract: {})
            #expect(try !controls.inspect().find(button: "Take it back").isDisabled())
            await composer.retract(through: store)
            try await awaitWorkChange { composer.steer?.retractedAt != nil }
            let retracted = try #require(composer.steer)
            #expect(retracted.retractedAt != nil)
            #expect(retracted.deliveries.allSatisfy { $0.sentence == "Taken back before its next turn." })
            let now = WorkInputReceiptView(receipt: try #require(composer.receipt), canRetract: true, retract: {})
            #expect(throws: (any Error).self) { try now.inspect().find(button: "Take it back") }

            let studio = try #require(store.machines.first { $0.value.label == "Studio Mac" }?.key)
            await fixture.disconnect(studio)
            try await awaitWorkChange { !store.isLive(studio) }
            _ = try line.inspect().find(text: "Laptop (1)")
            #expect(try line.inspect().findAll(ViewType.Text.self).map { try $0.string() }
                .contains { $0.hasPrefix("Cannot confirm Studio Mac (as of") && $0.contains("unreachable:") })
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func terminalReadsHolderViewersAndUsesSeparateAttachment() async throws {
        try await withLiveFixture { store, fixture in
            let work = try #require(store.projection.ready.keys.first)
            let live = store.projection.liveSessions(for: .work(work))
            #expect(live.count == 2)
            let address = try #require(live.first { store.machineName($0.machine) == "Laptop" })
            var stream = await store.observeSession(address).makeAsyncIterator()
            let first = try #require(try await stream.next())
            let workspace = try #require(first.workspaceId)
            let workspaceSelection = WorkPageSelection.workspace(machineId: address.machine, id: workspace)
            #expect(store.projection.liveSessions(for: workspaceSelection) == [address])
            let strip = WorkTerminalStrip(presence: first.status, viewers: first.viewers,
                machine: nil, layout: .constant(.both), open: { _ in })
            let options = try strip.inspect().find(ViewType.Menu.self)
            _ = try options.find(text: "Sized by desktop-view-8 · 1 view")
            _ = try options.find(text: "Page + Session")
            #expect(throws: (any Error).self) { try strip.inspect().find(text: "Available") }
            let transient = ServerError(code: "unavailable", message: "Attachment is temporarily unavailable", data: .null)
            await fixture.failAttachments([transient])
            let attachment = try #require(try await store.attachment(for: address))
            #expect(attachment.argv.first == "/bin/sh")
            #expect(store.notices.current == nil)
            await fixture.failAttachments([transient, transient])
            await #expect(throws: transient) { _ = try await store.attachment(for: address) }

            try await store.openViewer(.ghostty, for: address)
            try await store.openViewer(.rex, for: address)
            let launches = await fixture.viewerLaunches
            #expect(launches.map(\.viewer) == [.ghostty, .rex])
            #expect(launches.allSatisfy { $0.session == address.id && $0.machine == address.machine })
            let updated = try #require(try await stream.next())
            let updatedStrip = WorkTerminalStrip(presence: updated.status, viewers: updated.viewers,
                machine: nil, layout: .constant(.both), open: { _ in })
            _ = try updatedStrip.inspect().find(ViewType.Menu.self).find(text: "Sized by desktop-view-8 · 3 views")
            await fixture.disconnect(address.machine)
            try await awaitWorkChange { !store.isLive(address.machine) }
            #expect(store.projection.liveSessions(for: .work(work)).count == 1)
            #expect(store.projection.liveSessions(for: workspaceSelection).isEmpty)
            await #expect(throws: (any Error).self) { try await store.openViewer(.herdr, for: address) }
        }
    }

    @Test func onlyClosedAndLiveSessionsAreWakeableButUnknownIsNot() throws {
        func status(_ state: String) throws -> SessionStatus {
            try JSONDecoder().decode(SessionStatus.self, from: Data(
                #"{"id":"s","title":"t","state":"\#(state)","availability":null}"#.utf8))
        }
        #expect(try WorkTreeProjection.isWakeable(status("closed")))
        #expect(try WorkTreeProjection.isWakeable(status("detached")))
        #expect(try !WorkTreeProjection.isWakeable(status("unknown")))
    }

    @Test(.timeLimit(.minutes(1)))
    func openingTheTerminalOfAParkedSessionReachesTheMachine() async throws {
        try await withLiveFixture { store, fixture in
            let snapshot = await fixture.snapshot()
            let laptop = try #require(snapshot.machines.first { $0.value.label == "Laptop" }?.key)
            let state = try #require(snapshot.machines[laptop]?.state)
            let id = try #require(state.works.first?.sessions.first?.id)
            let address = WorkTreeProjection.SessionAddress(machine: laptop, id: id)
            var fields = try #require(
                try JSONSerialization.jsonObject(with: JSONEncoder().encode(state)) as? [String: Any])
            var works = try #require(fields["works"] as? [[String: Any]])
            var sessions = try #require(works[0]["sessions"] as? [[String: Any]])
            sessions[0]["state"] = "closed"
            works[0]["sessions"] = sessions
            fields["works"] = works
            let parked = try JSONDecoder().decode(
                MachineState.self, from: JSONSerialization.data(withJSONObject: fields))
            await fixture.publishState(.live(value: parked), to: laptop)
            try await awaitWorkChange { store.projection.sessionStatus(at: address)?.value.state == .closed }

            #expect(!store.projection.hasLiveSession(address))
            let calls = await fixture.attachmentCalls
            #expect(try await store.attachment(for: address) != nil)
            #expect(await fixture.attachmentCalls == calls + 1)
            try await store.openViewer(.herdr, for: address)
            #expect(await fixture.viewerLaunches.last?.1 == id)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func chatModeLeavesTheTerminalUnattachedAndRetainsItAcrossToggles() async throws {
        try await withLiveFixture { store, fixture in
            let work = try #require(store.projection.ready.keys.first)
            let address = try #require(store.projection.chatSessions(for: .work(work)).first {
                store.machineName($0.machine) == "Laptop"
            })
            let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            defer { try? FileManager.default.removeItem(at: directory) }
            let transcripts = SessionTranscriptRegistry(directory: directory)
            let deck = WorkSessionDeckStore(transcripts: transcripts)
            _ = deck.panes(for: .work(work), sessions: [address])
            let key = try #require(deck.presentation(for: address, reading: nil, in: store.projection)).key
            let transcript = await transcripts.open(key, query: deck.query)
            var readings = await store.observeSession(address).makeAsyncIterator()
            let reading = try #require(try await readings.next())
            let initial = try #require(deck.presentation(for: address, reading: reading, in: store.projection))

            #expect(initial.canOpenTerminal)
            #expect(initial.ownsChatComposer)
            #expect(!initial.showsTerminal)
            let calls = await fixture.attachmentCalls
            #expect(try await deck.attachment(for: address, from: store) == nil)
            #expect(await fixture.attachmentCalls == calls)

            deck.setMode(.tui, for: address, model: transcript.model)
            let terminal = try #require(deck.presentation(for: address, reading: reading, in: store.projection))
            #expect(terminal.showsTerminal)
            #expect(!terminal.ownsChatComposer)
            let attachment = try #require(try await deck.attachment(for: address, from: store))
            #expect(await fixture.attachmentCalls == calls + 1)

            deck.setMode(.chat, for: address, model: transcript.model)
            #expect(deck.presentation(for: address, reading: reading, in: store.projection)?.transcript === transcript)
            #expect(try await deck.attachment(for: address, from: store) == nil)
            deck.setMode(.tui, for: address, model: transcript.model)
            #expect(try await deck.attachment(for: address, from: store)?.argv == attachment.argv)
            #expect(await fixture.attachmentCalls == calls + 1)
        }
    }

    @Test func workPageReservesTheComposerForChatBeforeItsTranscriptOpens() async throws {
        try await withFixture { store, fixture in
            let work = try #require(await fixture.snapshot().machines.values.first { $0.label == "Studio Mac" }?.state?.works.first?.workId)
            let selection = WorkPageSelection.work(work)
            let sessions = store.projection.chatSessions(for: selection)
            let address = try #require(sessions.first)
            let deck = WorkSessionDeckStore()
            let page = WorkPage(store: store, selection: selection, deck: deck)

            #expect(deck.existingPanes(for: selection) == nil)
            #expect(deck.presentation(for: address, reading: nil, in: store.projection)?.transcript == nil)
            #expect(throws: (any Error).self) { try page.inspect().find(WorkInputLineView.self) }

            let workspace = try #require(deck.panes(for: selection, sessions: sessions))
            #expect(throws: (any Error).self) { try page.inspect().find(WorkInputLineView.self) }
            workspace.setCollapsed(paneId: workspace.multiplexer.focusedPaneId, collapsed: true)
            _ = try page.inspect().find(WorkInputLineView.self)
            #expect(await fixture.callCount == 0)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func retainedPromptStaysInItsPane() async throws {
        try await withLiveFixture { store, fixture in
            let studio = try #require(store.machines.first { $0.value.label == "Studio Mac" }?.key)
            let address = WorkTreeProjection.SessionAddress(machine: studio, id: "session_work_fixture")
            let work = try #require(store.projection.work(for: address))
            let reply = try #require(store.projection.attentionOrder.first)
            let selection = WorkPageSelection.work(work)
            let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            defer { try? FileManager.default.removeItem(at: directory) }
            let transcripts = SessionTranscriptRegistry(directory: directory)
            let query = RegistryQuery(serve: { read in
                guard case .sessionTranscript(let id, _, _, _) = read else { throw RegistryQueryError("No fixture for \(read)") }
                return ReadOutput(#"""
                    {"session_id":"\#(id)","session":{"interactive":true,"title":"Review","skill":null,
                    "ended_at":null,"harness":null,"model":null,"model_switch":null},"conversation":null}
                    """#)
            })
            let deck = WorkSessionDeckStore(query: query, transcripts: transcripts)
            let key = try #require(deck.presentation(for: address, reading: nil, in: store.projection)).key
            let transcript = await transcripts.open(key, query: query)
            // The offscreen window is covered. Keep a drawable host so the
            // transcript projects its fresh reading into the shared model.
            let transcriptHost = UUID()
            transcript.activate(transcriptHost, as: .terminal, remote: true)
            defer { transcript.deactivate(transcriptHost) }
            try await awaitWorkChange { transcript.model.lastReadSucceeded }
            let status = ProgramStatusSurface()
            defer { status.close() }
            let prompt = ProgramStatusReport(state: .blocked, id: nil, kind: .question, progress: nil,
                                             app: nil, title: nil, msg: "Approve this command?")
            _ = deck.panes(for: selection, sessions: [address])
            deck.trackProgramStatus(status, for: address)
            #expect(work != reply)
            status.receive(.report(prompt), incarnation: status.incarnation)

            NSApplication.shared.accessibilitySetValue(true, forAttribute: .init(rawValue: "AXEnhancedUserInterface"))
            let host = NSHostingView(rootView: WorkWindowView(store: store, deck: deck))
            let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1100, height: 720),
                                  styleMask: .borderless, backing: .buffered, defer: false)
            window.contentView = host
            defer { window.contentView = nil }

            store.show(.page(selection), focus: .terminal(address))
            try await eventually("Chat shows the retained terminal prompt", timeout: .seconds(5), showing: {
                "blocked text: \(deck.waitingInTerminal(for: address) ?? "none"), fresh transcript: \(transcript.model.lastReadSucceeded)"
            }) {
                window.layoutIfNeeded()
                host.displayIfNeeded()
                return showsAXText("Waiting in terminal", in: host) && showsAXText(prompt.displayText, in: host)
            }
            #expect(store.projection.attention[work] == nil)
            store.show(.page(.work(reply)))
            try await awaitWorkChange { deck.existingPanes(for: .work(reply)) != nil }
            store.step(.back)
            #expect(store.restoringVisit.focus == .terminal(address))
            try await eventually("history returns to Chat", timeout: .seconds(5)) {
                window.layoutIfNeeded()
                return showsAXText("Waiting in terminal", in: host)
            }
            #expect(WorkAction.nextWaiting.perform(store))
            #expect(store.canvas == .page(.work(reply)))
            #expect(deck.mode(for: address) == .chat)
            #expect(await fixture.attachmentCalls == 0)
        }
    }

    private func showsAXText(_ label: String, in element: NSObject) -> Bool {
        axElement(label, in: element) != nil
    }

    private func axElement(_ label: String, in element: NSObject) -> NSObject? {
        for name in ["accessibilityLabel", "accessibilityValue"] where element.responds(to: NSSelectorFromString(name)) {
            if element.value(forKey: name) as? String == label { return element }
        }
        guard element.responds(to: NSSelectorFromString("accessibilityChildren")),
              let children = element.value(forKey: "accessibilityChildren") as? [NSObject] else { return nil }
        return children.lazy.compactMap { axElement(label, in: $0) }.first
    }

    @Test func routingUsesPositionalProvenanceAndRendersProducerSpend() async throws {
        try await withFixture { store, _ in
            let task = try #require(store.projection.ready.keys.first)
            let ancestors = store.projection.ancestors(of: task)
            let repo = try #require(ancestors.first { $0.isRepository })
            let root = try #require(ancestors.last)
            let key = "agents.implement"

            func route(_ scope: WorkId) async throws -> ConfigExplain {
                let routes = try await store.routing(for: scope)
                return try #require(routes.first { $0.key == key })
            }

            let inherited = try await route(task)
            #expect(inherited.value == .string("codex:sol"))
            #expect(inherited.layers[1].source == .workSetting(workId: task))
            #expect(inherited.layers[1].value == .cleared)
            let layers = try WorkRoutingLayers(store: store, route: inherited).inspect()
            _ = try layers.find(text: "Cleared · inherits")
            _ = try layers.find(text: "Studio personal")
            _ = try layers.find(text: ".lf/config.yaml")
            _ = try layers.find(text: "Read-only")

            _ = try await store.setAgent("codex:personal", for: key, in: root.id)
            let leaf = try await store.setAgent("claude:leaf", for: key, in: task)
            #expect(leaf.value == .string("claude:leaf"))
            #expect(try await route(repo.id).value == .string("codex:sol"))
            let cleared = try await store.setAgent(nil, for: key, in: task)
            #expect(cleared.value == .string("codex:sol"))
            #expect(cleared.layers[1].value == .cleared)
            _ = try await store.setAgent(nil, for: key, in: repo.id)
            let teamDefault = try await route(task)
            #expect(teamDefault.value == .string("claude:fable"))
            #expect(teamDefault.layers.last?.source == .builtin)

            let router = WorkRoutingMatrixView(store: store, work: task)
            _ = try router.inspect().find(text: "Settings & Routing")
            #expect(throws: (any Error).self) { try router.inspect().find(button: "Scope · Record one Run") }
            let missingUsage = try await store.usage(for: task)
            #expect(missingUsage == nil)
            let teamTable = WorkRoutingTable(store: store, routes: [teamDefault], usage: missingUsage, edit: { _ in })
            let unpriced = try teamTable.inspect()
            _ = try unpriced.find(text: "Set by .lf/config.yaml")
            _ = try unpriced.find(text: "Total spend · —")

            let usage = try await store.usage(for: root.id)
            let routes = try await store.routing(for: root.id)
            var edited: String?
            let table = WorkRoutingTable(store: store, routes: routes, usage: usage, edit: { edited = $0 })
            let content = try table.inspect()
            _ = try content.find(text: "Set by My Work")
            _ = try content.find(text: "Top 10 Work items by spend")
            _ = try content.find(text: "Average per Work · \(6.0.formatted(.currency(code: "USD"))) · 2 of 3 priced")
            _ = try content.find(text: 12_400.formatted())
            _ = try content.find(text: 0.75.formatted(.percent))
            _ = try content.find(viewWithAccessibilityLabel: "2 fallbacks")
            _ = try content.find(viewWithAccessibilityLabel: "— fallbacks")
            _ = try content.find(viewWithAccessibilityLabel: "Spend: —")
            _ = try content.find(viewWithAccessibilityLabel: "Share of spend: —")
            try content.find(button: "Edit…").tap()
            #expect(edited == key)
            try content.find(button: "Fixture Work 4").tap()
            let secondTask = try #require(usage?.topWorks.last?.workId)
            #expect(store.canvas == .page(.work(secondTask)))
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func workspaceActionsFollowTheReportedCheckoutAndKeepLandingHeadPinned() async throws {
        try await withLiveFixture { store, fixture in
            let unbound = try #require(store.projection.unboundWorkspaces.first { $0.value.pullRequest == nil })
            let machine = unbound.machine
            let checkout = WorkPageSelection.workspace(machineId: machine, id: unbound.value.id)
            let page = WorkDetailView(store: store, selection: checkout)
            #expect(try !page.inspect().find(button: "Sync").isDisabled())
            #expect(try page.inspect().find(button: "Land…").isDisabled())
            let synced = try await store.perform(.sync, on: checkout)
            #expect(synced.baseCommit != unbound.value.baseCommit)
            let published = try await store.perform(.publish, on: checkout)
            #expect(published.pullRequest?.phase == .open)
            let head = try #require(published.pullRequest?.headSha)
            try await awaitWorkChange { store.projection.workspace(checkout)?.value == published }
            #expect(try !page.inspect().find(button: "Land…").isDisabled())
            await #expect(throws: (any Error).self) {
                try await store.perform(.land(expectedHead: synced.baseCommit), on: checkout)
            }
            #expect(store.projection.workspace(checkout)?.value.landing == nil)
            let watching = try await store.perform(.land(expectedHead: head), on: checkout)
            #expect(watching.landing?.requestedHeadSha == head)
            #expect(watching.landing?.state == .watching)

            let blocked = try #require(store.projection.unboundWorkspaces.first { $0.value.landing?.state == .blocked })
            let source = blocked.machine
            let from = WorkPageSelection.workspace(machineId: source, id: blocked.value.id)
            let to = WorkPageSelection.workspace(machineId: machine, id: blocked.value.id)
            store.show(.page(from))
            #expect(store.workspaceDestinations(from: from) == [machine])
            let moved = try await store.perform(.move(to: machine), on: from)
            #expect(moved.path != blocked.value.path)
            try await awaitWorkChange {
                store.projection.workspace(from) == nil && store.projection.workspace(to)?.value == moved
            }
            #expect(store.canvas == .page(to))
            let arrived = WorkDetailView(store: store, selection: to)
            _ = try arrived.inspect().find(text: moved.path)
            let movedHead = try #require(moved.pullRequest?.headSha)
            _ = try await store.perform(.land(expectedHead: movedHead), on: to)
            try await awaitWorkChange {
                store.projection.workspace(to)?.value.landing?.state == .watching
            }
            _ = try arrived.inspect().find(text: "Watching required checks.")

            await fixture.disconnect(source)
            try await awaitWorkChange { !store.isLive(source) }
            #expect(try arrived.inspect().find(button: "Move…").isDisabled())
            await #expect(throws: (any Error).self) {
                try await store.perform(.move(to: source), on: to)
            }
        }
    }

    @Test func reconcilingLivePanesKeepsTheSurvivingPaneAndItsFocus() {
        let first = "laptop/session-a", second = "studio/session-b", third = "studio/session-c"
        let layout = MultiplexerStore(paneId: first)
        layout.reconcile([first, second])
        layout.setFocusedPane(second)
        layout.updateRatio(between: first, and: second, ratio: 0.64)
        let split = layout.layout
        layout.reconcile([first, second, third])
        #expect(layout.layout.paneIds.contains(second))
        #expect(layout.focusedPaneId == second)
        layout.reconcile([first, second])
        #expect(layout.layout == split)
        layout.reconcile([first])
        #expect(layout.focusedPaneId == first)
    }

    private func withLiveFixture(
        _ test: (WorkStore, WorkFixtureTransport) async throws -> Void
    ) async throws {
        try await withFixture { store, fixture in
            try await withThrowingTaskGroup(of: Void.self) { group in
                group.addTask { await store.observe() }
                defer { group.cancelAll() }
                try await awaitWorkChange {
                    store.machines.count == 2 && store.machines.keys.allSatisfy { id in
                        store.isLive(id)
                    }
                }
                try await test(store, fixture)
            }
        }
    }

    private func withFixture(
        _ test: (WorkStore, WorkFixtureTransport) async throws -> Void
    ) async throws {
        let fixture = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        try seedWorkCache(await fixture.snapshot(), in: directory)
        let store = WorkStore(transport: fixture, directory: directory)
        #expect(await fixture.callCount == 0)
        try await test(store, fixture)
    }
}
