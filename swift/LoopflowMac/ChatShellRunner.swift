import Darwin
import Foundation
import Loopflow
import Synchronization

/// Runs an explicitly submitted composer command, with no inherited stdin.
enum ChatShellRunner {
    private static let outputLimit = 64 * 1024

    static func run(_ command: String, directory: String, timeout: Duration = .seconds(15)) async throws -> ChatAttachment {
        let cancelled = Mutex(false)
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                // Waiting on process I/O must not occupy Swift's cooperative executor.
                DispatchQueue.global(qos: .userInitiated).async {
                    continuation.resume(with: Result {
                        try capture(command, directory: directory, timeout: timeout) {
                            if cancelled.withLock({ $0 }) { throw CancellationError() }
                        }
                    })
                }
            }
        } onCancel: {
            cancelled.withLock { $0 = true }
        }
    }

    private static func capture(
        _ command: String, directory: String, timeout: Duration, checkCancellation: () throws -> Void
    ) throws -> ChatAttachment {
        try checkCancellation()
        let pipe = Pipe()
        let reader = pipe.fileHandleForReading
        let writer = pipe.fileHandleForWriting
        let fd = reader.fileDescriptor
        try check(fcntl(fd, F_SETFL, O_NONBLOCK) < 0 ? errno : 0)
        try check(fcntl(fd, F_SETFD, FD_CLOEXEC) < 0 ? errno : 0)
        try check(fcntl(writer.fileDescriptor, F_SETFD, FD_CLOEXEC) < 0 ? errno : 0)
        let pid = try spawn(command, directory: directory, output: writer.fileDescriptor)
        try? writer.close()

        // Leave the group leader unreaped until the whole group has been
        // signaled. Its PID still names this command, even if it exited first.
        var status: Int32 = 0
        func reap() -> Int32 {
            kill(-pid, SIGKILL)
            while waitpid(pid, &status, 0) < 0 && errno == EINTR {}
            return status
        }
        func terminate() {
            if kill(-pid, SIGTERM) == 0 { _ = poll(nil, 0, 75) }
        }

        let deadline = ContinuousClock.now + timeout
        var wake = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
        var buffer = [UInt8](repeating: 0, count: 8192)
        var output = Data()
        var truncated = false
        var eof = false
        func drain() throws {
            // A continuous writer must not starve the deadline/cancellation check.
            for _ in 0..<16 where !eof {
                let count = buffer.withUnsafeMutableBytes { read(fd, $0.baseAddress, $0.count) }
                if count == 0 { eof = true; return }
                if count < 0 {
                    if errno == EAGAIN || errno == EINTR { return }
                    throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
                }
                let kept = min(count, outputLimit - output.count)
                output.append(contentsOf: buffer.prefix(kept))
                truncated = truncated || kept < count
            }
        }

        func hasExited() throws -> Bool {
            var info = siginfo_t()
            let result = waitid(P_PID, id_t(pid), &info, WEXITED | WNOHANG | WNOWAIT)
            if result < 0 && errno != EINTR { try check(errno) }
            return info.si_pid == pid
        }

        var timedOut = false
        do {
            while true {
                try checkCancellation()
                timedOut = ContinuousClock.now >= deadline
                if timedOut { break }
                if try hasExited() { break }
                try drain()
                // At EOF, still wait for the actual command to exit.
                if eof {
                    _ = poll(nil, 0, 20)
                } else {
                    _ = poll(&wake, 1, 20)
                }
            }
        } catch {
            terminate()
            _ = reap()
            throw error
        }

        if timedOut { terminate() }
        status = reap()
        try checkCancellation()
        try drain()
        var text = String(decoding: output, as: UTF8.self)
        if timedOut { text += (text.isEmpty || text.hasSuffix("\n") ? "" : "\n") + "[Command timed out]\n" }
        let signal = status & 0x7f
        let code: Int32 = timedOut ? 124 : signal == 0 ? (status >> 8) & 0xff : 128 + signal
        return .shell(command: command, output: text, exitCode: code, truncated: truncated)
    }

    private static func spawn(_ command: String, directory: String, output: Int32) throws -> pid_t {
        var actions: posix_spawn_file_actions_t?
        try check(posix_spawn_file_actions_init(&actions))
        defer { posix_spawn_file_actions_destroy(&actions) }
        try check(posix_spawn_file_actions_addchdir(&actions, directory))
        try check(posix_spawn_file_actions_addopen(&actions, STDIN_FILENO, "/dev/null", O_RDONLY, 0))
        try check(posix_spawn_file_actions_adddup2(&actions, output, STDOUT_FILENO))
        try check(posix_spawn_file_actions_adddup2(&actions, output, STDERR_FILENO))
        try check(posix_spawn_file_actions_addclose(&actions, output))

        var attrs: posix_spawnattr_t?
        try check(posix_spawnattr_init(&attrs))
        defer { posix_spawnattr_destroy(&attrs) }
        try check(posix_spawnattr_setpgroup(&attrs, 0))
        try check(posix_spawnattr_setflags(&attrs, Int16(POSIX_SPAWN_SETPGROUP | POSIX_SPAWN_CLOEXEC_DEFAULT)))

        let argv: [UnsafeMutablePointer<CChar>?] = [strdup("zsh"), strdup("-lc"), strdup(command), nil]
        defer { for arg in argv { free(arg) } }
        guard argv.dropLast().allSatisfy({ $0 != nil }) else { throw POSIXError(.ENOMEM) }
        var pid: pid_t = 0
        try check(posix_spawn(&pid, "/bin/zsh", &actions, &attrs, argv, environ))
        return pid
    }

    private static func check(_ error: Int32) throws {
        if error != 0 { throw POSIXError(POSIXErrorCode(rawValue: error) ?? .EIO) }
    }
}
