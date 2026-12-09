#if os(macOS)
import Foundation
import Loopflow

/// One Graph step's commits: a run of commits whose subjects start
/// `lf <step>:`. A commit without that prefix is a step of its own.
struct ReviewStep: Equatable, Sendable, Identifiable {
    /// The step's name, or the subject of a commit standing alone.
    let name: String
    /// The first parent of the step's first commit.
    let base: String
    let commits: [TaskCommit]
    /// A step's last commit, which no other step shares.
    let head: String
    var id: String { head }

    /// "implement · 3 commits".
    var title: String { commits.count == 1 ? name : "\(name) · \(commits.count) commits" }

    /// A commit joins the step before it only when it is the same step's and
    /// builds on that step's head; anything between them, a merge included,
    /// keeps them apart.
    static func steps(_ commits: [TaskCommit]) -> [ReviewStep] {
        var steps: [ReviewStep] = []
        for commit in commits {
            let name = Self.name(commit.subject)
            if let name, let last = steps.last, last.head == commit.parent, Self.name(last.commits[0].subject) == name {
                steps[steps.count - 1] = ReviewStep(name: name, base: last.base, commits: last.commits + [commit], head: commit.sha)
            } else {
                steps.append(ReviewStep(name: name ?? commit.subject, base: commit.parent, commits: [commit], head: commit.sha))
            }
        }
        return steps
    }

    /// `implement` from `lf implement: parse the old name`.
    private static func name(_ subject: String) -> String? {
        guard subject.hasPrefix("lf "), let colon = subject.firstIndex(of: ":") else { return nil }
        let name = subject[subject.index(subject.startIndex, offsetBy: 3)..<colon]
        guard !name.isEmpty, name.allSatisfy({ $0.isLetter || $0.isNumber || $0 == "-" || $0 == "_" }) else { return nil }
        return String(name)
    }
}
#endif
