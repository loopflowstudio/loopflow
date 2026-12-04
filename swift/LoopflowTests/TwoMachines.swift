#if os(macOS)
import Foundation
import Testing
@testable import LoopflowMac

struct Checkout: Decodable { let worktree: String }

/// Both Machines serving; afterwards, however `body` ends, its shells close and both servers stop.
@MainActor
func withTwoMachines(_ body: (TwoMachines) async throws -> Void) async throws {
    let world = try await TwoMachines()
    defer { world.remove() }
    do {
        try await world.serve()
        try await body(world)
    } catch {
        await world.stop()
        throw error
    }
    await world.stop()
}

/// The laptop and its plan hub mini, each with its own home, store and server.
@MainActor
final class TwoMachines {
    let root: URL
    let laptop: BuiltLf
    let mini: BuiltLf
    let laptopServer: LocalServerFixture
    let miniServer: LocalServerFixture
    /// The laptop's clone of the shared origin.
    let repo: URL
    private(set) var laptopID = ""
    private(set) var miniID = ""

    init() async throws {
        // Short: server sockets live under these homes' hashes, and checkouts in /tmp.
        root = URL(fileURLWithPath: "/tmp").appendingPathComponent("lf-two-\(UUID().uuidString.prefix(8))")
        let fm = FileManager.default
        let local = root.appendingPathComponent("local"), remote = root.appendingPathComponent("remote")
        for dir in [root.appendingPathComponent("bin"), local, remote.appendingPathComponent("bin"),
                    remote.appendingPathComponent(".local/bin"), remote.appendingPathComponent("store")] {
            try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        }
        // A Task move carries the same person's claim to mini's fresh clone.
        let gitConfig = root.appendingPathComponent("gitconfig")
        try "[user]\n\tname = Fixture Person\n\temail = fixture@example.invalid\n"
            .write(to: gitConfig, atomically: true, encoding: .utf8)
        let binary = try BuiltLf.binary("lf")
        let remotePath = remote.appendingPathComponent("bin").path + ":/usr/bin:/bin"
        // `ssh mini <command>` runs the command in mini's home, as a login there would.
        try Self.executable(root.appendingPathComponent("bin/ssh"), """
            #!/bin/sh
            [ -e "$0.offline" ] && exit 255
            for arg in "$@"; do remote_command="$arg"; done
            cd \(shellEscape(remote.path)) || exit 1
            exec env -i HOME=\(shellEscape(remote.path)) PATH=\(shellEscape(remotePath)) bash -c "$remote_command"
            """)
        try Self.executable(remote.appendingPathComponent(".local/bin/lf"), """
            #!/bin/sh
            export LF_HOME=\(shellEscape(remote.appendingPathComponent("store").path)) LF_BIN=\(shellEscape(binary))
            export GIT_CONFIG_GLOBAL=\(shellEscape(gitConfig.path))
            exec \(shellEscape(binary)) "$@"
            """)
        // Mini's provider: it names its checkout on opening and in replies.
        try Self.executable(remote.appendingPathComponent("bin/claude"), """
            #!/bin/bash
            if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
            printf 'provider on mini in %s\\n' "$PWD"
            while IFS= read -r -t 60 line < /dev/tty; do
              printf 'mini received %s in %s\\n' "$line" "$PWD"
              [ "$line" = quit ] && exit 0
            done
            """)
        try Data(#"{"projects":{"/":{"hasTrustDialogAccepted":true}}}"#.utf8)
            .write(to: remote.appendingPathComponent(".claude.json"))
        // A Session the phone starts uses mini's harness configuration.
        try "agent: claude\n".write(to: remote.appendingPathComponent("store/config.yaml"),
                                     atomically: true, encoding: .utf8)
        laptop = try BuiltLf(home: local, overriding: ["PATH": root.appendingPathComponent("bin").path + ":/usr/bin:/bin",
                                                       "GIT_CONFIG_GLOBAL": gitConfig.path])
        mini = try BuiltLf(home: remote, overriding: ["LF_HOME": remote.appendingPathComponent("store").path,
                                                      "PATH": remotePath, "GIT_CONFIG_GLOBAL": gitConfig.path])
        laptopServer = LocalServerFixture(laptop)
        miniServer = LocalServerFixture(mini)

        let origin = root.appendingPathComponent("origin.git")
        repo = local.appendingPathComponent("repo")
        _ = try await laptop.run(["init", "-q", "--bare", "-b", "main", origin.path], executable: "/usr/bin/git")
        _ = try await laptop.run(["clone", "-q", origin.path, repo.path], executable: "/usr/bin/git")
        try "scratch/\n".write(to: repo.appendingPathComponent(".gitignore"), atomically: true, encoding: .utf8)
        try "unchanged on mini\n".write(to: repo.appendingPathComponent("document.txt"), atomically: true, encoding: .utf8)
        try "first notes\n".write(to: repo.appendingPathComponent("notes.txt"), atomically: true, encoding: .utf8)
        for args in [["add", "."], ["commit", "-qm", "Shared files"], ["push", "-q", "origin", "main"]] {
            _ = try await laptop.run(args, cwd: repo, executable: "/usr/bin/git")
        }
    }

    /// Migrate both stores before starting the servers and probing mini over SSH.
    func serve() async throws {
        struct Identity: Decodable { let id: String }
        _ = try await mini.run(["desktop", "portfolio", "--json"])
        _ = try await laptop.run(["desktop", "portfolio", "--json"])
        _ = try await miniServer.status()
        _ = try await laptopServer.status()
        miniID = try await laptop.json(["machine", "add", "mini", "--json"], as: Identity.self).id
        _ = try await laptop.run(["machine", "hub", "mini"])
        laptopID = try await laptop.json(["machine", "id", "--json"], as: Identity.self).id
    }

    func createTask(_ title: String) async throws -> String {
        struct Created: Decodable {
            struct Task: Decodable { let id: String }
            let task: Task
        }
        return try await laptop.json(["task", "create", "--title", title, "--json"], cwd: repo, as: Created.self).task.id
    }

    /// Mini makes the Task's checkout, cloning the shared origin.
    func miniCheckout(_ task: String) async throws -> URL {
        URL(fileURLWithPath: try await laptop.json(["--machine", "mini", "task", "checkout", task, "--json"],
                                                   cwd: repo, as: Checkout.self).worktree)
    }

    /// What a Desktop shell tab runs, with `command` in place of a login shell.
    func shell(_ task: String, id: String, run command: String) -> [String] {
        [laptop.binary, "desktop", "shell", task, "--id", id, "--create", "--", "/bin/sh", "-c", command]
    }

    func disconnect(_ offline: Bool) throws {
        let marker = root.appendingPathComponent("bin/ssh.offline")
        if offline { try Data().write(to: marker) } else { try FileManager.default.removeItem(at: marker) }
    }

    /// Shells to close on the Machine where they started, even if the Task moved.
    private var shells: [(task: String, id: String, machine: String)] = []

    func trackShell(_ task: String, id: String, on machine: String) {
        shells.append((task, id, machine))
    }

    func closeShell(_ task: String, id: String, on machine: String) async throws {
        _ = try await laptop.run(["desktop", "shell", task, "--id", id, "--close", "--started-on", machine], cwd: repo)
        shells.removeAll { $0 == (task, id, machine) }
    }

    func stop() async {
        for (task, id, machine) in shells {
            try? await closeShell(task, id: id, on: machine)
        }
        await laptopServer.stop()
        await miniServer.stop()
    }

    nonisolated func remove() {
        try? FileManager.default.removeItem(at: root)
    }

    private static func executable(_ url: URL, _ script: String) throws {
        try Data((script + "\n").utf8).write(to: url)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: url.path)
    }
}

@MainActor
func eventually(_ what: String, timeout: Duration = .seconds(20),
                        at location: SourceLocation = #_sourceLocation,
                        showing state: () -> String = { "" },
                        _ condition: () -> Bool) async throws {
    let deadline = ContinuousClock.now + timeout
    while !condition() {
        try #require(ContinuousClock.now < deadline, "Timed out: \(what) \(state())", sourceLocation: location)
        try await Task.sleep(for: .milliseconds(50))
    }
}
#endif
