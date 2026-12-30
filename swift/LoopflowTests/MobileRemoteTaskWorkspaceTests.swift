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
            let disconnect = ShellStartDisconnect()
            let client = try await world.phone(disconnect: disconnect)
            let id = try await world.createTask("Remote work")
            let task = try await client.task(id: id)
            _ = try await world.laptop.run(["task", "move", task.id, "--machine", "mini", "--json"], cwd: world.repo)

            // Not started: mini owns the Task but has no checkout for it yet.
            let files = TaskFilesTree(client: client, issue: task.id)
            await files.load("")
            #expect(files.notStarted)
            do {
                _ = try await client.query.workChanges(work: WorkId(task.id))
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
            let document = try await client.file(task: task.id, path: "document.txt")
            #expect(document.content == "unchanged on mini\n")

            // Changes: mini's uncommitted hunk.
            let changes = try await client.query.workChanges(work: WorkId(task.id))
            #expect(changes.files.map(\.path).contains("notes.txt"), "\(changes.files)")
            let diff = try await client.query.workDiff(work: WorkId(task.id), path: "notes.txt")
            #expect(diff.patch.contains("+changed on mini"), "\(diff.patch)")

            // Try again gets as far as the first start, but the connection drops.
            await disconnect.arm()
            let held = try await client.shell(task: task.id)
            world.trackShell(held)
            let shellScreen = TerminalScreen(shell)
            await shell.open()
            guard case .disconnected = shell.state else {
                Issue.record("Expected the first start to lose its connection, got \(shell.state)")
                return
            }
            // Reconnect on the same link still starts the first shell on mini.
            await shell.open()
            try await shellScreen.checkDirectory(checkout.path)

            // A clean quit leaves a saved Session for the phone to continue.
            // Mini's recovery pass starts a prepared Session on its own.
            let conversation = try world.mini.startTerminal(
                [world.mini.binary, "session", "resume", "--work", task.id, "-a", "claude"], cwd: checkout)
            try await conversation.waitFor("provider on mini")
            conversation.send("quit\r")
            try await conversation.waitFor("mini received quit")
            let stopped = try await conversation.finish()
            try #require(stopped.status == 0, "\(stopped.output)")
            let session = try #require(try await client.primarySession(task: task.id))
            let viewer = TerminalLink(client: client, task: task, target: .session(session))
            defer { viewer.close() }
            let sessionScreen = TerminalScreen(viewer)
            try await eventually("the saved Session offers to continue", showing: { "\(viewer.state)" }) { viewer.state != .opening }
            try #require(viewer.state == .notRunning)
            await viewer.start()
            // The provider's first line is on screen, from the snapshot if it printed
            // before the viewer attached; input typed before it is ready would be lost.
            try await sessionScreen.waitFor("provider on mini in \(checkout.path)")
            viewer.send(Data("hello\r".utf8))
            try await sessionScreen.waitFor("mini received hello in \(checkout.path)")
            viewer.send(Data("quit\r".utf8))
            try await eventually("the Session ends", showing: { "\(viewer.state)" }) { viewer.state == .ended }
            try await world.closeShell(held)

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
            #expect(failure.machine?.contains("mini") == true, "\(failure)")
            try await eventually("the watch reports mini's outage", showing: { "\(String(describing: files.unavailable))" }) {
                files.unavailable?.line.contains("mini") == true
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

    @Test func newWorkIsFiledUnderARepositoryAndRecoveredByItsRequest() async throws {
        try await withTwoMachines { world in
            let client = try await world.phone()
            // The repository has Work once it has filed something.
            _ = try await world.createTask("Existing work")
            _ = try await world.laptop.run(["set", "--global", "default_agent", "claude"], cwd: world.repo)
            let joined = AsyncThrowingStream<Reading<MobileWorkTree>, any Error>.makeStream(bufferingPolicy: .bufferingNewest(1))
            let observation = client.observeTasks { result in joined.continuation.yield(with: result) }
            defer { observation.close() }
            var readings = joined.stream.makeAsyncIterator()
            let reading = try await readings.next()
            let destinations = try #require(reading?.value?.destinations(on: client.machineID))
            let repository = try #require(destinations.repositories.first)
            #expect(repository.registration.launchable)
            #expect(repository.registration.path.hasSuffix(world.repo.path), "\(repository)")
            let submission = MobileTaskSubmission(id: UUID(), machineID: client.machineID, machineName: destinations.machineName,
                repository: repository.id, repositoryName: repository.name, request: "Fix the retry test", submittedAt: .now)
            let answer = try await client.create(submission)

            // A lost answer: ask the Machine for the same request.
            let lookup = try #require(try await client.receipt(submission.id))
            #expect(lookup.creationId == submission.id.uuidString.lowercased())
            #expect(lookup.disposition == .complete)
            #expect(lookup.taskId == answer.receipt.task.id)
            let task = try await client.task(id: try #require(lookup.taskId))
            #expect(task.title == "Fix the retry test")
            let works = try await client.query.works()
            #expect(works.filter { $0.title == "Fix the retry test" }.map(\.parentId) == [repository.id])
        }
    }

    @Test func thePhoneChangesWorkAnotherMachineOwnsByItsID() async throws {
        try await withTwoMachines { world in
            let client = try await world.phone()
            let id = try await world.createTask("Changed from the phone")
            _ = try await world.laptop.run(["task", "move", id, "--machine", "mini", "--json"], cwd: world.repo)
            let work = WorkId(id)
            func change(_ write: ServedWrite) async throws -> Work {
                _ = try await client.change(write, requestID: UUID().uuidString)
                return try await client.query.workDetail(id).work
            }

            _ = try await change(.workAuto(work: work, auto: false, reason: nil, machine: nil))
            // Ownership is recorded where the Work runs; the laptop's saved copy follows by sync.
            func ownerOnMini() async throws -> String? {
                try await world.mini.json(["work", "show", id, "--json"], cwd: world.repo, as: WorkDetail.self).work.owner?.person
            }
            _ = try await change(.workUnassign(work: work))
            #expect(try await ownerOnMini() == nil)
            _ = try await change(.workClaim(work: work))
            #expect(try await ownerOnMini() != nil)
            #expect(try await change(.workComplete(work: work, children: nil)).ended?.reason == .completed)
            #expect(try await change(.workReopen(work: work)).ended == nil)
        }
    }

    @Test func aMoveIsFollowedAndAnOldShellAsksForANewOne() async throws {
        try await withTwoMachines { world in
            let client = try await world.phone()
            let id = try await world.createTask("Moving work")
            let task = try await client.task(id: id)
            let laptopCheckout = try await world.laptop.json(["task", "checkout", task.id, "--json"], cwd: world.repo,
                                                             as: Checkout.self).worktree
            let size = TerminalGeometry(columns: 80, rows: 24)
            let laptopShell = try await client.shell(task: task.id)
            world.trackShell(laptopShell)
            // Open an already-running shell so attaching is what turns off auto-start.
            try await client.start(.shell, task: task.id, size: size)
            let shell = TerminalLink(client: client, task: task, target: .shell)
            defer { shell.close() }
            let screen = TerminalScreen(shell)
            try await screen.checkDirectory(laptopCheckout)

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
            let changes = try await client.query.workChanges(work: WorkId(task.id))
            #expect(changes.files.map(\.path).contains("mini.txt"), "\(changes.files)")

            // The phone's shell was started on the laptop. Reattaching reaches mini,
            // which never started it: the shell has ended there, and New shell starts one in mini's checkout.
            let miniShell = try await client.shell(task: task.id)
            world.trackShell(miniShell)
            await shell.open()
            try #require(shell.state == .ended, "Reopening after a move must offer New shell")
            await shell.start()
            try await screen.checkDirectory(moved.path)
            try await world.closeShell(miniShell)
            try await world.closeShell(laptopShell)
        }
    }
}

private extension TwoMachines {
    /// The phone speaks the mobile protocol to the laptop, using its Unix socket in place of Tailscale.
    func phone(disconnect: ShellStartDisconnect? = nil) async throws -> RemoteMobileClient {
        let socket = try await laptopServer.location().path()
        // The Tailscale listener opens after the server holds its Machine identity.
        // Mirror that readiness gate when connecting directly to the Unix socket.
        let local = ServerEndpoint.unix(path: socket)
        let deadline = ContinuousClock.now + .seconds(20)
        while true {
            let link = try await ServerLink.open(local)
            await link.close()
            if link.welcome.machine != .null { break }
            try #require(ContinuousClock.now < deadline, "Laptop server did not read its Machine identity")
            try await Task.sleep(for: .milliseconds(50))
        }

        let endpoint = ServerEndpoint(
            client: ServerClientIdentity(kind: "mobile", platform: "ios", name: "Loopflow", version: "test"),
            control: {
                let carrier = try UnixSocketCarrier(path: socket, limit: ServerProtocol.maxMessage)
                guard let disconnect else { return carrier }
                return ShellStartCarrier(carrier: carrier, disconnect: disconnect)
            },
            ticketed: { try UnixSocketCarrier(path: socket, limit: ServerProtocol.maxBulk) })
        let address = try #require(URL(string: "https://laptop.invalid"))
        return RemoteMobileClient(savedMachine: SavedMachine(endpoint: address, machineID: laptopID), endpoint: endpoint) { _, ticket in
            try await UnixTerminalCarrier.open(path: socket, ticket: ticket)
        }
    }
}

private actor ShellStartDisconnect {
    private var armed = false

    func arm() { armed = true }

    func drops(_ message: Data) throws -> Bool {
        guard armed,
              let request = try JSONSerialization.jsonObject(with: message) as? [String: Any],
              let operation = request["operation"] as? [String: Any],
              operation["kind"] as? String == "workspace.shell.start" else { return false }
        armed = false
        return true
    }
}

private struct ShellStartCarrier: ServerCarrier {
    let carrier: UnixSocketCarrier
    let disconnect: ShellStartDisconnect

    func send(_ message: Data) async throws {
        if try await disconnect.drops(message) {
            // EOF ends ServerLink and fails the pending start before Reconnect.
            await carrier.close()
            return
        }
        try await carrier.send(message)
    }

    func receive() async throws -> Data? { try await carrier.receive() }
    func close() async { await carrier.close() }
}

extension TaskFilesTree {
    /// What `path` lists now, once read.
    fileprivate func listing(_ path: String) -> Listing? {
        guard case .value(let listing)? = listings[path] else { return nil }
        return listing
    }
}

@MainActor
private final class TerminalScreen {
    private let link: TerminalLink
    private var text = ""

    init(_ link: TerminalLink) {
        self.link = link
        link.render = { [weak self] data, clear in
            if clear { self?.text = "" }
            self?.text += String(decoding: data, as: UTF8.self)
        }
        link.fit(columns: 80, rows: 24)
    }

    func checkDirectory(_ path: String) async throws {
        try await eventually("the shell is live", showing: { "\(link.state)" }) { link.state == .live }
        link.send(Data("printf 'cwd=%s\\n' \"$PWD\"\r".utf8))
        try await waitFor("cwd=\(path)")
    }

    func waitFor(_ expected: String) async throws {
        try await eventually("the terminal shows \(expected)", showing: { "\(link.state): \(text)" }) {
            // A snapshot soft-wraps at the phone's grid width.
            link.state == .live && text.filter { !$0.isNewline }.contains(expected)
        }
    }
}

/// The laptop's socket carries the same terminal bytes as the phone's WebSocket.
@MainActor
private final class UnixTerminalCarrier: TerminalCarrier {
    private let fd: Int32

    private init(fd: Int32) { self.fd = fd }

    deinit { Darwin.close(fd) }

    static func open(path: String, ticket: String) async throws -> UnixTerminalCarrier {
        let connection = UnixTerminalCarrier(fd: try UnixSocketCarrier.connect(path))
        do {
            var line = try JSONEncoder().encode(ServerClientMessage.attach(ticket: ticket))
            line.append(10)
            try await connection.sendBytes(line)
            let answer = try await connection.read(throughNewline: true)
            guard case .bridged = try ServerMessage(line: answer) else {
                throw RegistryQueryError("The ticket was not bridged: \(String(decoding: answer, as: UTF8.self))")
            }
            return connection
        } catch {
            connection.close()
            throw error
        }
    }

    func close() { Darwin.shutdown(fd, SHUT_RDWR) }

    func sendBytes(_ bytes: Data) async throws {
        try await withCheckedThrowingContinuation { (reply: CheckedContinuation<Void, any Error>) in
            DispatchQueue.global().async { [self] in
                reply.resume(with: Result { try UnixSocketCarrier.write(fd, bytes) })
            }
        }
    }

    func receiveBytes() async throws -> Data { try await read(throughNewline: false) }

    private func read(throughNewline: Bool) async throws -> Data {
        try await withCheckedThrowingContinuation { reply in
            DispatchQueue.global().async { [self] in
                reply.resume(with: Result {
                    // Admission ends at the newline. Leave the terminal stream in the socket.
                    var chunk = [UInt8](repeating: 0, count: throughNewline ? 1 : 65536)
                    var bytes = Data()
                    repeat {
                        let count = Darwin.read(fd, &chunk, chunk.count)
                        if count < 0 && errno == EINTR { continue }
                        guard count > 0 else { throw RegistryQueryError(ServerLink.disconnected) }
                        if throughNewline && chunk[0] == 10 { return bytes }
                        bytes.append(contentsOf: chunk.prefix(count))
                    } while throughNewline || bytes.isEmpty
                    return bytes
                })
            }
        }
    }
}

#endif
