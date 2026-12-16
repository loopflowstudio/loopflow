import Foundation
import Synchronization
import Testing
@testable import Loopflow
@testable import LoopflowMobile

@main struct Probe {
    @MainActor static func main() async throws {
        for unreadable in [false, true] {
            let peer = TranscriptPeer()
            await peer.replyToSteer(.error("invalid"))
            let fixture = try Fixture(peers: [peer])
            let cache = fixture.cache
            let file = cache.draftDirectory.appending(path: SessionTranscriptCache.File.chat(sessionID).name)
            if unreadable {
                try cache.saveDraft(.init(text: "earlier"), sessionID: sessionID)
                try Data("unreadable".utf8).write(to: file)
            }
            let stream = fixture.stream()
            defer { stream.suspend(); peer.close(); fixture.remove() }
            stream.resume()
            try await peer.waitForMessages("subscribe", kind: "session.transcript")
            stream.model.draft = "A"
            await stream.model.submit { try await stream.steer(body: $0, requestID: $1, delivery: $2) }
            print("Initially unreadable", unreadable, "held", stream.model.submissions.first?.state == .held)
            stream.model.draft = "B"
            stream.persistDraft()
            try await peer.reading(page(items: [item(1,"Ready")]))
            let deadline = ContinuousClock.now + .seconds(3)
            while true {
                if case .failed = stream.model.submissions.first?.state { break }
                guard ContinuousClock.now < deadline else { throw RegistryQueryError("No refusal") }
                try await Task.sleep(for: .milliseconds(10))
            }
            if unreadable {
                let preserved = try Data(contentsOf: file) == Data("unreadable".utf8)
                print("preserved unreadable bytes",preserved)
                try cache.saveDraft(.init(text: "earlier"), sessionID: sessionID)
                stream.retryStorage()
            }
            stream.suspend()
            let reopened = fixture.stream()
            print("writes",await peer.steerWrites.count,"warning after retry",stream.draftWarning != nil)
            print("in memory",stream.model.submissions.map(\.body), "reopened",reopened.model.submissions.map(\.body),"draft",reopened.model.draft.debugDescription)
        }
    }
}

func loadFixture(_ name:String) throws -> [String:Any] { fatalError() }
func loadSteerReading() throws -> RawJSON { fatalError() }
