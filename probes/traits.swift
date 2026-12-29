import UIKit
extension UITextInputTraits where Self: UIView {
    func keepTypedText() {
        smartQuotesType = .no
        smartDashesType = .no
        smartInsertDeleteType = .no
    }
}
