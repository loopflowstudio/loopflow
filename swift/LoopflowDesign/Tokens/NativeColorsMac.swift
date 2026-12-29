#if canImport(AppKit)
import AppKit

public extension ThemeRGB {
    var nsColor: NSColor {
        let c = channels
        return NSColor(srgbRed: c[0], green: c[1], blue: c[2], alpha: 1)
    }
}

public extension ThemePaint {
    var nsColor: NSColor { rgb.nsColor.withAlphaComponent(opacity) }
}
#endif
