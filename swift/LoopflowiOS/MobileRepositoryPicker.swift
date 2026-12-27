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
        let repositories = model.context?.repositories
        let query = search.trimmingCharacters(in: .whitespacesAndNewlines)
        let matches = (repositories ?? []).filter {
            query.isEmpty || $0.name.localizedStandardContains(query)
                || $0.path?.localizedStandardContains(query) == true
                || $0.foundAt.contains { $0.localizedStandardContains(query) }
        }.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }

        List {
            if let error = model.error {
                Text(error).font(Typography.text).foregroundStyle(theme.palette.warning)
                    .listRowBackground(theme.palette.surface)
            }
            ForEach(matches) { repository in
                Group {
                    if repository.error != nil {
                        row(repository)
                    } else {
                        Button {
                            model.selectRepository(repository.id)
                            if model.saveDraft() { dismiss() }
                        } label: {
                            row(repository)
                        }
                        .disabled(model.busy)
                        .accessibilityAddTraits(repository.id == model.draft.repository ? .isSelected : [])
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
                if repositories?.isEmpty == true {
                    StateView("No repositories",
                              sentence: "Add a repository in Loopflow on this Machine, then refresh this list.") {
                        Button("Refresh") { Task { await model.prepare() } }.buttonStyle(LoopflowButtonStyle(.accent))
                    }
                } else {
                    StateView("No results for “\(search)”") {
                        Button("Clear search") { search = "" }.buttonStyle(LoopflowButtonStyle(.accent))
                    }
                }
            }
        }
        .searchable(text: $search, prompt: "Repository name or path")
        .textInputAutocapitalization(.never)
        .scrollDismissesKeyboard(.interactively)
        .refreshable { await model.prepare() }
        .navigationTitle("Repository")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                if model.busy {
                    ProgressView().accessibilityLabel("Refreshing repositories")
                } else {
                    Button("Refresh repositories", systemImage: "arrow.clockwise") {
                        refresh = Task { await model.prepare() }
                    }
                }
            }
        }
        .onDisappear { refresh?.cancel() }
    }

    private func row(_ repository: MobileRepository) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            HStack(alignment: .top, spacing: Spacing.md) {
                Text(repository.name).font(Typography.textStrong)
                    .foregroundStyle(theme.palette.text)
                Spacer(minLength: 0)
                if repository.id == model.draft.repository {
                    Image(systemName: "checkmark").foregroundStyle(theme.palette.accentInk)
                        .accessibilityHidden(true)
                }
            }
            if let path = repository.path {
                Text(path).font(Typography.meta)
                    .foregroundStyle(theme.palette.textSecondary)
            }
            if repository.error != nil {
                MissingCheckoutReconnect(model: model, repository: repository)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, minHeight: HitTarget.touch, alignment: .leading)
        .contentShape(Rectangle())
        .padding(.vertical, Spacing.xs)
    }
}
