import AppKit
import Testing
import WebKit
@testable import Loopflow
@testable import LoopflowMac

@MainActor @Test func compiledReviewProbe() async throws {
    let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
    let path = ".lf/scratch/qa-origin/map.html"
    let html = try String(contentsOf: root.appending(path: path), encoding: .utf8)
    let bridge = TaskHTMLBridge(comments: ReviewComments(), readImage: { path in
        let image = try Data(contentsOf: root.appending(path: path))
        return TaskFileSnapshot(recoveries: [], issueIdentifier: "LOO-1", taskId: "work", path: path,
                                content: nil, data: image, state: .binary, revision: nil, readOnlyReason: nil,
                                sizeBytes: UInt64(image.count))
    }, localDirectoryOverride: { nil })
    var opened: [TerminalHyperlink] = []
    let (window, host) = CompanionFixture.mount(TaskHTMLView(path: path, html: html, bridge: bridge) { opened.append($0) })
    defer { window.contentView = nil }
    let web = try await host.waitForReviewPage(title: "Review navigation")
    #expect(try await web.evaluateJavaScript("location.href") as? String == "about:blank")
    try await eventually("loaded stamp", timeout: .seconds(5)) {
        try await web.evaluateJavaScript("document.querySelector('img').naturalWidth") as? Int == 1
    }
    _ = try await web.evaluateJavaScript("document.getElementById('anchor').click()")
    try await eventually("anchor") {
        try await web.evaluateJavaScript("location.hash") as? String == "#end"
    }
    _ = try await web.evaluateJavaScript("document.getElementById('sibling').click(); document.getElementById('file').click()")
    try await eventually("handoffs") { opened.count == 2 }
    #expect(opened == [.page(path: ".lf/scratch/qa-origin/tech-topics.html", fragment: "topic:7"),
                        .file(.init(path: ".lf/scratch/qa-origin/file.rs", host: nil, line: 12))])
}
