import Loopflow
import LoopflowDesign
import SwiftUI

enum WorkCanvasPane: Hashable {
    case session(WorkPanes.Address)
    case empty, companion
    case shell(WorkspaceAddress, String)

    var slot: CanvasLayout.Slot {
        switch self {
        case .session, .empty: .conversation
        case .companion: .companion
        case .shell: .shell
        }
    }
}

/// A single identity domain for the entire lifetime of the selected Place.
/// Frames can disappear without removing their pane from the mount list.
struct WorkCanvasHost<ID: Hashable, Content: View>: View {
    let mountedPanes: [ID]
    let frames: [ID: CGRect]
    let dividers: [CanvasLayout.Seam: CanvasLayout.Divider]
    let resize: (CanvasLayout.Seam, Double) -> Void
    @ViewBuilder let content: (ID, Bool) -> Content
    @Environment(\.palette) private var palette
    @State private var windowVisible = true

    var body: some View {
        ZStack(alignment: .topLeading) {
            ForEach(mountedPanes, id: \.self) { pane in
                let frame = frames[pane]
                CanvasPlacement(placement: frame, windowVisible: windowVisible,
                                content: content(pane, frame != nil))
            }
            ForEach([CanvasLayout.Seam.primary, .sessions, .shell], id: \.self) { seam in
                if let divider = dividers[seam] {
                    SplitDivider(axis: seam == .shell ? .vertical : .horizontal,
                                 ratio: divider.ratio, sizing: divider.sizing) { resize(seam, $0) }
                        .frame(width: divider.frame.width, height: divider.frame.height)
                        .position(x: divider.frame.midX, y: divider.frame.midY)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .clipped()
        .background(palette.desk)
        .background { PaneWindowVisibility(visible: $windowVisible) }
        .transaction { $0.animation = nil }
        .accessibilityIdentifier("sessions-multiplexer")
    }
}

private struct CanvasPlacement<Content: View>: View {
    let placement: CGRect?
    let windowVisible: Bool
    let content: Content
    @State private var lastSize: CGSize = .zero

    var body: some View {
        let visible = placement != nil
        let frame = placement ?? CGRect(origin: .zero, size: lastSize)
        content
            .environment(\.paneWindowVisible, visible && windowVisible)
            .frame(width: frame.width, height: frame.height)
            .clipped()
            .position(x: frame.midX, y: frame.midY)
            .opacity(visible ? 1 : 0)
            .disabled(!visible)
            .allowsHitTesting(visible)
            .accessibilityHidden(!visible)
            .onChange(of: placement?.size, initial: true) { _, size in
                if let size, size.width > 0, size.height > 0 { lastSize = size }
            }
    }
}
