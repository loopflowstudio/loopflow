import Foundation
import Testing
@testable import Loopflow

@MainActor
struct ProofOfWorkTests {
    private typealias Strip = ProofOfWorkStrip<String>

    @Test func distinguishesEmptyEvidenceFromAnUnavailableOrBoundedRead() throws {
        #expect(Strip.summary(try report()) == "No verification commands recorded")
        #expect(Strip.summary(try report(truncated: true)) == "No verification commands found in the records read")
        #expect(Strip.summary(try report(availability: #"{"kind":"unavailable","reason":"Transcript missing"}"#))
                == "Proof-of-work receipts")
    }

    @Test func evidenceShowsRecordedOutcomeAndDurationEvenWhenPartial() throws {
        let proof = try report(receipts: """
        [{"command":"cargo test -p crate exact_test","outcome":"passed","duration_ms":1250,
        "at":"2026-12-08T16:00:00Z","session_id":"session_one","stale_after_edits":true},
        {"command":"swift test | tail","outcome":"unknown","duration_ms":null,
        "at":null,"session_id":"session_two","stale_after_edits":false}]
        """, availability: #"{"kind":"unavailable","reason":"Transcript missing"}"#)
        #expect(Strip.summary(proof) == "Proof-of-work receipts · 2 commands")
        let receipt = try #require(proof.receipts.first)
        #expect(receipt.command == "cargo test -p crate exact_test")
        #expect(receipt.staleAfterEdits)
        #expect(Strip.detail(receipt).hasPrefix("Passed · "))
        #expect(Strip.detail(try #require(proof.receipts.last)) == "Unknown")
    }

    private func report(receipts: String = "[]", availability: String = #"{"kind":"available"}"#,
                        truncated: Bool = false) throws -> WorkProof {
        try JSONDecoder().decode(WorkProof.self, from: Data("""
        {"receipts":\(receipts),"availability":\(availability),"truncated":\(truncated)}
        """.utf8))
    }
}
