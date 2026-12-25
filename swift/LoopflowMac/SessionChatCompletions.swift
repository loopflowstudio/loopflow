import Foundation
import Loopflow

/// The inventories last read for this Chat host, not another checkout index.
@MainActor
final class SessionChatCompletions {
    private struct SkillListEntry: Decodable { let name: String; let kind: String }
    private var files: (key: AnyHashable, inventory: TaskFileInventory)?
    private var skills: (checkout: WorkspaceIdentity, names: [String])?

    /// Paths from one checkout, which `key` identifies and `find` searches.
    func files(matching text: String, key: AnyHashable?,
               find: (String?) async throws -> TaskFileInventory) async -> ChatCompletions {
        guard let key else { return ChatCompletions([], note: "File completion needs a Work checkout.") }
        do {
            var inventory: TaskFileInventory
            if let files, files.key == key {
                inventory = files.inventory
            } else {
                inventory = try await find(nil)
                try Task.checkCancellation()
                files = (key, inventory)
            }
            if inventory.truncated && !text.isEmpty {
                try await Task.sleep(for: .milliseconds(150))
                inventory = try await find(text)
                try Task.checkCancellation()
            }
            let paths = Self.ranked(inventory.paths, matching: text)
            return ChatCompletions(paths.lazy.map { ChatCompletionCandidate(token: "@" + $0) },
                note: inventory.truncated ? "Some paths aren’t listed. Keep typing to search the checkout." : nil)
        } catch {
            return ChatCompletions([], note: "Checkout files are unavailable.")
        }
    }

    func skills(matching text: String, checkout: WorkspaceIdentity) async -> ChatCompletions {
        let names: [String]
        if let skills, skills.checkout == checkout {
            names = skills.names
        } else {
            do {
                let entries = try await ServerClient.read(.skillLs(directory: checkout.worktree, path: []))
                    .decode([SkillListEntry].self)
                try Task.checkCancellation()
                names = entries.filter { $0.kind == "skill" }.map(\.name)
                skills = (checkout, names)
            } catch {
                return ChatCompletions([], note: "Checkout skills are unavailable.")
            }
        }
        return Self.match(names.map { ChatCompletionCandidate(token: "$" + $0) }, text: text)
    }

    static func work(matching text: String, projection: WorkTreeProjection, attended: Set<WorkId>,
                     pullRequest: PullRequest?) -> ChatCompletions {
        let hidden = Set(projection.setAsideWork(attended: attended))
        var linked = projection.catalog.compactMap { entry -> ChatCompletionCandidate? in
            guard let identifier = entry.work.tracker?.identifier, !hidden.contains(entry.id) else { return nil }
            return ChatCompletionCandidate(token: "#" + identifier, detail: entry.work.title)
        }
        if let number = pullRequest?.number {
            linked.insert(ChatCompletionCandidate(token: "#\(number)", detail: "Pull request"), at: 0)
        }
        return match(linked, text: text)
    }

    /// Subsequence matches, scratch files first, then name matches and the tightest spans.
    static func ranked(_ candidates: [String], matching text: String) -> [String] {
        let needle = text.lowercased()
        return candidates.compactMap { path -> (Int, Int, Int, String)? in
            let lower = path.lowercased()
            let scalars = lower.unicodeScalars
            var cursor = scalars.startIndex
            var start = cursor
            for (i, scalar) in needle.unicodeScalars.enumerated() {
                guard let hit = scalars[cursor...].firstIndex(of: scalar) else { return nil }
                if i == 0 { start = hit }
                cursor = scalars.index(after: hit)
            }
            let priority = path.hasPrefix(".lf/scratch/") ? 0 : 1
            let name = (lower as NSString).lastPathComponent
            return (priority, name.contains(needle) ? 0 : 1, lower.utf8.distance(from: start, to: cursor), path)
        }.sorted(by: <).map(\.3)
    }

    private static func match(_ candidates: [ChatCompletionCandidate], text: String) -> ChatCompletions {
        let needle = text.lowercased()
        var seen: Set<String> = []
        var prefix: [ChatCompletionCandidate] = []
        var matches: [ChatCompletionCandidate] = []
        for candidate in candidates {
            let token = candidate.token.dropFirst().lowercased()
            if token.hasPrefix(needle) {
                if seen.insert(token).inserted { prefix.append(candidate) }
            } else if token.contains(needle) || candidate.detail?.localizedCaseInsensitiveContains(text) == true {
                if matches.count < ChatCompletions.limit, seen.insert(token).inserted { matches.append(candidate) }
            }
            if prefix.count == ChatCompletions.limit { break }
        }
        return ChatCompletions(prefix + matches)
    }
}
