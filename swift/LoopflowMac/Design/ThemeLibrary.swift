import LoopflowDesign
import Foundation

/// Where theme files live; Loopflow writes only `themes`. The `theme:` choice is the server's.
struct ThemePaths: Equatable {
    var themes: URL
    var ghostty: URL?

    static var standard: Self {
        let environment = ProcessInfo.processInfo.environment
        let home = URL(fileURLWithPath: NSHomeDirectory(), isDirectory: true)
        let lf = environment["LF_HOME"].flatMap { $0.isEmpty ? nil : URL(fileURLWithPath: $0, isDirectory: true) }
            ?? home.appendingPathComponent(".lf", isDirectory: true)
        let xdg = environment["XDG_CONFIG_HOME"].flatMap { $0.isEmpty ? nil : URL(fileURLWithPath: $0, isDirectory: true) }
            ?? home.appendingPathComponent(".config", isDirectory: true)
        return Self(themes: lf.appendingPathComponent("themes", isDirectory: true),
                    ghostty: xdg.appendingPathComponent("ghostty/themes", isDirectory: true))
    }
}

extension ThemeLibrary {
    mutating func read(_ directory: URL, from source: Source) {
        guard let files = try? ThemeFile.directory(directory) else { return }
        for url in files {
            add(url.lastPathComponent, from: source) { try ThemeFile.read(url) }
        }
    }
}
