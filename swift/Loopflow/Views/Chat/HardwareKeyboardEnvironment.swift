import SwiftUI

public extension EnvironmentValues {
    #if os(iOS)
    @Entry var hardwareKeyboardConnected = false
    #else
    @Entry var hardwareKeyboardConnected = true
    #endif
}
