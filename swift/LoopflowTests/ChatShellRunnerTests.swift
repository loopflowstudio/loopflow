import Darwin
import Foundation
import Testing
@testable import Loopflow
@testable import LoopflowMac

struct ChatShellRunnerTests {
    @Test func usesTheCheckoutAndCombinesOutputWithExitStatus() async throws {
        try await inCheckout { directory in
            let command = "read unexpected && exit 9; pwd -P; cat marker; print -u2 stderr; exit 7"
            let result = try await ChatShellRunner.run(command, directory: directory.path)
            let physicalPath = try #require(realpath(directory.path, nil))
            defer { free(physicalPath) }
            #expect(result == .shell(command: command,
                                     output: String(cString: physicalPath) + "\ncheckout\nstderr\n",
                                     exitCode: 7, truncated: false))
        }
    }

    @Test func drainsExcessOutputWithoutBlockingOrGrowingTheAttachment() async throws {
        let command = "head -c 131072 /dev/zero | tr '\\000' x; print -u2 done"
        let result = try await ChatShellRunner.run(command, directory: NSTemporaryDirectory())
        #expect(result == .shell(command: command, output: String(repeating: "x", count: 65_536),
                                 exitCode: 0, truncated: true))
    }

    @Test func aMissingCheckoutDoesNotFallBackToTheAppDirectory() async throws {
        let missing = NSTemporaryDirectory() + UUID().uuidString
        await #expect(throws: POSIXError.self) {
            try await ChatShellRunner.run("pwd", directory: missing)
        }
    }

    @Test func deadlineKeepsOutputAndStopsTheCommandGroup() async throws {
        try await inCheckout { directory in
            let command = "trap '' TERM; sleep 30 & echo $! > child; print before-timeout; wait"
            let result = try await ChatShellRunner.run(command, directory: directory.path, timeout: .seconds(1))
            #expect(result == .shell(command: command, output: "before-timeout\n[Command timed out]\n",
                                     exitCode: 124, truncated: false))
            try await expectChildGone(in: directory)
        }
    }

    @Test func cancelReapsTheCommandAndStopsItsChild() async throws {
        try await inCheckout { directory in
            let task = Task {
                try await ChatShellRunner.run("trap '' TERM; sleep 30 & echo $! > child; wait", directory: directory.path)
            }
            defer { task.cancel() }
            // A busy AppKit test must not delay issuing cancellation until the runner times out.
            let deadline = ContinuousClock.now + .seconds(3)
            while childPID(in: directory) == nil {
                try #require(ContinuousClock.now < deadline, "The shell did not publish its child PID")
                try await Task.sleep(for: .milliseconds(20))
            }
            task.cancel()
            await #expect(throws: CancellationError.self) { try await task.value }
            try await expectChildGone(in: directory)
        }
    }

    private func inCheckout(_ body: (URL) async throws -> Void) async throws {
        let directory = URL(fileURLWithPath: NSTemporaryDirectory()).appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        try Data("checkout\n".utf8).write(to: directory.appending(path: "marker"))
        try await body(directory)
    }

    private func childPID(in directory: URL) -> pid_t? {
        (try? String(contentsOf: directory.appending(path: "child"), encoding: .utf8))
            .flatMap { pid_t($0.trimmingCharacters(in: .whitespacesAndNewlines)) }
    }

    private func expectChildGone(in directory: URL) async throws {
        let pid = try #require(childPID(in: directory))
        try await eventually("child from this shell process group exited", timeout: .seconds(3)) {
            kill(pid, 0) == -1 && errno == ESRCH
        }
    }
}
