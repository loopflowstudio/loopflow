import Loopflow
import LoopflowDesign
import SwiftUI

struct TakeOverConfirmationSheet: View {
    let cost: String
    let confirm: () -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.md) {
            Text(TakeOverConfirmation.title)
                .font(Typography.lede)
            MetaText(cost)
                .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: Spacing.sm) {
                Spacer(minLength: 0)
                Button(TakeOverConfirmation.cancelLabel) { dismiss() }
                    .buttonStyle(LoopflowButtonStyle())
                    .keyboardShortcut(.cancelAction)
                Button(TakeOverConfirmation.confirmLabel) {
                    confirm()
                    dismiss()
                }
                .buttonStyle(LoopflowButtonStyle(.destructive))
            }
        }
        .padding(Spacing.xl)
        .frame(width: SheetSurface.formWidth)
        .modifier(SheetSurface())
    }
}
