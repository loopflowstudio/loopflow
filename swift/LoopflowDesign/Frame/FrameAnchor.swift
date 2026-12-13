import SwiftUI

public enum FrameAnchor: Hashable, Sendable {
    case sidebarFirstControl, sidebarToggle, sidebar, header, stage
    case warningMark, failureMark, workingMark
}

public struct FrameAnchorKey: PreferenceKey {
    public static let defaultValue: [FrameAnchor: [Anchor<CGRect>]] = [:]

    public static func reduce(value: inout [FrameAnchor: [Anchor<CGRect>]],
                              nextValue: () -> [FrameAnchor: [Anchor<CGRect>]]) {
        value.merge(nextValue(), uniquingKeysWith: +)
    }
}

public extension View {
    func frameAnchor(_ kind: FrameAnchor, enabled: Bool = true) -> some View {
        transformAnchorPreference(key: FrameAnchorKey.self, value: .bounds) { frames, anchor in
            if enabled { frames[kind, default: []].append(anchor) }
        }
    }
}
