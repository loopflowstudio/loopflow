import AppKit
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
    @State private var confirming: String?

    private struct Request: Equatable {
        let id: WorkId
        let checkout: String?
        let refresh: Int
    }

    var body: some View {
        let request = Request(id: seat.id, checkout: seat.checkout, refresh: refresh)
        StudioSection("Setup") {
            if let path = seat.checkout {
                SettingRow("Checkout") {
                    RexIconButton("folder", "Show in Finder") {
                        NSWorkspace.shared.activateFileViewerSelecting([URL(filePath: path)])
                    }
                } details: {
                    Text(verbatim: path).font(Typography.mono).textSelection(.enabled)
                }
            }
            if let settings = store.settings, settings.repository == seat.id, settings.checkout == seat.checkout {
                preferences(settings).disabled(settings.saving)
                tracker(settings.tracker)
            }
            if let portfolio = store.portfolio.current {
                membership(seat.membership(in: portfolio.mode))
                    .buttonStyle(LoopflowButtonStyle(.quiet))
                    .disabled(store.changing)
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
            InlineCallout("Couldn’t read default agent", machine: error)
        }
        if let setting = settings.machine.current {
            machine(setting, settings)
        } else if let error = settings.machine.failure {
            InlineCallout("Couldn’t read the Machine for new Runs", machine: error)
        }
        if let error = settings.saveError {
            InlineCallout("Couldn’t save setting", machine: error)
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
                    if let error = hub.error { InlineCallout("Tracker unavailable", machine: error) }
                } else {
                    MetaText(status.provider?.capitalized ?? "No tracker configured")
                }
            }
        } else if let error = reading.failure {
            InlineCallout("Couldn’t read tracker", machine: error)
        }
    }

    @ViewBuilder private func membership(_ membership: RepositorySeat.Membership) -> some View {
        switch membership {
        case .noCheckout:
            SettingRow("This Mac") {
                EmptyView()
            } details: {
                MetaText("No checkout on this Mac.")
            }
        case .retained(let sentence):
            SettingRow("This Mac") {
                EmptyView()
            } details: {
                MetaText(sentence)
            }
        case .folder:
            SettingRow("This Mac") {
                Button("Use a manual list") { Task { await store.useManualList(stage) } }
            } details: {
                MetaText("This Mac shows every repository it has used.")
            }
        case .removable(let path):
            if confirming == path {
                SettingRow("This Mac") {
                    HStack(spacing: Spacing.sm) {
                        Button("Cancel") { confirming = nil }
                        Button("Remove from Loopflow") {
                            confirming = nil
                            Task { await store.change(.remove(path: path)) }
                        }
                        .buttonStyle(LoopflowButtonStyle(.destructive))
                    }
                } details: {
                    MetaText("Files and Work history stay.")
                }
            } else {
                SettingRow("This Mac") {
                    Button("Remove from Loopflow") { confirming = path }
                }
            }
        }
    }
}
