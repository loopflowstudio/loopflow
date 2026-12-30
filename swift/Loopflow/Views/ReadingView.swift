import LoopflowDesign
import SwiftUI

private extension EnvironmentValues {
    @Entry var showingReadFailure = false
}

/// A failed refresh adds a notice above the same mounted content.
public struct ReadingView<Value, Content: View>: View {
    @Environment(\.showingReadFailure) private var showingReadFailure
    private let reading: Reading<Value>
    private let loading: String
    private let unavailable: String
    private let retry: () -> Void
    private let content: (Value) -> Content

    public init(_ reading: Reading<Value>, loading: String, unavailable: String,
                retry: @escaping () -> Void, @ViewBuilder content: @escaping (Value) -> Content) {
        self.reading = reading
        self.loading = loading
        self.unavailable = unavailable
        self.retry = retry
        self.content = content
    }

    public var body: some View {
        if let value = reading.value {
            // A parent retry also reloads its nested previews.
            if !showingReadFailure, let failure = reading.failure {
                InlineCallout(unavailable, detail: failure.sentence, machine: failure.machine, tone: .failure) {
                    Button("Retry", action: retry)
                }
            }
            content(value)
                .environment(\.showingReadFailure, showingReadFailure || reading.failure != nil)
        } else if let failure = reading.failure {
            StateView(unavailable, sentence: failure.sentence, machine: failure.machine) {
                Button("Retry", action: retry)
            }
        } else {
            StateView(loading)
        }
    }
}
