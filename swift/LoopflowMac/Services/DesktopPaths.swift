import Foundation

/// Where Desktop's own files live inside the Machine.
enum DesktopPaths {
    /// The Machine this process is on: `LF_HOME`, else `~/.lf`.
    static var machineHome: URL {
        ProcessInfo.processInfo.environment["LF_HOME"].flatMap { $0.isEmpty ? nil : URL(fileURLWithPath: $0) }
            ?? URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent(".lf", isDirectory: true)
    }

    /// Where Desktop keeps what it saves inside the Machine.
    static var homeDirectory: URL { machineHome.appendingPathComponent("desktop-cache", isDirectory: true) }
}
