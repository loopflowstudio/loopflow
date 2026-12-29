#if canImport(UIKit)
import UIKit

public extension ThemeRGB {
    var uiColor: UIColor {
        let c = channels
        return UIColor(red: c[0], green: c[1], blue: c[2], alpha: 1)
    }
}
#endif
