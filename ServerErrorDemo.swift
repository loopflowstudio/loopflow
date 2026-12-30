import Foundation
import SwiftUI
import Testing
import LoopflowDesign
@testable import Loopflow

@MainActor
struct ServerErrorDemo {
    @Test func renderCapturedFrames() throws {
        LoopflowDesign.bootstrapLoopflowApp()
        let dir = URL(fileURLWithPath: try #require(ProcessInfo.processInfo.environment["DEMO_PATH"]))
        func read(_ name: String) throws -> ServerError {
            let bytes = try Data(contentsOf: dir.appendingPathComponent(name + ".json"))
            guard case let .error(_, code, failure, data, revisions) = try ServerMessage(line: bytes) else {
                throw CocoaError(.fileReadCorruptFile)
            }
            return ServerError(code: code, failure: failure, data: data, revisions: revisions)
        }
        let refusals = LaunchRefusals()
        let moved = WorkId("task_moved"), unreadable = WorkId("task_unreadable")
        try #require(refusals.take(read("moved"), for: moved))
        try #require(refusals.take(read("unreadable"), for: unreadable))
        let upgrade = try read("upgrade"), edit = try read("edit")
        let view = VStack(alignment: .leading, spacing: Spacing.lg) {
            ForEach([moved, unreadable], id: \.self) { work in
                MissingCheckoutCallout(for: work, refusals: refusals, report: { _ in nil },
                    machineName: { _ in "this Mac" }, openRepositories: {}) { _, _, _ in }
            }
            InlineCallout("Connection unavailable", failure: upgrade.failure)
            InlineCallout("Edit unconfirmed", failure: edit.failure)
        }.padding(Spacing.lg)
        for theme in try OffscreenSnapshot.themes() {
            let bitmap = try OffscreenSnapshot.render(view, size: CGSize(width: 420, height: 580), theme: theme, density: .compact)
            _ = try OffscreenSnapshot.write(bitmap, file: "demo-" + OffscreenSnapshot.slug(theme.name) + ".png",
                surface: "demo", group: "desktop", view: "ServerError", theme: theme, density: .compact, in: dir)
        }
    }
}
