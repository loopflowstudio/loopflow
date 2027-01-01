import Foundation

/// The JSON stamp emitted by `lf page build`. The HTML body never enters Chat's renderer.
struct ReviewPage: Decodable {
    static let maxBytes: UInt64 = 256 * 1024

    struct Control: Decodable {
        enum Kind: String, Decodable {
            case choice, multiselect, question

            var stateKey: String {
                switch self {
                case .choice: "choices"
                case .multiselect: "multiselects"
                case .question: "questions"
                }
            }
        }

        struct Option: Decodable {
            let value: String
            let label: String
            let reply: String
        }

        let kind: Kind
        let id: String
        let label: String
        let reference: String
        let options: [Option]

        func selected(in state: JSONValue) -> [String] {
            let entry = state[kind.stateKey][id]
            switch kind {
            case .choice: return entry["value"].string.map { [$0] } ?? []
            case .multiselect:
                guard case .array(let values) = entry["values"] else { return [] }
                return values.compactMap(\.string)
            case .question: return entry["answer"].string.map { [$0] } ?? []
            }
        }

        func reply(for selection: [String]) -> String? {
            guard !selection.isEmpty else { return nil }
            let answer = if kind == .question {
                Self.oneLine(selection[0])
            } else {
                selection.map { value in options.first { $0.value == value }?.reply ?? Self.oneLine(value) }
                    .joined(separator: ", ")
            }
            return answer.isEmpty ? nil : reference + answer
        }

        private static func oneLine(_ text: String) -> String {
            text.split { ch in
                ch == "\u{FEFF}" || (ch.isWhitespace && ch != "\u{85}")
                    || ch.unicodeScalars.allSatisfy { $0.value < 0x20 }
            }.joined(separator: " ")
        }
    }

    let path: String
    let buildId: String
    let controls: [Control]

    enum CodingKeys: String, CodingKey {
        case path, controls
        case buildId = "build_id"
    }

    struct StampedImage: Decodable, Sendable {
        let src: String
        let path: String
        let sha256: String
        let mime: String
    }

    private static func stampData(in html: String) -> Data? {
        guard let start = html.range(of: ReviewPageBridge.stamp)?.upperBound,
              let end = html.range(of: "</script>", range: start..<html.endIndex)?.lowerBound else { return nil }
        return Data(html[start..<end].utf8)
    }

    static func stampedImages(in html: String) -> [String: StampedImage] {
        struct Manifest: Decodable { let images: [StampedImage] }
        guard let data = stampData(in: html),
              let manifest = try? JSONDecoder().decode(Manifest.self, from: data) else { return [:] }
        return Dictionary(manifest.images.map { ($0.src, $0) }, uniquingKeysWith: { first, _ in first })
    }

    static func read(_ file: WorkspaceFileSnapshot) -> Self? {
        guard file.sizeBytes <= maxBytes, let html = file.content, html.utf8.count <= maxBytes,
              let data = stampData(in: html),
              let page = try? JSONDecoder().decode(Self.self, from: data),
              page.path == file.path, !page.controls.isEmpty else { return nil }
        return page
    }

    /// Recognize a direct invocation from the recorded tool subject. Compound
    /// commands and ambiguous paths still have their ordinary tool row.
    static func path(in item: ChatItem) -> String? {
        guard case .tool(_, .runs, .completed, let subject?, _, _, _, _) = item.content,
              subject.kind == .command else { return nil }
        let command = subject.text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let match = command.wholeMatch(of: #/lf[ \t]+page[ \t]+(build|show|open)[ \t]+(?:"([^"\r\n]+)"|'([^'\r\n]+)'|([^\s;&|$<>]+))(?:[ \t]+--(?:base[ \t]+[\w./^~@-]+|host[ \t]+[a-z]+|print|no-retain))*/#),
              let argument = match.2 ?? match.3 ?? match.4 else { return nil }
        var path = String(argument)
        if path.hasPrefix("./") { path.removeFirst(2) }
        guard path.hasPrefix(".lf/scratch/"),
              !path.split(separator: "/").contains(where: { $0 == ".." || $0 == "." }),
              !path.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }) else { return nil }
        if match.1 == "build" {
            guard path.hasSuffix(".page.html") else { return nil }
            path = String(path.dropLast(".page.html".count)) + ".html"
        }
        return path.hasSuffix(".html") ? path : nil
    }
}

private extension JSONValue {
    var string: String? {
        if case .string(let value) = self { return value }
        return nil
    }
}

extension ReviewComments {
    func select(_ selection: [String], for control: ReviewPage.Control, on page: ReviewPage) {
        let saved = pageReady(path: page.path, buildID: page.buildId) ?? .null
        var fields: [String: JSONValue] = if case .object(let fields) = saved { fields } else { [:] }
        let key = control.kind.stateKey
        var group: [String: JSONValue] = if case .object(let group) = fields[key] ?? .null { group } else { [:] }
        let oldReference = control.reply(for: control.selected(in: saved))
        let newReference = control.reply(for: selection)
        if newReference == nil {
            group.removeValue(forKey: control.id)
        } else {
            var entry: [String: JSONValue] = ["label": .string(control.label)]
            switch control.kind {
            case .choice: entry["value"] = .string(selection[0])
            case .multiselect: entry["values"] = .array(selection.map(JSONValue.string))
            case .question: entry["answer"] = .string(selection[0])
            }
            group[control.id] = .object(entry)
        }
        fields[key] = .object(group)

        // A page may also have markup notes and operation receipts. Replace
        // this control's reference in place and leave those other picks intact.
        var references = items.compactMap { item -> String? in
            guard case .page(let path, let reference) = item.target, path == page.path else { return nil }
            return reference
        }
        if let oldReference, let index = references.firstIndex(of: oldReference) {
            if let newReference { references[index] = newReference }
            else { references.remove(at: index) }
        } else if let newReference {
            references.append(newReference)
        }
        syncPage(path: page.path, buildID: page.buildId, state: .object(fields), items: references)
    }
}
