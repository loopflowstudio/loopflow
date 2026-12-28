import LoopflowDesign
import Loopflow
import LoopflowMobile
import SwiftUI

/// Only the header can dismiss by dragging. Content keeps its native scroll
/// and text-selection gestures, even when the sheet is already at the top.
struct MobileSheetContainerView<Content: View>: View {
    let stack: MobileSheetStack
    var sessionModel: SessionChatModel? = nil
    @ViewBuilder let content: (MobileSheetStack.Page) -> Content
    @Environment(\.theme) private var theme

    var body: some View {
        VStack(spacing: 0) {
            if let page = stack.top {
                header(page)
                Divider()
                content(page)
                    .id(page.withoutFragment)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(theme.palette.background)
        .presentationDragIndicator(.hidden)
        .interactiveDismissDisabled()
    }

    private func header(_ page: MobileSheetStack.Page) -> some View {
        HStack(spacing: Spacing.sm) {
            if stack.canGoBack {
                Button("Back", systemImage: "chevron.left", action: stack.pop)
                    .labelStyle(.iconOnly)
                    .frame(minWidth: HitTarget.touch, minHeight: HitTarget.touch)
            }
            Text(verbatim: sessionModel?.session?.headlessTitle ?? page.title)
                .font(Typography.textStrong)
                .lineLimit(2)
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityAddTraits(.isHeader)
            if case .diff(let path, let line) = page {
                Button("Whole file") { stack.push(.file(path: path, line: line)) }
                    .buttonStyle(LoopflowButtonStyle())
            }
            if case .headlessSession = page, let sessionModel {
                Menu {
                    ChatHeaderControls(model: sessionModel)
                } label: {
                    Label("Chat actions", systemImage: "ellipsis").labelStyle(.iconOnly)
                }
                .frame(minWidth: HitTarget.touch, minHeight: HitTarget.touch)
            }
            Button("Close", systemImage: "xmark", action: stack.dismissAll)
                .labelStyle(.iconOnly)
                .frame(minWidth: HitTarget.touch, minHeight: HitTarget.touch)
        }
        .padding(.horizontal, Spacing.md)
        .frame(minHeight: HitTarget.touch)
        .contentShape(Rectangle())
        .simultaneousGesture(DragGesture().onEnded { drag in
            let distance = drag.translation
            if distance.height > 40 && distance.height > abs(distance.width) { stack.dismissAll() }
        })
    }
}

private extension MobileSheetStack.Page {
    var title: String {
        switch self {
        case .fileReference(let reference): (reference.path as NSString).lastPathComponent
        case .file(let path, _), .diff(let path, _),
             .reviewPage(let path, _), .directory(let path):
            (path as NSString).lastPathComponent
        case .headlessSessions: "Headless Sessions"
        case .headlessSession(let session): session.title
        }
    }
}
