#if os(iOS)
import UIKit

@MainActor func copyToPasteboard(_ text: String) {
    UIPasteboard.general.string = text
}
#endif
