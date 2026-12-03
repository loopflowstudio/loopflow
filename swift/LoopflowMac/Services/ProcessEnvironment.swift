// Shared environment helpers for child processes spawned by the Loopflow GUI.
//
// GUI-launched apps inherit a minimal PATH (/usr/bin:/bin:/usr/sbin:/sbin) that
// doesn't include Homebrew, ~/.local/bin, or ~/.cargo/bin. Anything Loopflow
// shells out to — git and lf — inherits that, so execvp can't
// find user-installed binaries. Pipe child envs through `enrichedPath` so they
// resolve the same binaries the user's shell would. This covers only what Swift
// starts: lf repairs its own PATH from `os_process::TOOL_DIRS`.

import Foundation

enum GUIProcessEnvironment {
    static func enrichedPath(from existing: String?) -> String {
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        let candidates = [
            "\(home)/.local/bin",
            "/opt/homebrew/bin",
            "/opt/homebrew/sbin",
            "/usr/local/bin",
            "/usr/local/sbin",
            "\(home)/.cargo/bin",
        ]
        let existingComponents = existing?.split(separator: ":").map(String.init) ?? []
        var seen = Set(existingComponents)
        var prepended: [String] = []
        for dir in candidates where !seen.contains(dir) {
            prepended.append(dir)
            seen.insert(dir)
        }
        return (prepended + existingComponents).joined(separator: ":")
    }

    static func enriched(_ env: [String: String]) -> [String: String] {
        var copy = env
        // Launches select this app's protocol, including nested commands.
        copy["PATH"] = enrichedPath(from: env["PATH"])
        let lf = LocalWaveAgentLauncher.machineLf(environment: env)
        if let helper = try? lf.path {
            copy["LF_BIN"] = helper
            copy["PATH"] = URL(filePath: helper).deletingLastPathComponent().path + ":" + (copy["PATH"] ?? "")
        } else if !lf.startsServer {
            copy.removeValue(forKey: "LF_BIN")
        }
        // The GUI is a new human control surface, not a continuation of the
        // Work process that opened it. Retain Machine routing and native provider configuration.
        for key in ["LF_WAVE_ID", "LF_EXECUTION_ID", "LF_CAPTURE_KEY", "LF_RUN_DIR", "LF_TRACE_ID", "LF_PROCESS_ID",
                    "LF_AS", "LF_GRAPH_ID", "LF_AGENT_CALLER",
                    "LOOPFLOW_DIRECTIVE_FILE",
                    "LF_TERMINAL_ID", "LF_TERMINAL_TTY"] {
            copy.removeValue(forKey: key)
        }
        // Embedded terminals are their own terminal. A launcher's terminal
        // session and agent output policy (`open` passes both through) would
        // otherwise strip color and paging from every pane. Native provider
        // credentials and homes share those prefixes and remain available.
        for key in copy.keys where !nativeProviderKeys.contains(key)
            && (launcherTerminalKeys.contains(key)
                || launcherTerminalPrefixes.contains(where: key.hasPrefix)) {
            copy.removeValue(forKey: key)
        }
        // `lf open` and `lf desktop` from any child address this app, not the
        // launcher's host or another installed Loopflow.
        copy["LF_DESKTOP"] = Bundle.main.bundleIdentifier ?? "com.loopflow.mac"
        return copy
    }

    private static let launcherTerminalKeys: Set<String> = [
        "NO_COLOR", "FORCE_COLOR", "CLICOLOR", "CLICOLOR_FORCE", "COLORTERM",
        "TERM", "TERM_PROGRAM", "TERM_PROGRAM_VERSION", "TMUX", "TMUX_PANE",
        "CI", "PAGER", "GIT_PAGER", "GH_PAGER", "AI_AGENT", "CLAUDECODE",
    ]
    private static let nativeProviderKeys: Set<String> = [
        "CODEX_HOME", "CODEX_ACCESS_TOKEN", "CODEX_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN",
    ]
    private static let launcherTerminalPrefixes = ["WARP_", "REX_", "CMUX_", "HERDR_", "CLAUDE_CODE_", "CODEX_"]
}
