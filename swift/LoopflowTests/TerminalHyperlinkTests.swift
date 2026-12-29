#if os(macOS)
import Foundation
@testable import Loopflow
import Synchronization
import Testing
import WebKit
@testable import LoopflowMac

@Suite("Terminal links")
struct TerminalHyperlinkTests {
    @Test(arguments: ["https://example.com/pr#discussion", "https://example.com:8080",
                      "http://localhost:8080/", "HTTPS://git.example.org/o/r/pull/1"])
    func webLinksKeepTheirAddress(_ target: String) throws {
        let url = try #require(URL(string: target))
        let link = TerminalHyperlink(target: target)
        #expect(link == .web(url))
        #expect(link.webURL == url)
    }

    @Test func mailLinksHaveNoWebURL() throws {
        let target = "mailto:team@example.com?subject=Review"
        let link = TerminalHyperlink(target: target)
        #expect(link == .mail(try #require(URL(string: target))))
        #expect(link.webURL == nil)
    }

    @Test(arguments: [nil, "README.md", "slack://channel", "file:///tmp/test", "loopflow://open/task/LOO-1"] as [String?])
    func nonWebTargetsHaveNoWebURL(_ target: String?) {
        #expect(TerminalHyperlink(target: target).webURL == nil)
    }

    @Test(arguments: [1, 42] as [UInt64])
    func chatOpensAnyNumberInTheWorkspacesGitHubRepository(_ number: UInt64) throws {
        let link = TerminalHyperlink(pullRequest: number, beside: "https://GitHub.com/o/r/pull/1?tab=files#comment")
        let url = try #require(URL(string: "https://github.com/o/r/pull/\(number)"))
        #expect(link == .web(url))
    }

    @Test(arguments: [
        nil, "https://git.example.org/o/r/pull/1", "https://github.com/o/r/issues/1",
        "https://github.com/o/r/pull/x", "https://github.com/o/r/pull/1/files",
        "slack://github.com/o/r/pull/1", "https://user@github.com/o/r/pull/1",
    ] as [String?])
    func chatNeedsAValidGitHubPullRequest(_ known: String?) {
        #expect(TerminalHyperlink(pullRequest: 42, beside: known) == .refused("No pull request link is available for #42."))
    }

    @Test(arguments: ["slack://channel?id=C123", "tel:911", "localhost:8080"])
    func externalSchemesCannotLaunchApps(_ target: String) throws {
        let url = try #require(URL(string: target))
        #expect(TerminalHyperlink(target: url.absoluteString) == .externalScheme(url))
    }

    @Test(arguments: [
        "", "https:relative", "//tmp/file", "/tmp/../file", "/tmp/file#other", ".", "./", "../x.py:3",
        "~/x.md:1", "src/../test.py:1", "a.rs:0", "a.rs:42:0", "a.rs:1#L2", "/tmp/a.rs:1:9#L2",
        "a.rs:\(Int.max)", "a.rs:42:\(Int.max)0", "file://host", "file://host//etc/passwd",
        "src/\u{202e}file:2", "src/fi\0le",
        "https://example.com/\u{202e}test", "https://example.com/%E2%80%AEtest",
        "https:///missing", "https://example.com/\\test",
        "https://example.com/%00", "https://example.com/%zz", "https://user@example.com",
        "file:relative", "file:///tmp/%2e%2e/note", "file:///tmp/note#other", "file:///tmp/note#L0", "file:///tmp/note#L+1",
        "file:///tmp/note#L12-", "file:///tmp/note#L12-L0", "file:///tmp/note#L20-L12",
        "file:///tmp/note#L\(Int.max)", "loopflow://repo/task/%00",
    ])
    func invalidTargetsAreRefused(_ target: String) {
        let link = TerminalHyperlink(target: target)
        #expect(link.refusal != nil)
        #expect(link.webURL == nil)
    }

    @Test(arguments: [
        "loopflow://open/task/LOO-1", "loopflow://my%20repo/wave/my%20wave",
        "loopflow://repo?session=a%2Bb%26c&machine=home_11111111111111111111111111111111",
        "loopflow://update", "loopflow://open?repo=/tmp", "LOOPFLOW://SESSIONS",
        "loopflow://repo/task/LOO-1#fragment",
    ])
    func workAddressesGoOnlyToTheWorkLinkr(_ target: String) throws {
        #expect(TerminalHyperlink(target: target) == .work(try #require(URL(string: target))))
    }

    @Test(arguments: [
        ("doc%20set/my%20file.md", "doc set/my file.md"),
        ("src/a%2520b.rs", "src/a%20b.rs"),
        ("file:///tmp/a%2520b.rs", "/tmp/a%20b.rs"),
        ("README.md#L8", "README.md:8"),
        ("AGENTS.md:12", "AGENTS.md:12"),
    ])
    func markdownPathsDecodeOnce(_ encoded: String, _ target: String) throws {
        let url = try #require(URL(string: encoded))
        #expect(TerminalHyperlink(url: url) == TerminalHyperlink(target: target))
    }

    @Test(arguments: ["src/%2e%2e/x.rs", "src/a%00b.rs", "src/%E2%80%AE.rs", "https%3A//example.com"])
    func unsafeMarkdownPathsAreRefused(_ encoded: String) throws {
        let url = try #require(URL(string: encoded))
        #expect(TerminalHyperlink(url: url).refusal != nil)
    }

    @MainActor @Test(arguments: ["about:blank", "file:///co/page.html"])
    func reviewLoadsOnlyTheSuppliedDocument(_ base: String) throws {
        let document = try #require(URL(string: base))
        let links = ReviewPageLinks(path: "page.html", baseURL: document) { link in
            Issue.record("Unexpected handoff: \(link)")
        }
        let inline = try #require(URL(string: "about:srcdoc"))
        let anchor = try #require(URL(string: base + "#end"))
        for type in [WKNavigationType.reload, .formSubmitted, .formResubmitted, .backForward] {
            #expect(links.decide(type, document, mainFrame: true) == .cancel)
            #expect(links.decide(type, anchor, mainFrame: true) == .cancel)
            #expect(links.decide(type, inline, mainFrame: false) == .cancel)
        }
        #expect(links.decide(.other, document, mainFrame: nil) == .cancel)
        #expect(links.decide(.other, document, mainFrame: true) == .allow)
        #expect(links.decide(.other, document, mainFrame: true) == .cancel)
        #expect(links.decide(.other, nil, mainFrame: true) == .cancel)
        #expect(links.decide(.other, inline, mainFrame: true) == .cancel)
        #expect(links.decide(.other, inline, mainFrame: false) == .allow)
        #expect(links.decide(.other, URL(string: "about:blank"), mainFrame: false) == .allow)
        for address in ["file:///co/other.html", "file:///co/page.html?query#end", "about:srcdoc#end",
                        "https://example.com/", "loopflow://open/task/LOO-1", "data:text/plain,hello"] {
            let url = try #require(URL(string: address))
            #expect(links.decide(.other, url, mainFrame: true) == .cancel)
            #expect(links.decide(.other, url, mainFrame: false) == .cancel)
        }
        links.depart(baseURL: document)
        #expect(links.decide(.other, document, mainFrame: true) == .allow)
    }

    @MainActor @Test(arguments: ["about:blank", "file:///co/page.html"])
    func reviewKeepsAnchorsInTheMainFrameAndRoutesLinksFromEveryFrame(_ base: String) throws {
        let document = try #require(URL(string: base))
        var opened: [TerminalHyperlink] = []
        let links = ReviewPageLinks(path: "page.html", baseURL: document) { opened.append($0) }
        #expect(links.decide(.other, document, mainFrame: true) == .allow)
        for suffix in base == "about:blank" ? ["#end", "#", "%23end", "%23"] : ["#end", "#"] {
            let anchor = try #require(URL(string: base + suffix))
            for type in [WKNavigationType.other, .linkActivated] {
                #expect(links.decide(type, anchor, mainFrame: true) == .allow)
                #expect(links.decide(type, anchor, mainFrame: false) == .cancel)
                #expect(links.decide(type, anchor, mainFrame: nil) == .cancel)
            }
        }
        #expect(opened.isEmpty)
        let web = try #require(URL(string: "https://example.com/"))
        for target in [true, false, nil] {
            #expect(links.decide(.linkActivated, web, mainFrame: target) == .cancel)
            #expect(opened == [.web(web)])
            opened.removeAll()
        }
    }

    @Test(arguments: [
        ("about:blank", "about:blank%23end"),
        ("about:blank", "about:blank#end"),
        ("file:///co/page.html", "file:///co/page.html#end"),
    ])
    func onlyPageAnchorsStayInWebKit(_ base: String, _ target: String) throws {
        let document = try #require(URL(string: base))
        let url = try #require(URL(string: target))
        #expect(TerminalHyperlink(pageLink: url, from: "page.html", in: document) == nil)
    }

    @Test(arguments: [
        ("about:blank", "about:blank%23topic:7&node:work", "topic:7&node:work"),
        ("about:blank", "about:blank%23", ""),
        ("file:///p.html", "file:///p.html#a%20b", "a%20b"),
        ("file:///p.html", "file:///p.html#", ""),
        ("file:///p.html", "file:///p.html%23end", nil),
        ("file:///p.html", "file:///p.html.other#end", nil),
        ("file:///p.html", "file:///p.html", nil),
    ])
    func reviewAnchorOnlyAcceptsTheDisplayedDocument(_ base: String, _ url: String, _ anchor: String?) throws {
        let document = try #require(URL(string: base))
        #expect(try #require(URL(string: url)).reviewAnchor(in: document) == anchor)
    }

    @Test(arguments: [
        ("file:///co/.lf/scratch/tech-map.html", "file:///co/.lf/scratch/tech-topics.html#topic:7"),
        ("about:blank", "tech-topics.html#topic:7"),
        ("about:blank", "about:/tech-topics.html#topic:7"),
    ])
    func siblingPagesResolveBesideThePageOnEveryHost(_ base: String, _ target: String) throws {
        let document = try #require(URL(string: base))
        let url = try #require(URL(string: target))
        let link = TerminalHyperlink(pageLink: url, from: ".lf/scratch/tech-map.html", in: document)
        #expect(link == .page(path: ".lf/scratch/tech-topics.html", fragment: "topic:7"))
    }

    @Test(arguments: [
        ("./tech-topics.html#topic%3A7", "tech-topics.html", "topic:7"),
        ("map.html#Links", "map.html", "Links"),
        ("map.html#L12", "map.html", "L12"),
        ("map.html#", "map.html", nil),
        ("sub/other.html", "sub/other.html", nil),
    ] as [(String, String, String?)])
    func pageFragmentsBelongToTheRenderedDocument(_ href: String, _ path: String, _ fragment: String?) throws {
        let document = try #require(URL(string: "about:blank"))
        let url = try #require(URL(string: href))
        let link = TerminalHyperlink(pageLink: url, from: "dir/index.html", in: document)
        #expect(link == .page(path: "dir/" + path, fragment: fragment))
    }

    @Test(arguments: ["notes.txt#topic:7", "map.page.html#x", "map.page.html#L12"])
    func sourceLinksKeepOnlyLineNumbers(_ href: String) throws {
        let document = try #require(URL(string: "about:blank"))
        let url = try #require(URL(string: href))
        let link = TerminalHyperlink(pageLink: url, from: "dir/index.html", in: document)
        #expect(link == .file(.init(path: "dir/" + url.path, host: nil, line: url.fragment == "L12" ? 12 : nil)))
    }

    @Test(arguments: ["sub/a%20b.rs#L3", "about:/sub/a%20b.rs#L3"])
    func pageFilesKeepTheirLineAcrossAnchorJumps(_ target: String) throws {
        let url = try #require(URL(string: target))
        let document = try #require(URL(string: "about:blank"))
        let link = TerminalHyperlink(pageLink: url, from: "dir/index.html", in: document)
        #expect(link == .file(.init(path: "dir/sub/a b.rs", host: nil, line: 3)))
    }

    @Test(arguments: [
        "https://user@example.com", "https://example.com/#end", "mailto:team@example.com",
        "loopflow://open/task/LOO-1", "slack://x", "data:text/plain,hello", "file:///co/other.rs#L3",
        "../outside.rs", "sub/%2e%2e/file.rs", "notes.txt#L0", "about:blanket%23end",
    ])
    func pageLinksKeepTheSharedChecks(_ target: String) throws {
        let url = try #require(URL(string: target))
        let document = try #require(URL(string: "about:blank"))
        #expect(TerminalHyperlink(pageLink: url, from: "dir/page.html", in: document) == TerminalHyperlink(url: url))
    }

    @Test(arguments: [
        "about:/https://example.com", "file://user@host/file.md#topic:7", "file:///co/file.md?query#topic:7",
        "../other.html#topic:7", "about:blank%23%0a", "map.html?query#topic:7", "file://user@host/map.html",
        "page.html#%E2%80%AE", "about:/sub/%2e%2e/file.rs", "//host/file.md",
    ])
    func pageResolutionCannotTurnInvalidPathsIntoLinks(_ target: String) throws {
        let url = try #require(URL(string: target))
        let document = try #require(URL(string: "about:blank"))
        let link = TerminalHyperlink(pageLink: url, from: "dir/page.html", in: document)
        #expect(link?.refusal != nil)
    }

    @Test func printedPathsStayLiteralAndUseTheSameFileChecks() {
        #expect(TerminalHyperlink(path: "src/a%20b.rs", line: 8) == TerminalHyperlink(target: "src/a%20b.rs:8"))
        for path in ["src/../x", "src/fi\0le", "src/\u{202e}file"] {
            #expect(TerminalHyperlink(path: path, line: nil).refusal != nil)
        }
        for line in [0, -1, NSNotFound] {
            #expect(TerminalHyperlink(path: "file.md", line: line).refusal != nil)
        }
    }

    @Test func filesStayInTheTaskCheckout() {
        #expect(checkoutRelativePath("/work/task/doc set/guide", in: "/work/task/") == "doc set/guide")
        #expect(checkoutRelativePath("/work/task/./src/file", in: "/work/task") == "src/file")
        #expect(checkoutRelativePath("src/./file", in: "/work/task") == "src/file")
        #expect(checkoutRelativePath("src/../file", in: "/work/task") == "file")
        #expect(checkoutRelativePath("src/..", in: "/work/task") == nil)
        #expect(checkoutRelativePath("/work/task/file", in: "") == nil)
        for path in ["/work/task-old/file", "/work/task/../file", "./", "src/fi\0le", "../file", "~/file"] {
            #expect(checkoutRelativePath(path, in: "/work/task") == nil)
        }
    }

    private func reference(_ target: String, from directory: String? = "/work/task/swift") -> CheckoutFileReference? {
        guard case .file(let file) = TerminalHyperlink(target: target, directories: directory.map { [$0] } ?? []) else {
            Issue.record("Expected a terminal file link for \(target)")
            return nil
        }
        return file.reference(in: "/work/task/")
    }

    @Test func terminalPathsTryOnlyDirectoriesInsideTheCheckout() {
        let path = "Loopflow/Foo.swift"
        let target = "./" + path + ":42"
        #expect(reference(target, from: "/work/task/swift/./") ==
            .init(path: "swift/" + path, fallbacks: [path], line: 42))
        for directory in [nil, "", "~", "/work/task", "/work/task/", "/work/task-old/swift",
                          "/work/task/../other", "/work/task/bad\0name", "/work/task/\u{202e}swift"] {
            #expect(reference(target, from: directory) == .init(path: path, line: 42))
        }
        for target in ["/work/task/file:9", "file:///outside", "https://example.com"] {
            #expect(TerminalHyperlink(target: target, directories: ["/work/task/swift"]) == TerminalHyperlink(target: target))
        }
        #expect(reference("/outside") == nil)
    }

    @Test func terminalParentSegmentsStayInsideTheCheckout() {
        #expect(reference("../AGENTS.md:12") == .init(path: "AGENTS.md", line: 12))
        #expect(reference("Loopflow/../Package.swift:4") ==
            .init(path: "swift/Package.swift", fallbacks: ["Package.swift"], line: 4))
        #expect(reference("swift/../AGENTS.md", from: "/work/task") == .init(path: "AGENTS.md"))
        #expect(reference("..", from: "/work/task/swift/Loopflow") == .init(path: "swift"))
        for target in ["..", "../../outside.txt", "../../task/AGENTS.md"] {
            #expect(reference(target) == nil)
        }
        for directory in ["/work/task-old/swift", "/work/task/../other"] {
            #expect(reference("../file", from: directory) == nil)
        }
    }

    @Test func parentSegmentsRequireARelativeTerminalPathAndReportedDirectory() throws {
        for directory in [nil, "", "~", "/work/task/bad\0name"] {
            #expect(TerminalHyperlink(target: "../file", directories: directory.map { [$0] } ?? []).refusal != nil)
        }
        for target in ["/work/task/swift/../file", "file:///work/task/swift/../file"] {
            #expect(TerminalHyperlink(target: target, directories: ["/work/task/swift"]).refusal != nil)
        }
        let url = try #require(URL(string: "../file"))
        #expect(TerminalHyperlink(url: url).refusal != nil)
    }

    @Test func orderedDirectoriesResolveAllRelativeLinkForms() async throws {
        let bases = ["swift", "/repo/swift/.", "/repo", "rust", "../outside", "/repo/bad\u{202e}"]
        let url = try #require(URL(string: "./README.md#L4"))
        let nameWithLine = try #require(URL(string: "README.md:4"))
        for link in [TerminalHyperlink(target: "./README.md:4", directories: bases),
                     TerminalHyperlink(url: nameWithLine, directories: bases),
                     TerminalHyperlink(url: url, directories: bases),
                     TerminalHyperlink(path: "README.md", line: 4, directories: bases)] {
            guard case .file(let file) = link else {
                Issue.record("Expected a relative file")
                continue
            }
            let reference = try #require(file.reference(in: "/repo/"))
            #expect(reference == .init(path: "swift/README.md", fallbacks: ["README.md", "rust/README.md"], line: 4))
            var probes: [String] = []
            let selected = await reference.resolvedPath {
                probes.append($0)
                return $0 != "README.md"
            }
            #expect(selected == "README.md")
            #expect(probes == ["swift/README.md", "README.md"])
        }
        #expect(reference("../AGENTS.md:12", from: "swift") == .init(path: "AGENTS.md", line: 12))
        #expect(reference("../../escape", from: "swift") == nil)
    }

    @Test func onlyMissingFilesFallBackToTheCheckoutRoot() async {
        let single = CheckoutFileReference(path: "README.md")
        let chosen = await single.resolvedPath { _ in
            Issue.record("Unexpected file read")
            return true
        }
        #expect(chosen == single.path)
        let reference = CheckoutFileReference(path: "swift/README.md", fallbacks: ["rust/README.md", "README.md"])
        var probes: [String] = []
        let fallback = await reference.resolvedPath {
            probes.append($0)
            return true
        }
        #expect(fallback == "README.md")
        #expect(probes == ["swift/README.md", "rust/README.md"])
        await #expect(throws: RegistryQueryError.self) {
            try await reference.resolvedPath {
                if $0 == reference.path { return true }
                throw RegistryQueryError("Machine unavailable")
            }
        }
    }

    @Test func checkoutFileLinksKeepTheirLineAndHostname() {
        let link = TerminalHyperlink(target: "file://WORKSTATION.local/tmp/check%20out/scripts/test.py#L12")
        guard case .file(let file) = link else {
            Issue.record("Expected a file link")
            return
        }
        #expect(file.path == "/tmp/check out/scripts/test.py")
        #expect(file.line == 12)
        #expect(file.isLocal(hostName: "workstation.local"))
        #expect(!file.isLocal(hostName: "another.local"))
    }

    @Test(arguments: [
        ("swift/Foo.swift:42", "swift/Foo.swift", 42),
        ("./AGENTS.md:12", "./AGENTS.md", 12),
        ("AGENTS.md:12", "AGENTS.md", 12),
        ("rust/x/src/lib.rs:42:10", "rust/x/src/lib.rs", 42),
        ("scripts/test.py#L12", "scripts/test.py", 12),
        ("doc set/my file.md:12", "doc set/my file.md", 12),
        ("/tmp/file:42", "/tmp/file", 42),
        ("/tmp/file#L12", "/tmp/file", 12),
        ("file:///tmp/file#L12-L20", "/tmp/file", 12),
        ("/tmp/file#L12-20", "/tmp/file", 12),
        ("example.com:8080", "example.com", 8080),
        ("127.0.0.1:8080", "127.0.0.1", 8080),
    ])
    func fileLinksKeepTheStartingLine(_ target: String, _ path: String, _ line: Int) {
        #expect(TerminalHyperlink(target: target) == .file(.init(path: path, host: nil, line: line)))
    }

    @Test func relativeLinksNeverResolveAgainstTheAppsWorkingDirectory() throws {
        let link = TerminalHyperlink(target: "./Package.swift")
        guard case .file(let file) = link else {
            Issue.record("Expected a relative file link")
            return
        }
        #expect(file.line == nil)
        #expect(throws: TerminalHyperlink.File.OpenError.missing) { try file.openableURL() }
    }

    private func localLink(to url: URL, host: String? = nil) throws -> URL {
        try TerminalHyperlink.File(path: url.path, host: host, line: nil).openableURL()
    }

    @Test func localDocumentsOpenAfterResolvingSymlinks() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let document = root.appendingPathComponent("notes.txt")
        try Data("Notes".utf8).write(to: document)
        let shortcut = root.appendingPathComponent("shortcut.txt")
        try FileManager.default.createSymbolicLink(at: shortcut, withDestinationURL: document)
        #expect(try localLink(to: shortcut) == document.resolvingSymlinksInPath())
        #expect(try localLink(to: root) == root.resolvingSymlinksInPath())
    }

    @Test func localFileLinksRefuseLaunchers() throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let app = root.appendingPathComponent("Example.app")
        try manager.createDirectory(at: app, withIntermediateDirectories: false)
        let alias = root.appendingPathComponent("app-alias")
        try manager.createSymbolicLink(at: alias, withDestinationURL: app)
        try Data("echo test".utf8).write(to: root.appendingPathComponent("test.command"))
        try Data().write(to: root.appendingPathComponent("launcher.jar"))
        let profile = root.appendingPathComponent("Profile.terminal")
        try Data("<plist/>".utf8).write(to: profile)
        let profileLink = root.appendingPathComponent("profile-link")
        try manager.createSymbolicLink(at: profileLink, withDestinationURL: profile)
        try Data("#!/bin/sh\n".utf8).write(to: root.appendingPathComponent("script"))
        let executable = root.appendingPathComponent("executable.txt")
        try Data("test".utf8).write(to: executable)
        try manager.setAttributes([.posixPermissions: 0o755], ofItemAtPath: executable.path)
        for name in ["app-alias", "test.command", "launcher.jar", "Profile.terminal", "profile-link", "script", "executable.txt"] {
            #expect(throws: TerminalHyperlink.File.OpenError.unsafe) {
                try localLink(to: root.appendingPathComponent(name))
            }
        }
        #expect(throws: TerminalHyperlink.File.OpenError.missing) {
            try localLink(to: root.appendingPathComponent("missing.txt"))
        }
    }

    @Test func filesNamedOnAnotherMachineDoNotOpenHere() {
        #expect(throws: TerminalHyperlink.File.OpenError.anotherMachine) {
            try localLink(to: URL(fileURLWithPath: "/tmp"), host: "elsewhere.invalid")
        }
    }
}
#endif
