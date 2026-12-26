import Foundation
import Observation
import Testing
@testable import Loopflow
@testable import LoopflowMac

@Suite("Program Status", .serialized)
struct ProgramStatusTests {
    private func report(_ state: ProgramStatusState, id: String? = nil,
                        kind: ProgramStatusKind? = nil, msg: String? = nil) -> ProgramStatusReport {
        ProgramStatusReport(state: state, id: id, kind: kind,
                            progress: nil, app: nil, title: nil, msg: msg)
    }

    @Test func replacementAndChildLifetime() {
        var reducer = ProgramStatusReducer()
        reducer.apply(.report(report(.blocked, id: "graph/step", kind: .question, msg: "Proceed?")))
        reducer.apply(.report(report(.working, id: "graph")))
        #expect(reducer.snapshot.blockedPrompt == "Question · Proceed?")
        reducer.apply(.report(report(.working, id: "graph/step")))
        #expect(reducer.snapshot.records.count == 2)
        #expect(reducer.snapshot.blockedPrompt == nil)
        #expect(reducer.snapshot.records.last == report(.working, id: "graph/step"))
    }

    @Test func clearUsesPathComponents() {
        var reducer = ProgramStatusReducer()
        for id in ["a", "a/b", "ab"] { reducer.apply(.report(report(.blocked, id: id))) }
        reducer.apply(.report(report(.clear, id: "a")))
        #expect(reducer.snapshot.records.map(\.id) == ["ab"])
        reducer.apply(.report(report(.clear)))
        #expect(reducer.snapshot.records.isEmpty)
        #expect(reducer.snapshot.seen)
    }

    @Test func promptAndExitRetainOnlyResultsUntilInput() {
        for boundary in [ProgramStatusEvent.prompt, .exit] {
            var reducer = ProgramStatusReducer()
            for (index, state) in [ProgramStatusState.working, .blocked, .done, .error, .idle].enumerated() {
                reducer.apply(.report(report(state, id: "r\(index)")))
            }
            reducer.apply(boundary)
            #expect(reducer.snapshot.records.map(\.state) == [.done, .error])
            reducer.apply(.interaction)
            #expect(reducer.snapshot.records.isEmpty)
            #expect(reducer.snapshot.seen)
        }
    }

    @Test func resetPreservesReportPrecedence() {
        var reducer = ProgramStatusReducer()
        reducer.apply(.report(report(.blocked)))
        reducer.apply(.reset)
        #expect(reducer.snapshot.seen)
        #expect(reducer.snapshot.records.isEmpty)
    }

    @Test func boundedRecordsEvictLeastRecentlyUpdated() {
        var reducer = ProgramStatusReducer()
        for i in 0..<64 { reducer.apply(.report(report(.working, id: "r\(i)"))) }
        reducer.apply(.report(report(.blocked, id: "r0")))
        reducer.apply(.report(report(.working, id: "r64")))
        #expect(reducer.snapshot.records.count == 64)
        #expect(!reducer.snapshot.records.contains { $0.id == "r1" })
        #expect(reducer.snapshot.records.contains { $0.id == "r0" })
    }

    @Test func newestBlockedPromptSurvivesAnUnrelatedExit() {
        var reducer = ProgramStatusReducer()
        reducer.apply(.report(report(.blocked, id: "a", msg: "First?")))
        reducer.apply(.report(report(.blocked, id: "b", msg: "Second?")))
        reducer.apply(.report(report(.done, id: "c")))
        #expect(reducer.snapshot.blockedPrompt == "Second?")
        reducer.apply(.report(report(.done, id: "b")))
        #expect(reducer.snapshot.blockedPrompt == "First?")
        reducer.apply(.report(report(.done, id: "a")))
        #expect(reducer.snapshot.blockedPrompt == nil)
    }

    private func prompt(_ report: ProgramStatusReport) -> String? {
        ProgramStatusRecords(seen: true, records: [report]).blockedPrompt
    }

    @Test func onlyBlockedReportsCanAsk() {
        for state in [ProgramStatusState.done, .working, .idle, .error, .clear] {
            #expect(prompt(report(state, msg: "Done")) == nil)
        }
    }

    @Test func bareBlockedPromptStillOffersAResponse() {
        #expect(prompt(report(.blocked)) == "Open the terminal to respond.")
        #expect(prompt(report(.blocked, msg: " \u{202E}\u{200B}\u{07}")) == "Open the terminal to respond.")
        #expect(prompt(report(.blocked, kind: .auth, msg: "\u{200B}")) == "Auth")
    }

    @Test func displayRemovesInvisibleFormattingAndKeepsLiteralMarkup() {
        let value = ProgramStatusReport(state: .blocked, id: nil, kind: .question, progress: 50,
                                        app: nil, title: nil, msg: "**question** [click](https://example.com)\u{202E}\u{200B}\u{07}")
        #expect(prompt(value) == "Question · 50% · **question** [click](https://example.com)")
        #expect(value.msg?.contains("\u{202E}") == true)
    }

    @Test func snapshotsEncodeNullableFieldsAndRequireSeen() throws {
        let snapshot = ProgramStatusRecords(seen: true, records: [report(.working)])
        let data = try JSONEncoder().encode(snapshot)
        let object = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let records = try #require(object["records"] as? [[String: Any]])
        #expect(records[0]["msg"] is NSNull)
        #expect(records[0]["kind"] is NSNull)
        #expect(try JSONDecoder().decode(ProgramStatusRecords.self, from: data) == snapshot)
        #expect(throws: (any Error).self) {
            try JSONDecoder().decode(ProgramStatusRecords.self, from: Data(#"{"records":[]}"#.utf8))
        }
    }

    @Test func callbackCopiesBorrowedStrings() throws {
        let pointer = strdup("Continue?")!
        let event = copyProgramStatusEvent(event: 0, state: 3, kind: 1, progress: -1,
                                          id: nil, app: nil, title: nil, msg: pointer)
        pointer[0] = 88
        free(pointer)
        guard case .report(let value) = try #require(event) else {
            Issue.record("Expected copied report")
            return
        }
        #expect(value.msg == "Continue?")
        #expect(value.kind == .question)
        #expect(value.progress == nil)
        #expect(copyProgramStatusEvent(event: 2, state: -1, kind: -1, progress: -1,
                                       id: nil, app: nil, title: nil, msg: nil) == .reset)
    }

    @Test(.timeLimit(.minutes(1))) @MainActor func staleSurfaceAndClosedCallbacksCannotPublish() async throws {
        let surface = ProgramStatusSurface()
        surface.receive(.report(report(.blocked)), incarnation: UUID())
        try await Task.sleep(for: .milliseconds(300))
        #expect(!surface.snapshot.seen)
        await withCheckedContinuation { (publication: CheckedContinuation<Void, Never>) in
            withObservationTracking {
                _ = surface.snapshot
            } onChange: {
                publication.resume()
            }
            surface.receive(.report(report(.working)), incarnation: surface.incarnation)
        }
        #expect(surface.snapshot.records.last?.state == .working)
        surface.close()
        surface.receive(.report(report(.blocked)), incarnation: surface.incarnation)
        try await Task.sleep(for: .milliseconds(300))
        #expect(surface.snapshot.records.isEmpty)
        #expect(surface.snapshot.seen)
    }

    /// What the server would have recorded, with the first sends refused.
    private final class StatusSink: @unchecked Sendable {
        struct Reading { let stream: String; let sequence: Int; let snapshot: ProgramStatusRecords }
        private let lock = NSLock()
        private var refusals: Int
        private var readings: [Reading] = []

        init(refusals: Int = 0) { self.refusals = refusals }

        func send(_ write: ServedWrite) throws {
            try lock.withLock {
                if refusals > 0 {
                    refusals -= 1
                    throw RegistryQueryError("Status observation unavailable")
                }
                guard case .sessionStatus(_, _, _, let stream, let sequence, let records) = write else { return }
                readings.append(Reading(stream: stream, sequence: sequence, snapshot: records))
            }
        }

        var received: [Reading] { lock.withLock { readings } }
    }

    @Test("A later status event recovers a refused observer without replacing the Session")
    @MainActor func observationFailureRecovers() async throws {
        let sink = StatusSink(refusals: 1)
        let surface = ProgramStatusSurface(send: { try sink.send($0) })
        defer { surface.close() }
        surface.associate(sessionId: "retained", provider: .init(agentProcessId: AgentProcessId(rawValue: "agent"), placement: "terminal"))
        surface.receive(.report(report(.working, msg: "First turn")), incarnation: surface.incarnation)
        try await eventually { surface.observationError != nil }
        #expect(surface.sessionId == "retained")
        #expect(surface.observationError == "Status observation unavailable")
        // The new turn clears the previous report before its fresh result arrives.
        surface.receive(.reset, incarnation: surface.incarnation)
        try await eventually {
            guard let last = sink.received.last else { return false }
            return last.snapshot.seen && last.snapshot.records.isEmpty && surface.observationError == nil
        }
        surface.receive(.report(report(.blocked, msg: "New result")), incarnation: surface.incarnation)
        try await eventually { sink.received.last?.snapshot.records.last?.msg == "New result" }
        #expect(surface.sessionId == "retained")
        surface.close()
        // The closing snapshot still reaches the server, in order, on one stream.
        try await eventually { sink.received.count == 3 }
        #expect(sink.received.map(\.sequence) == [1, 2, 3])
        #expect(Set(sink.received.map(\.stream)).count == 1)
        #expect(sink.received.last?.snapshot.records.isEmpty == true)
    }

    @Test("A restored question reaches the first Session reading without leaking to its replacement")
    @MainActor func restoredStatusSurvivesLateAssociation() async throws {
        let sink = StatusSink()
        let surface = ProgramStatusSurface(send: { try sink.send($0) })
        defer { surface.close() }
        func received() -> ProgramStatusRecords? { sink.received.last?.snapshot }
        surface.receive(.report(report(.blocked, msg: "Original question")), incarnation: surface.incarnation)
        try await eventually { surface.snapshot.records.last?.state == .blocked }
        surface.associate(sessionId: "retained", provider: .init(agentProcessId: AgentProcessId(rawValue: "first"), placement: "terminal"))
        try await eventually { received()?.records.last?.msg == "Original question" }
        surface.associate(sessionId: "retained", provider: .init(agentProcessId: AgentProcessId(rawValue: "replacement"), placement: "terminal"))
        surface.receive(.report(report(.idle, id: "new")), incarnation: surface.incarnation)
        try await eventually { received()?.records.last?.state == .idle }
        #expect(received()?.records.count == 1)
        // The replacement provider is a new observer, counted from one.
        #expect(sink.received.last?.sequence == 1)
        #expect(Set(sink.received.map(\.stream)).count == 2)
    }

    @MainActor private func eventually(_ condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(5)
        while !condition() {
            try #require(ContinuousClock.now < deadline, "Status observation did not settle")
            try await Task.sleep(for: .milliseconds(10))
        }
    }
}
