import Foundation

@MainActor
enum ChatComposerMarkdown {
    enum Style: Equatable {
        case marker, strong, emphasis, code, quote
    }

    struct Span: Equatable {
        let range: NSRange
        let style: Style
    }

    struct Edit: Equatable {
        let range: NSRange
        let replacement: String
        let caret: Int
    }

    static let stylingLimit = 16_384
    private static let list = /\A([ \t]*)(?:((?:> ?)+)|([-+*] )(\[[ xX]\] )?|([0-9]+)\. )/
    private static let fence = /\A([ \t]*)(`{3,}|~{3,})(.*)/
    private static let block = /\A[ \t]*(#{1,6}[ \t]+|(?:> ?)+)/
    // Inline code takes precedence over emphasis inside it. The composer is a
    // lightweight editor and leaves unmatched syntax in the base style.
    private static let inline = /\\.|(?:`([^`\r\n]+)`|\*\*([^*\r\n]+)\*\*|\*([^*\r\n]+)\*)/

    private struct Fence {
        let indent: Substring
        let marker: Substring
        let suffix: Substring

        @MainActor init?(_ line: String) {
            guard let match = line.prefixMatch(of: fence) else { return nil }
            (_, indent, marker, suffix) = match.output
        }

        func closes(_ opener: Fence) -> Bool {
            marker.first == opener.marker.first && marker.count >= opener.marker.count
                && suffix.allSatisfy(\.isWhitespace)
        }
    }

    static func continueNewline(in text: String, selection: NSRange) -> Edit {
        let source = text as NSString
        let line = source.lineRange(for: NSRange(location: selection.location, length: 0))
        let before = source.substring(with: NSRange(location: line.location, length: selection.location - line.location))
        func insert(_ replacement: String, caretOffset: Int? = nil) -> Edit {
            Edit(range: selection, replacement: replacement, caret: selection.location + (caretOffset ?? replacement.utf16.count))
        }
        // Let a selection crossing a line break behave like a native replacement.
        let tail = source.substring(from: NSMaxRange(selection))
        if source.substring(with: selection).contains(where: \.isNewline) { return insert("\n") }
        var open: Fence?
        source.enumerateSubstrings(in: NSRange(location: 0, length: line.location), options: .byLines) { text, _, _, _ in
            guard let text, let token = Fence(text) else { return }
            if let opener = open {
                if token.closes(opener) { open = nil }
            } else {
                open = token
            }
        }
        if open != nil { return insert("\n") }
        let after = tail.prefix(while: { !$0.isNewline })
        if let opener = Fence(before), after.allSatisfy(\.isWhitespace) {
            let hasCloser = tail.split(whereSeparator: \.isNewline).dropFirst(after.isEmpty ? 0 : 1)
                .contains { Fence(String($0))?.closes(opener) == true }
            if hasCloser { return insert("\n" + opener.indent) }
            return insert("\n" + opener.indent + "\n" + opener.indent + opener.marker,
                          caretOffset: 1 + opener.indent.utf16.count)
        }

        guard let prefix = before.prefixMatch(of: list) else { return insert("\n") }
        if before[prefix.range.upperBound...].allSatisfy(\.isWhitespace), after.allSatisfy(\.isWhitespace) {
            return Edit(range: NSRange(location: line.location, length: NSMaxRange(selection) - line.location),
                        replacement: "", caret: line.location)
        }
        let (_, indent, quote, bullet, checkbox, number) = prefix.output
        if let quote { return insert("\n" + indent + quote + (quote.hasSuffix(" ") ? "" : " ")) }
        if let bullet { return insert("\n" + indent + bullet + (checkbox == nil ? "" : "[ ] ")) }
        if let number, let value = Int(number), value < Int.max { return insert("\n\(indent)\(value + 1). ") }
        return insert("\n")
    }

    static func styleSpans(in text: String, selection: NSRange?) -> [Span] {
        let length = text.utf16.count
        guard length <= stylingLimit else { return [] }

        var spans: [Span] = []
        func add(_ range: NSRange, _ style: Style) {
            if range.length > 0 { spans.append(Span(range: range, style: style)) }
        }
        func dim(_ marker: NSRange, in span: NSRange) {
            if let selection, selection.location <= NSMaxRange(span), NSMaxRange(selection) >= span.location { return }
            add(marker, .marker)
        }

        var open: Fence?
        (text as NSString).enumerateSubstrings(in: NSRange(location: 0, length: length), options: .byLines) { line, range, _, _ in
            guard let line else { return }
            func documentRange(_ bounds: Range<String.Index>) -> NSRange {
                let local = NSRange(bounds, in: line)
                return NSRange(location: range.location + local.location, length: local.length)
            }

            if let token = Fence(line), open == nil || open.map(token.closes) == true {
                add(range, .code)
                dim(NSRange(location: range.location + token.indent.utf16.count, length: token.marker.utf16.count), in: range)
                open = open == nil ? token : nil
                return
            }
            if open != nil {
                add(range, .code)
                return
            }
            if let prefix = line.prefixMatch(of: block) {
                let marker = documentRange(prefix.range)
                if prefix.1.hasPrefix("#") {
                    add(range, .strong)
                } else {
                    add(NSRange(location: NSMaxRange(marker), length: NSMaxRange(range) - NSMaxRange(marker)), .quote)
                }
                dim(marker, in: range)
            }
            for match in line.matches(of: inline) {
                guard let content = match.1 ?? match.2 ?? match.3 else { continue }
                let bounds = documentRange(match.range)
                let middle = documentRange(content.startIndex..<content.endIndex)
                add(middle, match.1 != nil ? .code : match.2 != nil ? .strong : .emphasis)
                dim(NSRange(location: bounds.location, length: middle.location - bounds.location), in: bounds)
                dim(NSRange(location: NSMaxRange(middle), length: NSMaxRange(bounds) - NSMaxRange(middle)), in: bounds)
            }
        }
        return spans
    }
}
