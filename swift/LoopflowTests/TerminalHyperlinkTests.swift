#if os(macOS)
import Foundation
@testable import Loopflow
import Synchronization
import Testing
@testable import LoopflowMac

@Suite("Terminal links")
struct TerminalHyperlinkTests {
    @Test(arguments: ["https://example.com/pr#discussion", "http://localhost:8080/", "mailto:team@example.com?subject=Review"])
    func webAndMailLinksOpenInTheDefaultApp(_ target: String) throws {
        #expect(TerminalHyperlink(target: target) == .defaultApp(try #require(URL(string: target))))
    }

    @Test func externalSchemesRequireConfirmation() throws {
        let url = try #require(URL(string: "slack://channel?id=C123"))
        #expect(TerminalHyperlink(target: url.absoluteString) == .externalScheme(url))
    }

    @Test(arguments: [
        "", "https:relative", "//tmp/file", "/tmp/../file", "/tmp/file#other", "scripts/test.py#L12",
        "https://example.com/\u{202e}test", "https://example.com/%E2%80%AEtest",
        "https://example.com/%00", "https://example.com/%zz", "https://user@example.com",
        "file:relative", "file:///tmp/%2e%2e/note", "file:///tmp/note#other", "file:///tmp/note#L0", "file:///tmp/note#L+1",
        "file:///tmp/note#L12-", "file:///tmp/note#L12-L0", "file:///tmp/note#L20-L12",
        "file:///tmp/note#L\(Int.max)", "loopflow://repo/task/%00",
    ])
    func invalidTargetsAreRefused(_ target: String) {
        guard case .refused = TerminalHyperlink(target: target) else {
            Issue.record("Opened an invalid terminal target")
            return
        }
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

    @Test func checkoutFileLinksKeepTheirLineAndHostname() {
        let link = TerminalHyperlink(target: "file://WORKSTATION.local/tmp/check%20out/scripts/test.py#L12")
        guard case .file(let file) = link else {
            Issue.record("Expected a file link")
            return
        }
        #expect(file.path == "/tmp/check out/scripts/test.py")
        #expect(file.lines == 12...12)
        #expect(file.isLocal(hostName: "workstation.local"))
        #expect(!file.isLocal(hostName: "another.local"))
        #expect(TerminalHyperlink(target: "/tmp/file#L12") ==
                .file(.init(path: "/tmp/file", host: nil, lines: 12...12)))
        #expect(TerminalHyperlink(target: "file:///tmp/file#L12-L20") ==
                .file(.init(path: "/tmp/file", host: nil, lines: 12...20)))
        #expect(TerminalHyperlink(target: "/tmp/file#L12-20") ==
                .file(.init(path: "/tmp/file", host: nil, lines: 12...20)))
    }

    private func localLink(to url: URL, host: String? = nil) throws -> URL {
        try TerminalHyperlink.File(path: url.path, host: host, lines: nil).openableURL()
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
