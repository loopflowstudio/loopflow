import Foundation
import Testing
@testable import Loopflow

@MainActor
struct ChatHostsTests {
    @Test func replacementInTheSameWindowDoesNotCountAsAnotherReader() {
        let hosts = ChatHosts()
        let first = ChatHosts.ID(pane: UUID(), window: UUID())
        let replacement = ChatHosts.ID(pane: UUID(), window: first.window)
        for id in [first, replacement] {
            hosts.set(.init(showing: .chat, covered: false), for: id)
        }
        #expect(!hosts.hasChat(outside: first.window))
        #expect(hosts.remove(first))
        #expect(!hosts.remove(first))
        #expect(hosts.drawableChat)
        #expect(!hosts.hasChat(outside: first.window))
        hosts.remove(replacement)
        #expect(hosts.isEmpty)
    }

    @Test func coveredChatKeepsItsPlaceWhileTerminalOnlyNeedsTranscriptUpdates() {
        let hosts = ChatHosts()
        let chat = ChatHosts.ID(pane: UUID(), window: UUID())
        let terminal = ChatHosts.ID(pane: UUID(), window: UUID())
        hosts.set(.init(showing: .chat, covered: true), for: chat)
        #expect(!hosts.drawable)
        #expect(hosts.hasChat(outside: terminal.window))
        hosts.set(.init(showing: .terminal, covered: false), for: terminal)
        #expect(hosts.drawable)
        #expect(!hosts.drawableChat)
        #expect(!hosts.hasChat(outside: chat.window))
        hosts.set(.init(showing: .terminal, covered: true), for: chat)
        #expect(!hosts.hasChat(outside: terminal.window))
    }
}
