import LoopflowDesign
import Loopflow
import SwiftUI
import LoopflowMobile

struct MobileRepositoryPicker: View {
    let model: MobileTaskCreation
    @Environment(\.theme) private var theme
    @State private var search = ""
    @State private var refresh: Task<Void, Never>?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let destinations = model.destinations
        let repositories = destinations?.repositories
        let selected = destinations?.selected?.id
        let query = search.trimmingCharacters(in: .whitespacesAndNewlines)
        let matches = (repositories ?? []).filter {
            query.isEmpty || $0.name.localizedStandardContains(query)
                || $0.registration.path.localizedStandardContains(query)
                || $0.registration.foundAt.contains { $0.localizedStandardContains(query) }
        }.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }

        List {
            if let error = model.error {
                Text(error).font(Typography.text).foregroundStyle(theme.palette.warning)
                    .listRowBackground(theme.palette.surface)
            }
            ForEach(matches) { repository in
                Group {
                    let label = row(repository, selected: repository.id == selected, live: destinations?.live == true)
                    if repository.registration.launchable {
                        Button {
                            model.selectRepository(repository.id)
                            if model.saveDraft() { dismiss() }
                        } label: {
                            label
                        }
                        .disabled(model.busy)
                        .accessibilityAddTraits(repository.id == selected ? .isSelected : [])
                    } else {
                        label
                    }
                }
                .listRowBackground(theme.palette.background)
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(theme.palette.background)
        .overlay {
            if matches.isEmpty && model.error == nil {
                if repositories == nil {
                    StateView("Machine unavailable") {
                        Button("Retry connection") { Task { await model.refreshDestinations() } }
                            .buttonStyle(LoopflowButtonStyle(.accent))
                    }
                } else if repositories?.isEmpty == true {
                    StateView("No repositories",
                              sentence: "Add a repository in Loopflow on this Machine, then refresh this list.") {
                        Button("Refresh") { Task { await model.refreshDestinations() } }.buttonStyle(LoopflowButtonStyle(.accent))
                    }
                } else {
                    StateView("No results for “\(search)”") {
                        Button("Clear search") { search = "" }.buttonStyle(LoopflowButtonStyle(.accent))
                    }
                }
            }
        }
        .safeAreaInset(edge: .top, spacing: 0) {
            InputField.search("Repository name or path", text: $search, on: \.background)
                .padding(.horizontal, Spacing.lg)
                .padding(.vertical, Spacing.sm)
                .background(theme.palette.background)
        }
        .scrollDismissesKeyboard(.interactively)
        .refreshable { await model.refreshDestinations() }
        .navigationTitle("Repository")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                if model.busy {
                    ProgressView().accessibilityLabel("Refreshing repositories")
                } else {
                    Button("Refresh repositories", systemImage: "arrow.clockwise") {
                        refresh = Task { await model.refreshDestinations() }
                    }
                }
            }
        }
        .onDisappear { refresh?.cancel() }
    }

    private func row(_ repository: MobileRepository, selected: Bool, live: Bool) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            HStack(alignment: .top, spacing: Spacing.md) {
                Text(repository.name).font(Typography.textStrong)
                    .foregroundStyle(repository.registration.launchable ? theme.palette.text : theme.palette.textSecondary)
                Spacer(minLength: 0)
                if selected {
                    Image(systemName: "checkmark").foregroundStyle(theme.palette.accentInk)
                        .accessibilityHidden(true)
                }
            }
            if repository.registration.launchable {
                Text(verbatim: repository.registration.path)
                    .metadataStyle(theme.palette)
            } else {
                MissingCheckoutReconnect(model: model, repository: repository, live: live)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, minHeight: HitTarget.touch, alignment: .leading)
        .contentShape(Rectangle())
        .padding(.vertical, Spacing.xs)
    }
}
