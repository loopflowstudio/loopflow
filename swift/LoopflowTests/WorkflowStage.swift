#if os(macOS)
import Foundation
import Loopflow
@testable import LoopflowMac

/// The same checkout at five points in a Desktop walkthrough.
enum WorkflowStage: String, Sendable {
    case fresh = "stage-1-fresh-repo"
    case live = "stage-2-live-workspace"
    case kickoff = "stage-3-task-kickoff"
    case review = "stage-4-mid-task-checkpoint-diff"
    case land = "stage-5-ready-to-land"

    var waiting: Bool { self == .review || self == .land }
    var question: String { self == .land ? "Land PR #42?" : "Keep the handshake on reconnect?" }
    var brief: String {
        switch self {
        case .fresh: "Start a conversation about this repository or create Work for a change."
        case .land: "PR #42 restores the handshake before resuming a remote conversation. All 12 CI checks passed on the reviewed commit."
        default: "Resume the conversation after the laptop wakes. Complete the handshake before sending a saved draft, and keep the draft if the connection drops again."
        }
    }

    typealias Fields = [String: Any]

    func populate(_ nodes: inout [Fields]) {
        nodes[1]["title"] = "loopflow"
        nodes[1]["short_name"] = "loopflow"
        nodes[1]["repository"] = ["remote_url": "https://example.com/loopflow.git"]
        if self == .fresh {
            nodes.removeLast(2)
            return
        }
        nodes[2]["title"] = "Connections"
        nodes[2]["short_name"] = "connections"
        nodes[3]["title"] = "Resume after sleep"
        nodes[3]["short_name"] = NSNull()
        nodes[3]["rank"] = 0
        func add(_ title: String, under parent: Int, repository: Bool = false, group: Bool = false) -> Int {
            var node = nodes[2]
            let index = nodes.count
            node["id"] = repository ? "repo_00000000000000000000000000000099"
                : String(format: "00000000-0000-4000-8000-%012d", index + 1)
            node["parent_id"] = nodes[parent]["id"]
            node["title"] = title
            node["kind"] = repository ? "repository" : (group ? "area" : "task")
            node["rank"] = index
            node["short_name"] = NSNull()
            if group || repository { node["short_name"] = title.lowercased().replacingOccurrences(of: " ", with: "-") }
            if repository { node["repository"] = ["remote_url": "https://example.com/manabot.git"] }
            nodes.append(node)
            return index
        }
        func group(_ title: String, under parent: Int, _ children: [String]) {
            let area = add(title, under: parent, group: true)
            for child in children { _ = add(child, under: area) }
        }
        if self == .live {
            _ = add("Refresh the connection", under: 3)
            _ = add("Retry the handshake", under: 3)
        }
        _ = add("Retain queued drafts", under: 2)
        _ = add("Pair a second Mac", under: 2)
        group("Desktop", under: 1, ["Review page links", "Restore pane focus", "Sidebar shortcuts"])
        group("Run history", under: 1, ["Trace step retries", "Export receipts"])
        _ = add("Update release notes", under: 1)
        let bot = add("manabot", under: 0, repository: true)
        group("Match engine", under: bot, ["Replay turn order", "Resolve tied scores", "Rank openings"])
        group("Tournament", under: bot, ["Import pairings", "Check deck lists", "Publish standings"])
    }

    func configure(_ execution: inout Fields, workspace: inout Fields, checkpoint: inout Fields, run: inout Fields) throws {
        workspace["path"] = "/work/loopflow/resume-after-sleep"
        workspace["branch"] = "resume-after-sleep"
        workspace["stack_parent_branch"] = NSNull()
        workspace["stack_parent_work_id"] = NSNull()
        if self != .land { workspace["pull_request"] = NSNull() }
        checkpoint["question"] = question
        if self == .review {
            checkpoint["options"] = [["value": "keep", "label": "Keep handshake"], ["value": "revise", "label": "Revise"]]
        }
        guard var status = run["status"] as? Fields, var steps = run["steps"] as? [Fields],
              var sessions = execution["sessions"] as? [Fields] else { throw RegistryQueryError("Missing workflow fixture") }
        sessions[0]["title"] = "Wake and reconnect"
        sessions[0]["state"] = "active"
        execution["sessions"] = sessions
        steps[0]["name"] = "implement"
        steps[1]["name"] = "verify"
        steps[1]["stop"] = NSNull()
        steps[1]["exit_code"] = 0
        if waiting {
            var stop = checkpoint
            stop["kind"] = "checkpoint"
            steps[2]["stop"] = stop
        } else {
            steps = [steps[0]]
            steps[0]["state"] = "running"
            steps[0]["exit_code"] = NSNull()
            status["current_step_id"] = steps[0]["id"]
            status["state"] = "running"
        }
        run["steps"] = steps
        run["status"] = status
        run["sentence"] = waiting ? "Waiting for review." : "Implement is running."
        execution.setExecutionStatus(waiting ? .waiting : .working)
        execution["sentence"] = run["sentence"]
        execution["primary_run"] = status
        execution["workspaces"] = [workspace]
        execution["checkpoints"] = waiting ? [checkpoint] : []
    }

    var transcript: ChatTranscript {
        let conversation = ChatConversation(harness: "codex", agentSessionID: "reconnect")
        var turns: [ChatTurn] = []
        func exchange(_ request: String, _ answer: String, command: String? = nil, running: Bool = false) {
            var contents: [ChatItem.Content] = [.request(from: .person, body: ChatText(request))]
            if let command {
                contents.append(.tool(name: "run_command", effect: .runs, status: .completed,
                    subject: .init(kind: .command, text: command), input: nil, output: nil, duration: nil))
            }
            contents.append(.message(body: ChatText(answer)))
            let items = contents.enumerated().map { index, content in
                ChatItem(key: .init(sourceGen: "wake", recordLocator: String(turns.count), partOrdinal: UInt32(index)),
                         content: content)
            }
            turns.append(.init(key: items.first?.key, conversation: conversation,
                               state: running ? .running : .ended, items: items))
        }
        exchange("When I open the laptop, my conversation sometimes reconnects with an empty draft. Can you reproduce it?",
                 "I’ll start with a saved draft, put the connection offline, then wake it twice before sending.",
                 running: self == .kickoff)
        if self != .kickoff {
            exchange("Try it with a second Mac still connected.",
                     "Reproduced on the laptop. The second Mac kept the draft. The laptop marked the socket ready before the server acknowledged the conversation.",
                     command: "swift test --filter ReconnectTests")
            exchange("Where do we mark it ready?",
                     "In `Sources/Transport.swift`. The first connection waits for a handshake. The reconnect path returns as soon as the socket opens.")
            exchange("Do we need to save another copy on disk?",
                     "The draft is already there. Reading it after the handshake lets us reuse the existing receipt and skip a second write.")
            exchange("What if the network drops during the handshake?",
                     "I added a test that interrupts the handshake and reconnects again. It checks the exact draft text and counts sends.",
                     command: "swift test --filter ReconnectTests/interruptedHandshake")
            exchange("Keep the first connection and reconnect paths consistent.",
                     "Both paths now wait for the server to acknowledge the conversation. I’m checking the wake sequence with two viewers attached.",
                     running: self == .live)
        }
        if waiting {
            exchange("Check the result on both machines.",
                     "The saved draft survived both wakes. Only the laptop sent it, and the second Mac received exactly one copy.",
                     command: "swift test --filter TransportTests")
        }
        if self == .land {
            exchange("Open a pull request with the reproduction steps.",
                     "PR #42 is open. All 12 checks passed, including the interrupted handshake and two-viewer tests. The reviewed commit is still at the branch tip.",
                     command: "gh pr checks 42")
        }
        return ChatTranscript(source: .read, session: TranscriptSession(interactive: true, title: "Wake and reconnect",
            skill: nil, endedAt: nil,
            agent: .init(harness: "codex", model: "gpt-5",
                         harnessLabel: "Codex", label: "Codex · gpt-5"),
            modelSwitch: nil), turns: turns)
    }
}
#endif
