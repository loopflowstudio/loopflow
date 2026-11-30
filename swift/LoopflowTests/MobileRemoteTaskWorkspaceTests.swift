#if os(macOS)
import Darwin
import Foundation
import Loopflow
import Testing
@testable import LoopflowMac
@testable import LoopflowMobile

/// A phone paired with the laptop follows a Task to mini through the laptop's server.
@Suite("A Task on another Machine through the phone", .serialized)
@MainActor
struct MobileRemoteTaskWorkspaceTests {
    @Test func everyViewOpensOnTheOwningMachine() async throws {
        try await withTwoMachines { world in
            let socket = try await world.laptopServer.location().path()
            let client = try await Self.phone(socket: socket)
            let id = try await world.createTask("Remote work")
            let task = try #require(try await client.task(id: id, directory: world.repo.path))
            _ = try await world.laptop.run(["task", "move", task.id, "--machine", "mini", "--json"], cwd: world.repo)

            // Not started: mini owns the Task but has no checkout for it yet.
            let files = TaskFilesTree(client: client, issue: task.id)
            await files.load("")
            #expect(files.notStarted)
            do {
                _ = try await client.query.taskChanges(issue: task.id)
                Issue.record("Changes of an unstarted Task must say Not started")
            } catch let refusal as ServerError { #expect(refusal.notStarted, "\(refusal)") }
            let shell = TerminalLink(client: client, task: task, target: .shell)
            shell.fit(columns: 80, rows: 24)
            defer { shell.close() }
            try await eventually("the shell says Not started", showing: { "\(shell.state)" }) { shell.state == .notStarted }
            // The one watch reads the unstarted Task, then fills Files in when mini checks it out.
            let watching = Task { await files.follow() }
            defer { watching.cancel() }
            try await eventually("the watch names mini before a checkout") { files.machineID != nil }
            #expect(files.notStarted)
            #expect(files.checkout == nil)

            let checkout = try await world.miniCheckout(task.id)
            try "changed on mini\n".write(to: checkout.appendingPathComponent("notes.txt"), atomically: true, encoding: .utf8)

            // Files: the tree and an unchanged file read from mini; the laptop never had a checkout.
            try await eventually("Files fills in once mini has the checkout", showing: { "\(files.listings)" }) {
                !files.notStarted && files.listing("")?.entries.map(\.path).contains("document.txt") == true
            }
            #expect(files.checkout == checkout.path)
            let entries = try #require(files.listing("")).entries.map(\.path)
            #expect(entries.contains("document.txt"), "\(entries)")
            let document = try await client.query.taskFile(issue: task.id, path: "document.txt")
            #expect(document.content == "unchanged on mini\n")

            // Changes: mini's uncommitted hunk.
            let changes = try await client.query.taskChanges(issue: task.id)
            #expect(changes.files.map(\.path).contains("notes.txt"), "\(changes.files)")
            let diff = try await client.query.taskDiff(issue: task.id, path: "notes.txt")
            #expect(diff.patch.contains("+changed on mini"), "\(diff.patch)")

            // Shell: the phone's shell starts in mini's checkout, and repeating its ID starts nothing.
            let size = TerminalGeometry(columns: 80, rows: 24)
            world.trackShell(task.id, id: RemoteMobileClient.shellID(task: task.id), on: world.miniID)
            try await client.start(.shell, task: task.id, request: "", size: size)
            try await client.start(.shell, task: task.id, request: "", size: size)
            let terminal = try await TerminalConnection.open(socket: socket, ticket: try await client.ticket(.shell, task: task.id))
            try terminal.type("pwd\r")
            try await terminal.waitFor(checkout.path)

            // Session: the Task's primary, prepared on mini, opens from the phone and takes input.
            let prepared = try await world.mini.run(["session", "resume", "--task", task.id, "--prepare", "--json", "-a", "claude"],
                                                    cwd: checkout)
            let session = try JSONDecoder().decode(SessionRecord.self, from: Data(prepared.utf8)).id
            let primary = try await client.primarySession(task: task.id)
            #expect(primary == session)
            // Open the Session on the phone, using Start it if the terminal has not opened yet.
            let ticket: String
            do {
                ticket = try await client.ticket(.session(session), task: task.id)
            } catch is SessionNotRunning {
                try await client.start(.session(session), task: task.id, request: UUID().uuidString, size: size)
                ticket = try await client.ticket(.session(session), task: task.id)
            }
            let viewer = try await TerminalConnection.open(socket: socket, ticket: ticket)
            // The provider's first line is on screen, from the snapshot if it printed
            // before the viewer attached; input typed before it is ready would be lost.
            try await viewer.waitFor("provider on mini in \(checkout.path)")
            try viewer.type("hello\r")
            try await viewer.waitFor("mini received hello")
            try viewer.type("quit\r")
            try await world.closeShell(task.id, id: RemoteMobileClient.shellID(task: task.id), on: world.miniID)

            // Mini goes away: the open watch and a new read both name it.
            // Keep ssh offline whenever mini's server is stopped so a watch retry
            // cannot run `lf server connect` into `ensure()` / `launchctl`.
            try world.disconnect(true)
            await world.miniServer.stop()
            await files.load("")
            guard case .failed(let failure)? = files.listings[""] else {
                Issue.record("Expected mini's outage, got \(String(describing: files.listings[""]))")
                return
            }
            #expect(failure.contains("mini"), "\(failure)")
            try await eventually("the watch reports mini's outage", showing: { "\(String(describing: files.unavailable))" }) {
                files.unavailable?.contains("mini") == true
            }

            // Mini returns: Try again reads the same checkout.
            _ = try await world.miniServer.status()
            try world.disconnect(false)
            try await eventually("the watch recovers", showing: { "\(String(describing: files.unavailable))" }) {
                files.unavailable == nil
            }
            await files.load("")
            #expect(files.listing("")?.entries.map(\.path).contains("document.txt") == true)
        }
    }

    @Test func aMoveIsFollowedAndAnOldShellAsksForANewOne() async throws {
        try await withTwoMachines { world in
            let socket = try await world.laptopServer.location().path()
            let client = try await Self.phone(socket: socket)
            let id = try await world.createTask("Moving work")
            let task = try #require(try await client.task(id: id, directory: world.repo.path))
            let laptopCheckout = try await world.laptop.json(["task", "checkout", task.id, "--json"], cwd: world.repo,
                                                             as: Checkout.self).worktree
            let size = TerminalGeometry(columns: 80, rows: 24)
            world.trackShell(task.id, id: RemoteMobileClient.shellID(task: task.id), on: world.laptopID)
            try await client.start(.shell, task: task.id, request: "", size: size)

            let files = TaskFilesTree(client: client, issue: task.id)
            await files.load("")
            let watching = Task { await files.follow() }
            defer { watching.cancel() }
            try await eventually("the watch reads the laptop's checkout") { files.checkout == laptopCheckout }

            _ = try await world.laptop.run(["task", "move", task.id, "--machine", "mini", "--json"], cwd: world.repo)
            let moved = try await world.miniCheckout(task.id)
            try "only on mini\n".write(to: moved.appendingPathComponent("mini.txt"), atomically: true, encoding: .utf8)

            // Files follows the Task to mini and reads its tree again.
            try await eventually("Files follows the Task to mini", showing: { "\(String(describing: files.machineID)) \(String(describing: files.unavailable))" }) {
                files.machineID.map { StructuredIdentity.prefixed($0, "home_") } == StructuredIdentity.prefixed(world.miniID, "home_")
                    && files.listing("")?.entries.map(\.path).contains("mini.txt") == true
            }
            #expect(files.checkout == moved.path)
            let changes = try await client.query.taskChanges(issue: task.id)
            #expect(changes.files.map(\.path).contains("mini.txt"), "\(changes.files)")

            // The phone's shell was started on the laptop. Reattaching reaches mini,
            // which never started it: the shell has ended there, and New shell starts one in mini's checkout.
            do {
                _ = try await client.ticket(.shell, task: task.id)
                Issue.record("mini must not attach a shell the laptop started")
            } catch is SessionNotRunning {}
            world.trackShell(task.id, id: RemoteMobileClient.shellID(task: task.id), on: world.miniID)
            try await client.start(.shell, task: task.id, request: "", size: size)
            let terminal = try await TerminalConnection.open(socket: socket, ticket: try await client.ticket(.shell, task: task.id))
            try terminal.type("pwd\r")
            try await terminal.waitFor(moved.path)
            try await world.closeShell(task.id, id: RemoteMobileClient.shellID(task: task.id), on: world.miniID)
            try await world.closeShell(task.id, id: RemoteMobileClient.shellID(task: task.id), on: world.laptopID)
        }
    }

    /// The phone speaks the mobile protocol to the laptop, using its Unix socket in place of Tailscale.
    private static func phone(socket: String) async throws -> RemoteMobileClient {
        let endpoint = ServerEndpoint(
            client: ServerClientIdentity(kind: "mobile", platform: "ios", name: "Loopflow", version: "test"),
            control: { try UnixSocketCarrier(path: socket, limit: ServerProtocol.maxMessage) },
            ticketed: { try UnixSocketCarrier(path: socket, limit: ServerProtocol.maxBulk) })
        let link = try await ServerLink.open(endpoint)
        await link.close()
        guard case .object(let machine) = link.welcome.machine, case .string(let id)? = machine["id"] else {
            throw RegistryQueryError("The laptop did not say who it is")
        }
        let address = try #require(URL(string: "https://laptop.invalid"))
        return RemoteMobileClient(savedMachine: SavedMachine(endpoint: address, machineID: id), endpoint: endpoint)
    }
}

extension TaskFilesTree {
    /// What `path` lists now, once read.
    fileprivate func listing(_ path: String) -> Listing? {
        guard case .value(let listing)? = listings[path] else { return nil }
        return listing
    }
}

/// A terminal ticket presented on the laptop's socket: after `bridged`, the
/// owner protocol, decoded as the phone's attachment decodes it.
@MainActor
private final class TerminalConnection {
    private let fd: Int32
    private var decoder = OwnerStream()
    private var text = ""

    private init(fd: Int32) { self.fd = fd }

    deinit { Darwin.close(fd) }

    static func open(socket: String, ticket: String) async throws -> TerminalConnection {
        let fd = try UnixSocketCarrier.connect(socket)
        let connection = TerminalConnection(fd: fd)
        var line = try JSONEncoder().encode(ServerClientMessage.attach(ticket: ticket))
        line.append(10)
        try UnixSocketCarrier.write(fd, line)
        let answer = try await Task.detached { try readLine(fd) }.value
        guard case .bridged = try ServerMessage(line: Data(answer.prefix(while: { $0 != 10 }))) else {
            throw RegistryQueryError("The ticket was not bridged: \(String(decoding: answer, as: UTF8.self))")
        }
        connection.decoder.expectAttachment(1)
        try UnixSocketCarrier.write(fd, OwnerStream.attachRequest(id: 1, columns: 80, rows: 24, name: "Loopflow iPhone"))
        return connection
    }

    func type(_ text: String) throws { try UnixSocketCarrier.write(fd, OwnerStream.input(Data(text.utf8))) }

    /// Read the terminal until it has shown `expected`. Line breaks are ignored: a snapshot
    /// soft-wraps a line longer than the 80 columns, as a long checkout path is on CI.
    func waitFor(_ expected: String) async throws {
        let deadline = ContinuousClock.now + .seconds(20)
        while !text.filter({ $0 != "\r" && $0 != "\n" && $0 != "\r\n" }).contains(expected) {
            guard ContinuousClock.now < deadline else { throw RegistryQueryError("The terminal never showed \(expected): \(text)") }
            let fd = fd
            let bytes = try await Task.detached { try readSome(fd, timeout: 1) }.value
            for event in try decoder.receive(bytes) {
                switch event {
                case .snapshot(let data), .output(let data): text += String(decoding: data, as: UTF8.self)
                default: break
                }
            }
        }
    }
}

/// What has arrived, waiting up to `timeout` seconds; empty at the end of the stream or after the wait.
private func readSome(_ fd: Int32, timeout: Int? = nil) throws -> Data {
    if let timeout {
        var poll = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
        guard Darwin.poll(&poll, 1, Int32(timeout * 1000)) > 0 else { return Data() }
    }
    var chunk = [UInt8](repeating: 0, count: 65536)
    let count = Darwin.read(fd, &chunk, chunk.count)
    guard count >= 0 else { throw RegistryQueryError("Socket read failed") }
    return Data(chunk.prefix(count))
}

/// One newline-ended line, read a byte at a time so nothing after it is taken.
private func readLine(_ fd: Int32) throws -> Data {
    var line = Data()
    var byte: UInt8 = 0
    while Darwin.read(fd, &byte, 1) == 1 {
        line.append(byte)
        if byte == 10 { return line }
    }
    throw RegistryQueryError("The connection closed before answering: \(String(decoding: line, as: UTF8.self))")
}

#endif
