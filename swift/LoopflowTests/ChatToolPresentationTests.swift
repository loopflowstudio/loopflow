import Foundation
import Testing
@testable import Loopflow

struct ChatToolPresentationTests {
    @Test(arguments: [
        (TranscriptToolStatus.pending, "Waiting to run"),
        (.running, "Running"),
        (.completed, "Ran"),
        (.failed, "Couldn’t run"),
        (.interrupted, "Stopped running")
    ])
    func executionUsesTheMachineSubject(status: TranscriptToolStatus, title: String) {
        let tool = ChatToolPresentation(name: "opaque", effect: .runs, status: status,
                                        subject: .init(kind: .command, text: "cargo test"),
                                        duration: status == .completed ? .milliseconds(1_800) : nil)
        #expect(tool.title == title)
        #expect(tool.detail == (status == .completed ? 1.8.formatted(.number.precision(.fractionLength(1))) + "s" : nil))
        #expect(tool.reference(trackerPrefixes: ["LOO"]) == nil)
    }

    @Test func summarizesFilesAndOnlyLinksKnownEntities() {
        let file = TranscriptToolSubject(kind: .file, text: "Some Folder/file#1.swift")
        let read = ChatToolPresentation(name: "opaque", effect: .reads, status: .completed, subject: file, duration: .zero)
        #expect(read.title == "Read")
        #expect(read.detail == "0ms")
        #expect(read.reference(trackerPrefixes: []).flatMap(MarkdownReference.init(url:))
                == .file(path: file.text, line: nil))
        let edit = ChatToolPresentation(name: "opaque", effect: .edits, status: .running, subject: file, duration: nil)
        #expect(edit.title == "Editing")
        let search = ChatToolPresentation(name: "opaque", effect: .reads, status: .running,
                                          subject: .init(kind: .query, text: "in src/main.rs"), duration: nil)
        #expect(search.title == "Searching")
        #expect(search.reference(trackerPrefixes: ["LOO"]) == nil)

        let mcp = ChatToolPresentation(name: "mcp__linear__get_issue", effect: .other, status: .failed,
                                       subject: .init(kind: .query, text: "LOO-12"), duration: nil)
        #expect(mcp.title == "linear · get issue")
        #expect(mcp.detail == "Failed")
        #expect(mcp.reference(trackerPrefixes: []) == nil)
        #expect(mcp.reference(trackerPrefixes: ["LOO"]).flatMap(MarkdownReference.init(url:)) == .task("LOO-12"))
        let unknown = ChatToolPresentation(name: "exec", effect: .runs, status: .running, subject: nil, duration: nil)
        #expect(unknown.title == "exec")
        #expect(unknown.detail == "Running")
    }

    @Test(arguments: [
        (TranscriptToolStatus.running, "Fetching"),
        (.completed, "Fetched"),
        (.failed, "Couldn’t fetch")
    ])
    func summarizesFetchedURLs(status: TranscriptToolStatus, title: String) {
        let url = "https://example.com/retry?line=1#result"
        let tool = ChatToolPresentation(name: "opaque", effect: .reads, status: status,
                                        subject: .init(kind: .url, text: url), duration: nil)
        #expect(tool.title == title)
        #expect(tool.reference(trackerPrefixes: [])?.absoluteString == url)
    }

    @Test(arguments: ["file:///tmp/a", "javascript:alert(1)", "https:opaque", "/relative", "https://",
                      "https://user@example.com", "mailto:team@example.com"])
    func onlyLinksWebURLs(text: String) {
        let tool = ChatToolPresentation(name: "opaque", effect: .reads, status: .completed,
                                        subject: .init(kind: .url, text: text), duration: nil)
        #expect(tool.reference(trackerPrefixes: []) == nil)
    }
}
