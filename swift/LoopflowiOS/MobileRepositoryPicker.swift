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

    private var repositories: [MobileRepository] {
        let query = search.trimmingCharacters(in: .whitespacesAndNewlines)
        return (model.context?.repositories ?? []).filter {
            query.isEmpty || $0.name.localizedStandardContains(query)
                || $0.path?.localizedStandardContains(query) == true
        }.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
    }

    var body: some View {
        List {
            if let error = model.error {
                Section {
                    Text(error).font(Typography.text).foregroundStyle(theme.palette.warning)
                        .listRowBackground(theme.palette.surface)
                }
            }
            Section {
                ForEach(repositories) { repository in
                    Button {
                        model.selectRepository(repository.id)
                        if model.saveDraft() { dismiss() }
                    } label: {
                        HStack(alignment: .top, spacing: Spacing.md) {
                            VStack(alignment: .leading, spacing: Spacing.xs) {
                                Text(repository.name).font(Typography.textStrong)
                                    .foregroundStyle(theme.palette.text)
                                if let path = repository.path {
                                    Text(path).font(Typography.meta)
                                        .foregroundStyle(theme.palette.textSecondary)
                                }
                                if let error = repository.error {
                                    Label(error, systemImage: "exclamationmark.circle")
                                        .font(Typography.text).foregroundStyle(theme.palette.warning)
                                }
                            }
                            .fixedSize(horizontal: false, vertical: true)
                            Spacer(minLength: 0)
                            if repository.id == model.draft.repository {
                                Image(systemName: "checkmark").foregroundStyle(theme.palette.accentInk)
                                    .accessibilityHidden(true)
                            }
                        }
                        .frame(maxWidth: .infinity, minHeight: HitTarget.touch, alignment: .leading)
                        .contentShape(Rectangle())
                        .padding(.vertical, Spacing.xs)
                    }
                    .disabled(repository.error != nil || model.busy)
                    .accessibilityAddTraits(repository.id == model.draft.repository ? .isSelected : [])
                    .listRowBackground(theme.palette.background)
                }
            } header: {
                // An empty list is the state's to describe; a header would sit under its title.
                if !repositories.isEmpty {
                    Text(model.context?.name ?? "Paired Machine")
                        .font(Typography.meta).foregroundStyle(theme.palette.textSecondary).textCase(nil)
                }
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(theme.palette.background)
        .overlay {
            if repositories.isEmpty && model.error == nil {
                if model.context?.repositories.isEmpty == true {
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
}
