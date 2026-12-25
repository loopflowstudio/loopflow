import XCTest

/// Launch configuration for the Mac app under UI test.
///
/// The app is a SEPARATE process from the runner, so every knob must be
/// forwarded onto `launchEnvironment`; the runner's own environment never
/// reaches it.
struct UITestLaunch {
    var mode: String
    var width: Double?

    @MainActor
    func makeApp() -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments += ["-ui-test-mode", mode]
        app.launchEnvironment["LOOPFLOW_UI_TEST_MODE"] = mode
        if let width {
            app.launchEnvironment["LOOPFLOW_UI_TEST_WIDTH"] = String(Int(width))
        }
        return app
    }
}
