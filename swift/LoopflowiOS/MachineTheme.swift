import Foundation
import Loopflow
import LoopflowDesign
import LoopflowMobile
import Observation

/// Resolve both sides once per answer. The cached wire bytes take the same path on offline launch.
@Observable @MainActor
final class MachineTheme {
    private var light = ThemeDefinition.light
    private var dark = ThemeDefinition.dark
    private var machineID: String?

    func show(machineID: String?) {
        self.machineID = machineID
        let bytes = machineID.flatMap { UserDefaults.standard.data(forKey: Self.key($0)) }
        apply(bytes.flatMap { try? RawJSON($0).decode(MachineThemeAnswer.self) })
    }

    func forget(machineID: String) {
        UserDefaults.standard.removeObject(forKey: Self.key(machineID))
        if machineID == self.machineID { show(machineID: nil) }
    }

    func refresh(_ client: RemoteMobileClient) async {
        guard let raw = try? await client.machineTheme(), !Task.isCancelled else { return }
        remember(raw, machineID: client.savedMachine.machineID)
    }

    func remember(_ raw: RawJSON, machineID: String) {
        guard machineID == self.machineID, let answer = try? raw.decode(MachineThemeAnswer.self) else { return }
        UserDefaults.standard.set(raw.bytes, forKey: Self.key(machineID))
        apply(answer)
    }

    private func apply(_ answer: MachineThemeAnswer?) {
        guard let answer, let choice = answer.choice else {
            light = .light
            dark = .dark
            return
        }
        let library = answer.library
        func readable(_ name: String) -> ThemeDefinition? {
            guard let theme = library.resolve(name), theme.readabilityErrors.isEmpty else { return nil }
            return theme
        }
        light = choice.theme(dark: false, resolve: readable)
        dark = choice.theme(dark: true, resolve: readable)
    }

    func theme(dark: Bool) -> ThemeDefinition { dark ? self.dark : light }

    private static func key(_ machineID: String) -> String { "theme-\(machineID)" }
}
