import SwiftUI

struct CodeSyntaxHighlighter {
    private let tokens: NSRegularExpression?

    init(path: String, enabled: Bool) {
        let ext = (path as NSString).pathExtension.lowercased()
        switch ext {
        case "swift", "rs", "js", "jsx", "ts", "tsx", "json", "html": tokens = enabled ? Self.slashes : nil
        case "py", "sh", "bash", "zsh", "toml", "yaml", "yml": tokens = enabled ? Self.hash : nil
        case "md", "markdown": tokens = enabled ? Self.markdown : nil
        default: tokens = nil
        }
    }

    private static let spans = #"("(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\b\d+(?:\.\d+)?\b)|(\b(?:as|async|await|break|case|class|const|def|else|enum|export|false|fn|for|from|func|function|guard|if|impl|import|in|let|match|mod|mut|nil|None|null|private|pub|public|return|self|static|struct|switch|throw|true|try|use|var|while)\b|</?[\w-]+)"#
    private static let slashes = try? NSRegularExpression(pattern: #"(//.*|<!--.*)|"# + spans)
    private static let hash = try? NSRegularExpression(pattern: #"(#.*)|"# + spans)
    private static let markdown = try? NSRegularExpression(pattern: #"^(>.*)|(\x60[^\x60]*\x60)|^(#+ .*)"#)

    func text(_ line: Substring, palette: LoopflowPalette) -> Text {
        guard let tokens, line.utf8.count <= 2_000 else { return Text(verbatim: String(line)) }
        let source = String(line)
        var result = AttributedString(source)
        for match in tokens.matches(in: source, range: NSRange(source.startIndex..., in: source)) {
            guard let range = Range(match.range, in: source),
                  let span = Range(range, in: result) else { continue }
            result[span].foregroundColor = match.range(at: 1).location != NSNotFound ? palette.textSecondary
                : match.range(at: 2).location != NSNotFound ? palette.emphasisInk : palette.linkInk
        }
        return Text(result)
    }
}
