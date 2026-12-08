import Foundation
import Loopflow

/// The inventories last read for this Chat host, not another checkout index.
@MainActor
final class SessionChatCompletions {
    private struct SkillListEntry: Decodable { let name: String; let kind: String }
    private var files: (task: String, checkout: WorkspaceIdentity?, inventory: TaskFileInventory)?
    private var skills: (checkout: WorkspaceIdentity, names: [String])?

    func files(matching text: String, task: String?, checkout: WorkspaceIdentity?, query: RegistryQuery) async -> ChatCompletions {
        guard let task else { return ChatCompletions([], note: "File completion needs a Task checkout.") }
        do {
            var inventory: TaskFileInventory
            if let files, files.task == task, files.checkout == checkout {
                inventory = files.inventory
            } else {
                inventory = try await query.taskFind(issue: task)
                try Task.checkCancellation()
                files = (task, checkout, inventory)
            }
            if inventory.truncated && !text.isEmpty {
                try await Task.sleep(for: .milliseconds(150))
                inventory = try await query.taskFind(issue: task, query: text)
                try Task.checkCancellation()
            }
            let paths = TaskFilePicker.ranked(inventory.paths, matching: text)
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
                let entries = try await ServerClient.read(.skillList(directory: checkout.worktree, path: []))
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

    static func work(matching text: String, items: [RoadmapTask]) -> ChatCompletions {
        match(items.flatMap { task -> [ChatCompletionCandidate] in
            let title = task.task.title
            var candidates = [ChatCompletionCandidate(token: "#" + task.task.identifier, detail: title)]
            if let pr = task.reference.pullRequest {
                candidates.append(ChatCompletionCandidate(token: "#\(pr.number)", detail: title))
            }
            return candidates
        }, text: text)
    }

    static func atlasWork(matching text: String, works: some Sequence<Work>, pullRequest: PullRequest?) -> ChatCompletions {
        var linked = works.compactMap { work in
            work.tracker?.identifier.map { ChatCompletionCandidate(token: "#" + $0, detail: work.title) }
        }
        if let number = pullRequest?.number {
            linked.insert(ChatCompletionCandidate(token: "#\(number)", detail: "Pull request"), at: 0)
        }
        return match(linked, text: text)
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
