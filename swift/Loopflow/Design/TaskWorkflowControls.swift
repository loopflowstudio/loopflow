import SwiftUI

/// Jump directly to one of the Task's runnable steps, including its start.
public struct TaskStartFromMenu: View {
    let steps: [String]
    let run: (String) -> Void

    public init(steps: [String], run: @escaping (String) -> Void) {
        self.steps = steps
        self.run = run
    }

    public var body: some View {
        Menu("Start from…") {
            ForEach(steps, id: \.self) { step in
                Button(step) { run(step) }
                    .accessibilityIdentifier("task-workflow-move-\(step)")
            }
        }
        .accessibilityIdentifier("task-workflow-move")
    }
}
