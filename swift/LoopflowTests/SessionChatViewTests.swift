import LoopflowDesign
import AppKit
import SwiftUI
import Testing
import UniformTypeIdentifiers
import ViewInspector
@testable import Loopflow

@MainActor
struct SessionChatViewTests {
    @Test func interactiveComposerShowsTheAgentAndDisablesThePickerOffline() throws {
        let model = SessionChatModel()
        let actions = SessionChatActions(steer: { _, _, _ in throw CancellationError() },
                                         loadEarlier: {}, loadMore: { _ in }, retry: {}, openPullRequest: { _ in }, openLink: { _ in },
                                         modelSwitcher: ("mac", { _ in throw CancellationError() },
                                                          { _, _ in throw CancellationError() }))
        let identifier = "harness-model-switcher"
        let interactive = TranscriptSession(interactive: true, title: "", skill: nil, endedAt: nil,
                                            agent: .piOpus, modelSwitch: .liveModelSwitch)
        let connected = try SessionChatView(model: model, actions: actions, session: interactive).inspect()
        let control = try connected.find(viewWithAccessibilityIdentifier: identifier)
        _ = try control.find(text: "anthropic/opus")
        #expect(!control.isDisabled())
        let offline = try SessionChatView(model: model, actions: actions, session: interactive, link: .away).inspect()
        #expect(try offline.find(viewWithAccessibilityIdentifier: identifier).isDisabled())
        let headless = TranscriptSession(interactive: false, title: "", skill: nil, endedAt: nil,
            agent: nil, modelSwitch: nil)
        let worker = try SessionChatView(model: model, actions: actions, session: headless).inspect()
        #expect(throws: InspectionError.self) { try worker.find(viewWithAccessibilityIdentifier: identifier) }
    }

    @Test func sessionLiveTailPacesOnlyGrowthAndRespectsReduceMotion() {
        #expect(ChatLiveTailRow.revealStart("Streaming", after: "", shown: nil, reduceMotion: false) == nil)
        #expect(ChatLiveTailRow.revealStart("Streaming", after: "Stream", shown: "Strea", reduceMotion: false) == 5)
        #expect(ChatLiveTailRow.revealStart("Streaming", after: "Stream", shown: "Strea", reduceMotion: true) == nil)
        #expect(ChatLiveTailRow.revealStart("Stream", after: "Streaming", shown: "Streami", reduceMotion: false) == nil)
        #expect(ChatLiveTailRow.revealStart("Repaint", after: "Stream", shown: "Strea", reduceMotion: false) == nil)
    }

    @Test func sessionLiveTailIsInsideTheTranscriptAndFollowsTheRunningTurn() throws {
        let model = SessionChatModel()
        let session = TranscriptSession(interactive: true, title: "Chat", skill: nil, endedAt: nil,
            agent: nil, modelSwitch: nil)
        let reply = item(1, .message(body: ChatText("Committed prose")))
        let reading = Reading.available(ChatTranscript(source: .read, session: session, turns: [turn([reply], state: .running)]))
        model.apply(reading)
        model.liveTail = ["Unflushed prose"]
        let view = SessionChatView(model: model, actions: actions())
        let transcript = try view.inspect().find(ViewType.ScrollView.self)
        _ = try transcript.find(ChatLiveTailRow.self)
        _ = try transcript.find(text: "Committed prose")
        #expect(model.timeline.rows.map(\.id) == [.item(reply.key)])
        _ = try ChatLiveTailToggle(model: model).inspect().find(ViewType.Toggle.self)

        model.apply(reading.failed(.machine("Machine unavailable")))
        #expect(try view.inspect().findAll(ChatLiveTailRow.self).isEmpty)
        model.apply(.available(ChatTranscript(source: .read, session: session, turns: [turn([reply])])))
        #expect(try view.inspect().findAll(ChatLiveTailRow.self).isEmpty)
    }

    @Test(arguments: [false, true])
    func savedPlacePaintsTheReaderInsteadOfTheTailUnlessANewerHandoffWins(newerHandoff: Bool) async throws {
        let model = SessionChatModel()
        let rows = (1...45).map { item($0, .message(body: ChatText("Message \($0)"))) }
        let place = rows[12].key, remotePlace = rows[26].key
        model.restoreReadingPlace(place, savedAt: Date(timeIntervalSince1970: 100)) { _ in }
        model.pendingRestore?.viewport = .init(target: .row(.item(rows[8].key)), deltaY: 12)
        let handoff = try JSONDecoder().decode(SessionReadingHandoff.self, from: JSONSerialization.data(withJSONObject: [
            "from": ["id": "phone", "device": "iPhone"],
            "last_read_key": JSONSerialization.jsonObject(with: JSONEncoder().encode(remotePlace)),
            "handed_off_at": newerHandoff ? 101_000 : 99_000,
        ]))
        model.applyReadingHandoff(handoff, follow: true)
        #expect(model.pendingRestore?.viewport?.deltaY == (newerHandoff ? nil : 12))
        let window = host(SessionChatView(model: model, actions: actions()))
        defer { window.contentView = nil }
        model.apply(.available(ChatTranscript(source: .read, turns: rows.map { turn([$0]) })))
        let expected = newerHandoff ? remotePlace : place
        try await settle(window, "saved reading place") {
            model.continuityScrollTarget == nil && model.lastSeenKey == expected
                && model.lastVisibleKey != rows.last?.key && model.lastVisibleKey != nil
        }
        #expect(!model.isFollowingLatest)
    }

    private func messageIsVisible(_ text: String, in scroll: NSScrollView) -> Bool {
        let clip = scroll.contentView
        return descendants(clip, NSTextField.self).contains {
            $0.stringValue == text && !$0.visibleRect.isEmpty && clip.bounds.intersects($0.convert($0.bounds, to: clip))
        }
    }

    fileprivate struct ChatMount: View {
        @Observable final class Mode {
            var chatID: Int? = 0
        }

        let mode: Mode
        let model: SessionChatModel
        let actions: SessionChatActions
        var session: TranscriptSession?
        var windowID: UUID?

        var body: some View {
            if let id = mode.chatID {
                SessionChatView(model: model, actions: actions, windowID: windowID, session: session).id(id)
            } else {
                Color.clear
            }
        }
    }

    @Test func loadedChatRemount() throws {
        let model = SessionChatModel()
        let mode = ChatMount.Mode()
        mode.chatID = nil
        let window = host(ChatMount(mode: mode, model: model, actions: actions()))
        defer { window.contentView = nil }

        func mount(_ latest: String) throws -> NSTextView {
            let items = (0..<80).map { index in
                ChatItem(key: .init(sourceGen: "desktop-benchmark", recordLocator: "\(index)", partOrdinal: 0),
                         content: .message(body: ChatText(index == 79 ? latest : "Transcript row \(index)")))
            }
            let turn = ChatTurn(key: items.first?.key, conversation: .init(harness: "codex", agentSessionID: "session_work_fixture"),
                                state: .ended, items: items)
            model.apply(.available(ChatTranscript(source: .read, turns: [turn])))
            model.lastVisibleKey = nil
            _ = window.measureFrame { mode.chatID = 0 }
            let scroll = try #require(model.transcriptScroll.scrollView(in: window))
            #expect(messageIsVisible(latest, in: scroll))
            #expect(model.lastVisibleKey == items.last?.key)
            return try #require(descendants(window.contentView, NSTextView.self).first {
                SessionChatModel.isComposerResponder($0) && $0.isEditable && !$0.visibleRect.isEmpty
            })
        }

        let draft = "Compare the two replies"
        let editor = try mount("Transcript row 79")
        editor.insertText(draft, replacementRange: editor.selectedRange())
        _ = window.measureFrame { mode.chatID = nil }
        #expect(model.transcriptScroll.scrollView(in: window) == nil)

        // The tail can change without changing its key while Terminal is open.
        let restored = try mount("Transcript row 79 — updated")
        #expect(restored.string == draft)
        #expect(model.isFollowingLatest)
        #expect(model.continuityScrollTarget == nil)
    }

    @Test func failedDiffRefreshKeepsThePreviousCardUntilRetry() async throws {
        let model = SessionChatModel()
        let original = turn([item(1, .message(body: ChatText("First change")))])
        let newer = turn([item(2, .message(body: ChatText("Next change")))])
        let diff = try turnDiffInterval(at: 10, turn: original.key)
        let next = try turnDiffInterval(at: 20, turn: newer.key, reason: "Missing checkout")
        var reads = 0
        let actions = actions(readTurnDiffs: {
            reads += 1
            if reads == 1 { return [diff] }
            if reads == 2 { throw RegistryQueryError("Reconnect to the Machine.", machine: "transport: EOF") }
            return [diff, next]
        })
        model.apply(.available(ChatTranscript(source: .read, turns: [original])))
        let window = host(SessionChatView(model: model, actions: actions, session: endedSession))
        defer { window.contentView = nil }
        let label = ChatTurnDiffCard.summary(diff)
        try await settle(window, "original checkout changes") { element(label, in: window) != nil }
        model.apply(.available(ChatTranscript(source: .read, turns: [original, newer])))
        let retry = "Retry checkout snapshots"
        try await settle(window, "failed checkout refresh") { element(retry, in: window) != nil }
        #expect(element(label, in: window) != nil)
        #expect(element("Could not read checkout snapshots.", in: window) != nil)
        #expect(element("Reconnect to the Machine.", in: window) != nil)
        #expect(element("transport: EOF", in: window) != nil)
        try press(retry, in: window)
        try await settle(window, "both snapshots after retry") {
            element(label, in: window) != nil && element(ChatTurnDiffCard.summary(next), in: window) != nil
                && element(retry, in: window) == nil
        }
    }

    @Test func checkoutOnlyChatRendersBeforeRefreshAndRetriesAFailedPatchOnRemount() async throws {
        let model = SessionChatModel()
        let interval = try turnDiffInterval(at: 10)
        let session = TranscriptSession(interactive: false, title: "", skill: nil, endedAt: nil,
                                        agent: nil, modelSwitch: nil)
        model.apply(turnDiffs: .available([interval]))
        let label = ChatTurnDiffCard.summary(interval)
        var reads = 0
        let actions = actions(readPatch: { _, _ in
            reads += 1
            if reads == 1 { throw URLError(.networkConnectionLost) }
            return checkoutPatch(lines: 1)
        })
        func chat() -> SessionChatView { SessionChatView(model: model, actions: actions, session: session) }
        _ = try chat().inspect().find(text: label)
        model.apply(.available(ChatTranscript(source: .read, session: session)))
        _ = try chat().inspect().find(text: label)
        let first = host(chat())
        defer { first.contentView = nil }
        try await settle(first, "checkout card without messages") { element(label, in: first) != nil }
        try press(label, in: first)
        try await settle(first, "failed patch") { element("Retry patch", in: first) != nil }
        first.contentView = nil

        let second = host(chat())
        defer { second.contentView = nil }
        try await settle(second, "patch after reconnect") { element("main.swift", in: second) != nil }
        #expect(reads == 2)
        #expect(element("Retry patch", in: second) == nil)
    }

    @Test func joiningAnOpenDiffKeepsItsLoadedPatch() async throws {
        let model = SessionChatModel()
        let first = turn([item(1, .message(body: ChatText("First change")))])
        let next = turn([item(2, .message(body: ChatText("Next change")))])
        let unjoined = try turnDiffInterval(at: 10)
        let joined = try turnDiffInterval(at: 10, turn: first.key)
        let skipped = try turnDiffInterval(at: 20, turn: next.key, reason: "Missing checkout")
        var patchReads = 0
        let actions = actions(readTurnDiffs: {
            model.latestKey == next.key ? [joined, skipped] : [unjoined]
        }, readPatch: { _, _ in
            patchReads += 1
            return checkoutPatch(lines: 1)
        })
        model.apply(.available(ChatTranscript(source: .read, turns: [first])))
        let window = host(SessionChatView(model: model, actions: actions, session: endedSession))
        defer { window.contentView = nil }
        let label = ChatTurnDiffCard.summary(unjoined)
        try await settle(window, "unjoined checkout changes") { element(label, in: window) != nil }
        try press(label, in: window)
        try await settle(window, "loaded patch") { element("main.swift", in: window) != nil }

        model.apply(.available(ChatTranscript(source: .read, turns: [first, next])))
        try await settle(window, "joined patch and next snapshot") {
            element(ChatTurnDiffCard.summary(skipped), in: window) != nil && element("main.swift", in: window) != nil
        }
        #expect(patchReads == 1)
    }

    // Remount with the patch far above the tail and with it near the bottom.
    @Test(arguments: [80, 16], [false, true])
    func findAndFocusReturnFromInsideAnExpandedDiff(rowCount: Int, viaTerminal: Bool) async throws {
        let model = SessionChatModel()
        var saved: ChatItemKey?
        model.restoreReadingPlace(nil, savedAt: .distantPast) { saved = $0 }
        let passage = "A unique passage before the patch"
        let rows = (0..<rowCount).map { index in
            let detail = index.isMultiple(of: 4) ? "\n\nMore context" : ""
            return item(index, .message(body: ChatText(index == 10 ? passage : "Message \(index)\(detail)")))
        }
        let interval = try turnDiffInterval(at: 10, turn: rows[10].key)
        model.apply(.available(ChatTranscript(source: .read, turns: rows.map { turn([$0]) })))
        // Lay out the loaded patch before Find sets the reading position.
        model.apply(turnDiffs: .available([interval]))
        model.toggleExpanded(interval.id)
        model.apply(.available(.init(checkoutPatch(lines: 80), before: "base", after: "head")), for: interval.id)
        var patchReads = 0
        let readPatch: ChatTurnDiffCard.ReadPatch = { _, _ in
            patchReads += 1
            return checkoutPatch(lines: 80)
        }
        let mode = ChatMount.Mode()
        let window = host(ChatMount(mode: mode, model: model, actions: actions(readPatch: readPatch), session: endedSession))
        defer { window.contentView = nil }
        let scroll = try #require(model.transcriptScroll.scrollView(in: window))
        try await settle(window, "the first transcript layout") { model.transcriptScroll.viewport(in: scroll) != nil }
        func findPassage() async throws {
            model.openFind()
            model.queryFind(passage)
            try await settle(window, "Find scrolls to the passage above the patch", showing: {
                "clip \(scroll.contentView.bounds), visible \(String(describing: model.lastVisibleKey))"
            }) {
                model.find?.current?.key == rows[10].key && messageIsVisible(passage, in: scroll)
                    && model.lastVisibleKey == rows[10].key
            }
            model.closeFind()
        }
        try await findPassage()
        func scrollIntoPatch() async throws {
            try #require(model.scrollTranscript(for: .pageDown, in: window))
            try await settle(window, "only the expanded patch in the viewport", showing: {
                "clip \(scroll.contentView.bounds), visible \(String(describing: model.lastVisibleKey)), saved \(String(describing: saved))"
            }) {
                !messageIsVisible(passage, in: scroll) && model.lastVisibleKey == nil
            }
            #expect(saved == rows[10].key)
        }
        try await scrollIntoPatch()
        try await findPassage()
        try await scrollIntoPatch()
        model.focusTurn(-1)
        model.focusTurn(10 - (rows.count - 1))
        try await settle(window, "keyboard focus returns to the passage") {
            model.focusedTurn == rows[10].key && messageIsVisible(passage, in: scroll)
                && model.lastVisibleKey == rows[10].key
        }
        try await scrollIntoPatch()
        // Lazy layout can change the document origin. Compare the actual ink
        // against the top of the clip on each side of the round trip.
        func lineOffset(in window: NSWindow) -> CGFloat? {
            guard let clip = model.transcriptScroll.scrollView(in: window)?.contentView,
                  let line = element("let value30 = 30", in: window),
                  let frame = line.value(forKey: "accessibilityFrame") as? NSValue else { return nil }
            let viewport = window.convertToScreen(clip.convert(clip.bounds, to: nil))
            guard viewport.intersects(frame.rectValue) else { return nil }
            return viewport.maxY - frame.rectValue.maxY
        }
        let original = try #require(lineOffset(in: window))
        if viaTerminal { model.enteredTerminal(offset: 12, atBottom: false) }
        _ = window.measureFrame { mode.chatID = nil }
        try #require(model.pendingRestore?.viewport?.target == .diff(interval.id))
        if viaTerminal { model.returnToChat(offset: 12, atBottom: false) { nil } }
        var refresh: CheckedContinuation<[SessionTurnDiff], Never>?
        defer { refresh?.resume(returning: [interval]) }
        let actions = actions(readTurnDiffs: {
            await withCheckedContinuation { refresh = $0 }
        }, readPatch: readPatch)
        let restored = host(SessionChatView(model: model, actions: actions, session: endedSession))
        defer { restored.contentView = nil }
        try await settle(restored, "same diff line while checkout snapshots reload", showing: {
            "Expected \(original), got \(String(describing: lineOffset(in: restored)))"
        }) {
            guard refresh != nil, model.pendingRestore == nil, let offset = lineOffset(in: restored) else { return false }
            return abs(offset - original) <= 0.5
        }
        let reader = try #require(model.transcriptScroll.scrollView(in: restored))
        #expect(!messageIsVisible(passage, in: reader))
        #expect(model.lastSeenKey == rows[10].key)
        #expect(patchReads == 0)
        try #require(model.scrollTranscript(for: .pageDown, in: restored))
        try await settle(restored, "paging away from the restored line") {
            lineOffset(in: restored) == nil
        }
    }

    @Test(arguments: [true, false])
    func restoringPastTheEndOfAShorterCardFallsBackToThePassageOnlyIfRemoved(removed: Bool) async throws {
        let model = SessionChatModel()
        let rows = (0..<60).map { item($0, .message(body: ChatText("Message \($0)"))) }
        let interval = try turnDiffInterval(at: 10, turn: rows[25].key)
        model.apply(.available(ChatTranscript(source: .read, turns: rows.map { turn([$0]) })))
        model.apply(turnDiffs: .available([interval]))
        model.toggleExpanded(interval.id)
        let snapshot = checkoutPatch(lines: 1)
        model.apply(.available(.init(snapshot, before: "base", after: "head")), for: interval.id)
        model.restoreReadingPlace(rows[25].key, savedAt: .now) { _ in }
        model.pendingRestore?.viewport = .init(target: .diff(interval.id), deltaY: 2000)
        if removed { model.apply(turnDiffs: .available([])) }
        let window = host(SessionChatView(model: model, actions: actions(readPatch: { _, _ in snapshot })))
        defer { window.contentView = nil }
        try await settle(window, "restored after the card shrank or disappeared") {
            guard model.pendingRestore == nil, let scroll = model.transcriptScroll.scrollView(in: window) else { return false }
            if removed { return messageIsVisible("Message 25", in: scroll) }
            return !messageIsVisible("Message 25", in: scroll) && messageIsVisible("Message 26", in: scroll)
        }
    }

    @Test func growingReplyFollowsLatestAndLeavesADetachedReaderInPlace() async throws {
        let model = SessionChatModel()
        let previous = (0..<48).map { item($0, .message(body: ChatText("Earlier message \($0)"))) }
        func update(_ paragraphs: Int, hasOlder: Bool) {
            let text = (1...paragraphs).map { "Streaming paragraph \($0)" }.joined(separator: "\n\n")
            let reply = item(48, .message(body: ChatText(text)))
            let history = hasOlder ? Array(previous.dropFirst(12)) : previous
            model.apply(.available(ChatTranscript(source: .read, hasOlder: hasOlder,
                                                  turns: [turn(history), turn([reply], state: .running)])))
        }
        update(1, hasOlder: true)
        let window = host(SessionChatView(model: model, actions: actions()))
        defer { window.contentView = nil }
        let scroll = try #require(model.transcriptScroll.scrollView(in: window))
        try await settle(window, "first paragraph") { messageIsVisible("Streaming paragraph 1", in: scroll) }
        update(10, hasOlder: true)
        try await settle(window, "same-key growth follows the last paragraph") {
            messageIsVisible("Streaming paragraph 10", in: scroll)
        }
        try #require(model.scrollTranscript(for: .pageUp, in: window))
        try await settle(window, "detached from the streaming reply") {
            previous.contains { $0.key == model.lastVisibleKey }
        }
        let clip = scroll.contentView
        let anchor = try #require(descendants(clip, NSTextField.self).first {
            $0.stringValue.hasPrefix("Earlier message") && clip.bounds.contains($0.convert($0.bounds, to: clip))
        })
        let passage = anchor.stringValue
        _ = window.measureFrame { update(18, hasOlder: true) }
        #expect(messageIsVisible(passage, in: scroll))
        _ = window.measureFrame { update(18, hasOlder: false) }
        #expect(messageIsVisible(passage, in: scroll))
        #expect(!model.isFollowingLatest)
        model.jumpToLatest()
        try await settle(window, "Latest after older history and streaming growth") {
            messageIsVisible("Streaming paragraph 18", in: scroll) && model.lastVisibleKey == model.latestKey
        }
    }

    enum ChatSwitch: CaseIterable {
        case removed, reidentified, interrupted, terminal, uncaptured
    }

    @Test(arguments: ChatSwitch.allCases)
    func remountingChatRestoresThePassageAndAnyCapturedOffset(_ change: ChatSwitch) async throws {
        let model = SessionChatModel()
        var reported: [ChatItemKey?] = []
        model.restoreReadingPlace(nil, savedAt: .distantPast) { reported.append($0) }
        let rows = (1...75).map { item($0, .message(body: ChatText("Reading passage \($0)"))) }
        let fullTranscript = ChatTranscript(source: .read, turns: rows.map { turn([$0]) })
        model.apply(.available(fullTranscript))
        let mode = ChatMount.Mode()
        let window = host(ChatMount(mode: mode, model: model, actions: actions()))
        defer { window.contentView = nil }
        try await settle(window, "transcript at the latest item") { model.lastVisibleKey == rows.last?.key }
        try #require(model.scrollTranscript(for: .pageUp, in: window))
        try await settle(window, "earlier reading place") {
            model.lastVisibleKey != nil && model.lastVisibleKey != rows.last?.key
                && reported.last == model.lastVisibleKey
        }
        func viewport() -> SessionChatModel.SavedViewport? {
            model.transcriptScroll.scrollView(in: window).flatMap { model.transcriptScroll.viewport(in: $0) }
        }
        let original = try #require(viewport())
        let place = try #require(model.lastVisibleKey)
        let scroll = try #require(model.transcriptScroll.scrollView(in: window))
        if change == .reidentified {
            _ = window.measureFrame { mode.chatID = 1 }
        } else {
            if change == .terminal { model.enteredTerminal(offset: 100, atBottom: true) }
            _ = window.measureFrame { mode.chatID = nil }
            try #require(model.transcriptScroll.scrollView(in: window) == nil)
            if change == .uncaptured {
                // Closing a Work window can detach the scroll view before dismantle.
                model.pendingRestore = nil
                reported.removeAll()
            } else if change == .interrupted {
                // The saved row arrives on an earlier page after this mount leaves.
                let latest = try #require(rows.last)
                let tail = ChatTranscript(source: .read, hasOlder: true, turns: [turn([latest])])
                model.apply(.available(tail))
                mode.chatID = 0
                try await settle(window, "tail page before the saved passage arrives") {
                    viewport()?.target == .row(.item(latest.key))
                }
                try #require(model.continuityScrollTarget == nil)
                _ = window.measureFrame { mode.chatID = nil }
                try #require(model.pendingRestore?.viewport?.target == original.target)
                model.apply(.available(fullTranscript))
            } else if change == .terminal {
                model.returnToChat(offset: 100, atBottom: true) {
                    Issue.record("An unchanged TUI viewport should not need a text read")
                    return nil
                }
            }
            mode.chatID = 0
        }
        if change == .uncaptured {
            let passage = "Reading passage \(place.recordLocator)"
            try await settle(window, "reopened Chat showing \(passage)", showing: {
                "Reports \(reported), viewport \(String(describing: viewport())), visible \(String(describing: model.lastVisibleKey))"
            }) {
                guard let reopened = model.transcriptScroll.scrollView(in: window) else { return false }
                return model.pendingRestore == nil && model.lastVisibleKey == place
                    && messageIsVisible(passage, in: reopened) && !messageIsVisible("Reading passage 75", in: reopened)
            }
            let reply = item(76, .message(body: ChatText("New reply")))
            _ = window.measureFrame {
                model.apply(.available(ChatTranscript(source: .read, turns: fullTranscript.turns + [turn([reply])])))
            }
            let reopened = try #require(model.transcriptScroll.scrollView(in: window))
            #expect(messageIsVisible(passage, in: reopened))
            #expect(model.lastVisibleKey == place)
            #expect(Set(reported) == [place])
        } else {
            try await settle(window, "exact detached Chat offset \(original)", showing: {
                "Restored viewport \(String(describing: viewport()))"
            }) {
                guard let current = viewport(),
                      model.transcriptScroll.scrollView(in: window) !== scroll else { return false }
                return current.target == original.target && abs(current.deltaY - original.deltaY) <= 0.5
            }
        }
        #expect(!model.isFollowingLatest)
        #expect(model.lastSeenKey == place)
    }

    @Test(arguments: [1, 3, 4])
    func secondWindowJoinsTheSharedReadingPlace(pages: Int) async throws {
        try await checkWindowJoin(pages: pages, terminalAtBottom: nil)
    }

    @Test(arguments: [false, true])
    func returningFromTerminalKeepsTheOtherWindowInPlace(atBottom: Bool) async throws {
        try await checkWindowJoin(pages: 3, terminalAtBottom: atBottom)
    }

    private func checkWindowJoin(pages: Int, terminalAtBottom: Bool?) async throws {
        let model = SessionChatModel()
        var reported: [ChatItemKey?] = []
        model.restoreReadingPlace(nil, savedAt: .distantPast) { reported.append($0) }
        let first = ChatHost(window: UUID(), showing: .chat, visible: true)
        let second = ChatHost(window: UUID(), showing: .chat, visible: true)
        let pane = UUID()
        let rows = (1...75).map { item($0, .message(body: ChatText("Reading passage \($0)"))) }
        model.apply(.available(ChatTranscript(source: .read, turns: rows.map { turn([$0]) })))
        model.hosts[UUID()] = first
        let staying = host(SessionChatView(model: model, actions: actions(), windowID: first.window))
        defer { staying.contentView = nil }
        let reader = try #require(model.transcriptScroll.scrollView(in: staying))
        try await settle(staying, "latest reply") { model.lastVisibleKey == rows.last?.key }
        let mode = ChatMount.Mode()
        if terminalAtBottom == nil { mode.chatID = nil }
        else { model.hosts[pane] = second }
        let joining = host(ChatMount(mode: mode, model: model, actions: actions(), windowID: second.window))
        defer { joining.contentView = nil }
        // At the start of the transcript a taller pane has more replies below the shared one.
        if pages == 4 { joining.setContentSize(NSSize(width: 680, height: 800)) }
        for _ in 0..<pages {
            let previous = model.lastVisibleKey
            try #require(model.scrollTranscript(for: .pageUp, in: staying))
            try await settle(staying, "earlier reply") {
                model.lastVisibleKey != nil && model.lastVisibleKey != previous
            }
        }
        let origin = reader.contentView.bounds.origin
        let place = try #require(model.lastVisibleKey)
        let passage = "Reading passage \(place.recordLocator)"
        try #require(messageIsVisible(passage, in: reader))

        reported.removeAll()
        if let terminalAtBottom {
            model.enteredTerminal(offset: 10, atBottom: false)
            model.hosts[pane] = ChatHost(window: second.window, showing: .terminal, visible: true)
            _ = joining.measureFrame { mode.chatID = nil }
            try #require(model.transcriptScroll.scrollView(in: joining) == nil)
            try #require(model.pendingRestore == nil)
            model.returnToChat(offset: 50, atBottom: terminalAtBottom, from: second.window) {
                Issue.record("Returning to another reader should skip the TUI viewport")
                return "Reading passage 10"
            }
            #expect(model.tuiEntry == nil)
            #expect(model.pendingRestore == nil)
            #expect(!model.isFollowingLatest)
        }
        model.hosts[pane] = second
        _ = joining.measureFrame { mode.chatID = 0 }
        let other = try #require(model.transcriptScroll.scrollView(in: joining))
        try await settle(joining, "second window showing \(passage)", showing: {
            "Scroll \(other.contentView.bounds), cursor \(String(describing: model.lastVisibleKey)), reports \(reported)"
        }) {
            messageIsVisible(passage, in: other) && !messageIsVisible("Reading passage 75", in: other)
        }
        _ = joining.measureFrame {}
        _ = staying.measureFrame {}
        #expect(reported.allSatisfy { $0 == place })
        #expect(reader.contentView.bounds.origin == origin)
        #expect(!model.isFollowingLatest)
        #expect(model.pendingRestore == nil)
        #expect(model.lastVisibleKey == place)

        try #require(model.scrollTranscript(for: .pageDown, in: joining))
        try await settle(joining, "the new reader can move the shared place") {
            model.lastVisibleKey != nil && model.lastVisibleKey != place
        }
        #expect(reader.contentView.bounds.origin == origin)
    }

    @Test func leavingChatKeepsTheOtherWindowInPlace() async throws {
        let model = SessionChatModel()
        let rows = (1...75).map { item($0, .message(body: ChatText("Reading passage \($0)"))) }
        model.apply(.available(ChatTranscript(source: .read, turns: rows.map { turn([$0]) })))
        let mode = ChatMount.Mode()
        let first = ChatHost(window: UUID(), showing: .chat, visible: true)
        let second = ChatHost(window: UUID(), showing: .chat, visible: true)
        let pane = UUID()
        model.hosts[pane] = first
        model.hosts[UUID()] = second
        let leaving = host(ChatMount(mode: mode, model: model, actions: actions(), windowID: first.window))
        let staying = host(SessionChatView(model: model, actions: actions(), windowID: second.window))
        defer { leaving.contentView = nil; staying.contentView = nil }
        let reader = try #require(model.transcriptScroll.scrollView(in: staying))
        try await settle(staying, "latest in the other window") { messageIsVisible("Reading passage 75", in: reader) }
        try #require(model.scrollTranscript(for: .pageUp, in: leaving))
        try await settle(leaving, "earlier reading place") {
            model.lastVisibleKey != nil && model.lastVisibleKey != model.latestKey
        }
        let origin = reader.contentView.bounds.origin
        model.hosts[pane] = nil
        _ = leaving.measureFrame { mode.chatID = nil }
        #expect(model.transcriptScroll.scrollView(in: leaving) == nil)
        #expect(model.continuityScrollTarget == nil)
        _ = staying.measureFrame {}
        #expect(reader.contentView.bounds.origin == origin)
    }

    @Test func loadingEmptyFactsAndReadFailureSayDifferentThings() throws {
        let model = SessionChatModel()
        var retries = 0
        let view = SessionChatView(model: model, actions: actions(retry: { retries += 1 }))
        _ = try view.inspect().find(text: "Reading transcript")
        for source in [ChatSource.noConversation, .read] {
            model.apply(.available(ChatTranscript(source: source)))
            model.draft = "Start here"
            let canvas = try view.inspect()
            #expect(throws: InspectionError.self) { try canvas.find(text: "No conversation yet") }
            #expect(throws: InspectionError.self) { try canvas.find(text: "No messages yet") }
            _ = try canvas.find(ViewType.ScrollView.self)
            #expect(!(try canvas.find(button: "Send").isDisabled()))
        }
        model.apply(.available(ChatTranscript(source: .factsOnly(reason: "Source expired", turnCount: 7))))
        _ = try view.inspect().find(text: "7 recorded turns")
        _ = try view.inspect().find(text: "Source expired")

        let unreadable = SessionChatModel()
        unreadable.draft = "check the queue"
        unreadable.apply(.available(ChatTranscript(source: .unreadable(reason: "Transcript file busy"))))
        let error = try SessionChatView(model: unreadable, actions: actions(retry: { retries += 1 })).inspect()
        _ = try error.find(text: "Transcript unreadable")
        #expect(try error.find(text: "Transcript file busy").attributes().font() == Typography.mono)
        #expect(!(try error.find(button: "Send").isDisabled()))
        try error.find(button: "Retry").tap()
        #expect(retries == 1)
    }

    @Test func headlessChatSteersUntilEndedAndKeepsReceipts() async throws {
        let model = SessionChatModel()
        let receipt = ChatSteerReceipt(steerID: "steer-1", sentence: "Queued")
        let view = SessionChatView(
            model: model, actions: actions(steer: { body, _, _ in
                #expect(body == "Use the smaller diff")
                return receipt
            }), session: TranscriptSession(interactive: false, title: "Step title", skill: nil, endedAt: nil,
                agent: nil, modelSwitch: nil),
            waitingInTerminal: "A terminal prompt from the host"
        )
        let running = TranscriptSession(interactive: false, title: "Step title", skill: "implement", endedAt: nil,
            agent: nil, modelSwitch: nil)
        model.apply(.available(ChatTranscript(source: .noConversation, session: running)))
        model.draft = "Use the smaller diff"
        let live = try view.inspect()
        _ = try live.find(text: "No conversation yet")
        _ = try live.find(text: "Waiting for this Session to start.")
        #expect(!(try live.submitButton("Steer").isDisabled()))
        #expect(throws: InspectionError.self) { try live.find(text: "Waiting in terminal") }
        #expect(throws: InspectionError.self) { try live.find(button: "Open TUI") }

        try live.submitButton("Steer").tap()
        try await eventually("saved headless steer", timeout: .seconds(3)) {
            model.submissions.first?.state == .saved(receipt)
        }
        model.draft = "Keep this unsent draft"
        model.restoreSubmission(id: "unknown", body: "Earlier steer", state: .unconfirmed(reason: "Connection lost"))
        let ended = TranscriptSession(interactive: false, title: running.title, skill: running.skill, endedAt: UnixSeconds(rawValue: 1_000),
            agent: nil, modelSwitch: nil)
        model.apply(.available(ChatTranscript(source: .unreadable(reason: "Provider busy"), session: ended)))
        let unreadable = try view.inspect()
        _ = try unreadable.find(text: "Ended · read-only")
        _ = try unreadable.find(text: "Provider busy")
        #expect(throws: InspectionError.self) { try unreadable.find(text: "This Session ended with no recorded messages.") }
        model.apply(.available(ChatTranscript(source: .noConversation, session: ended)))
        model.apply("Already received it", forSteer: "steer-1")

        let finished = try view.inspect()
        _ = try finished.find(text: "This Session ended with no recorded messages.")
        _ = try finished.find(text: "Ended · read-only")
        _ = try finished.find(text: "Already received it")
        #expect(throws: InspectionError.self) { try finished.find(ChatComposerControls.self) }
        #expect(throws: InspectionError.self) { try finished.submitButton("Steer") }
        #expect(throws: InspectionError.self) { try finished.find(button: "Resend") }
        #expect(!model.canSubmit)
        await model.submit(using: actions().steer)
        await model.resend("unknown", using: actions().steer)
        #expect(model.draft == "Keep this unsent draft")
        #expect(model.submissions.count == 2)
        try finished.find(button: "Dismiss").tap()
        #expect(model.submissions.count == 1)

        model.apply(.available(ChatTranscript(source: .read, session: ended)))
        _ = try view.inspect().find(text: "This Session ended with no recorded messages.")
    }

    @Test func reconnectKeepsTheChatReaderAndFocusedDraft() async throws {
        let model = SessionChatModel()
        let rows = (1...75).map { item($0, .message(body: ChatText("Reading passage \($0)"))) }
        let reading = Reading.available(ChatTranscript(source: .read, turns: rows.map { turn([$0]) }))
        model.apply(reading, receivedAt: .now)
        model.cite("Reading passage 1", source: rows[0].key)
        model.draft = "Check @Sources/Transport.swift"
        let window = host(SessionChatView(model: model, actions: actions()))
        defer { window.contentView = nil }
        try await settle(window, "live tail") { model.lastVisibleKey == rows.last?.key }
        let editor = try #require(descendants(window.contentView, NSTextView.self).first {
            SessionChatModel.isComposerResponder($0) && $0.isEditable
        })
        try #require(window.makeFirstResponder(editor))
        try #require(model.scrollTranscript(for: .pageUp, in: window))
        try await settle(window, "reading earlier rows") {
            model.lastVisibleKey != nil && model.lastVisibleKey != rows.last?.key
        }
        let scroll = try #require(model.transcriptScroll.scrollView(in: window))
        let offset = scroll.contentView.bounds.origin
        let revision = model.timelineRevision
        for frame in [reading.failed(.machine("Offline")), reading] {
            _ = window.measureFrame { model.apply(frame, receivedAt: frame.current == nil ? nil : .now) }
            #expect(model.timelineRevision == revision)
            #expect(scroll.contentView.bounds.origin == offset)
            #expect(window.firstResponder === editor)
            #expect(model.composerDraft.attachments == [.quote(text: "Reading passage 1", source: rows[0].key)])
            if frame.failure != nil {
                editor.insertText(" again", replacementRange: NSRange(location: editor.string.utf16.count, length: 0))
            }
            #expect(model.draft == "Check @Sources/Transport.swift again")
        }
    }

    @Test func staleReadingRetainsRowsAndDraftButCannotSteer() throws {
        let model = SessionChatModel()
        model.draft = "keep this draft"
        let reply = item(1, .message(body: ChatText("Last good reply")))
        let receiptTime = Date(timeIntervalSince1970: 1_000)
        let running = Reading.available(ChatTranscript(source: .read, turns: [turn([reply], state: .running)]))
        model.apply(running, receivedAt: receiptTime)
        var retries = 0
        let view = SessionChatView(model: model, actions: actions(retry: { retries += 1 }))

        #expect(!(try view.inspect().submitButton("Steer").isDisabled()))
        model.apply(.available(ChatTranscript(source: .unreadable(reason: "Transcript file busy"))))
        let busy = try view.inspect()
        _ = try busy.find(textWhere: { text, _ in text.hasPrefix("Was working as of ") })
        _ = try busy.find(text: "Transcript file busy")
        _ = try busy.find(text: "Last good reply")
        #expect(!(try busy.submitButton("Steer").isDisabled()))

        model.apply(running.failed(.machine("Machine unreachable")))
        let stale = try view.inspect()
        _ = try stale.find(textWhere: { text, _ in text.hasPrefix("Was working as of ") })
        #expect(try stale.find(text: "Machine unreachable").attributes().font() == Typography.mono)
        _ = try stale.find(text: "Last good reply")
        #expect(try stale.submitButton("Steer").isDisabled())
        try stale.find(button: "Retry").tap()
        #expect(retries == 1)
        #expect(model.draft == "keep this draft")

        let ended = Reading.available(ChatTranscript(source: .read, turns: [turn([reply])]))
        model.apply(ended, receivedAt: receiptTime)
        #expect(!(try view.inspect().find(button: "Send").isDisabled()))
        model.apply(ended.failed(.machine("Machine unreachable")))
        _ = try view.inspect().find(textWhere: { text, _ in
            text.hasPrefix("As of ") && text.hasSuffix("Nothing here says it stopped")
        })
        #expect(try view.inspect().find(button: "Send").isDisabled())
    }

    @Test(arguments: [false, true])
    func wakingChatShowsTheCachedReplyOrEmptyCanvasAndOffersRetryAfterThirtySeconds(cached: Bool) throws {
        let model = SessionChatModel()
        if cached {
            let reply = item(1, .message(body: ChatText("Last good reply")))
            model.apply(.unavailable(lastGood: ChatTranscript(source: .read, turns: [turn([reply])]),
                                     reason: .sentence("Waiting for a fresh transcript")))
        }
        model.draft = "Hold me"
        let started = Date.now
        model.beginWaking(at: started)
        let view = SessionChatView(model: model, actions: actions(retry: { model.beginWaking() }))
        let waking = try view.inspect()
        if cached { _ = try waking.find(text: "Last good reply") }
        #expect(!(try waking.find(button: "Hold").isDisabled()))
        let notice = try waking.find(ViewType.TimelineView.self)
        let before = try notice.contentView(.init(date: started.addingTimeInterval(29)))
        _ = try before.find(text: "Waking Machine…")
        #expect(throws: InspectionError.self) { try before.find(button: "Try again") }
        let after = try notice.contentView(.init(date: started.addingTimeInterval(30)))
        _ = try after.find(text: "Machine is still waking")
        try after.find(button: "Try again").tap()
        #expect(try #require(model.awaitingFirstLive) > started)
        #expect(model.draft == "Hold me")
    }

    @Test func waitingAndPagingInvokeTheirOwnHostActions() throws {
        let model = SessionChatModel()
        let prompt = item(1, .request(from: .person, body: ChatText("Read that file")))
        let reply = item(2, .message(body: ChatText("A preview", totalBytes: 40, hasMore: true)))
        let omitted = item(3, .omittedRecord(reason: "Record exceeded budget", sourceBytes: 8_000_000))
        let reading = Reading.available(ChatTranscript(source: .read, hasOlder: true, turns: [turn([prompt, reply, omitted])]))
        model.apply(reading)
        var opened = 0
        var pages = 0
        var loaded: [ChatItemKey] = []
        let view = SessionChatView(
            model: model, actions: actions(loadEarlier: { pages += 1 }, loadMore: { loaded.append($0) },
                                           openTerminal: { opened += 1 }),
            waitingInTerminal: "Approve the command in the terminal."
        )
        let chat = try view.inspect()
        _ = try chat.find(text: "Waiting in terminal")
        _ = try chat.find(text: "Approve the command in the terminal.")
        #expect(throws: InspectionError.self) { try chat.find(text: "You") }
        _ = try chat.find(text: "Read that file")
        _ = try chat.find(text: "31 bytes not loaded")
        _ = try chat.find(text: "Record exceeded budget")
        try chat.find(button: "Open TUI").tap()
        try chat.find(button: "Load earlier").tap()
        try chat.find(button: "Load more").tap()
        #expect(opened == 1)
        #expect(pages == 1)
        #expect(!model.isFollowingLatest)
        #expect(loaded == [reply.key])

        model.apply(.available(ChatTranscript(source: .unreadable(reason: "Transcript file busy"))))
        _ = try view.inspect().find(text: "Waiting in terminal")
        _ = try view.inspect().find(button: "Open TUI")

        model.apply(reading.failed(.machine("Offline")))
        #expect(throws: InspectionError.self) { try view.inspect().find(button: "Open TUI") }
        _ = try view.inspect().find(button: "Load earlier")
    }

    @Test func latestOffersToCatchUpWithoutRecountingOlderRows() throws {
        let model = SessionChatModel()
        let recent = item(2, .message(body: ChatText("Last seen")))
        let older = item(1, .request(from: .person, body: ChatText("Earlier")))
        let new = item(3, .message(body: ChatText("New here")))
        model.apply(.available(ChatTranscript(source: .read, turns: [turn([recent])])))
        model.setFollowingLatest(false)
        model.apply(.available(ChatTranscript(source: .read, turns: [turn([older, recent, new])])))
        let view = SessionChatView(model: model, actions: actions())
        try view.inspect().find(button: "Latest (1 new)").tap()
        #expect(model.isFollowingLatest)
        #expect(model.lastSeenKey == new.key)
    }

    @Test func toolRowsOnlyDisclosePayloadAndFailuresShowTheirOutputInline() throws {
        let model = SessionChatModel()
        let ran = item(1, .tool(name: "run_command", effect: .runs, status: .completed,
                               subject: .init(kind: .command, text: "git status"),
                               input: nil, output: nil, duration: nil))
        let failed = item(2, .tool(name: "run_command", effect: .runs, status: .failed,
                                  subject: .init(kind: .command, text: "swift test"),
                                  input: nil, output: ChatText("Test failed"), duration: nil))
        model.apply(.available(ChatTranscript(source: .read, turns: [turn([ran, failed])])))
        let chat = try SessionChatView(model: model, actions: actions()).inspect()
        for label in ["Ran", "git status", "swift test", "Test failed"] {
            _ = try chat.find(text: label)
        }
        for label in ["run_command", "Output"] {
            #expect(throws: InspectionError.self) { try chat.find(text: label) }
        }
        #expect(throws: InspectionError.self) {
            try chat.find(ViewType.Image.self) { try $0.actualImage().name() == "chevron.right" }
        }
    }

    @Test func composerHandoffSavesTheVisibleItemAndDraftStripTransfersText() async throws {
        let machine = ContinuityMachine()
        let mac = machine.chat("Mac")
        let phone = machine.chat("iPhone")
        defer { mac.controller.stop(); phone.controller.stop() }
        let macView = SessionChatView(model: mac.model, actions: actions())
        let phoneView = SessionChatView(model: phone.model, actions: actions())
        let phoneHeader = ChatHeaderControls(model: phone.model)
        try await eventually("both seats available", timeout: .seconds(3)) {
            mac.controller.isAvailable && phone.controller.isAvailable
        }
        #expect(try macView.inspect().find(button: "Continue on iPhone").isDisabled())

        let seen = item(1, .message(body: ChatText("Read this")))
        let unseen = item(2, .message(body: ChatText("Not this yet")))
        let reading = Reading.available(ChatTranscript(source: .read, turns: [turn([seen, unseen])]))
        mac.model.apply(reading)
        phone.model.apply(reading)
        mac.model.lastVisibleKey = seen.key
        mac.model.draft = "Check this"
        try macView.inspect().find(button: "Continue on iPhone").tap()
        try await eventually("draft and reading saved", timeout: .seconds(3)) {
            mac.model.continuityNotice != nil && phone.model.readingHandoff != nil
        }
        #expect(machine.handoffKey == seen.key)
        #expect(machine.handoffDraft == "Check this")
        #expect(machine.saves.isEmpty)
        _ = try macView.inspect().find(text: "Reading position saved for iPhone. This Session keeps running here.")
        try macView.inspect().find(button: "Dismiss").tap()
        #expect(mac.model.continuityNotice == nil)
        _ = try phoneView.inspect().find(text: "Mac is drafting (10 chars)")
        _ = try phoneView.inspect().find(text: "Read on Mac up to here")
        #expect(try phoneView.inspect().findAll(ChatHeaderControls.self).isEmpty)
        _ = try phoneHeader.inspect().find(button: "Continue on Mac")

        phone.model.draft = "A local draft"
        try phoneView.inspect().find(button: "Continue here").tap()
        #expect(phone.model.draft == "A local draft")
        #expect(machine.claims.isEmpty)
        phone.model.draft = ""
        try phoneView.inspect().find(button: "Continue here").tap()
        try await eventually("claim moved composer text", timeout: .seconds(3)) {
            phone.model.draft == "Check this" && mac.model.draft.isEmpty
        }
        #expect(machine.claims == [phone.controller.seat])
    }

    @Test func continuityRulesUseExactAnchorsAtEveryActivityLevelAndHandoffWinsTheScroll() async throws {
        let machine = ContinuityMachine()
        let mac = machine.chat("Mac")
        let phone = machine.chat("iPhone")
        defer { mac.controller.stop(); phone.controller.stop() }
        try await eventually("both seats available", timeout: .seconds(3)) {
            mac.controller.isAvailable && phone.controller.isAvailable
        }
        func read(_ record: Int) -> ChatItem {
            item(record, .tool(name: "Read file \(record)", effect: .reads, status: .completed,
                               input: nil, output: nil, duration: nil))
        }
        let first = read(1)
        let anchor = read(2)
        let next = read(3)
        let reply = item(4, .message(body: ChatText("New reply")))
        let transcript = ChatTranscript(source: .read, turns: [turn([first, anchor, next, reply])])
        let view = SessionChatView(model: phone.model, actions: actions())
        let now = Date()
        let digest = try #require(ChatCatchUpDigest.compute(
            after: AwayCursor(key: anchor.key, since: now.addingTimeInterval(-240)), in: transcript, now: now
        ))
        phone.model.apply(.available(transcript))
        phone.model.setCatchUpDigest(digest)
        try await mac.controller.handoffReading(at: anchor.key)
        try await eventually("handoff scroll takes priority", timeout: .seconds(3)) {
            phone.model.continuityScrollTarget == .handoffRule(anchor.key)
        }

        let rule = ChatTimelineProjection.Row.ID.handoffRule(anchor.key)
        let digestRule = ChatTimelineProjection.Row.ID.catchUpDigest(anchor.key)
        let variants: [(ChatActivity, [ChatTimelineProjection.Row.ID])] = [
            (.full, [.item(first.key), .item(anchor.key), rule, digestRule, .item(next.key), .item(reply.key)]),
            (.grouped, [.item(first.key), rule, digestRule, .item(next.key), .item(reply.key)]),
            (.essential, [rule, digestRule, .item(reply.key)]),
        ]
        for (activity, expected) in variants {
            phone.model.activity = activity
            #expect(phone.model.timeline.rows.map(\.id) == expected)
            _ = try view.inspect().find(text: "Read on Mac up to here")
            _ = try view.inspect().find(text: digest.label)
        }
        phone.model.followContinuity(to: rule)
        #expect(!phone.model.isFollowingLatest)
        #expect(phone.model.latestLabel == "Latest (2 new)")
        #expect(phone.model.continuityScrollTarget == nil)
        phone.model.apply(.available(ChatTranscript(source: .read, turns: [
            turn([first, anchor, next, reply, item(5, .message(body: ChatText("More output")))]),
        ])))
        #expect(phone.model.lastSeenKey == anchor.key)
        #expect(!phone.model.isFollowingLatest)
        #expect(phone.model.latestLabel == "Latest (3 new)")
        #expect(phone.model.continuityScrollTarget == nil)
        let dismiss = try view.inspect().find(ViewType.Button.self, where: {
            (try? $0.accessibilityLabel().string()) == "Dismiss catch-up"
        })
        try dismiss.tap()
        #expect(phone.model.catchUpDigest == nil)
        #expect(throws: InspectionError.self) { try view.inspect().find(text: digest.label) }

        let bounded = ChatTranscript(source: .read, hasOlder: true, turns: [turn([reply])])
        phone.model.apply(.available(bounded))
        #expect(throws: InspectionError.self) { try view.inspect().find(text: "Read on Mac up to here") }
        let truncated = try #require(ChatCatchUpDigest.compute(
            after: AwayCursor(key: anchor.key, since: now), in: bounded, now: now
        ))
        phone.model.setCatchUpDigest(truncated)
        #expect(phone.model.timeline.rows.map(\.id) == [digestRule, .item(reply.key)])
        _ = try view.inspect().find(text: truncated.label)
    }

    @Test func keepsSteerReceiptVerbatimAndShowsUnconfirmedActions() async throws {
        let model = SessionChatModel()
        model.apply(.available(ChatTranscript(source: .read)))
        let view = SessionChatView(model: model, actions: actions())
        model.draft = "sleep awhile"
        let receipt = ChatSteerReceipt(
            steerID: "steer-1", sentence: "Saved to the Session. Delivery waits for the next tool call."
        )
        await model.submit { _, _, _ in receipt }
        _ = try view.inspect().find(text: receipt.steerID)
        _ = try view.inspect().find(text: receipt.sentence)
        let delivered = "Delivered to the Session."
        model.apply(delivered, forSteer: receipt.steerID)
        _ = try view.inspect().find(text: delivered)
        #expect(throws: InspectionError.self) { try view.inspect().find(text: receipt.sentence) }
        model.draft = "check back"
        await model.submit { _, _, _ in throw URLError(.networkConnectionLost) }
        _ = try view.inspect().find(text: "Delivery unconfirmed")
        #expect(!(try view.inspect().find(button: "Resend").isDisabled()))
        model.apply(model.reading.failed(.machine("Offline")))
        #expect(try view.inspect().find(button: "Resend").isDisabled())
        try view.inspect().find(button: "Dismiss").tap()
        #expect(model.submissions.map(\.state) == [.saved(ChatSteerReceipt(steerID: receipt.steerID, sentence: delivered))])
    }

    @Test func groupedReadsAreLazyAndFailuresStayOpenInEssential() throws {
        let at = "2026-12-06T12:00:00Z"
        let read = item(1, .tool(name: "Read", effect: .reads, status: .completed, input: nil,
                                 output: ChatText("File contents"), duration: .milliseconds(100)), at: at)
        let grep = item(2, .tool(name: "grep", effect: .reads, status: .completed, input: nil,
                                 output: nil, duration: .milliseconds(300)), at: at)
        let failed = item(3, .tool(name: "Run", effect: .runs, status: .failed, input: ChatText("make"),
                                   output: ChatText("Error details"), duration: nil))
        let model = SessionChatModel()
        model.apply(.available(ChatTranscript(source: .read, turns: [turn([read, grep, failed])])))
        let view = SessionChatView(model: model, actions: actions())
        _ = try view.inspect().find(text: "Error details")
        let parallelTime = 0.3.formatted(.number.precision(.fractionLength(1)))
        let reads = try view.inspect().find(button: "2 reads")
        _ = try reads.find(text: "· \(parallelTime)s")
        #expect(throws: InspectionError.self) { try view.inspect().find(text: "File contents") }
        try reads.tap()
        try view.inspect().find(button: "Read").tap()
        _ = try view.inspect().find(text: "File contents")
        model.activity = .essential
        _ = try view.inspect().find(text: "Error details")
        #expect(throws: InspectionError.self) { try view.inspect().find(button: "Read") }
    }

    @Test func groupedDisclosesThoughtAndCommandSummaryWhileShowingTheRunningCommand() throws {
        let thought = item(1, .thought(body: ChatText("Inspect the current state.")))
        let finished = item(2, .tool(name: "run_command", effect: .runs, status: .completed,
                                     subject: .init(kind: .command, text: "git status --short"),
                                     input: nil, output: nil, duration: nil))
        let other = item(3, .tool(name: "manage_task", effect: .other, status: .completed,
                                  input: nil, output: nil, duration: nil))
        let running = item(4, .tool(name: "run_command", effect: .runs, status: .running,
                                    subject: .init(kind: .command, text: "swift test"),
                                    input: nil, output: nil, duration: nil))
        let model = SessionChatModel()
        model.apply(.available(ChatTranscript(source: .read, turns: [turn([thought, finished, other, running])])))
        let view = SessionChatView(model: model, actions: actions())
        _ = try view.inspect().find(text: "swift test")
        #expect(throws: InspectionError.self) { try view.inspect().find(text: "git status --short") }
        try view.inspect().find(button: "Thought · 1 command · 1 tool").tap()
        _ = try view.inspect().find(text: "Inspect the current state.")
        _ = try view.inspect().find(text: "Ran")
        _ = try view.inspect().find(text: "git status --short")
        _ = try view.inspect().find(text: "manage task")
        #expect(throws: InspectionError.self) { try view.inspect().find(button: "manage task") }
        model.activity = .essential
        _ = try view.inspect().find(text: "swift test")
        #expect(throws: InspectionError.self) { try view.inspect().find(text: "git status --short") }
    }

    @Test(arguments: [false, true])
    func toolChipOpensItsTargetWithoutExpandingAndDisclosureShowsPayload(web: Bool) throws {
        let model = SessionChatModel()
        model.activity = .full
        let target = web ? "https://example.com/retry" : "src/parser.rs"
        let title = web ? "Fetched" : "Read"
        let name = web ? "WebFetch" : "read_file"
        let input = web ? #"{"url":"https://example.com/retry"}"# : #"{"file_path":"src/parser.rs","offset":8}"#
        let call = item(1, .tool(name: name, effect: .reads, status: .completed,
                                 subject: .init(kind: web ? .url : .file, text: target),
                                 input: ChatText(input), output: ChatText("contents"), duration: .milliseconds(18)))
        let run = item(0, .tool(name: "bash", effect: .runs, status: .completed,
                                input: nil, output: nil, duration: nil, workingDirectory: "swift"))
        model.apply(.available(ChatTranscript(source: .read, turns: [turn([run, call])])))
        var links: [TerminalHyperlink] = []
        let chat = SessionChatView(model: model, actions: actions(openLink: { links.append($0) }))
            .environment(\.openURL, OpenURLAction {
                Issue.record("Tool chip escaped Chat: \($0)")
                return .handled
            })
        let chip = try chat.inspect().find(text: target).find(ViewType.Link.self, relation: .parent)
        let open = try chip.environment(\.openURL)
        #expect(throws: InspectionError.self) { try chat.inspect().find(text: input) }
        open(try chip.url())
        #expect(links == [TerminalHyperlink(target: target, directories: ["swift"])])
        #expect(!model.isExpanded(call.key))
        try chat.inspect().find(button: title).tap()
        #expect(throws: InspectionError.self) { try chat.inspect().find(text: name) }
        _ = try chat.inspect().find(text: input)
        _ = try chat.inspect().find(text: "contents")
    }

    @Test func turnHoverKeepsItsSlotAndClearsWhenTheTranscriptScrolls() async throws {
        let model = SessionChatModel()
        let earlier = (1...24).map { item($0, .message(body: ChatText("Earlier \($0)"))) }
        let prompt = item(25, .request(from: .person, body: ChatText("A prompt")))
        let reply = item(26, .message(body: ChatText("The reply")))
        let stamp = "2024-01-05T20:22:00Z"
        let active = ChatTurn(key: prompt.key, conversation: turn(earlier).conversation, state: .ended,
                              items: [prompt, reply], startedAt: stamp)
        model.apply(.available(ChatTranscript(source: .read, turns: [turn(earlier), active])))
        var copied: [String] = []
        let window = host(SessionChatView(model: model, actions: actions())
            .environment(\.copyText, { copied.append($0) }))
        defer { window.contentView = nil }
        let label = ChatTimestampFormatter.label(for: try #require(ChatTimestampFormatter.recordedDate(stamp)))

        func field(_ text: String) -> NSTextField? {
            descendants(window.contentView, NSTextField.self).first { $0.stringValue == text }
        }
        func region(at field: NSTextField) throws -> ChatTurnHoverRegion.TrackingView {
            let center = field.convert(CGPoint(x: field.bounds.midX, y: field.bounds.midY), to: nil)
            return try #require(descendants(window.contentView, ChatTurnHoverRegion.TrackingView.self)
                .first { $0.bounds.contains($0.convert(center, from: nil)) })
        }
        func pointer(_ type: NSEvent.EventType, on view: NSView) throws -> NSEvent {
            let location = view.convert(CGPoint(x: view.bounds.midX, y: view.bounds.midY), to: nil)
            if type == .mouseMoved {
                return try #require(NSEvent.mouseEvent(with: type, location: location, modifierFlags: [],
                    timestamp: 0, windowNumber: window.windowNumber, context: nil, eventNumber: 0,
                    clickCount: 0, pressure: 0))
            }
            return try #require(NSEvent.enterExitEvent(with: type, location: location, modifierFlags: [],
                timestamp: 0, windowNumber: window.windowNumber, context: nil, eventNumber: 0,
                trackingNumber: 0, userData: nil))
        }
        try await settle(window, "both rows of the turn") {
            field("A prompt") != nil && field("The reply") != nil && model.lastVisibleKey == reply.key
        }
        let promptText = try #require(field("A prompt"))
        let replyText = try #require(field("The reply"))
        let promptRegion = try region(at: promptText)
        let replyRegion = try region(at: replyText)
        #expect(promptRegion !== replyRegion)
        #expect(element("Copy turn", in: window) == nil)
        #expect(element(label, in: window) == nil)
        let frame = promptText.convert(promptText.bounds, to: nil)
        let scroll = try #require(descendants(window.contentView, NSScrollView.self)
            .first { ($0.documentView?.bounds.height ?? 0) > $0.contentSize.height })
        let offset = scroll.documentVisibleRect.minY
        replyRegion.mouseMoved(with: try pointer(.mouseMoved, on: replyRegion))
        try await settle(window, "hovering the reply reveals one action slot beside the prompt") {
            element("Copy turn", in: window) != nil
        }
        #expect(element("Cite turn", in: window) != nil)
        #expect(element(label, in: window) != nil)
        #expect(promptText.convert(promptText.bounds, to: nil) == frame)
        #expect(scroll.documentVisibleRect.minY == offset)
        replyRegion.mouseExited(with: try pointer(.mouseExited, on: replyRegion))
        promptRegion.mouseEntered(with: try pointer(.mouseEntered, on: promptRegion))
        try press("Copy turn", in: window)
        #expect(copied == ["A prompt\n\nThe reply"])

        scroll.contentView.scroll(to: NSPoint(x: 0, y: offset - 24))
        scroll.reflectScrolledClipView(scroll.contentView)
        try await settle(window, "scroll clears the hover controls and timestamp") {
            scroll.documentVisibleRect.minY < offset
                && element("Copy turn", in: window) == nil && element(label, in: window) == nil
        }
        promptRegion.mouseEntered(with: try pointer(.mouseEntered, on: promptRegion))
        #expect(element("Copy turn", in: window) == nil)
        promptRegion.mouseMoved(with: try pointer(.mouseMoved, on: promptRegion))
        try await settle(window, "deliberate pointer motion reopens the slot") { element("Copy turn", in: window) != nil }
        try press("Cite turn", in: window)
        #expect(model.composerDraft.attachments == [.quote(text: "The reply", source: reply.key)])
    }

    enum Disclosure: String, CaseIterable {
        case reads = "8 reads"
        case thought = "Thought"
        case tool = "Run"
        case preview = "Load more"

        var items: [ChatItem.Content] {
            let detail = String(repeating: "A line of detail\n\n", count: 6)
            switch self {
            case .reads:
                return (1...8).map {
                    .tool(name: "Read file \($0)", effect: .reads, status: .completed,
                          input: nil, output: nil, duration: nil)
                }
            case .thought:
                return [.thought(body: ChatText(detail))]
            case .tool:
                return [.tool(name: "Run", effect: .runs, status: .completed,
                              input: nil, output: ChatText(detail), duration: nil)]
            case .preview:
                return [.message(body: ChatText("Preview", totalBytes: 500, hasMore: true))]
            }
        }
    }

    @Test(arguments: Disclosure.allCases, [true, false])
    func disclosureHoldsItsTopEdge(_ disclosure: Disclosure, following: Bool) async throws {
        let model = SessionChatModel()
        let preceding = (1...18).map { item($0, .message(body: ChatText("Earlier \($0)"))) }
        let target = disclosure.items.enumerated().map { item(100 + $0.offset, $0.element) }
        let followingRows = (1...(following ? 2 : 20)).map { item(200 + $0, .message(body: ChatText("Later \($0)"))) }
        let lead = item(99, .message(body: ChatText("Before the disclosure")))
        func reading(_ contents: [ChatItem]) -> Reading<ChatTranscript> {
            .available(ChatTranscript(source: .read, turns: [turn(preceding), turn([lead] + contents), turn(followingRows)]))
        }
        model.apply(reading(target))
        var requested: ChatItemKey?
        let window = host(SessionChatView(model: model, actions: actions(loadMore: { requested = $0 })))
        defer { window.contentView = nil }
        let label = disclosure.rawValue
        var transcript: NSScrollView?
        try await settle(window, "the scrollable transcript at its tail") {
            transcript = descendants(window.contentView, NSScrollView.self)
                .first { ($0.documentView?.bounds.height ?? 0) > $0.contentSize.height }
            guard let transcript, let document = transcript.documentView else { return false }
            return model.lastVisibleKey == followingRows.last?.key
                && abs(transcript.documentVisibleRect.maxY - document.bounds.maxY) < 1
        }
        let scroll = try #require(transcript)
        if !following {
            model.focusTurn(-1)
            model.focusTurn(-1)
            try await settle(window, "\(label) in the middle of the transcript") {
                element(label, in: window) != nil
                    && (scroll.documentView?.bounds.maxY ?? 0) - scroll.documentVisibleRect.maxY > 100
            }
        }

        func anchorTop() throws -> CGFloat {
            if disclosure == .preview {
                // The button disappears when the last chunk loads. The text
                // immediately before it must still be at its original Y.
                let preview = try #require(descendants(window.contentView, NSTextField.self)
                    .first { $0.stringValue == "Preview" })
                return window.convertToScreen(preview.convert(preview.bounds, to: nil)).maxY
            }
            let button = try #require(element(label, in: window))
            let frame = try #require(button.value(forKey: "accessibilityFrame") as? NSValue).rectValue
            #expect(frame.height > 0)
            return frame.maxY
        }

        let trigger = try #require(element(label, in: window))
        let top = try anchorTop()
        let viewport = window.convertToScreen(scroll.convert(scroll.bounds, to: nil))
        #expect((viewport.minY...viewport.maxY).contains(top))
        let collapsedHeight = try #require(scroll.documentView).bounds.height
        let y = scroll.documentVisibleRect.minY
        try press(trigger)
        if disclosure == .preview {
            #expect(requested == target[0].key)
            try await settle(window, "the reader detaches before the chunk arrives") { element("Latest", in: window) != nil }
            #expect(abs(try anchorTop() - top) < 0.5)
            let extended = item(100, .message(body: ChatText("Preview\n\n" + String(repeating: "Continuation\n\n", count: 6))))
            model.applyExpandedContent(reading([extended]))
        }
        try await settle(window, "expanded \(label) was laid out") {
            (scroll.documentView?.bounds.height ?? 0) > collapsedHeight + 24
        }
        let expandedTop = try anchorTop()
        #expect(abs(expandedTop - top) < 0.5, "Trigger moved \(expandedTop - top) pt; scroll offset \(y) → \(scroll.documentVisibleRect.minY)")
        #expect(!model.isFollowingLatest)
        if disclosure == .preview { return }

        let expandedHeight = try #require(scroll.documentView).bounds.height
        try press(label, in: window)
        try await settle(window, "collapsed \(label) was laid out") {
            (scroll.documentView?.bounds.height ?? 0) < expandedHeight - 24
        }
        let collapsedTop = try anchorTop()
        #expect(abs(collapsedTop - top) < 0.5, "Trigger moved \(collapsedTop - top) pt; scroll offset \(y) → \(scroll.documentVisibleRect.minY)")
        if following {
            try await settle(window, "following resumes after collapse at the tail") { model.isFollowingLatest }
        } else {
            #expect(!model.isFollowingLatest)
        }
    }

    @Test func toolPagingExtendsThePayloadBesideItsButton() throws {
        let model = SessionChatModel()
        func reading(input: ChatText) -> Reading<ChatTranscript> {
            let call = item(1, .tool(name: "Run", effect: .runs, status: .completed, input: input,
                                     output: ChatText("first output", totalBytes: 100, hasMore: true), duration: nil))
            return .available(ChatTranscript(source: .read, turns: [turn([call])]))
        }
        model.apply(reading(input: ChatText("first input", totalBytes: 100, hasMore: true)))
        model.toggleExpanded(try #require(model.latestKey))
        var request: ChatItemKey?
        let view = SessionChatView(model: model, actions: actions(loadMore: { request = $0 }))
        func footer(_ label: String) throws -> InspectableView<ViewType.HStack> {
            try view.inspect().find(ViewType.HStack.self, where: { (try? $0.text(0).string()) == label })
        }
        let output = try footer("88 bytes not loaded")
        #expect(throws: InspectionError.self) { try output.find(button: "Load more") }
        try footer("89 bytes not loaded").find(button: "Load more").tap()
        #expect(request == model.latestKey)

        model.applyExpandedContent(reading(input: ChatText("first input plus the rest")))
        _ = try footer("88 bytes not loaded").find(button: "Load more")
    }

    @Test func turnEndAndFinalReplyAppearInTheSameFrame() async throws {
        let model = SessionChatModel()
        let prompt = item(1, .request(from: .person, body: ChatText("What did you find?")))
        let reply = item(2, .message(body: ChatText("The final reply")))
        model.apply(.available(ChatTranscript(source: .read, turns: [turn([prompt], state: .running)])))
        let window = host(SessionChatView(model: model, actions: actions()))
        defer { window.contentView = nil }
        try await settle(window, "running turn") { element("Steer", in: window) != nil }

        model.apply(.available(ChatTranscript(source: .read, turns: [turn([prompt, reply])])))
        var finalVisible = false
        var endedVisible = false
        try await settle(window, "the first frame with the final reply or Send") {
            finalVisible = descendants(window.contentView, NSTextField.self).contains { $0.stringValue == "The final reply" }
            endedVisible = element("Send", in: window) != nil
            return finalVisible || endedVisible
        }
        #expect(finalVisible)
        #expect(endedVisible)
    }

    @Test func findMakesCollapsedReadOutputVisibleAndClosingRestoresTheRows() async throws {
        let model = SessionChatModel()
        let read = item(1, .tool(name: "Read", effect: .reads, status: .completed, input: nil,
                                 output: ChatText("The requested line"), duration: nil))
        model.apply(.available(ChatTranscript(source: .read, turns: [turn([read])])))
        let palette = LoopflowPalette.dark
        let view = SessionChatView(model: model, actions: actions()).environment(\.palette, palette)
        #expect(throws: InspectionError.self) { try view.inspect().find(text: "The requested line") }
        model.openFind()
        model.queryFind("requested")
        await model.refreshFind(referencePrefixes: [])
        _ = try view.inspect().find(text: "1 of 1")
        let output = try view.inspect().find(text: "The requested line")
        try expectHighlights(output, [("requested", palette.keyboardFocus.opacity(0.45))])
        model.closeFind()
        #expect(throws: InspectionError.self) { try view.inspect().find(text: "The requested line") }
    }

    @Test func floatingFindLeavesTheTranscriptViewportInPlace() async throws {
        let model = SessionChatModel()
        let reply = item(1, .message(body: ChatText("A reading position Find can leave alone")))
        model.apply(.available(ChatTranscript(source: .read, turns: [turn([reply])])))
        let window = host(SessionChatView(model: model, actions: actions()))
        defer { window.contentView = nil }
        try await settle(window, "transcript scroll view") { model.transcriptScroll.scrollView(in: window) != nil }
        let scroll = try #require(model.transcriptScroll.scrollView(in: window))
        let viewport = scroll.convert(scroll.bounds, to: nil)
        model.openFind()
        try await settle(window, "floating Find") { element("Close Find", in: window) != nil }
        #expect(model.transcriptScroll.scrollView(in: window) === scroll)
        #expect(scroll.convert(scroll.bounds, to: nil) == viewport)
        try press("Close Find", in: window)
        #expect(model.find == nil)
    }

    @Test func restoringStashKeepsTheQuoteChipAndItsRemoveAction() throws {
        let model = SessionChatModel()
        let reply = item(1, .message(body: ChatText("An agent reply")))
        model.apply(.available(ChatTranscript(source: .read, turns: [turn([reply])])))
        model.citeFocusedTurn()
        model.toggleStash()
        let view = SessionChatView(model: model, actions: actions())
        try view.inspect().find(button: "Restore stash").tap()
        #expect(throws: InspectionError.self) { try view.inspect().find(button: "Restore stash") }
        _ = try view.inspect().find(button: "An agent reply")
        let remove = try view.inspect().find(ViewType.Button.self, where: {
            (try? $0.accessibilityLabel().string()) == "Remove attachment"
        })
        try remove.tap()
        #expect(model.composerDraft.isEmpty)
    }

    @Test func linksRouteThroughTheView() throws {
        let model = SessionChatModel()
        let prompt = item(1, .request(from: .person, body: ChatText("Read README.md")))
        let replySource = """
            See `README.md:8` for LOO-12.

            [docs](slack://channel) [notes](file:///Applications/Calculator.app) [books](https://bücher.example/a) [invalid](https://user@example.com) [parser](src/parser.rs:12) [work](loopflow://open/task/LOO-1)
            """
        let reply = item(2, .message(body: ChatText(replySource)))
        let run = item(0, .tool(name: "bash", effect: .runs, status: .completed,
                                input: nil, output: nil, duration: nil, workingDirectory: "swift"))
        let later = item(3, .tool(name: "bash", effect: .runs, status: .completed,
                                  input: nil, output: nil, duration: nil, workingDirectory: "rust"))
        model.apply(.available(ChatTranscript(source: .read, turns: [turn([run, prompt, reply]), turn([later])])))
        var tasks: [String] = []
        var opened: [URL] = []
        var links: [TerminalHyperlink] = []
        let view = SessionChatView(model: model, actions: actions(
            openTask: { tasks.append($0) }, openLink: { links.append($0) }), referencePrefixes: ["LOO"])
        .environment(\.openURL, OpenURLAction { opened.append($0); return .handled })
        let matches = try view.inspect().findAll(MarkdownBlocks.self).filter {
            try $0.actualView().source == replySource
        }
        let replyMarkdown = try #require(matches.first, "The reply renders Markdown")
        for text in replyMarkdown.findAll(ViewType.Text.self) {
            guard let attributed = try? text.attributedString() else { continue }
            let action = try text.environment(\.openURL)
            for url in attributed.runs.compactMap(\.link) { action(url) }
        }
        try replyMarkdown.environment(\.openURL)(#require(URL(string: "loopflow-ref://pr?number=0")))
        #expect(tasks == ["LOO-12"])
        #expect(links == [
            .file(.init(path: "README.md", host: nil, line: 8, directories: ["swift"])),
            .externalScheme(URL(string: "slack://channel")!),
            .file(.init(path: "/Applications/Calculator.app", host: nil, line: nil)),
            .web(URL(string: "https://xn--bcher-kva.example/a")!),
            .refused("Invalid web link."),
            .file(.init(path: "src/parser.rs", host: nil, line: 12, directories: ["swift"])),
            .work(URL(string: "loopflow://open/task/LOO-1")!),
        ])
        #expect(opened.isEmpty)
    }

    @Test(arguments: InterfaceDensity.allCases)
    func restingComposerFitsTwoRowsAndGrowsUpToFiveLines(density: InterfaceDensity) async throws {
        let model = SessionChatModel()
        model.apply(.available(ChatTranscript(source: .read)))
        var height: CGFloat = 0
        let window = host(VStack(spacing: 0) {
            Spacer(minLength: 0)
            ChatComposerView(model: model, session: nil, actions: actions(), jumpToQuote: { _ in })
                .onGeometryChange(for: CGFloat.self, of: { $0.size.height }) { height = $0 }
        }.environment(\.interfaceDensity, density))
        defer { window.contentView = nil }
        try await settle(window, "empty composer and inline Send") {
            height > 0 && element("Send", in: window) != nil
        }
        let resting = height
        #expect((80...84).contains(resting), "Empty composer was \(resting) pt")
        let editor = try #require(descendants(window.contentView, ChatComposerInputMac.Editor.self).first)
        #expect(editor.accessibilityLabel() == "Message")
        let scroll = try #require(editor.enclosingScrollView)
        let layout = try #require(editor.layoutManager)
        let font = try #require(editor.font)
        let line = layout.defaultLineHeight(for: font)
        let inset = editor.textContainerInset.height
        #expect(scroll.frame.height == InterfaceDensity.composerWritingHeight)

        model.draft = Array(repeating: "line", count: 5).joined(separator: "\n")
        try await settle(window, "five-line draft grows the composer") {
            scroll.frame.height == ceil(5 * line + 2 * inset) && height > resting
        }
        let full = height
        model.draft += "\nsixth line"
        try await settle(window, "sixth line scrolls inside the composer") {
            editor.string == model.draft && editor.frame.height > scroll.frame.height
        }
        #expect(height == full)
        model.draft = ""
        try await settle(window, "clearing the draft restores the resting height") { height == resting }
    }

    @Test func insertMenuOffersLocalShellOnlyWhenAvailableAndKeepsThePlaceholderShort() throws {
        let model = SessionChatModel()
        let remote = SessionChatView(model: model, actions: actions(completions: { _ in ChatCompletions([]) }))
        let remoteInput = try remote.inspect().find(ChatComposerInputMac.self)
        _ = try remoteInput.overlay().find(text: "Message …")
        #expect(try remote.inspect().find(button: "Send").isDisabled())
        #expect(throws: InspectionError.self) { try remote.inspect().find(button: "! Local shell") }

        let local = SessionChatView(model: model, actions: actions(
            completions: { _ in ChatCompletions([]) },
            runShell: { _ in throw CancellationError() }
        ))
        let localInput = try local.inspect().find(ChatComposerInputMac.self)
        _ = try localInput.overlay().find(text: "Message …")
        try local.inspect().find(button: "! Local shell").tap()
        #expect(model.draft == "!")
        #expect(try local.inspect().find(button: "Run").isDisabled())
    }

    @Test(arguments: InterfaceDensity.allCases, [CGFloat(680), 940])
    func requestReplyCodeAndEditorShareTheSameRail(density: InterfaceDensity, width: CGFloat) async throws {
        let model = SessionChatModel()
        let request = item(1, .request(from: .person, body: ChatText("Measure the request")))
        let reply = item(2, .message(body: ChatText("Measure the reply\n\n```\nMeasure the code\n```")))
        model.apply(.available(ChatTranscript(source: .read, turns: [turn([request, reply])])))
        let window = host(SessionChatView(model: model, actions: actions())
            .environment(\.interfaceDensity, density)
            .ground(.stage)
            .environment(\.palette, .light), width: width)
        defer { window.contentView = nil }

        let samples = ["Measure the request", "Measure the reply", "Measure the code"]
        func fields() -> [NSTextField] {
            descendants(window.contentView, NSTextField.self).filter { samples.contains($0.stringValue) }
        }
        try await settle(window, "request, prose, and code on screen") { fields().count == samples.count }
        let editor = try #require(descendants(window.contentView, ChatComposerInputMac.Editor.self).first)
        let expected = (width - min(width, InterfaceDensity.columnMax)) / 2 + density.columnInset + density.textInset
        #expect(abs(editor.convert(.zero, to: window.contentView).x - expected) <= 1)
        let content = try #require(window.contentView)
        for field in fields() {
            // The selection field extends beyond the glyphs. Measure the
            // painted ink so AppKit's selection margins stay out of the comparison.
            let rect = field.convert(field.bounds, to: content)
            let bitmap = try #require(content.bitmapImageRepForCachingDisplay(in: rect))
            content.cacheDisplay(in: rect, to: bitmap)
            let firstInk = try #require((0..<bitmap.pixelsWide).first { x in
                (0..<bitmap.pixelsHigh).contains { y in
                    guard let rgb = bitmap.colorAt(x: x, y: y)?.usingColorSpace(.deviceRGB) else { return false }
                    return rgb.alphaComponent > 0.9 && rgb.redComponent < 0.4
                }
            })
            let leading = rect.minX + CGFloat(firstInk) * rect.width / CGFloat(bitmap.pixelsWide)
            #expect(abs(leading - expected) <= 2, "\(field.stringValue) began at \(leading) pt, expected \(expected) pt")
        }
    }

    @Test func nativeEditorCompletesAtTheCaretAndOnlySendsOnPlainEnter() async throws {
        let model = SessionChatModel()
        let earlier = item(1, .request(from: .person, body: ChatText("An earlier prompt")))
        model.apply(.available(ChatTranscript(source: .read, turns: [turn([earlier])])))
        var sent: [String] = []
        var completed: [String] = []
        let window = host(SessionChatView(model: model, actions: actions(
            steer: { body, _, _ in
                sent.append(body)
                return ChatSteerReceipt(steerID: "test", sentence: "Saved")
            },
            completions: {
                guard $0.kind == .file else { return ChatCompletions([]) }
                completed.append($0.query)
                return ChatCompletions([.init(token: "@first.swift"), .init(token: "@second.swift")])
            }
        )))
        defer { window.contentView = nil }
        let editor = try #require(descendants(window.contentView, ChatComposerInputMac.Editor.self).first)
        try #require(window.makeFirstResponder(editor))
        editor.keyDown(with: try terminalKeyEvent("\u{f700}", 126))
        try await settle(window, "recalled prompt") { editor.string == "An earlier prompt" }
        let undo = try #require(editor.undoManager)
        // Direct editor calls don't dispatch AppKit events. Give typing and
        // accepting a completion the separate undo groups of real key events.
        undo.groupsByEvent = false
        undo.beginUndoGrouping()
        editor.insertText("compare @partial with @b.swift", replacementRange: NSRange(location: 0, length: editor.string.utf16.count))
        undo.endUndoGrouping()
        editor.setSelectedRange(NSRange(location: "compare @par".utf16.count, length: 0))
        try await settle(window, "file completion at the caret") { completed.last == "par" }
        editor.keyDown(with: try terminalKeyEvent("\u{f701}", 125))
        let tab = try terminalKeyEvent("\t", 48)
        undo.beginUndoGrouping()
        editor.keyDown(with: tab)
        undo.endUndoGrouping()
        try await settle(window, "completion replaced the whole token") {
            editor.string == "compare @second.swift with @b.swift"
        }
        #expect(sent.isEmpty)
        #expect(editor.selectedRange().location == "compare @second.swift".utf16.count)
        undo.undo()
        #expect(model.draft == "compare @partial with @b.swift")
        undo.redo()
        #expect(model.draft == "compare @second.swift with @b.swift")
        undo.groupsByEvent = true
        editor.setSelectedRange(NSRange(location: editor.string.utf16.count, length: 0))
        editor.keyDown(with: try terminalKeyEvent("\r", 36, .shift))
        #expect(model.draft.hasSuffix("\n"))
        #expect(sent.isEmpty)
        editor.keyDown(with: try terminalKeyEvent("\r", 36))
        try await settle(window, "native Enter sent the draft") { sent.count == 1 }
        #expect(sent == ["compare @second.swift with @b.swift\n"])

        editor.insertText("@fir", replacementRange: NSRange(location: 0, length: editor.string.utf16.count))
        try await settle(window, "completion button at end of draft") {
            completed.last == "fir" && element("@first.swift", in: window) != nil
        }
        try press("@first.swift", in: window)
        #expect(model.draft == "@first.swift ")
        #expect(window.firstResponder === editor)
    }

    @Test func savedActivityUpdatesTwoOpenTranscriptsAndKeepsTheirDrafts() async throws {
        let suite = "chat-activity-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        defaults.set(ChatActivity.essential.rawValue, forKey: UserDefaults.chatActivityKey)
        let first = SessionChatModel()
        let second = SessionChatModel()
        let thought = item(1, .thought(body: ChatText("Checking the inputs")))
        let reply = item(2, .message(body: ChatText("Inputs checked")))
        for model in [first, second] {
            model.apply(.available(ChatTranscript(source: .read, turns: [turn([thought, reply])])))
            model.draft = "Keep this unsent"
        }

        let window = host(VStack {
            SessionChatView(model: first, actions: actions())
            SessionChatView(model: second, actions: actions())
        }.defaultAppStorage(defaults))
        defer { window.contentView = nil }
        try await settle(window, "both transcripts load Essential") {
            [first, second].allSatisfy { $0.timeline.rows.map(\.id) == [.item(reply.key)] }
        }
        defaults.cycleChatActivity()
        try await settle(window, "both transcripts switch to Grouped") {
            [first, second].allSatisfy { $0.activity == .grouped }
        }
        defaults.cycleChatActivity()
        try await settle(window, "both transcripts show full activity") {
            [first, second].allSatisfy { $0.timeline.rows.map(\.id) == [.item(thought.key), .item(reply.key)] }
        }
        #expect([first, second].allSatisfy { $0.draft == "Keep this unsent" })
    }

    @Test(arguments: SteerDeliveryMode.allCases)
    func busyEnterAndOptionEnterUseTheTwoModesAndShowFeedbackBeforeTheReceipt(
        preference: SteerDeliveryMode
    ) async throws {
        let suite = "busy-send-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        if preference == .afterTurn { defaults.set(preference.rawValue, forKey: UserDefaults.chatBusySendModeKey) }
        let model = SessionChatModel()
        let reply = item(1, .message(body: ChatText("Still running")))
        model.apply(.available(ChatTranscript(source: .read, turns: [turn([reply], state: .running)])))
        var deliveries: [SteerDeliveryMode] = []
        let (receipts, acknowledge) = AsyncStream<ChatSteerReceipt>.makeStream()
        defer { acknowledge.finish() }
        let chat = SessionChatView(model: model, actions: actions(steer: { _, _, delivery in
            deliveries.append(delivery)
            for await receipt in receipts { return receipt }
            throw CancellationError()
        }))
        let window = host(chat.defaultAppStorage(defaults))
        defer { window.contentView = nil }
        let editor = try #require(descendants(window.contentView, ChatComposerInputMac.Editor.self).first)
        try #require(window.makeFirstResponder(editor))

        for (index, mode) in [preference, preference.alternate].enumerated() {
            editor.insertText("Keep the small diff", replacementRange: editor.selectedRange())
            let modifiers: NSEvent.ModifierFlags = index == 0 ? [] : .option
            editor.keyDown(with: try terminalKeyEvent("\r", 36, modifiers))
            let feedback = mode == .immediate ? "Sending" : "Queueing"
            try await settle(window, "native editor submitted the draft") { deliveries.count == index + 1 }
            #expect(deliveries.last == mode)
            #expect(model.submissions.last?.state == .submitting)
            _ = try chat.inspect().find(text: feedback)
            acknowledge.yield(ChatSteerReceipt(steerID: "saved-\(index)", sentence: "Saved"))
            try await settle(window, "Machine acknowledged request") {
                model.submissions.last?.state == .saved(ChatSteerReceipt(steerID: "saved-\(index)", sentence: "Saved"))
            }
        }
        #expect(deliveries == [preference, preference.alternate])
        try press("\(preference.alternate.label) delivery", in: window)
        try await settle(window, "the delivery switch saves the busy send preference") {
            defaults.string(forKey: UserDefaults.chatBusySendModeKey) == preference.alternate.rawValue
        }
    }

    @Test func nativeComposerContinuesMarkdownAndRevealsMarkersWhileEditing() async throws {
        let model = SessionChatModel()
        let window = host(SessionChatView(model: model, actions: actions()).environment(\.palette, .light))
        defer { window.contentView = nil }
        let editor = try #require(descendants(window.contentView, ChatComposerInputMac.Editor.self).first)
        try #require(window.makeFirstResponder(editor))
        editor.insertText("- **turtle**", replacementRange: editor.selectedRange())
        editor.keyDown(with: try terminalKeyEvent("\r", 36, .shift))
        #expect(model.draft == "- **turtle**\n- ")
        let storage = try #require(editor.textStorage)
        #expect(storage.attribute(.foregroundColor, at: 2, effectiveRange: nil) as? NSColor == editor.mutedInk)
        editor.setSelectedRange(NSRange(location: 5, length: 0))
        #expect(storage.attribute(.foregroundColor, at: 2, effectiveRange: nil) as? NSColor == editor.ink)
        #expect(storage.attribute(.font, at: 5, effectiveRange: nil) as? NSFont != editor.baseFont)
        editor.setSelectedRange(NSRange(location: storage.length, length: 0))
        editor.keyDown(with: try terminalKeyEvent("\r", 36, .shift))
        #expect(model.draft == "- **turtle**\n")
    }

    @Test func pastedAndDroppedImagesSendCheckoutPathsInOrder() async throws {
        let model = SessionChatModel()
        model.apply(.available(ChatTranscript(source: .read)))
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: directory) }
        let data = try ChatCraftTests.imageData(.tiff)
        var sent: String?
        let chat = SessionChatView(model: model, actions: actions(steer: { body, _, _ in
            sent = body
            return ChatSteerReceipt(steerID: "image", sentence: "Saved")
        }, attachImage: { payload in
            try await payload.save(in: directory.path)
        }))
        let window = host(chat)
        defer { window.contentView = nil }
        let editor = try #require(descendants(window.contentView, ChatComposerInputMac.Editor.self).first)
        try #require(window.makeFirstResponder(editor))
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally() }
        board.declareTypes([.tiff], owner: nil)
        #expect(board.setData(data, forType: .tiff))
        #expect(editor.paste(from: board, raw: false))
        let file = directory.appending(path: "Photo.tiff")
        try data.write(to: file)
        let composer = try chat.inspect().find(ChatComposerControls.self).actualView()
        let fileProvider = NSItemProvider(item: file.dataRepresentation as NSData, typeIdentifier: UTType.fileURL.identifier)
        let imageProvider = NSItemProvider(item: data as NSData, typeIdentifier: UTType.tiff.identifier)
        #expect(composer.dropImages([fileProvider, imageProvider]))
        try await settle(window, "ready to send three images") {
            model.composerDraft.attachments.count == 3 && model.canSubmit
        }
        let paths = model.composerDraft.attachments.map(\.wire)
        #expect(paths.map { URL(filePath: $0).lastPathComponent.split(separator: "-").first } == ["image", "Photo", "image"])
        for path in paths {
            #expect(path.hasSuffix(".png"))
            #expect(FileManager.default.fileExists(atPath: directory.appendingPathComponent(path).path))
        }
        editor.keyDown(with: try terminalKeyEvent("\r", 36))
        try await settle(window, "sent the three paths") { sent == paths.joined(separator: "\n\n") }
    }

    @Test func nativePasteStripsRichTextBeforeApplyingComposerStyles() throws {
        let model = SessionChatModel()
        let window = host(SessionChatView(model: model, actions: actions()))
        defer { window.contentView = nil }
        let editor = try #require(descendants(window.contentView, ChatComposerInputMac.Editor.self).first)
        try #require(window.makeFirstResponder(editor))
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally() }
        let styled = NSAttributedString(string: "Plain after pasting", attributes: [
            .foregroundColor: NSColor.red, .font: NSFont.boldSystemFont(ofSize: 30)
        ])
        let data = try styled.data(from: NSRange(location: 0, length: styled.length),
                                   documentAttributes: [.documentType: NSAttributedString.DocumentType.rtf])
        board.declareTypes([.rtf], owner: nil)
        #expect(board.setData(data, forType: .rtf))
        #expect(editor.paste(from: board, raw: false))
        #expect(model.draft == styled.string)
        #expect(editor.textStorage?.attribute(.font, at: 0, effectiveRange: nil) as? NSFont == editor.baseFont)
        #expect(editor.textStorage?.attribute(.foregroundColor, at: 0, effectiveRange: nil) as? NSColor == editor.ink)
    }

    @Test func nativePasteAttachesLargeTextUnlessRawWasRequested() throws {
        let model = SessionChatModel()
        let window = host(SessionChatView(model: model, actions: actions()))
        defer { window.contentView = nil }
        let editor = try #require(descendants(window.contentView, ChatComposerInputMac.Editor.self).first)
        try #require(window.makeFirstResponder(editor))
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally() }
        let text = String(repeating: "é", count: 16_385)
        try #require(board.setString(text, forType: .string))
        #expect(editor.paste(from: board, raw: false))
        #expect(model.composerDraft.attachments == [.paste(text)])
        #expect(editor.string.isEmpty)
        #expect(editor.paste(from: board, raw: true))
        #expect(model.draft == text)
        #expect(model.composerDraft.attachments.count == 1)
    }

    @Test func shellRunAttachesWithoutSteeringAndUnavailableRunDoesNothing() async throws {
        let model = SessionChatModel()
        model.apply(.available(ChatTranscript(source: .read)))
        model.draft = "!printf ok"
        let remote = SessionChatView(model: model, actions: actions())
        _ = try remote.inspect().find(text: "Local checkout unavailable. Use the Shell tab (⌃`).")
        #expect(try remote.inspect().find(button: "Run").isDisabled())

        let local = SessionChatView(model: model, actions: actions(runShell: { command in
            #expect(command == "printf ok")
            return .shell(command: command, output: "ok", exitCode: 0, truncated: false)
        }))
        try local.inspect().find(button: "Run").tap()
        try await eventually("shell output chip", timeout: .seconds(3)) { !model.isRunningShell }
        #expect(model.draft.isEmpty)
        #expect(model.submissions.isEmpty)
        _ = try local.inspect().find(text: "printf ok · Exit 0")
    }

    @Test func runningShellOffersCancelAndKeepsTheCommandDraft() async throws {
        let model = SessionChatModel()
        model.apply(.available(ChatTranscript(source: .read)))
        model.draft = "!printf ok"
        var started = false
        let chat = SessionChatView(model: model, actions: actions(runShell: { _ in
            started = true
            try await Task.sleep(for: .seconds(60))
            throw CancellationError()
        }))
        try chat.inspect().find(button: "Run").tap()
        try await eventually("shell started", timeout: .seconds(3)) { started }
        _ = try chat.inspect().find(text: "Running command…")
        try chat.inspect().find(button: "Cancel").tap()
        try await eventually("shell cancelled", timeout: .seconds(3)) { !model.isRunningShell }
        #expect(model.draft == "!printf ok")
        #expect(model.composerDraft.attachments.isEmpty)
        _ = try chat.inspect().find(button: "Run")
    }

    @Test func nativeAgentSelectionCitesOnlyTheSelectedTextAndItsSource() async throws {
        let model = SessionChatModel()
        let prompt = item(1, .request(from: .person, body: ChatText("Not an agent reply")))
        let reply = item(2, .message(body: ChatText("Select this agent reply")))
        model.apply(.available(ChatTranscript(source: .read, turns: [turn([prompt, reply])])))
        let window = host(SessionChatView(model: model, actions: actions()))
        defer { window.contentView = nil }
        func field(_ text: String) -> NSTextField? {
            descendants(window.contentView, NSTextField.self).first { $0.stringValue == text }
        }
        try await settle(window, "native selectable transcript text") { field("Select this agent reply") != nil }
        let person = try #require(field("Not an agent reply"))
        person.selectText(nil)
        let personEditor = try #require(person.currentEditor() as? NSTextView)
        personEditor.setSelectedRange(NSRange(location: 0, length: 3))
        #expect(element("Cite in composer", in: window) == nil)
        let agent = try #require(field("Select this agent reply"))
        agent.selectText(nil)
        let agentEditor = try #require(agent.currentEditor() as? NSTextView)
        agentEditor.setSelectedRange(NSRange(location: 7, length: 4))
        try await settle(window, "Cite in composer pill") { element("Cite in composer", in: window) != nil }
        try press("Cite in composer", in: window)
        #expect(model.composerDraft.attachments == [.quote(text: "this", source: reply.key)])
    }

    private func host(_ view: some View, width: CGFloat = 680) -> NSWindow {
        _ = NSApplication.shared
        NSApp.accessibilitySetValue(true, forAttribute: NSAccessibility.Attribute(rawValue: "AXEnhancedUserInterface"))
        let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: width, height: 540),
                              styleMask: .titled, backing: .buffered, defer: false)
        window.contentView = NSHostingView(rootView: view)
        window.contentView?.layoutSubtreeIfNeeded()
        window.layoutIfNeeded()
        return window
    }

    private func descendants<T: NSView>(_ view: NSView?, _ type: T.Type) -> [T] {
        guard let view else { return [] }
        return ((view as? T).map { [$0] } ?? []) + view.subviews.flatMap { descendants($0, type) }
    }

    private func press(_ label: String, in window: NSWindow) throws {
        try press(try #require(element(label, in: window)))
    }

    private func press(_ button: NSObject) throws {
        let press = NSSelectorFromString("accessibilityPerformPress")
        try #require(button.responds(to: press))
        button.perform(press)
    }

    private func element(_ label: String, in window: NSWindow) -> NSObject? {
        func find(_ root: Any?) -> NSObject? {
            guard let object = root as? NSObject else { return nil }
            if object.responds(to: NSSelectorFromString("accessibilityLabel")),
               object.value(forKey: "accessibilityLabel") as? String == label { return object }
            if object.responds(to: NSSelectorFromString("accessibilityValue")),
               object.value(forKey: "accessibilityValue") as? String == label { return object }
            guard object.responds(to: NSSelectorFromString("accessibilityChildren")),
                  let children = object.value(forKey: "accessibilityChildren") as? [Any] else { return nil }
            return children.lazy.compactMap(find).first
        }
        return find(window.contentView)
    }

    private func settle(_ window: NSWindow, _ description: String, showing state: () -> String = { "" },
                        until ready: () -> Bool) async throws {
        try await eventually(description, timeout: .seconds(3), showing: state) {
            window.contentView?.layoutSubtreeIfNeeded()
            window.layoutIfNeeded()
            if let content = window.contentView,
               let bitmap = content.bitmapImageRepForCachingDisplay(in: content.bounds) {
                content.cacheDisplay(in: content.bounds, to: bitmap)
            }
            return ready()
        }
    }

    private func item(_ record: Int, _ content: ChatItem.Content, at: String? = nil) -> ChatItem {
        ChatItem(key: ChatItemKey(sourceGen: "test", recordLocator: String(record), partOrdinal: 0), at: at, content: content)
    }

    private func turn(_ items: [ChatItem], state: ChatTurn.State = .ended) -> ChatTurn {
        ChatTurn(key: items.first?.key, conversation: ChatConversation(harness: "codex", agentSessionID: "chat"),
                 state: state, items: items)
    }

    private var endedSession: TranscriptSession {
        TranscriptSession(interactive: true, title: "Chat", skill: nil, endedAt: .init(rawValue: 100),
                          agent: .init(harness: "codex", model: nil,
                                       harnessLabel: "Codex", label: "Codex"),
                          modelSwitch: nil)
    }

    private func actions(
        readTurnDiffs: (() async throws -> [SessionTurnDiff])? = nil,
        readPatch: ChatTurnDiffCard.ReadPatch? = nil,
        loadEarlier: @escaping () -> Void = {},
        loadMore: @escaping (ChatItemKey) -> Void = { _ in },
        retry: @escaping () -> Void = {},
        openTerminal: @escaping () -> Void = {},
        openTask: @escaping (String) -> Void = { _ in },
        openLink: @escaping @MainActor (TerminalHyperlink) -> Void = { _ in },
        steer: @escaping SessionChatModel.Steer = { _, _, _ in
            Issue.record("Unexpected steer")
            throw CancellationError()
        },
        completions: SessionChatActions.Complete? = nil,
        attachImage: SessionChatActions.AttachImage? = nil,
        runShell: SessionChatActions.RunShell? = nil
    ) -> SessionChatActions {
        SessionChatActions(steer: steer,
                           loadEarlier: loadEarlier, loadMore: loadMore, retry: retry,
                           openTerminal: openTerminal, openTask: openTask, openPullRequest: { _ in }, openLink: openLink,
                           readTurnDiffs: readTurnDiffs, readPatch: readPatch,
                           completions: completions, attachImage: attachImage, runShell: runShell)
    }
}

private extension InspectableView {
    func submitButton(_ title: String) throws -> InspectableView<ViewType.Button> {
        try find(ViewType.Button.self) {
            try $0.labelView().find(ViewType.Label.self).title().text().string() == title
        }
    }
}
