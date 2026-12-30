import Loopflow
import LoopflowDesign
import SwiftUI

struct RepositorySetup: View {
    let store: RepositoriesStore
    let seat: RepositorySeat
    let stage: RepositoryStage
    let refresh: Int
    @Binding var navigation: SettingsNavigation
    @Environment(\.openSettings) private var openSettings

    private struct Request: Equatable {
        let id: WorkId
        let checkout: String?
        let refresh: Int
    }

    var body: some View {
        let request = Request(id: seat.id, checkout: seat.checkout, refresh: refresh)
        StudioSection("Setup") {
            SettingRow("Checkouts") {
                if seat.checkout != nil, store.repositories.current?.mode == .folder {
                    Button("Use a manual list") { Task { await store.useManualList(stage) } }
                        .buttonStyle(LoopflowButtonStyle(.quiet))
                        .disabled(store.changing || seat.registrations.first?.cachedAt != nil)
                }
            } details: {
                if seat.registrations.isEmpty { MetaText("No Machine reports a checkout.") }
                ForEach(seat.registrations, id: \.machine) { report in
                    RepositoryCheckout(store: store, title: report.machine == store.work.localMachineId ? "This Mac" : report.label,
                                       report: report, manuallyListed: seat.explicitlyAdded && store.repositories.current?.mode == .manual)
                }
            }
            if let settings = store.settings, settings.repository == seat.id, settings.checkout == seat.checkout {
                preferences(settings).disabled(settings.saving)
                tracker(settings.tracker)
            }
        }
        .task(id: request) {
            let settings: RepositorySettings
            if let current = store.settings, current.repository == seat.id, current.checkout == seat.checkout {
                settings = current
            } else {
                settings = RepositorySettings(seat, transport: store.work.transport)
                store.settings = settings
            }
            await settings.load()
        }
    }

    @ViewBuilder private func preferences(_ settings: RepositorySettings) -> some View {
        if let setting = settings.agent.current, let catalog = store.harnesses.current {
            let options = catalog.harnesses.filter(\.installed)
            let name = options.first { $0.harness == setting.stringValue }?.label
            SettingRow("Default agent", description: setting.repositoryProvenance) {
                DropdownMenu(name ?? setting.stringValue ?? "Inherit", truncates: true) {
                    Button("Inherit") { Task { await settings.save(nil, for: setting) } }
                    ForEach(options, id: \.harness) { option in
                        Button(option.label) { Task { await settings.save(option.harness, for: setting) } }
                    }
                }
            }
        } else if let error = settings.agent.failure ?? store.harnesses.failure {
            InlineCallout("Couldn’t read default agent", detail: error.sentence, machine: error.machine, tone: .failure)
        }
        if let setting = settings.machine.current {
            machine(setting, settings)
        } else if let error = settings.machine.failure {
            InlineCallout("Couldn’t read the Machine for new Runs", detail: error.sentence, machine: error.machine, tone: .failure)
        }
        if let error = settings.saveError {
            InlineCallout("Couldn’t save setting", machine: error, tone: .failure)
        }
    }

    private func machine(_ setting: ConfigExplain, _ settings: RepositorySettings) -> some View {
        let work = store.work
        let machines = work.machines.keys.sorted { (work.machineName($0), $0) < (work.machineName($1), $1) }
        let selected = setting.stringValue
        let save: (String?) -> Void = { value in Task { await settings.save(value, for: setting) } }
        return SettingRow("New Runs start on", description: setting.repositoryProvenance) {
            ViewThatFits(in: .horizontal) {
                if !machines.isEmpty, machines.count <= 3, selected.map(machines.contains) != false {
                    SegmentedSwitch<String?>(items: machines.map { .init($0, work.machineName($0)) },
                                             selection: selected, compact: true, select: save)
                        .fixedSize()
                }
                DropdownMenu(selected.map(work.machineName) ?? "Inherit", truncates: true) {
                    ForEach(machines, id: \.self) { id in
                        Button(work.machineName(id)) { save(id) }
                    }
                }
            }
        } details: {
            if setting.winningLayer?.source == .workSetting(workId: seat.id) {
                Button("Use inherited Machine") { save(nil) }
                    .buttonStyle(LoopflowButtonStyle(.quiet))
                    .padding(.leading, -Spacing.sm)
            }
        }
    }

    @ViewBuilder private func tracker(_ reading: Reading<RepositorySettings.Tracker>) -> some View {
        if let status = reading.current {
            SettingRow("Tracker") {
                if let checkout = seat.checkout {
                    Button(status.provider != nil ? "Open in Settings" : "Connect Linear") {
                        navigation.open(.project, row: "repo.tracker", checkout: checkout)
                        openSettings()
                    }
                    .buttonStyle(LoopflowButtonStyle(.quiet))
                }
            } details: {
                if let hub = status.hub {
                    MetaText(status.provider?.capitalized, hub.line)
                    if let error = hub.error { InlineCallout("Tracker unavailable", machine: error, tone: .failure) }
                } else {
                    MetaText(status.provider?.capitalized ?? "No tracker configured")
                }
            }
        } else if let error = reading.failure {
            InlineCallout("Couldn’t read tracker", detail: error.sentence, machine: error.machine, tone: .failure)
        }
    }
}
