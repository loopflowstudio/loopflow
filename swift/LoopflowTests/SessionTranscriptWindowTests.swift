import Foundation
import Loopflow
import Testing

struct SessionTranscriptWindowTests {
    @Test func onlyEightDistinctToolDirectoriesAreProbed() {
        let transcript = transcriptWithDirectories("a", "b", "c", "d", "e", "f", "g", "h", "i", "h")
        #expect(transcript.toolWorkingDirectories() == ["h", "i", "g", "f", "e", "d", "c", "b"])
    }

    @Test func recordedDirectoriesFollowTheClickedItemAcrossPages() throws {
        var window = SessionTranscriptWindow()
        window.replaceTail(try page(before: "older", turns: [turn([
            tool(4, name: "bash", directory: "swift"), item(5, "Package.swift"),
            tool(6, name: "bash", directory: "/repo"), tool(7, name: "bash"),
        ], key: 3)]))
        #expect(window.prepend(try page(turns: [turn([
            tool(1, name: "bash", directory: "swift"), tool(2, name: "bash", directory: "rust"),
        ])]), before: "older"))
        let transcript = try #require(window.transcript)
        #expect(transcript.toolWorkingDirectories(before: chatKey(4)) == ["rust", "swift"])
        #expect(transcript.toolWorkingDirectories(before: chatKey(5)) == ["swift", "rust"])
        #expect(transcript.toolWorkingDirectories() == ["/repo", "swift", "rust"])
        #expect(transcript.toolWorkingDirectories(before: chatKey(99)).isEmpty)
    }

    @Test func metadataComesFromTheTailWithOrWithoutAProviderConversation() throws {
        var window = SessionTranscriptWindow()
        let awaiting = try page(content: nil, interactive: false)
        window.replaceTail(awaiting)
        #expect(window.transcript?.source == .noConversation)
        #expect(window.transcript?.session == awaiting.session)

        let ended = try page(before: "older", turns: [turn([item(2, "last")])],
                             interactive: false, endedAt: 1_000)
        window.replaceTail(ended)
        #expect(window.prepend(try messages([1]), before: "older"))
        #expect(rows(window) == ["1", "last"])
        #expect(window.transcript?.session == ended.session)
    }

    @Test func stitchesAcrossPagesWithoutJoiningAnEarlierProviderThread() throws {
        var window = SessionTranscriptWindow()
        window.replaceTail(try page(before: "same", turns: [turn([item(2, "updated"), item(3, "tail")],
                                                                  key: nil, state: "ended")]))
        let start = "2026-12-07T01:02:03.456Z"
        #expect(window.prepend(try page(before: "thread", turns: [
            turn([item(1, "first"), item(2, "preview")], provenance: ["kind": "continued"], startedAt: start),
        ]),
                               before: "same"))
        #expect(window.prepend(try page(generation: "other", thread: "previous",
                                       turns: [turn([item(1, "previous thread", generation: "other")], generation: "other")]),
                               before: "thread"))
        let turns = try #require(window.transcript).turns
        #expect(turns.map(\.conversation.agentSessionID) == ["previous", "active"])
        #expect(turns.map(\.state) == [.running, .ended])
        #expect(turns[1].key == chatKey(0))
        #expect(turns.map(\.startedAt) == [nil, start])
        #expect(turns.map(\.provenance) == [nil, .continued])
        #expect(rows(window) == ["previous thread", "first", "updated", "tail"])
        #expect(window.transcript?.hasOlder == false)
    }

    @Test func anchorsAnItemOverlapToItsTurnAndSkipsEmptyTurns() throws {
        var window = SessionTranscriptWindow()
        window.replaceTail(try page(before: "history", turns: [
            turn([item(2, "updated"), item(3, "added")], key: nil, state: "ended"),
            turn([], key: 80),
        ]))
        #expect(window.prepend(try page(turns: [
            turn([item(1, "first"), item(2, "preview")]),
            turn([item(4, "next turn")], key: 4, id: "different"),
        ]), before: "history"))
        let turns = try #require(window.transcript).turns
        #expect(turns.map(\.key) == [chatKey(0), chatKey(4)])
        #expect(turns.map(\.state) == [.ended, .running])
        #expect(rows(window) == ["first", "updated", "added", "next turn"])
    }

    @Test func stitchesOnlyLeadingContinuationsOfTheSameTurn() throws {
        var window = SessionTranscriptWindow()
        window.replaceTail(try page(before: "history", turns: [
            turn([item(2, "different turn")], key: nil, id: "different"),
            turn([item(3, "nonleading continuation")], key: nil, id: "different"),
        ]))
        #expect(window.prepend(try page(turns: [turn([item(1, "earlier")])]), before: "history"))
        #expect(window.transcript?.turns.map { $0.items.map(\.key) } == [[chatKey(1)], [chatKey(2)], [chatKey(3)]])

        window.replaceTail(try page(before: "history", turns: [turn([item(2, "unkeyed continuation")], key: nil)]))
        #expect(window.transcript?.turns.count == 1)
        #expect(rows(window) == ["earlier", "unkeyed continuation"])
    }

    @Test(arguments: ["other thread", "other generation"])
    func keepsLeadingContinuationsSeparateAcrossSources(difference: String) throws {
        var window = SessionTranscriptWindow()
        window.replaceTail(try page(before: "earlier", turns: [turn([item(2, "tail")], key: nil)]))
        let generation = difference == "other generation" ? "old" : "gen"
        let thread = difference == "other thread" ? "old" : "active"
        #expect(window.prepend(try page(generation: generation, thread: thread, turns: [
            turn([item(1, "earlier", generation: generation)], generation: generation),
        ]), before: "earlier"))
        #expect(window.transcript?.turns.map { $0.items.count } == [1, 1])
    }

    @Test func bridgesASlidingTailThenDropsHistoryAtAnUnfilledGap() throws {
        var window = SessionTranscriptWindow()
        window.replaceTail(try messages(before: "2", [2, 3]))
        #expect(window.prepend(try messages([1]), before: "2"))
        #expect(!window.replaceTail(try messages(before: "3", [3, 4])))
        #expect(rows(window) == ["1", "2", "3", "4"])
        #expect(window.transcript?.hasOlder == false)

        #expect(window.replaceTail(try messages(before: "gap", [20])))
        #expect(rows(window) == ["20"])
        #expect(window.older == "gap")
        #expect(window.prepend(try messages([19]), before: "gap"))
        #expect(rows(window) == ["19", "20"])
    }

    @Test(arguments: [false, true])
    func bridgeIsBoundedAndDirectOverlapFreesIt(rewind: Bool) throws {
        var window = SessionTranscriptWindow()
        window.replaceTail(try messages(before: "2", [2, 3]))
        #expect(window.prepend(try messages([1]), before: "2"))
        for n in 3...10 {
            #expect(!window.replaceTail(try messages(before: String(n), [n, n + 1])))
        }
        #expect(rows(window) == (1...11).map(String.init))

        if rewind {
            // This tail touches loaded history directly. The old bridge must
            // leave so the next slide still has room to keep history contiguous.
            #expect(!window.replaceTail(try messages(Array(1...11))))
            #expect(!window.replaceTail(try messages(before: "11", [11, 12])))
            #expect(rows(window) == (1...12).map(String.init))
        } else {
            #expect(window.replaceTail(try messages(before: "11", [11, 12])))
            #expect(rows(window) == ["11", "12"])
            #expect(window.older == "11")
        }
    }

    @Test(arguments: [8, nil] as [Int?])
    func historyLimitDoesNotEvictRows(limit: Int?) throws {
        var window = SessionTranscriptWindow(earlierLimit: limit)
        window.replaceTail(try messages(before: "8", [9]))
        for n in (1...8).reversed() {
            #expect(window.prepend(try messages(before: String(n - 1), [n]), before: String(n)))
        }
        #expect(window.atHistoryLimit == (limit != nil))
        #expect(window.prepend(try messages([0]), before: "0") == (limit == nil))
        #expect(rows(window) == (limit == nil ? 0...9 : 1...9).map(String.init))
        window.discardHistory()
        #expect(!window.atHistoryLimit)
        #expect(window.older == "8")
        #expect(rows(window) == ["9"])
    }

    @Test func rejectsUnreadablePagesAndNonAdvancingOrWrongCursors() throws {
        var window = SessionTranscriptWindow()
        window.replaceTail(try messages(before: "2", [2]))
        #expect(window.prepend(try messages(before: "1", [1]), before: "2"))
        let unreadable = try page(generation: "elsewhere", content: ["kind": "unreadable", "reason": "lost", "facts": []])
        let droppedHistory = window.replaceTail(unreadable)
        let prepended = window.prepend(unreadable, before: "1")
        let absent = try page(content: nil)
        let prependedAbsent = window.prepend(absent, before: "1")
        #expect(!prependedAbsent)
        #expect(!droppedHistory)
        #expect(!prepended)
        #expect(!window.prepend(try messages(before: "1", [0]), before: "1"))
        #expect(!window.prepend(try messages([0]), before: "stale"))
        #expect(window.older == "1")
        #expect(rows(window) == ["1", "2"])
    }

    @Test(arguments: [false, true])
    func rebasesHistoryAndChunksForANewGenerationOrSourceMode(modeChange: Bool) throws {
        var window = SessionTranscriptWindow()
        let preview = item(2, "é", more: "chunk", total: 6)
        window.replaceTail(try page(before: "history", turns: [turn([preview])]))
        #expect(window.prepend(try messages([1]), before: "history"))
        let request = try #require(window.nextChunk(for: chatKey(2)))
        #expect(window.append(try chunk(), for: request) == .applied)
        #expect(rows(window) == ["1", "é🦊"])
        let replacement = if modeChange {
            try page(content: nil)
        } else {
            try page(before: "history", generation: "new",
                     turns: [turn([item(2, "new", generation: "new")], generation: "new")])
        }
        let droppedHistory = window.replaceTail(replacement)
        #expect(droppedHistory)
        #expect(window.older == (modeChange ? nil : "history"))
        #expect(window.transcript?.source == (modeChange ? .noConversation : .read))
        #expect(rows(window) == (modeChange ? [] : ["new"]))
        window.replaceTail(try page(before: "history", turns: [turn([preview])]))
        #expect(rows(window) == ["é"])
        #expect(window.nextChunk(for: chatKey(2))?.token == "chunk")
    }

    @Test func countsFactsAcrossPagesAndKeepsHistoryWhenFactsChangeWithinTheSameWindow() throws {
        var window = SessionTranscriptWindow()
        window.replaceTail(try page(before: "facts", content: facts("initial", [3])))
        #expect(window.prepend(try page(content: facts("earlier", [1, 2])), before: "facts"))
        #expect(window.transcript?.source == .factsOnly(reason: "initial", turnCount: 3))
        #expect(!window.replaceTail(try page(before: "facts", content: facts("updated", [3, 4]))))
        #expect(window.transcript?.source == .factsOnly(reason: "updated", turnCount: 4))
        #expect(window.transcript?.hasOlder == false)

        #expect(window.replaceTail(try messages(before: "facts", [5])))
        #expect(window.transcript?.source == .read)
        #expect(window.transcript?.hasOlder == true)
    }

    @Test func chunksRejectInvalidUTF8OffsetsTotalsAndContinuationTokens() throws {
        var window = SessionTranscriptWindow()
        window.replaceTail(try page(turns: [turn([item(1, "é", more: "chunk", total: 6)])]))
        let request = try #require(window.nextChunk(for: chatKey(1)))
        for invalid in try [chunk(offset: 1), chunk(offset: UInt64.max), chunk(total: 7, more: "next"),
                            chunk(text: "", more: "next"), chunk(text: "🦊!"), chunk(text: "!"),
                            chunk(more: "extra"), chunk(text: "!", more: "chunk")] {
            #expect(window.append(invalid, for: request) == .invalid)
            #expect(rows(window) == ["é"])
        }
        #expect(window.append(try chunk(), for: request) == .applied)
        #expect(window.append(try chunk(), for: request) == .stale)
        #expect(window.nextChunk(for: chatKey(1)) == nil)
        #expect(rows(window) == ["é🦊"])
    }

    @Test func changingPreviewBytesInvalidatesBothRequestsAndExpandedText() throws {
        let original = "e\u{0301}\u{0323}"
        let rewritten = "e\u{0323}\u{0301}"
        #expect(original == rewritten)
        let total = original.utf8.count + 1
        var window = SessionTranscriptWindow()
        window.replaceTail(try page(turns: [turn([item(1, original, more: "same", total: total)])]))
        let request = try #require(window.nextChunk(for: chatKey(1)))
        let reply = try chunk(offset: UInt64(total - 1), total: UInt64(total), text: "!")
        window.replaceTail(try page(turns: [turn([item(1, rewritten, more: "same", total: total)])]))
        #expect(window.append(reply, for: request) == .stale)
        let updated = try #require(window.nextChunk(for: chatKey(1)))
        #expect(window.append(reply, for: updated) == .applied)
        #expect(rows(window).first?.utf8.elementsEqual((rewritten + "!").utf8) == true)
        window.replaceTail(try page(turns: [turn([item(1, original, more: "same", total: total)])]))
        #expect(rows(window).first?.utf8.elementsEqual(original.utf8) == true)
        #expect(window.nextChunk(for: chatKey(1)) == request)
    }

    @Test(arguments: [10, 12])
    func loadsToolInputThenOutputAndCountsExpandedUTF8BytesAcrossFields(limit: Int) throws {
        var window = SessionTranscriptWindow(expansionBytes: limit)
        let toolItem = tool(1, name: "exec_command", input: wireText("é", more: "input", total: 6),
                            output: wireText("é", more: "output", total: 6))
        window.replaceTail(try page(turns: [turn([toolItem])]))
        let input = try #require(window.nextChunk(for: chatKey(1)))
        #expect(input.token == "input")
        #expect(window.append(try chunk(), for: input) == .applied)
        let output = try #require(window.nextChunk(for: chatKey(1)))
        #expect(output.token == "output")
        #expect(window.append(try chunk(), for: output) == (limit == 12 ? .applied : .full))
        let outputText = limit == 12 ? ChatText("é🦊") : ChatText("é", totalBytes: 6, hasMore: true)
        #expect(window.transcript?.turns.first?.items.first?.content ==
                .tool(name: "exec_command", effect: .runs, status: .completed,
                      input: ChatText("é🦊"), output: outputText, duration: nil))
        window.discardHistory()
        #expect(window.nextChunk(for: chatKey(1)) == input)
    }

    @Test
    func passesWireEffectSubjectAndDurationThrough() throws {
        var window = SessionTranscriptWindow()
        window.replaceTail(try page(turns: [turn([tool(1, name: "anything", effect: "edits", durationMs: 420, subject: ["kind": "file", "text": "src/main.rs"])])]))
        #expect(window.transcript?.turns.first?.items.first?.content ==
                .tool(name: "anything", effect: .edits, status: .completed, subject: .init(kind: .file, text: "src/main.rs"), input: nil, output: nil,
                      duration: .milliseconds(420)))
    }
}

private func rows(_ window: SessionTranscriptWindow) -> [String] {
    window.transcript?.turns.flatMap(\.items).compactMap {
        if case .message(let body) = $0.content { return body.text }
        return nil
    } ?? []
}

private func messages(before: String? = nil, _ ids: [Int]) throws -> SessionTranscriptPage {
    try page(before: before, turns: [turn(ids.map { item($0, String($0)) })])
}

private func page(before: String? = nil, generation: String = "gen", thread: String = "active",
                  content: [String: Any]? = ["kind": "read"], turns: [[String: Any]] = [],
                  interactive: Bool = true, endedAt: Int64? = nil) throws -> SessionTranscriptPage {
    let session = "session_00000000000000000000000000000001"
    let metadata: [String: Any] = [
        "interactive": interactive, "title": "Fixture", "skill": NSNull(), "ended_at": endedAt as Any? ?? NSNull(),
        "agent": NSNull(), "model_switch": NSNull(),
    ]
    guard var content else {
        return try decode(["session_id": session, "session": metadata, "conversation": NSNull()])
    }
    if content["kind"] as? String == "read" { content["turns"] = turns }
    return try decode(["session_id": session, "session": metadata, "conversation": [
        "harness": "codex", "agent_session_id": thread,
        "retention": ["path": NSNull(), "policy": ["kind": "kept"], "expires_after": NSNull()],
        "window": ["source_gen": generation, "older": before as Any? ?? NSNull(),
                   "trailing_partial": false, "source_bytes": NSNull(), "last_written_at": NSNull()],
        "content": content,
    ]])
}

private func turn(_ items: [[String: Any]], key: Int? = 0, id: String = "turn", generation: String = "gen",
                  state: String = "running", provenance: [String: String]? = nil,
                  startedAt: String? = nil) -> [String: Any] {
    ["key": key.map { wireKey($0, generation) } as Any? ?? NSNull(),
     "id": id, "state": state, "started_at": startedAt as Any? ?? NSNull(), "ended_at": NSNull(), "model": NSNull(),
     "usage": NSNull(), "provenance": provenance as Any? ?? NSNull(), "items": items]
}

private func item(_ id: Int, _ text: String, generation: String = "gen", more: String? = nil,
                  total: Int? = nil) -> [String: Any] {
    ["key": wireKey(id, generation), "native_id": NSNull(), "at": NSNull(),
     "content": ["kind": "message", "phase": NSNull(), "body": wireText(text, more: more, total: total)]]
}

private func tool(_ id: Int, name: String, effect: String = "runs", durationMs: Int? = nil, directory: String? = nil,
                  subject: [String: String]? = nil, input: [String: Any]? = nil, output: [String: Any]? = nil) -> [String: Any] {
    ["key": wireKey(id, "gen"), "native_id": NSNull(), "at": NSNull(),
     "content": ["kind": "tool", "working_directory": directory as Any? ?? NSNull(), "name": name, "effect": effect, "status": "completed", "subject": subject as Any? ?? NSNull(),
                 "input": input as Any? ?? NSNull(), "output": output as Any? ?? NSNull(),
                 "duration_ms": durationMs as Any? ?? NSNull(), "exit_code": NSNull()]]
}

private func wireText(_ text: String, more: String?, total: Int?) -> [String: Any] {
    ["text": text, "total_bytes": total ?? text.utf8.count, "more": more as Any? ?? NSNull()]
}

private func wireKey(_ id: Int, _ generation: String) -> [String: Any] {
    ["source_gen": generation, "record_locator": String(id), "part_ordinal": 0]
}

private func chatKey(_ id: Int) -> ChatItemKey {
    ChatItemKey(sourceGen: "gen", recordLocator: String(id), partOrdinal: 0)
}

private func facts(_ reason: String, _ ids: [Int]) -> [String: Any] {
    ["kind": "facts_only", "reason": reason, "facts": ids.map {
        ["turn": String($0), "started_at": NSNull(), "settled_at": NSNull(), "status": NSNull()]
    }]
}

private func chunk(offset: UInt64 = 2, total: UInt64 = 6, text: String = "🦊",
                   more: String? = nil) throws -> TranscriptItemChunk {
    try decode(["offset": offset, "total_bytes": total, "text": text, "more": more as Any? ?? NSNull()])
}

private func decode<T: Decodable>(_ fields: [String: Any]) throws -> T {
    try JSONDecoder().decode(T.self, from: JSONSerialization.data(withJSONObject: fields))
}
