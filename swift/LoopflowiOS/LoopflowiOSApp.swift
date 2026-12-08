import Loopflow
import Observation
import SwiftUI
import UIKit

/// UIKit owns event dispatch; the screens remain SwiftUI.
@main
enum LoopflowiOSApp {
    static func main() {
        UIApplicationMain(CommandLine.argc, CommandLine.unsafeArgv,
                          NSStringFromClass(InputApplication.self), NSStringFromClass(MobileAppDelegate.self))
    }
}

final class MobileAppDelegate: UIResponder, UIApplicationDelegate {
    func application(_ application: UIApplication, didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
        bootstrapLoopflowApp()
        return true
    }

    func application(_ application: UIApplication, configurationForConnecting session: UISceneSession,
                     options: UIScene.ConnectionOptions) -> UISceneConfiguration {
        let configuration = UISceneConfiguration(name: nil, sessionRole: session.role)
        configuration.delegateClass = MobileSceneDelegate.self
        return configuration
    }
}

@Observable @MainActor
final class SceneActivity {
    var phase = ScenePhase.inactive
    var workLink: URL?

    func receive(_ contexts: Set<UIOpenURLContext>) {
        if let url = contexts.lazy.map(\.url).first(where: { $0.scheme?.lowercased() == "loopflow" }) {
            workLink = url
        }
    }
}

@MainActor
final class MobileSceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?
    private let activity = SceneActivity()

    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options: UIScene.ConnectionOptions) {
        guard let scene = scene as? UIWindowScene else { return }
        activity.receive(options.urlContexts)
        let window = UIWindow(windowScene: scene)
        window.rootViewController = UIHostingController(rootView: MobileRoot(activity: activity))
        self.window = window
        window.makeKeyAndVisible()
    }

    func scene(_ scene: UIScene, openURLContexts contexts: Set<UIOpenURLContext>) {
        activity.receive(contexts)
    }

    func sceneDidBecomeActive(_ scene: UIScene) { activity.phase = .active }
    func sceneWillResignActive(_ scene: UIScene) { activity.phase = .inactive }
    func sceneDidEnterBackground(_ scene: UIScene) {
        activity.phase = .background
        Task { await InteractionFrame.disableCapture() }
    }
}

private struct MobileRoot: View {
    let activity: SceneActivity
    var body: some View {
        MachineConnectionView()
            .environment(activity)
            .environment(\.scenePhase, activity.phase)
    }
}
