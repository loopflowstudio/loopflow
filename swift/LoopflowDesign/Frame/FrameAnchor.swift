import SwiftUI

public enum FrameAnchor: Hashable, Sendable {
    case sidebarFirstControl, sidebarToggle, header, stage
}

public enum WindowScaffoldSpace: Hashable, Sendable {
    case window
}

public struct FrameAnchorKey: PreferenceKey {
    public static let defaultValue: [FrameAnchor: [Anchor<CGRect>]] = [:]

    public static func reduce(value: inout [FrameAnchor: [Anchor<CGRect>]],
                              nextValue: () -> [FrameAnchor: [Anchor<CGRect>]]) {
        value.merge(nextValue(), uniquingKeysWith: +)
    }
}

public extension View {
    func frameAnchor(_ kind: FrameAnchor) -> some View {
        transformAnchorPreference(key: FrameAnchorKey.self, value: .bounds) { $0[kind, default: []].append($1) }
    }
}
