#if os(macOS)
import AppKit
import SwiftUI
import Synchronization
import Testing
import ViewInspector
import WebKit
@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct WorkReviewTests {
    typealias Target = ViewAddress.Target

    @Test func reviewRestoresLegacyPreferencesAndPreciseSelections() throws {
        let decoder = JSONDecoder()
        #expect(try decoder.decode(Target.self, from: Data(#"{"pages":{}}"#.utf8)) == .review)
        let files = WorkspaceId(rawValue: "ws_review")
        let legacy = Data(#"{"page":{"machineId":"mini","path":"b.html"}}"#.utf8)
        #expect(try decoder.decode(Target.self, from: legacy) == .page(machineId: "mini", workspace: nil, path: "b.html"))
        let targets: [Target] = [
            .page(machineId: "mini", workspace: files, path: "a.html", fragment: "node:work"),
            .retainedPage(machineId: "mini", work: WorkId("merged"), path: ".lf/scratch/qa.html"),
            .review, .landed(work: WorkId("merged")), .page(machineId: "mini", workspace: files, path: "a.html"),
            .page(machineId: "mini", workspace: nil, path: "b.html"), .brief, .workflow(), .files,
            .changes(machineId: "mini", turn: .init(before: "a", after: "b")),
            .file(machineId: "mini", workspace: files, path: "file", line: 3, revision: nil),
        ]
        for target in targets {
            let encoded = try JSONEncoder().encode(target)
            #expect(try decoder.decode(Target.self, from: encoded) == target)
        }
        #expect(CompanionMode.allCases.last == .review)
        #expect(WorkAction.modes.last?.title == "Review")
    }

    @Test func waveMergesByWorkWithoutReorderingAndKeepsPagesOnTheirMachine() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            let store = workWindow.store
            let transport = try #require(store.transport as? WorkFixtureTransport)
            let local = try #require(store.localMachineId)
            let peer = try #require(store.machines.keys.first { $0 != local })
            let first = try WorkFixtureTransport.reviewWindow()
            let wave = try #require(first.landed.first?.parentId)
            let cursor = try #require(first.landedNext)
            let remote = try WorkFixtureTransport.reviewWindow { fields in
                var page = try #require((fields["pages"] as? [Fields])?.first)
                page["modified_at"] = 1800000000
                page["title"] = NSNull()
                fields["pages"] = [page]
                var row = try #require((fields["landed"] as? [Fields])?.first)
                var retained = try #require((row["pages"] as? [Fields])?.first)
                retained["title"] = "Reconnect checks"
                row["pages"] = [retained]
                row["body"] = "Merged on the other Mac"
                row["merge_commit"] = "abc"
                row["open"] = true
                row["landed_at"] = 1700000000
                var extra = row
                extra["work_id"] = "another"
                fields["landed"] = [extra, row]
                fields["landed_next"] = "another"
            }
            let second = try WorkFixtureTransport.reviewWindow { fields in
                var row = try #require((fields["landed"] as? [Fields])?.first)
                row["work_id"] = "older"
                row["number"] = 41
                fields["landed"] = [row]
                fields["landed_next"] = NSNull()
                fields["pages"] = []
            }
            await transport.onReview { work, after, machine in
                guard wave == work else { throw RegistryQueryError("Missing route") }
                if after == cursor { return second }
                return machine == local ? first : remote
            }
            let checkpoints = store.projection.reviewCheckpoints(in: wave)
            var review = await store.review(wave, after: nil, checkpoints: checkpoints.pages)
            #expect(review.pages.map(\.address.machine) == [peer, local])
            #expect(review.pages.map(\.title) == [nil, "Review everywhere"])
            #expect(review.pages.last?.workTitle == "Record the run")
            #expect(review.selection(.review, wide: false) == nil)
            #expect(review.selection(.review, wide: true) == review.pages.first?.id)
            let row = try #require(review.pages.last)
            #expect(checkpoints.pages.map(\.id) == [row.id])
            #expect(checkpoints.waiting == [row.id])
            let link = Target.page(machineId: local, workspace: nil, path: row.path, fragment: "Links")
            let selected = review.selection(link, wide: false)
            #expect(selected == .page(machineId: local, workspace: row.address.workspace, path: row.path, fragment: "Links"))
            #expect(selected?.withoutFragment == row.id)
            #expect(review.landed.map(\.id) == [cursor])
            let item = try #require(review.landed.first)
            #expect(item.row.body == "Merged on the other Mac")
            #expect(!item.row.open)
            #expect(item.row.landedAt == first.landed.first?.landedAt)
            #expect(item.proofMachine == peer)
            #expect(item.mergeCommit == "abc")
            #expect(item.retainedPages.map(\.title) == [nil, "Reconnect checks"])
            #expect(item.retainedPages.map(\.id) == [local, peer].map {
                Target.retainedPage(machineId: $0, work: cursor, path: ".lf/scratch/qa.html")
            })
            #expect(await transport.reviewReads.isEmpty)
            #expect(item.followUps == first.followUps)
            #expect(review.next?.workId == cursor)
            review.apply(await store.review(wave, after: cursor, checkpoints: checkpoints.pages), appending: true)
            #expect(review.landed.map(\.row.number) == [42, 41])
            #expect(review.next == nil)
            // Discovery missed this page. The checkpoint still resolves inside its child Workspace.
            #expect(review.pages.map(\.id) == [row.id])
        }
    }

    @Test func reviewKeepsEachMachinesPagesUntilItAnswersOrLeaves() async throws {
        let sample = try WorkFixtureTransport.reviewWindow()
        let empty = try WorkFixtureTransport.reviewWindow { $0["pages"] = [] }
        var studio = MachineReport(label: "Studio", state: nil)
        var mini = MachineReport(label: "Mini", state: nil)
        studio.stateReach = .live
        mini.stateReach = .live
        let both = ["studio": studio, "mini": mini]

        func load(_ machines: [String: MachineReport], reply: WorkReview? = nil) async -> ReviewContents {
            await ReviewContents.load(machines: machines, local: "studio", checkpoints: [], parentName: { _ in nil }) { id in
                if id == "studio" { return sample }
                guard let reply else { throw RegistryQueryError("Offline") }
                return reply
            }
        }

        var review = await load(both, reply: sample)
        let pages = review.pages.map(\.id)
        #expect(review.pages.map(\.address.machine) == ["mini", "studio"])
        #expect(review.landed.first?.proofMachine == "studio")

        review.apply(await load(["studio": studio, "mini": mini.cached], reply: empty), appending: false)
        #expect(review.pages.map(\.id) == pages)
        #expect(review.selection(.review, wide: true) == pages.first)
        let banner = ReviewUnavailableCallout(review.unavailable) {}
        #expect(banner.sentence == "Review unavailable on Mini")
        #expect(banner.tone == .stopped)

        review.apply(await load(both), appending: true)
        #expect(review.pages.map(\.id) == pages)
        #expect(ReviewUnavailableCallout(review.unavailable) {}.tone == .failure)

        for remaining in [studio, studio.cached] {
            var withoutMini = review
            withoutMini.apply(await load(["studio": remaining]), appending: false)
            #expect(withoutMini.pages.map(\.address.machine) == ["studio"])
            #expect(withoutMini.hasAnswer)
            #expect(withoutMini.landed.map(\.row) == sample.landed)
            #expect(withoutMini.next?.workId == sample.landedNext)
        }

        review.apply(await load(both, reply: empty), appending: false)
        #expect(review.pages.map(\.address.machine) == ["studio"])
        #expect(review.unavailable.isEmpty)
    }

    @Test func reviewDoesNotShowTheServerFallbackIDForAnUnnamedMachine() async {
        let id = "home_123456789abcdef"
        let review = await ReviewContents.load(machines: [id: MachineReport(label: id, state: nil)],
                                               local: nil, checkpoints: [], parentName: { _ in nil }) { _ in
            throw RegistryQueryError("Offline")
        }
        let banner = ReviewUnavailableCallout(review.unavailable) {}
        #expect(banner.sentence == "Review unavailable on another Machine")
    }

    @Test func failedMachineLeavesSyncedLandingsVisibleAndDoesNotMeanEmpty() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            let store = workWindow.store
            let transport = try #require(store.transport as? WorkFixtureTransport)
            let local = try #require(store.localMachineId)
            let peer = try #require(store.machines.keys.first { $0 != local })
            let first = try WorkFixtureTransport.reviewWindow()
            let repository = try #require(first.landed.first?.repositoryId)
            await transport.onReview { _, _, machine in
                if machine == peer { throw RegistryQueryError("Unavailable") }
                return first
            }
            let checkpoints = store.projection.reviewCheckpoints(in: repository).pages
            var partial = await store.review(repository, after: nil, checkpoints: checkpoints)
            #expect(partial.unavailable.map(\.machine) == [peer])
            #expect(partial.pages.map(\.address.machine) == [local])
            #expect(partial.landed.map(\.row) == first.landed)
            #expect(partial.landed.first?.proofMachine == local)
            await transport.disconnect(local)
            try await awaitWorkChange { !store.isLive(local) }
            let failure = await store.review(repository, after: nil, checkpoints: checkpoints)
            #expect(!failure.hasAnswer)
            partial.apply(failure, appending: false)
            let banner = ReviewUnavailableCallout(partial.unavailable) {}
            let names = [peer, local].sorted().map(store.machineName).formatted()
            #expect(banner.sentence == "Review unavailable on \(names)")
            #expect(banner.tone == .failure)
            #expect(partial.landed.map(\.row) == first.landed)
        }
    }

    @Test func sessionCheckpointAddsAnUnwalkedPageWithoutAnnouncingWaiting() async throws {
        try await WorkWindowSnapshotFixture.use(stage: .live) { fixture in
            let workWindow = try #require(fixture.page)
            let store = workWindow.store
            let transport = try #require(store.transport as? WorkFixtureTransport)
            let local = try #require(store.localMachineId)
            let unwalked = try WorkFixtureTransport.reviewWindow { $0["pages"] = [] }
            await transport.onReview { _, _, _ in unwalked }
            workWindow.showCompanion(.review)
            let (window, host) = Self.reviewWindow(workWindow, width: 640)
            defer { window.contentView = nil }
            try await host.waitForAX("Landed")
            #expect(host.axElement("review.html") == nil)

            let state = try JSONDecoder().decode(MachineState.self, from: loadFixtureData("contract_machine_state.json"))
            await transport.publishState(.live(value: state), to: local)
            let row = try await host.waitForAX("review.html")
            let value = try #require(row.value(forKey: "accessibilityValue") as? String)
            #expect(!value.contains("Waiting"))
        }
    }

    @Test func answeringClearsWaitingEvenWhenReviewReloadFails() async throws {
        try await WorkWindowSnapshotFixture.use(stage: .review) { fixture in
            let workWindow = try #require(fixture.page)
            let store = workWindow.store
            let transport = try #require(store.transport as? WorkFixtureTransport)
            let task = try #require(workWindow.companionWork)
            let stop = try #require(store.projection.answeringCheckpoint(for: task))
            workWindow.showCompanion(.review)
            let (window, host) = Self.reviewWindow(workWindow, width: 640)
            defer { window.contentView = nil }

            @MainActor func pageValue() async throws -> String {
                let row = try await host.waitForAX("Review everywhere")
                return try #require(row.value(forKey: "accessibilityValue") as? String)
            }

            #expect(try await pageValue().contains("Waiting"))
            await transport.onReview { _, _, _ in throw RegistryQueryError("Unavailable") }
            _ = try await transport.reply("keep", to: stop, requestID: UUID().uuidString)
            try await host.waitForAX("Some pages and PR details may be missing.")
            #expect(try await !pageValue().contains("Waiting"))
        }
    }

    @Test func wideReviewReadsTheSelectedMachineAndWorkspaceWhenPathsCollide() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let source = try #require(fixture.page)
            let store = source.store
            let peer = try #require(store.machines.keys.first { $0 != store.localMachineId })
            let sample = try WorkFixtureTransport.reviewWindow()
            let wave = try #require(sample.landed.first?.parentId)
            let page = try #require(sample.pages.first)
            let target = Target.page(machineId: peer, workspace: page.workspaceId, path: page.path)
            let expected = ServedRead.workspaceFileRead(page.workspaceId, machine: peer, path: page.path,
                                                        at: nil, maxBytes: nil)
            let query = CompanionFixture.query { read in
                #expect(read == expected)
                throw RegistryQueryError("Remote page unavailable")
            }
            let workWindow = store.fixtureWindow(for: WorkWindowID(), query: query)
            workWindow.navigate(to: .init(place: .work(wave), target: target))
            let (window, host) = Self.reviewWindow(workWindow, width: 920)
            defer { window.contentView = nil }
            try await host.waitForAX("Remote page unavailable")
            try await host.waitForAX("Review pages")
            try await host.waitForAX("Landed")
            workWindow.navigate(to: .init(place: .work(wave), target: .page(machineId: peer, workspace: nil, path: "missing.html")))
            try await host.waitForAX("This page is no longer available")
        }
    }

    @Test func countsOnlyNotesForThisPage() {
        let comments = ReviewComments()
        let path = "notes.html"
        let lines = ReviewSelection(path: path, side: .new, revision: "abc", first: 1, last: 1)
        comments.items = [ReviewComment(selection: lines, text: "Changes note", anchor: [])]
        comments.syncPage(path: "other.html", buildID: "1", state: .null, items: ["Elsewhere"])
        #expect(comments.queued(onPage: path) == 0)
        comments.syncPage(path: path, buildID: "1", state: .null, items: ["Line note", "Choice"])
        #expect(comments.queued(onPage: path) == 2)
        _ = comments.pageReady(path: path, buildID: "2")
        #expect(comments.queued(onPage: path) == 0)
        #expect(comments.queued(onPage: "other.html") == 1)
    }

    @Test func queuedNotesNameTheDestinationWhenKnown() {
        #expect(QueuedNotesLine.sentence(count: 0, destination: "Wire server") == nil)
        #expect(QueuedNotesLine.sentence(count: 1, destination: "Wire server") ==
                "1 note goes with your next message in Wire server")
        #expect(QueuedNotesLine.sentence(count: 2, destination: "") == "2 notes go with your next message")
        #expect(QueuedNotesLine.sentence(count: 1, destination: nil) == "1 note goes with your next message")
    }

    @Test func terminalInsertsOnlyIntoAReadyPrompt() async throws {
        _ = NSApplication.shared
        GhosttyManager.shared.initialize()
        try await WorkWindowSnapshotFixture.use(stage: .live) { fixture in
            let page = try #require(fixture.page)
            await fixture.seedTranscripts(in: page)
            let transport = try #require(page.store.transport as? WorkFixtureTransport)
            let socket = fixture.directory.appendingPathComponent("socket")
            await transport.setSessionScript("""
                printf '%s' "$LF_SERVER_STATUS" > \(shellEscape(socket.path))
                printf 'ready\\n'
                exec /bin/cat
                """)
            let deck = page.deck
            let work = try #require(page.store.projection.workID(for: page.canvas))
            let address = try #require(deck.existingPanes(for: page.canvas)?.focused)
            let terminal = TerminalIdentity.session(address.id, machineId: address.machine)
            let comments = deck.transcripts.reviewQueues[work]
            deck.setMode(.tui, for: address, model: nil)
            let view = deck.surfaces.view(for: terminal)
            let (window, host) = CompanionFixture.mount(WorkPage(window: page, selection: page.canvas), width: 1120)
            defer { window.contentView = nil; deck.surfaces.release(terminal) }
            try await waitForTerminal(view, timeout: .seconds(5)) {
                window.layoutIfNeeded()
                return terminalViewport(view).contains("ready")
            }
            #expect(host.axElement("Insert") == nil)
            let selection = ReviewSelection(path: "x", side: .new, revision: "a", first: 1, last: 1)
            let note = ReviewComment(selection: selection, text: "Check\nretry", anchor: ["retry()"])
            comments.items = [note]
            try await host.pressAX("Insert")
            try await host.waitForAX("Session input is paused or held by another viewer; no input was sent.")
            #expect(comments.items == [note] && comments.deliveries.isEmpty)
            let relay = try ServerConnectionTests.Relay(path: String(contentsOf: socket, encoding: .utf8))
            defer { withExtendedLifetime(relay) {} }
            try relay.publish(generation: 1, state: "connected")
            try await waitForTerminal(view) { view.connectionAcceptsInput }
            let status = view.programStatus
            status.receive(.report(.init(state: .blocked, id: nil, kind: .question, progress: nil,
                                         app: nil, title: nil, msg: "Continue?")), incarnation: status.incarnation)
            try await eventually("Insert disabled for a question") {
                window.layoutIfNeeded()
                let insert = host.axElement("Insert")
                return insert?.value(forKey: "accessibilityEnabled") as? Bool == false
                    && insert?.value(forKey: "accessibilityHelp") as? String == "Answer the terminal prompt first"
            }
            status.receive(.reset, incarnation: status.incarnation)
            try await eventually("Insert enabled after answering") {
                window.layoutIfNeeded()
                let insert = host.axElement("Insert")
                let help = insert?.value(forKey: "accessibilityHelp") as? String
                return insert?.value(forKey: "accessibilityEnabled") as? Bool == true
                    && (help == nil || help == "")
            }
            let pool = deck.surfaces
            let incarnation = try #require(pool.surfaceIncarnation(for: terminal))
            #expect(throws: RegistryQueryError.self) {
                try pool.insertText("bad\u{9b}", terminal: terminal, surface: incarnation)
            }
            #expect(throws: RegistryQueryError.self) {
                try pool.insertText("wrong", terminal: terminal, surface: "replaced")
            }
            let range = NSRange(location: 0, length: 0)
            view.setMarkedText("に", selectedRange: range, replacementRange: range)
            #expect(throws: RegistryQueryError.self) {
                try pool.insertText("busy", terminal: terminal, surface: incarnation)
            }
            view.setMarkedText("", selectedRange: range, replacementRange: range)
            try await host.pressAX("Insert")
            try await waitForTerminal(view) { terminalViewport(view).contains("Check retry") }
            try pool.insertText("again", terminal: terminal, surface: incarnation)
            try await waitForTerminalLine("`x:L1` (after, a) Check retry again", in: view)
            #expect(comments.sent.first?.note == note)
            #expect(comments.sent.first?.route == .terminal)
            #expect(comments.items.isEmpty)
            #expect(deck.mode(for: address) == .tui)
            #expect(window.firstResponder === view)
            try await eventually("Insert line unmounts once the queue is empty") {
                window.layoutIfNeeded()
                return host.axElement("Insert") == nil
            }
        }
    }

    @Test func terminalCountsBothPageAndChangesNotes() throws {
        let comments = ReviewComments()
        let line = QueuedNotesLine.terminal(comments) {}
        #expect((try? line.inspect().find(button: "Insert")) == nil)
        comments.syncPage(path: "page.html", buildID: "1", state: .null, items: ["Check retry"])
        _ = try line.inspect().find(text: "1 note ready for your next message")
        let selection = ReviewSelection(path: "file", side: .new, revision: "abc", first: 1, last: 2)
        comments.items.append(ReviewComment(selection: selection, text: "Check log", anchor: []))
        _ = try line.inspect().find(text: "2 notes ready for your next message")
        _ = try line.inspect().find(button: "Insert")
    }

    @Test func terminalLineFlattensTheEntireDraftAndLeavesRoomToType() throws {
        let controls = (Array(0...31) + Array(127...159)).map { String(UnicodeScalar($0)!) }.joined()
        let selection = ReviewSelection(path: "a\nb", side: .new, revision: "abc", first: 2, last: 2)
        let note = ReviewComment.message([
            ReviewComment(pagePath: "page.html", reference: "review\(controls)é"),
            ReviewComment(selection: selection, text: "check\r\nlog", anchor: []),
        ], receipts: ["ran\u{9b}this"])
        let line = ReviewComment.line(note, images: [.image(path: "x\u{1b}y.png", byteCount: 3)])
        #expect(line == "x y.png (1) review é (2) `a b:L2` (after, abc) check log [already ran: ran this] ")
        try validateDesktopLiteralText(line)
    }

    @Test func onlyAcceptedInsertionsConsumeNotesAndMarks() async throws {
        let comments = ReviewComments()
        let state = JSONValue.object(["nextMark": .integer(3), "pending": .bool(true)])
        comments.syncPage(path: "a", buildID: "1", state: state, items: ["#2"],
                          composites: [.init(name: "marked.png", data: Data([1]))])
        let selection = ReviewSelection(path: "x", side: .new, revision: "a", first: 1, last: 1)
        let note = ReviewComment(selection: selection, text: "Check retry", anchor: ["retry()"])
        comments.items.append(note)
        let original = comments.items
        comments.insert(route: .terminal) { _ in false }
        #expect(comments.items == original)
        #expect(throws: RegistryQueryError.self) {
            try comments.insert(route: .terminal) { _ in throw RegistryQueryError("Paused") }
        }
        #expect(comments.items == original)
        #expect(comments.deliveries.isEmpty)
        #expect(comments.savedPageState(path: "a") == state)
        #expect(comments.composites.count == 1)

        let cancelled = Task {
            try await comments.savedImages { _ in
                withUnsafeCurrentTask { $0?.cancel() }
                return .image(path: "marked.png", byteCount: 1)
            }
        }
        await #expect(throws: CancellationError.self) { try await cancelled.value }
        #expect(comments.items == original)
        #expect(comments.composites.count == 1)

        let images = try await comments.savedImages { _ in .image(path: "marked.png", byteCount: 1) }
        comments.insert(route: .terminal) { text in
            ReviewComment.line(text, images: images) == "marked.png (1) #2 (2) `x:L1` (after, a) Check retry "
        }
        #expect(comments.items.isEmpty)
        #expect(comments.composites.isEmpty)
        #expect(comments.sent.map(\.note) == [note])
        #expect(comments.savedPageState(path: "a") == .object(["nextMark": .integer(3)]))
    }

    @Test(arguments: [true, false])
    func reviewTracksThePageQueueWithoutReloading(fromWave: Bool) async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            let store = workWindow.store
            let transport = try #require(store.transport as? WorkFixtureTransport)
            let peer = try #require(store.machines.keys.first { $0 != store.localMachineId })
            let sample = try WorkFixtureTransport.reviewWindow()
            let page = try #require(sample.pages.first)
            let wave = try #require(sample.landed.first?.parentId)
            let title = try #require(store.projection.work(page.workId)?.displayName)
            let empty = try WorkFixtureTransport.reviewWindow { $0["pages"] = [] }
            await transport.onReview { _, _, machine in machine == peer ? sample : empty }
            let target = Target.page(machineId: peer, workspace: page.workspaceId, path: page.path)
            let place = ViewAddress.Place.work(fromWave ? wave : page.workId)
            workWindow.navigate(to: .init(place: place, target: target))
            let (window, host) = Self.reviewWindow(workWindow, width: 920)
            defer { window.contentView = nil }
            let web = try await host.waitForReviewPage(title: "Reconnect review")
            let row = try await host.waitForAX("Review everywhere")
            let metadata = try #require(row.value(forKey: "accessibilityValue") as? String)
            let message = "1 note goes with your next message in \(title)"
            #expect(host.axElement(message) == nil)

            _ = try await web.callAsyncJavaScript("""
                await window.webkit.messageHandlers.loopflow.postMessage({
                    type:'sync', build_id:'1', state:{}, items:['Check retry']
                })
                """, arguments: [:], in: nil, contentWorld: .page)
            try await host.waitForAX("1 note queued · \(metadata)")
            #expect(try await host.waitForReviewPage(title: "Reconnect review") === web)
            if fromWave {
                try await host.waitForAX(message)
                try await host.pressAX("Open")
                #expect(workWindow.canvas == .work(page.workId))
                #expect(workWindow.deck.transcripts.reviewQueues[page.workId].items.map(\.path) == [page.path])
                workWindow.step(.back)
                #expect(workWindow.canvas == place)
            } else {
                #expect(host.axElement(message) == nil)
                #expect(host.axElement("1 note goes with your next message") == nil)
                #expect(host.axElement("Open") == nil)
            }
            let comments = workWindow.deck.transcripts.reviewQueues[page.workId]
            comments.insert(route: .terminal) { $0.contains("Check retry") }
            #expect(comments.deliveries.isEmpty)
            try await host.waitForAX(metadata)
            #expect(host.axElement(message) == nil)
            #expect(host.axElement("Open") == nil)
        }
    }

    @Test(arguments: [
        (true, "", "Waiting"),
        (true, "Studio Mac", "Waiting · Studio Mac"),
        (false, "Studio Mac", "Studio Mac"),
        (false, "", ""),
    ])
    func pageAnnouncesStatusAndMetadataOnce(waiting: Bool, machine: String, value: String) async throws {
        let page = ReviewPageItem(address: .init(workspace: CompanionFixture.workspace, machine: "desk"),
                                  path: "notes.html", work: CompanionFixture.work, workTitle: "",
                                  title: nil, branch: "", modified: nil)
        let queues = ReviewQueues()
        let list = ReviewList(pages: [page], waiting: waiting ? [page.id] : [], queues: queues,
                              groups: .init([], ended: { _ in nil }, next: nil), selected: nil,
                              machineName: { _ in machine }, select: { _ in },
                              complete: { _ in nil }, earlier: nil, loading: false)
        let (window, host) = CompanionFixture.mount(list)
        defer { window.contentView = nil }

        let button = try await host.waitForAX("notes.html")
        #expect((button.value(forKey: "accessibilityValue") as? String ?? "") == value)
        for label in ["1 note", "2 notes"] {
            queues[page.work].items.append(ReviewComment(pagePath: page.path, reference: "Check"))
            let expected = value.isEmpty ? "\(label) queued" : "\(label) queued · \(value)"
            let updated = try await host.waitForAX(expected)
            #expect(updated.value(forKey: "accessibilityLabel") as? String == "notes.html")
        }
    }

    @Test func twoReviewPagesShareMarksAndAnswersUntilSend() async throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        let runtime = try String(contentsOf: root.appending(path: "rust/loopflow-definitions/src/builtins/page/runtime.js"),
                                 encoding: .utf8)
        let path = ".lf/scratch/plan.html"
        let image = try #require(Data(base64Encoded: reviewPNG.encoded))
        let html = """
            <title>Plan</title>
            <main><img data-lf-src="x.png" width="100" height="100"><div data-question="Next"></div></main>
            \(ReviewPageBridge.stamp)
            {"path":"\(path)","build_id":"1","images":[
              {"src":"x.png","path":".lf/scratch/x.png","sha256":"\(reviewPNG.digest)","mime":"image/png"}
            ]}</script>
            <script>\(runtime)</script>
            <script>
            window.applies = 0;
            const apply = window.__lfDesktopApplyState;
            window.__lfDesktopApplyState = state => { window.applies++; apply(state); };
            </script>
            """
        try await withFixture { first, _ in
            let second = first.store.window(for: WorkWindowID())
            let place = ViewAddress.Place.work(CompanionFixture.work)
            @MainActor func mount(_ window: WorkWindow) throws -> (NSWindow, NSView) {
                let comments = try #require(window.reviewComments(for: place))
                let bridge = TaskHTMLBridge(comments: comments, readImage: { path in
                    TaskFileSnapshot(recoveries: [], issueIdentifier: "LOO-1", taskId: "work", path: path,
                                     content: nil, data: image, state: .binary, revision: nil, readOnlyReason: nil,
                                     sizeBytes: UInt64(image.count))
                }, localDirectoryOverride: { nil })
                return CompanionFixture.mount(TaskHTMLView(path: path, html: html, baseURL: nil,
                                                           bridge: bridge, openLink: { _ in }))
            }
            let (left, leftHost) = try mount(first)
            let (right, rightHost) = try mount(second)
            defer { left.contentView = nil; right.contentView = nil }
            let a = try await leftHost.waitForReviewPage(title: "Plan")
            let b = try await rightHost.waitForReviewPage(title: "Plan")
            for web in [a, b] {
                try await eventually("loaded capture", timeout: .seconds(5)) {
                    try await web.evaluateJavaScript("document.querySelector('img')?.naturalWidth > 0") as? Bool == true
                }
            }

            // Synthetic pointer events have no OS pointer to capture.
            _ = try await a.evaluateJavaScript("""
                document.querySelector('main').setPointerCapture = () => {};
                for (const type of ['pointerdown', 'pointerup']) {
                    document.querySelector('img').dispatchEvent(new PointerEvent(type, {
                        bubbles: true, isPrimary: true, pointerId: 1, clientX: 40, clientY: 40
                    }));
                }
                document.querySelector('.lf-mark-tags button').click();
                document.querySelector('.lf-float-composer .lf-btn-accent').click();
                """)
            let comments = try #require(second.reviewComments(for: place))
            try await eventually("mark in the second window", timeout: .seconds(5)) {
                try await b.evaluateJavaScript("document.querySelector('.lf-mark-number')?.textContent") as? String == "1"
            }
            #expect(try await a.evaluateJavaScript("window.applies") as? Int == 0)
            #expect(try await b.evaluateJavaScript("window.applies") as? Int == 1)
            let composite = try #require(comments.composites.first)
            _ = try await b.evaluateJavaScript("""
                const input = document.querySelector('[data-question] textarea');
                input.value = 'Check retry';
                input.dispatchEvent(new Event('input'));
                """)
            let answer = "document.querySelector('[data-question] textarea').value"
            try await eventually("answer in the first window", timeout: .seconds(5)) {
                try await a.evaluateJavaScript(answer) as? String == "Check retry"
            }
            #expect(try await a.evaluateJavaScript("window.applies") as? Int == 1)
            #expect(try await b.evaluateJavaScript("window.applies") as? Int == 1)
            #expect(comments.composites.map(\.data) == [composite.data])
            comments.insert(route: .terminal) { $0.contains("#1") && $0.contains("Check retry") }
            #expect(comments.items.isEmpty && comments.composites.isEmpty)
            for web in [a, b] {
                try await eventually("cleared page", timeout: .seconds(5)) {
                    try await web.evaluateJavaScript("!document.querySelector('.lf-mark') && !\(answer)") as? Bool == true
                }
                #expect(try await web.evaluateJavaScript("window.applies") as? Int == 2)
            }
        }
    }

    @Test(arguments: ["location.reload()", "location.href = 'other.html'"])
    func localReviewPageKeepsDiskFilesOutOfThePageAndFrames(_ navigation: String) async throws {
        let directory = URL.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: directory) }
        let url = directory.appending(path: "page.html")
        try "<title>Disk</title>Disk".write(to: url, atomically: true, encoding: .utf8)
        try "<title>Other</title>Other".write(to: directory.appending(path: "other.html"),
                                             atomically: true, encoding: .utf8)
        let html = """
            <title>Supplied</title>
            <iframe src="other.html"></iframe>
            <iframe srcdoc="<p>inline</p>"></iframe>
            <iframe name="sub"></iframe>
            <a id="anchor" target="sub" href="page.html#end">End</a>
            <button onclick="\(navigation)">Go</button>
            """
        var opened: [TerminalHyperlink] = []
        let page = TaskHTMLView(path: "page.html", html: html, baseURL: url) { opened.append($0) }
        let (window, host) = CompanionFixture.mount(page)
        defer { window.contentView = nil }
        let web = try await host.waitForReviewPage(title: "Supplied")
        _ = try await web.evaluateJavaScript("document.getElementById('anchor').click()")
        _ = try await web.evaluateJavaScript("document.querySelector('button').click()")
        try await web.clickLink("other.html")
        try await eventually("sibling link handoff") { opened == [.page(path: "other.html", fragment: nil)] }
        #expect(web.title == "Supplied")
        let bodies = try await web.evaluateJavaScript("Array.from(frames, frame => frame.document.body.textContent)")
        #expect(bodies as? [String] == ["", "inline", ""])
    }

    @Test func localReviewPageNavigatesToAnchorsAndHandsOffWebLinks() async throws {
        let html = """
            <title>Link test</title>
            <p id="end">End</p>
            <script>addEventListener("hashchange", () => { document.title = location.hash; });</script>
            """
        let url = FileManager.default.temporaryDirectory.appending(path: "\(UUID().uuidString).html")
        try html.write(to: url, atomically: true, encoding: .utf8)
        defer { try? FileManager.default.removeItem(at: url) }
        var opened: [TerminalHyperlink] = []
        var reports: [String?] = []
        let page = TaskHTMLView(path: url.lastPathComponent, html: html, baseURL: url,
                                fragmentChanged: { reports.append($0) }) { opened.append($0) }
        let (window, host) = CompanionFixture.mount(page)
        defer { window.contentView = nil }
        let web = try await host.waitForReviewPage(title: "Link test")
        try await web.clickLink("#end")
        try await eventually("anchor navigation", timeout: .seconds(5)) { web.title == "#end" && reports == ["end"] }
        let link = try #require(URL(string: "https://github.com/team/repo/pull/42"))
        try await web.clickLink(link.absoluteString)
        try await eventually("web link handoff") { opened == [.web(link)] }
    }

    @Test(arguments: [true, false])
    func pageArrivesAtFragmentAndChangesItInPlace(local: Bool) async throws {
        let html = """
            <h1 id="start">Map</h1><h1 id="end">Topics</h1>
            <script>addEventListener("hashchange", () => { document.title = location.hash; });</script>
            """
        let url = FileManager.default.temporaryDirectory.appending(path: "\(UUID().uuidString).html")
        if local { try html.write(to: url, atomically: true, encoding: .utf8) }
        defer { if local { try? FileManager.default.removeItem(at: url) } }
        var view = TaskHTMLView(path: url.lastPathComponent, html: html, baseURL: local ? url : nil,
                                fragment: "end", fragmentChanged: { _ in Issue.record("Echoed address change") },
                                openLink: { _ in Issue.record("Unexpected handoff") })
        let (window, host) = CompanionFixture.mount(view)
        defer { window.contentView = nil }
        let web = try await host.waitForReviewPage(title: "#end")
        let target = try await web.evaluateJavaScript("document.querySelector(':target')?.id")
        #expect(target as? String == "end")
        view.fragment = "start"
        host.rootView = view
        try await eventually("same page, new fragment", timeout: .seconds(5)) { web.title == "#start" }
        let updated = try await web.evaluateJavaScript("document.querySelector(':target')?.id")
        #expect(updated as? String == "start")
    }

    @Test func rewrittenPageRestoresTheLivePanel() async throws {
        let html = """
            <title>First</title>
            <script>
            addEventListener("hashchange", () => { document.title = "First " + location.hash; });
            </script>
            """
        var reports: [String?] = []
        func page(_ content: String, fragment: String? = nil) -> TaskHTMLView {
            TaskHTMLView(path: "topics.html", html: content, baseURL: nil, fragment: fragment,
                         fragmentChanged: { reports.append($0) }) { _ in }
        }
        let (window, host) = CompanionFixture.mount(page(html))
        defer { window.contentView = nil }
        let web = try await host.waitForReviewPage(title: "First")
        let second = html.replacingOccurrences(of: "First", with: "Second")
        _ = try await web.evaluateJavaScript("history.replaceState(null, '', '#topic:7')")
        try await eventually("live selection", timeout: .seconds(3)) { reports == ["topic:7"] }
        host.rootView = page(second, fragment: "topic:7")
        let rewritten = try await host.waitForReviewPage(title: "Second #topic:7")
        #expect(web.title == "First")
        _ = try await rewritten.evaluateJavaScript("location.hash = ''")
        try await eventually("hash cleared") { reports == ["topic:7", nil] }
    }

    @Test func repositoryReviewKeepsSiblingPagesAndOpensFilesInTheOwningWork() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            let local = try #require(workWindow.store.localMachineId)
            let sample = try WorkFixtureTransport.reviewWindow()
            let repository = try #require(sample.landed.first?.repositoryId)
            let page = try #require(sample.pages.first)
            let store = workWindow.store
            let peer = try #require(store.machines.keys.first { $0 != local })
            let transport = try #require(store.transport as? WorkFixtureTransport)
            let workspace = try #require(store.projection.workspace(.workspace(machineId: local, id: page.workspaceId)))
            try await transport.reportWorkspace(workspace.value, on: peer, for: page.workId)
            try await awaitWorkChange { store.projection.workspace(.workspace(machineId: peer, id: page.workspaceId)) != nil }
            let target = Target.page(machineId: peer, workspace: page.workspaceId, path: page.path)
            workWindow.navigate(to: .init(place: .work(repository), target: target))
            let (window, host) = Self.reviewWindow(workWindow, width: 920)
            defer { window.contentView = nil }
            let web = try await host.waitForReviewPage(title: "Reconnect review")
            for (href, reason) in [
                ("https://user@example.com", "Invalid web link."),
                ("slack://x", "App link blocked · slack://x"),
                ("../outside.txt", "File links need a path without parent-directory segments."),
            ] {
                try await web.clickLink(href)
                try await eventually("refusal for \(href)") { workWindow.notices.current?.text == reason }
            }
            #expect(workWindow.restoringVisit.target == target)
            try await web.clickLink("tech-topics.html#topic:7")
            try await eventually("sibling in repository Review") {
                workWindow.canvas == .work(repository) &&
                    workWindow.restoringVisit.target == .page(machineId: peer, workspace: page.workspaceId,
                                                               path: ".lf/scratch/tech-topics.html", fragment: "topic:7")
            }
            let sibling = try await host.waitForReviewPage(title: "#topic:7")
            workWindow.noteFocus(.composer, on: workWindow.canvas)
            let navigation = workWindow.navigationGeneration
            let back = workWindow.canStep(.back)
            _ = try await sibling.evaluateJavaScript("history.replaceState(null, '', '#topic:8')")
            try await eventually("live sibling panel") {
                workWindow.restoringVisit.target == .page(machineId: peer, workspace: page.workspaceId,
                                                         path: ".lf/scratch/tech-topics.html", fragment: "topic:8")
            }
            #expect(workWindow.navigationGeneration == navigation)
            #expect(workWindow.visitFocus == .composer)
            #expect(workWindow.canStep(.back) == back)
            try await sibling.clickLink("review.html#node:work")
            let original = try await host.waitForReviewPage(title: "#node:work")
            #expect(workWindow.restoringVisit.target?.withoutFragment == target)
            try await original.clickLink("notes.txt#L7")
            try await eventually("file in page owner's Workspace") {
                workWindow.canvas == .work(page.workId) &&
                    workWindow.restoringVisit.target == .file(machineId: peer, workspace: page.workspaceId,
                                                             path: ".lf/scratch/notes.txt", line: 7, revision: nil)
            }
        }
    }

    @Test func onlyRewritingTheOpenPageReloadsItAtTheLastPanel() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let store = try #require(fixture.page?.store)
            let peer = try #require(store.machines.keys.first { $0 != store.localMachineId })
            let page = try #require(WorkFixtureTransport.reviewWindow().pages.first)
            let waiting = try #require(store.projection.waiting.first { $0.work == page.workId })
            let files = page.workspaceId
            let feed = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>.makeStream()
            let reads = Mutex(0)
            let cancelled = Mutex(false)
            let query = RegistryQuery(serve: { read in
                #expect(read == .workspaceFileRead(files, machine: peer, path: page.path, at: nil, maxBytes: nil))
                let number = reads.withLock { $0 += 1; return $0 }
                let html = """
                    <script>addEventListener('hashchange', () => document.title = '\(number) ' + location.hash)</script>
                    """
                return ReadOutput("""
                    {"path":"\(page.path)","issue_identifier":"Review","task_id":"work_review",
                     "content":"\(html)","state":"text","recoveries":[],"size_bytes":\(html.utf8.count)}
                    """)
            }, subscribeRead: { read in
                #expect(read == .workspaceFilesWatch(files, machine: peer))
                return ServerWatch(updates: feed.stream, checkpoint: { _ in }, cancel: {
                    cancelled.withLock { $0 = true }
                    feed.continuation.finish()
                })
            })
            func publish(tree: Int, open: Int) {
                feed.continuation.yield(.reading(ReadOutput("""
                    {"answers":null,"unavailable":null,"read_at":null,"body":{
                     "task_id":"work_review","machine_id":"\(peer)","machine_label":null,
                     "checkout":"path","revision":"\(tree)","scratch_files":[
                     {"path":".lf/scratch/map.html","stamp":"\(tree)"},{"path":"\(page.path)","stamp":"\(open)"}]}}
                    """)))
            }
            let workWindow = store.fixtureWindow(for: WorkWindowID(), query: query)
            let place = ViewAddress.Place.work(page.workId)
            let initial = Target.page(machineId: peer, workspace: files, path: page.path, fragment: "topic:7")
            let live = Target.page(machineId: peer, workspace: files, path: page.path, fragment: "topic:8")
            workWindow.navigate(to: .init(place: place, target: initial))
            workWindow.openWaiting(waiting)
            let (window, host) = Self.reviewWindow(workWindow, width: 920)
            defer { window.contentView = nil }
            publish(tree: 1, open: 1)
            let web = try await host.waitForReviewPage(title: "1 #topic:7")
            publish(tree: 2, open: 1)
            _ = try await web.evaluateJavaScript("history.replaceState(null, '', '#topic:8')")
            try await eventually("saved panel") { workWindow.restoringVisit.target == live }
            #expect(workWindow.selectedWaitingItem == waiting.id)
            #expect(workWindow.visitFocus == .checkpoint)
            #expect(reads.withLock { $0 } == 1)
            feed.continuation.yield(.unavailable("offline"))
            publish(tree: 2, open: 2)
            _ = try await host.waitForReviewPage(title: "2 #topic:8")
            #expect(workWindow.restoringVisit.target == live)
            #expect(workWindow.selectedWaitingItem == waiting.id)
            #expect(workWindow.visitFocus == .checkpoint)
            let saved = try JSONEncoder().encode(workWindow.state.visits)
            #expect(try JSONDecoder().decode(WorkVisitLog.self, from: saved).current.target == live)
            workWindow.showCompanion(.brief)
            workWindow.noteTarget(initial, replacing: live, on: place)
            #expect(workWindow.restoringVisit.target == .brief)
            try await eventually("left Review", timeout: .seconds(3)) { cancelled.withLock { $0 } }
        }
    }

    @Test func narrowReviewOpensLandedWorkAndReturnsToTheWaveList() async throws {
        try await WorkWindowSnapshotFixture.use(stage: .review) { fixture in
            let workWindow = try #require(fixture.page)
            let sample = try WorkFixtureTransport.reviewWindow()
            let wave = try #require(sample.landed.first?.parentId)
            workWindow.navigate(to: .init(place: .work(wave)))
            workWindow.setScope(wave)
            workWindow.showCompanion(.review)
            let (window, host) = Self.reviewWindow(workWindow, width: 640)
            defer { window.contentView = nil }
            try await host.waitForAX("Review pages")
            try await host.waitForAX("Landed")
            try await host.waitForAX("Review everywhere")
            try await host.pressAX("Keep run history")
            try await host.waitForAX("Preserve earlier runs.")
            try await host.pressAX("All 2")
            try await host.waitForAX("Review pages")
            #expect(workWindow.restoringVisit.target == .review)
            #expect(workWindow.scope == wave)
            try await host.pressAX("Keep run history")
            try await host.pressAX("Follow-up filed · Record the run")
            let followUp = try #require(sample.followUps.first)
            try await awaitWorkChange { workWindow.canvas == .work(followUp.workId) }
        }
    }

    @Test func confirmedMergesRespectTimeIdTiesAndTheLoadedTail() throws {
        let sample = try WorkFixtureTransport.reviewWindow { fields in
            let row = try #require((fields["landed"] as? [Fields])?.first)
            fields["landed"] = [
                ("c", 20, true), ("a", 20, true), ("z", 10, true),
                ("d", 30, false), ("b", 20, false),
            ].map { id, date, open in
                row.merging(["work_id": id, "landed_at": date, "open": open]) { _, value in value }
            }
        }
        let items = sample.landed.map {
            ReviewLanding(row: $0, parent: nil, proofMachine: nil, mergeCommit: nil, retainedPages: [], followUps: [])
        }
        let open = Array(items.prefix(3))
        let openPage = ReviewGroups(open, ended: { $0 == WorkId("z") }, next: open.last?.row)
        #expect(openPage.resumeAfter == WorkId("a"))
        let completed = [WorkId("c"): true, WorkId("z"): true]
        let partial = ReviewGroups(items, ended: { completed[$0] }, next: items.last?.row)
        #expect(partial.resumeAfter == WorkId("b"))
        #expect(partial.openMerged.map(\.id.rawValue) == ["a"])
        #expect(partial.landed.map(\.id.rawValue) == ["d", "c", "b"])
        let full = ReviewGroups(items, ended: { _ in true }, next: nil)
        #expect(full.openMerged.isEmpty)
        #expect(full.landed.map(\.id.rawValue) == ["d", "c", "b", "a", "z"])

        let changes = [WorkId("c"): true, WorkId("b"): false]
        let reopened = ReviewGroups(items, ended: { changes[$0] }, next: items.last?.row)
        #expect(reopened.openMerged.map(\.id.rawValue) == ["b", "a", "z"])
        #expect(reopened.landed.map(\.id.rawValue) == ["d", "c"])
        #expect(reopened.resumeAfter == WorkId("d"))

        let allReopened = ReviewGroups(items, ended: { $0 == WorkId("c") }, next: items.last?.row)
        #expect(allReopened.openMerged.map(\.id.rawValue) == ["d", "b", "a", "z"])
        #expect(allReopened.landed.map(\.id.rawValue) == ["c"])
        #expect(allReopened.resumeAfter == WorkId("z"))
    }

    @Test func aCompletedCursorCanReturnAsTheLastLandingOnAnEarlierPage() throws {
        let closed = try WorkFixtureTransport.reviewWindow()
        let cursor = try #require(closed.landed.first)
        let snapshot = try WorkFixtureTransport.reviewWindow { fields in
            var row = try #require((fields["landed"] as? [Fields])?.first)
            row["open"] = true
            fields["landed"] = [row]
        }
        let item = ReviewLanding(row: try #require(snapshot.landed.first), parent: nil, proofMachine: nil,
                                 mergeCommit: nil, retainedPages: [], followUps: [])
        let page = ReviewGroups([item], ended: { _ in true }, next: cursor)
        #expect(page.resumeAfter == item.id)
        #expect(page.landed.map(\.id) == [item.id])
    }

    private enum MergePage { case openOnly, mixed, afterCompletion }

    private func mergePage(_ page: MergePage) throws -> WorkReview {
        try WorkFixtureTransport.reviewWindow { fields in
            let row = try #require((fields["landed"] as? [Fields])?.first)
            var merged = WorkFixtureTransport.openMerge(from: row)
            if page == .openOnly {
                merged["landed_at"] = 1700000000
                fields["landed"] = [merged]
                fields["landed_next"] = merged["work_id"]
                return
            }
            if page == .afterCompletion {
                merged["open"] = false
                merged["title"] = "Pair a second Mac after reload"
            }
            fields["landed"] = [merged, row]
            fields["landed_next"] = NSNull()
        }
    }

    @Test func inlineCompletionKeepsSelectionAndUndoRestoresTheOpenGroup() async throws {
        try await WorkWindowSnapshotFixture.use(stage: .review) { fixture in
            let workWindow = try #require(fixture.page)
            let transport = try #require(workWindow.store.transport as? WorkFixtureTransport)
            let sample = try mergePage(.mixed)
            let item = try #require(sample.landed.first)
            let wave = try #require(item.parentId)
            let target = Target.landed(work: item.workId)
            await transport.onReview { _, _, _ in sample }
            workWindow.navigate(to: .init(place: .work(wave), target: target))
            let (window, host) = Self.reviewWindow(workWindow, width: 920)
            defer { window.contentView = nil }
            let detail = try #require(item.body)
            try await host.waitForAX(detail)
            try await host.waitForAX("Open merged")
            await transport.onReview { _, _, _ in
                Issue.record("Completing a row must preserve the loaded Review window")
                return sample
            }
            let pending = AsyncStream<Void>.makeStream()
            defer { pending.continuation.finish() }
            await transport.handleTriageWrites { _, _ in
                for await _ in pending.stream {}
                throw RegistryQueryError("There are open children.")
            }
            try await host.pressAX("Complete")
            try await eventually("Disable completion during the write") {
                workWindow.triaging && host.axElement("Complete")?.value(forKey: "accessibilityEnabled") as? Bool == false
            }
            #expect(!workWindow.canUndoTriage)
            pending.continuation.finish()
            try await eventually("Show the refusal") {
                workWindow.notices.current?.text == "Complete Pair a second Mac · There are open children."
            }
            #expect(!workWindow.canUndoTriage)
            try await eventually("Re-enable completion after refusal") {
                window.layoutIfNeeded()
                return host.axElement("Complete")?.value(forKey: "accessibilityEnabled") as? Bool == true
            }
            await transport.handleTriageWrites { _, _ in }
            try await host.pressAX("Complete")
            try await eventually("Move the row into Landed without its Complete button") {
                window.layoutIfNeeded()
                return workWindow.canUndoTriage && host.axElement("Open merged") == nil && host.axElement("Complete") == nil
            }
            try await host.waitForAX(item.title)
            try await host.waitForAX(detail)
            #expect(workWindow.restoringVisit.target == target)
            #expect(WorkAction.undo.perform(workWindow))
            try await host.waitForAX("Open merged")
            try await host.waitForAX("Complete")
            let writes = await transport.triageWrites
            #expect(writes.map(\.action) == ["complete", "reopen"])
            #expect(writes.map(\.work) == [item.workId, item.workId])
            #expect(workWindow.restoringVisit.target == target)
            #expect(await transport.reviewReads.isEmpty)
        }
    }

    @Test func reopenedWorkReturnsToOpenMergedAcrossReloadsAndOutsideReopens() async throws {
        try await WorkWindowSnapshotFixture.use(stage: .review) { fixture in
            let workWindow = try #require(fixture.page)
            let store = workWindow.store
            let transport = try #require(store.transport as? WorkFixtureTransport)
            let sample = try mergePage(.mixed)
            let item = try #require(sample.landed.first)
            let wave = try #require(item.parentId)
            let closed = try mergePage(.afterCompletion)
            let reads = Mutex(0)
            await transport.onReview { _, _, _ in
                reads.withLock { $0 += 1; return $0 == 1 ? sample : closed }
            }
            workWindow.navigate(to: .init(place: .work(wave), target: .review))
            let (window, host) = Self.reviewWindow(workWindow, width: 640)
            defer { window.contentView = nil }

            try await host.pressAX("Complete")
            try await eventually("Remove the completed Work from the open list and Review group") {
                window.layoutIfNeeded()
                return store.projection.work(item.workId) == nil && host.axElement("Open merged") == nil
            }
            try await transport.setWorkEnded(item.workId, ended: false)
            try await host.waitForAX("Open merged")
            let button = try await host.waitForAX("Complete")
            #expect(button.value(forKey: "accessibilityEnabled") as? Bool == true)

            let other = store.window(for: WorkWindowID())
            await other.triage(.complete, works: [item.workId])
            try await eventually("Reflect completion from another window") {
                window.layoutIfNeeded()
                return host.axElement("Open merged") == nil && host.axElement("Complete") == nil
            }
            #expect(reads.withLock { $0 } == 1)

            let task = try #require(sample.pages.first?.workId)
            let stop = try #require(store.projection.answeringCheckpoint(for: task))
            _ = try await transport.reply("keep", to: stop, requestID: UUID().uuidString)
            try await host.waitForAX(try #require(closed.landed.first?.title))
            #expect(host.axElement("Open merged") == nil)
            #expect(WorkAction.undo.perform(other))
            try await host.waitForAX("Open merged")
            try await eventually("Re-enable Complete after undo") {
                window.layoutIfNeeded()
                return host.axElement("Complete")?.value(forKey: "accessibilityEnabled") as? Bool == true
            }
            #expect(reads.withLock { $0 } == 2)
            #expect(await transport.reviewReads.isEmpty)
        }
    }

    @Test func confirmedChangesStandUntilTheWorkListCatchesUp() async throws {
        try await WorkWindowSnapshotFixture.use(stage: .review) { fixture in
            let window = try #require(fixture.page)
            let store = window.store
            let transport = try #require(store.transport as? WorkFixtureTransport)
            let list = try #require(await transport.snapshot().work)
            let revision = try #require(list.revisions.domains["planning"])
            let id = try #require(list.works.last?.id)
            #expect(store.ended(id) == false)
            store.confirm(id, ended: true, at: Revisions(["planning": revision + 1]))
            #expect(store.ended(id) == true)
            try await transport.setWorkEnded(id, ended: true)
            try await eventually("Hide completed Work") { store.projection.work(id) == nil }
            #expect(store.ended(id) == true)
            window.state.sidebarFilter.run = .done
            try await eventually("Show completed Work") { store.projection.work(id)?.ended != nil }
            #expect(store.ended(id) == true)
            window.state.sidebarFilter.run = .all
            try await eventually("Hide Done again") { store.projection.work(id) == nil }
            #expect(store.ended(id) == true)

            store.confirm(id, ended: false, at: Revisions(["planning": revision + 2]))
            #expect(store.ended(id) == false)
            try await transport.setWorkEnded(id, ended: false)
            try await eventually("Publish the reopen") { store.projection.work(id) != nil }
            #expect(store.ended(id) == false)
            try await transport.setWorkEnded(id, ended: true)
            try await eventually("Forget the reopen after outside completion") { store.ended(id) == nil }
            store.confirm(id, ended: true, at: nil)
            #expect(store.ended(id) == true)
            try await transport.setWorkEnded(id, ended: false)
            try await eventually("Prefer the list to an unversioned confirmation") { store.ended(id) == false }
        }
    }

    @Test func completingTheCursorKeepsDetailAndDoesNotSkipNewerLandings() async throws {
        try await WorkWindowSnapshotFixture.use(stage: .review) { fixture in
            let workWindow = try #require(fixture.page)
            let transport = try #require(workWindow.store.transport as? WorkFixtureTransport)
            let sample = try mergePage(.openOnly)
            let item = try #require(sample.landed.first)
            let wave = try #require(item.parentId)
            await transport.onReview { _, _, _ in sample }
            workWindow.navigate(to: .init(place: .work(wave), target: .landed(work: item.workId)))
            let (window, host) = Self.reviewWindow(workWindow, width: 920)
            defer { window.contentView = nil }
            try await host.pressAX("Complete")
            try await eventually("Hold back older Work") {
                workWindow.canUndoTriage && host.axElement("Open merged") == nil
            }
            try await host.waitForAX(try #require(item.body))
            #expect(host.axElement("Landed") == nil)
            let earlier = try WorkFixtureTransport.reviewWindow { $0["landed_next"] = NSNull() }
            await transport.onReview { _, after, _ in
                #expect(after == nil)
                return earlier
            }
            try await host.pressAX("Show earlier")
            try await host.waitForAX("Keep run history")
            try await host.waitForAX(item.title)
            try await host.waitForAX(try #require(item.body))
            #expect(workWindow.restoringVisit.target == .landed(work: item.workId))
        }
    }

    @Test func openOnlyPageStillOffersEarlierAndDisablesCompletionOffline() async throws {
        try await WorkWindowSnapshotFixture.use(stage: .review) { fixture in
            let workWindow = try #require(fixture.page)
            let store = workWindow.store
            let transport = try #require(store.transport as? WorkFixtureTransport)
            let sample = try mergePage(.openOnly)
            let wave = try #require(sample.landed.first?.parentId)
            await transport.onReview { _, _, _ in sample }
            workWindow.navigate(to: .init(place: .work(wave), target: .review))
            let (window, host) = Self.reviewWindow(workWindow, width: 640)
            defer { window.contentView = nil }
            try await host.waitForAX("Show earlier")
            try await host.waitForAX("Open merged")
            let button = try await host.waitForAX("Complete")
            #expect(button.value(forKey: "accessibilityEnabled") as? Bool == true)
            #expect(host.axElement("Landed") == nil)
            for machine in store.machines.keys { await transport.disconnect(machine) }
            try await eventually("Offline Work cannot be completed") {
                store.machines.values.allSatisfy { !$0.stateReach.isLive }
                    && host.axElement("Complete")?.value(forKey: "accessibilityEnabled") as? Bool == false
            }
        }
    }

    @Test func followUpKeepsTheNoteAndFallsBackToTheRepositoryWithoutStartingARun() throws {
        let sample = try WorkFixtureTransport.reviewWindow { fields in
            var row = try #require((fields["landed"] as? [Fields])?.first)
            row["parent_id"] = NSNull()
            fields["landed"] = [row]
        }
        let row = try #require(sample.landed.first)
        let item = ReviewLanding(row: row, parent: nil, proofMachine: nil, mergeCommit: nil, retainedPages: [], followUps: sample.followUps)
        #expect(item.followUps.map(\.label) == ["Follow-up filed", "Reverted by #43"])
        #expect(FollowUpSubmission(item: item, kind: .followUp, note: " \n", id: "a") == nil)
        let submission = try #require(FollowUpSubmission(item: item, kind: .followUp, note: " Keep logs ", id: "a"))
        #expect(submission.write == .workCreate(
            creationID: "a", parent: row.repositoryId, title: nil,
            request: "Keep logs\n\nFollow up on #42 (\(row.url)).", flow: nil, session: nil, run: false,
            follows: WorkFollows(workId: row.workId, kind: .followUp)))
        let revert = try #require(FollowUpSubmission(item: item, kind: .revert, note: "Lost logs", id: "b"))
        guard case .workCreate(_, _, _, let brief?, _, _, true, _) = revert.write else {
            Issue.record("Missing revert brief")
            return
        }
        #expect(brief.contains("Lost logs"))
        #expect(brief.contains(row.url))
        #expect(brief.contains("Look up the merge commit"))
    }

    @Test(arguments: [
        ("https://github.com/team/repo/pull/42", true),
        ("https://user@github.com/team/repo/pull/42", false),
        ("mailto:team@example.com", false),
        ("file:///tmp/test", false),
    ])
    func landedLinksKeepTheHeaderSeparateFromTheSummary(pr: String, valid: Bool) async throws {
        let sample = try WorkFixtureTransport.reviewWindow { fields in
            var row = try #require((fields["landed"] as? [Fields])?.first)
            row["url"] = pr
            row["body"] = "[Guide](https://example.org/guide) [Invalid](https://user@example.org)"
            fields["landed"] = [row]
        }
        let row = try #require(sample.landed.first)
        let item = ReviewLanding(row: row, parent: nil, proofMachine: nil, mergeCommit: nil, retainedPages: [], followUps: [])
        var opened: [TerminalHyperlink] = []
        var direct: [URL] = []
        let view = LandedDetail(item: item, machineName: { $0 }, select: { _ in },
                                readPr: { throw CancellationError() }, proof: { throw CancellationError() },
                                openLink: { opened.append($0) }, open: { _ in }, file: { _ in })
            .environment(\.openURL, OpenURLAction { direct.append($0); return .handled })
        let (window, host) = CompanionFixture.mount(view)
        defer { window.contentView = nil }
        try await host.waitForAX("Guide Invalid")
        let content = try view.inspect()
        let summary = try content.find(MarkdownBlocks.self)
        let text = try summary.find(text: "Guide Invalid").attributedString()
        let tap = try summary.environment(\.openURL)
        for url in text.runs.compactMap(\.link) { tap(url) }
        let guide = try #require(URL(string: "https://example.org/guide"))
        #expect(opened == [.web(guide), .refused("Invalid web link.")])
        #expect(direct.isEmpty)

        guard valid else {
            #expect(content.findAll(ViewType.Link.self).isEmpty)
            #expect(host.axElement(item.metadata.joined(separator: ", ")) != nil)
            return
        }
        let header = try content.find(ViewType.Link.self)
        let openPR = try header.environment(\.openURL)
        openPR(try header.url())
        #expect(direct.map(\.absoluteString) == [pr])
    }

    @Test func olderLandingReadsRemoteProofAndCreatesOnlyAfterConfirmation() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            let store = workWindow.store
            let transport = try #require(store.transport as? WorkFixtureTransport)
            let peer = try #require(store.machines.keys.first { $0 != store.localMachineId })
            let first = try WorkFixtureTransport.reviewWindow()
            let wave = try #require(first.landed.first?.parentId)
            let older = try #require(first.pages.first?.workId)
            @MainActor func second(_ remote: Bool) throws -> WorkReview {
                try WorkFixtureTransport.reviewWindow { fields in
                    var row = try #require((fields["landed"] as? [Fields])?.first)
                    row["work_id"] = older.rawValue
                    row["title"] = "Older landing"
                    if remote {
                        row["body"] = "Details from the other Mac."
                        row["merge_commit"] = "abcd1234"
                    }
                    fields["landed"] = [row]
                    fields["follow_ups"] = []
                    fields["landed_next"] = NSNull()
                }
            }
            let local = try second(false)
            let remote = try second(true)
            await transport.onReview { _, after, machine in
                if after == nil { return first }
                return machine == peer ? remote : local
            }
            workWindow.navigate(to: .init(place: .work(wave), target: .review))
            let (window, host) = Self.reviewWindow(workWindow, width: 640)
            defer { window.contentView = nil }
            try await host.pressAX("Show earlier")
            try await host.pressAX("Older landing")
            try await host.waitForAX("Details from the other Mac.")
            #expect(await transport.reviewReads.isEmpty)
            try await host.pressAX("File follow-up")
            try await host.waitForAX("File Work")
            try await host.pressAX("Cancel")
            try await host.pressAX("Revert…")
            try await host.pressAX("Cancel")
            try await host.pressAX("Revert…")
            try await host.waitForAX("Open revert PR")
            #expect(await transport.submissions.isEmpty)
            let proof = try #require(await transport.proofReads.last)
            #expect(proof.work == older)
            #expect(proof.machine == peer)
            await transport.onFollowUp { _ in throw RegistryQueryError("Connection lost") }
            try await host.pressAX("Open revert PR")
            try await host.waitForAX("Connection lost")
            let data = try loadFixtureData("task_create_receipt.json")
            let receipt = try #require(JSONDecoder().decode([TaskCreateReceipt].self, from: data).first)
            await transport.onFollowUp { _ in receipt }
            try await host.pressAX("Open revert PR")
            try await host.waitForAX("Revert opened · \(receipt.task.title)")
            #expect(workWindow.state.expandedWork?.contains(wave) == true)
            #expect(workWindow.restoringVisit.target == .landed(work: older))
            let writes = await transport.submissions
            #expect(writes.count == 2)
            let sent = try #require(writes.first)
            #expect(writes.last?.write == sent.write)
            guard case .workCreate(let id, let parent, _, let brief?, nil, nil, true, let link) = sent.write else {
                Issue.record("Expected a revert Run")
                return
            }
            #expect(id == sent.id)
            #expect(parent == wave)
            #expect(link == WorkFollows(workId: older, kind: .revert))
            #expect(brief.contains("abcd1234"))
            #expect(brief.contains("https://example.com/studio/pull/42"))
            try await host.pressAX("All 4")
            try await host.waitForAX("Older landing")
        }
    }

    @Test func retainedPageReturnsToLandingAndRetrySuppliesRevertCommit() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            let store = workWindow.store
            let transport = try #require(store.transport as? WorkFixtureTransport)
            let local = try #require(store.localMachineId)
            let peer = try #require(store.machines.keys.first { $0 != local })
            let sample = try WorkFixtureTransport.reviewWindow { $0["pages"] = [] }
            await transport.onReview { _, _, _ in sample }
            let row = try #require(sample.landed.first)
            let onlyLandings = await store.review(row.repositoryId, after: nil, checkpoints: [])
            #expect(onlyLandings.landed.first?.id == row.workId)
            #expect(onlyLandings.selection(.review, wide: true) == nil)
            #expect(row.summary(using: .empty) == row.brief)
            #expect(row.summary(using: .unavailable(reason: "Offline")) == row.brief)
            let wave = try #require(row.parentId)
            let data = try loadFixtureData("contract_work_review_pr.json")
            let prs = try JSONDecoder().decode([LandedPr].self, from: data)
            await transport.setReviewPr(prs[2])
            workWindow.navigate(to: .init(place: .work(wave), target: .review))
            let (window, host) = Self.reviewWindow(workWindow, width: 640)
            defer { window.contentView = nil }
            try await host.pressAX(row.title)
            try await host.waitForAX("Offline")
            try await host.waitForAX("Preserve earlier runs.")
            let read = ServedRead.workReviewPr(work: row.workId, machine: local)
            #expect(await transport.reviewReads == [read])
            let path = ".lf/scratch/qa.html"
            try await host.pressAX("\(path) · \(store.machineName(peer))")
            try await host.waitForAX("Back to landed Work")
            #expect(workWindow.restoringVisit.target == .retainedPage(machineId: peer, work: row.workId, path: path))
            let web = try await host.waitForReviewPage()
            for href in ["file:///tmp/notes.txt", "tech-map.html#node:work"] {
                workWindow.notices.dismiss()
                try await web.clickLink(href)
                try await eventually("retained page refuses \(href)") {
                    workWindow.notices.current?.text == ReviewLanding.filesUnavailable
                }
            }
            try await host.pressAX("Back to landed Work")
            try await host.waitForAX("Offline")
            #expect(await transport.reviewReads == [read, .workReviewPage(work: row.workId, path: path, machine: peer), read])
            await transport.setReviewPr(prs[0])
            try await host.pressAX("Retry")
            try await host.waitForAX("Summary")
            try await host.pressAX("Revert…")
            try await host.pressAX("Open revert PR")
            try await host.waitForAX("Could not confirm creation")
            let sent = try #require(await transport.submissions.first)
            guard case .workCreate(_, _, _, let brief?, _, _, true, _) = sent.write else {
                Issue.record("Missing revert request")
                return
            }
            #expect(brief.contains("Merge commit abc."))
        }
    }

    private static func reviewWindow(_ workWindow: WorkWindow, width: CGFloat) -> (NSWindow, NSView) {
        CompanionFixture.mount(WorkDetailView(window: workWindow, selection: workWindow.canvas), width: width, height: 720)
    }

    private typealias Fields = [String: Any]
}

private extension WKWebView {
    func clickLink(_ href: String) async throws {
        _ = try await callAsyncJavaScript("""
            const link = document.createElement("a");
            link.setAttribute("href", href);
            document.body.appendChild(link);
            link.click();
            """, arguments: ["href": href], in: nil, contentWorld: .page)
    }
}
#endif
