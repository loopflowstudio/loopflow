#if os(macOS)
import AppKit
import Testing
@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct SharedFindTests {
    @Test func chatFilesAndTerminalExchangeQueriesOnOpen() {
        _ = NSApplication.shared
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally() }
        let pasteboard = SharedFindPasteboard(board)
        let chat = SessionChatModel()
        let files = FileFind()

        pasteboard.publish("missing 🐢")
        chat.openFind(using: pasteboard)
        #expect(chat.find?.query == "missing 🐢")
        chat.editFind("Run failed", using: pasteboard)
        files.open(using: pasteboard)
        #expect(files.query == "Run failed")

        #if canImport(GhosttyKit)
        let terminal = GhosttyMetalView(terminal: .shell("find-proof", machineId: fixtureMachineId))
        files.edit("status 17", using: pasteboard)
        terminal.searchBar.open(needle: nil, using: pasteboard)
        #expect(terminal.searchBar.query == "status 17")
        terminal.searchBar.editFind("status 23", using: pasteboard)
        chat.openFind(using: pasteboard)
        #expect(chat.find?.query == "status 23")
        #endif
    }

    @Test func reopenKeepsAClearedQueryUntilTheSystemFindTermChanges() {
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally() }
        let pasteboard = SharedFindPasteboard(board)
        let chat = SessionChatModel()
        chat.openFind(using: pasteboard)
        chat.editFind("original", using: pasteboard)
        chat.editFind("", using: pasteboard)
        chat.openFind(using: pasteboard)
        #expect(chat.find?.query == "")
        #expect(board.string(forType: .string) == "original")

        // The same term explicitly selected again still replaces the cleared field.
        let focus = chat.findFocus
        pasteboard.publish("original")
        chat.refreshFind(using: pasteboard)
        #expect(chat.find?.query == "original")
        #expect(chat.findFocus == focus)

        chat.closeFind()
        pasteboard.publish("new selection")
        chat.refreshFind(using: pasteboard)
        #expect(chat.find == nil)
        chat.openFind(using: pasteboard)
        #expect(chat.find?.query == "new selection")
    }

    @Test(arguments: ChatFindCorner.allCases)
    func pillSnapsToTheNearestCornerAndMirrorsLeadingInRTL(corner: ChatFindCorner) {
        let viewport = CGSize(width: 672, height: 400)
        let pill = CGSize(width: 320, height: 32)
        let leading = corner == .topLeading || corner == .bottomLeading
        let top = corner == .topLeading || corner == .topTrailing
        for rtl in [false, true] {
            let center = CGPoint(x: leading != rtl ? 168 : 504, y: top ? 24 : 376)
            #expect(corner.center(in: viewport, pill: pill, inset: 8, rightToLeft: rtl) == center)
            #expect(ChatFindCorner.nearest(to: center, in: viewport, rightToLeft: rtl) == corner)
        }
    }
}
#endif
