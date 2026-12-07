import Foundation

struct ChatToolPresentation {
    let name: String
    let effect: ChatItem.ToolEffect
    let status: ChatItem.ToolStatus
    let subject: TranscriptToolSubject?
    let duration: Duration?

    var title: String {
        guard let subject else { return displayName }
        let verb: (ongoing: String, completed: String, infinitive: String)
        switch effect {
        case .reads:
            verb = switch subject.kind {
            case .file: ("Reading", "Read", "read")
            case .query, .command: ("Searching", "Searched", "search")
            case .url: ("Fetching", "Fetched", "fetch")
            }
        case .runs: verb = ("Running", "Ran", "run")
        case .edits: verb = ("Editing", "Edited", "edit")
        case .other: return displayName
        }
        switch status {
        case .pending: return "Waiting to \(verb.infinitive)"
        case .running: return verb.ongoing
        case .completed: return verb.completed
        case .failed: return "Couldn’t \(verb.infinitive)"
        case .interrupted: return "Stopped \(verb.ongoing.lowercased())"
        }
    }

    var detail: String? {
        let statusLabel: String? = switch status {
        case .pending: subject == nil || effect == .other ? "Pending" : nil
        case .running: subject == nil || effect == .other ? "Running" : nil
        case .completed: nil
        case .failed: subject == nil || effect == .other ? "Failed" : nil
        case .interrupted: subject == nil || effect == .other ? "Interrupted" : nil
        }
        let time = duration.map {
            $0 < .seconds(1)
                ? ($0 / .milliseconds(1)).formatted(.number.precision(.fractionLength(0))) + "ms"
                : ($0 / .seconds(1)).formatted(.number.precision(.fractionLength(1))) + "s"
        }
        let parts = [statusLabel, time].compactMap { $0 }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    func reference(trackerPrefixes: Set<String>) -> URL? {
        guard let subject else { return nil }
        switch subject.kind {
        case .file: return MarkdownReference.file(path: subject.text, line: nil).url
        case .command: return nil
        case .url:
            guard let url = URL(string: subject.text, encodingInvalidCharacters: false),
                  let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https",
                  let host = url.host, !host.isEmpty else { return nil }
            return url
        case .query:
            let linked = MarkdownReference.linking(AttributedString(subject.text), trackerPrefixes: trackerPrefixes)
            guard linked.runs.count == 1, let url = linked.runs.first?.link,
                  let reference = MarkdownReference(url: url) else { return nil }
            switch reference {
            case .task, .pullRequest: return url
            case .file: return nil
            }
        }
    }

    private var displayName: String {
        let parts = name.components(separatedBy: "__")
        guard parts.count == 3, parts[0] == "mcp", !parts[1].isEmpty, !parts[2].isEmpty else { return name }
        return "\(parts[1]) · \(parts[2].replacingOccurrences(of: "_", with: " "))"
    }
}
