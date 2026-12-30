import LoopflowDesign
import SwiftUI

public extension StateView {
    init(_ title: String, failure: FailureText?, @ViewBuilder actions: () -> Actions) {
        self.init(title, sentence: failure?.sentence, machine: failure?.machine, actions: actions)
    }
}

public extension InlineCallout {
    init(_ title: String, failure: FailureText, @ViewBuilder actions: () -> Actions = { EmptyView() }) {
        self.init(title, detail: failure.sentence, machine: failure.machine, tone: .failure, actions: actions)
    }
}

public extension FailureText {
    @MainActor @ViewBuilder var inlineText: some View {
        if let sentence { Text(verbatim: sentence).font(Typography.meta) }
        if let machine { Text(verbatim: machine).font(Typography.mono).textSelection(.enabled) }
    }
}
