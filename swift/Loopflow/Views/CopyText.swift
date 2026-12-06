import SwiftUI

private struct CopyTextKey: EnvironmentKey {
    static let defaultValue: (@MainActor @Sendable (String) -> Void)? = nil
}

extension EnvironmentValues {
    public var copyText: (@MainActor @Sendable (String) -> Void)? {
        get { self[CopyTextKey.self] }
        set { self[CopyTextKey.self] = newValue }
    }
}
