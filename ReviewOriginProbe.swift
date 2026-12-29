import AppKit
import Testing
import WebKit
@testable import LoopflowMac

@MainActor @Test func reviewOriginProbe() async throws {
    let scratch = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
        .deletingLastPathComponent().appending(path: ".lf/scratch")
    for root in [scratch, URL.temporaryDirectory] {
        let directory = root.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: directory) }
        let url = directory.appending(path: "page.html").standardized
        let image = try #require(Data(base64Encoded: reviewPNG.encoded))
        try image.write(to: directory.appending(path: "shot.png"))
        try "body { color: rgb(1, 2, 3); }".write(to: directory.appending(path: "style.css"), atomically: true, encoding: .utf8)
        try "window.loaded = true;".write(to: directory.appending(path: "go.js"), atomically: true, encoding: .utf8)
        let html = """
            <link rel="stylesheet" href="style.css">
            <script src="go.js"></script>
            <img src="shot.png"><img src="data:image/png;base64,\(reviewPNG.encoded)">
            <script>window.onload = () => document.title = 'Ready'</script>
            """
        try html.write(to: url, atomically: true, encoding: .utf8)
        for base in [url, nil] {
            let (window, host) = CompanionFixture.mount(TaskHTMLView(path: "page.html", html: html, baseURL: base) { _ in })
            defer { window.contentView = nil }
            let web = try await host.waitForReviewPage(title: "Ready")
            let result = try await web.evaluateJavaScript("JSON.stringify([location.protocol, ...Array.from(document.images, img => img.naturalWidth), getComputedStyle(document.body).color, !!window.loaded])")
            print("Review probe", root == scratch ? "scratch" : "temporary", result)
        }
    }
}
