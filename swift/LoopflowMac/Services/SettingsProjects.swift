import Loopflow

/// The checkouts and Waves Settings can apply to, read from the Work tree.
struct SettingsProjects: Equatable {
    struct Wave: Identifiable, Equatable {
        let id: WorkId
        let name: String
    }

    /// Keyed by each repository's checkout on the serving Machine.
    private(set) var repositories: [String: [Wave]] = [:]

    var checkouts: [String] { repositories.keys.sorted() }

    /// A linked checkout shows its origin repository's Waves.
    func waves(for checkout: String) -> [Wave] {
        let origin = WaveOrigin.resolve(checkout).normalizedFilePath
        return repositories.first { WaveOrigin.resolve($0.key).normalizedFilePath == origin }?.value ?? []
    }

    func name(of wave: WorkId) -> String? {
        repositories.values.joined().first { $0.id == wave }?.name
    }

    static func waves(under root: WorkId, in scopes: WorkScopes) -> [Wave] {
        guard !scopes.subtree(of: root).isEmpty, scopes.works[root]?.ended == nil else { return [] }
        var waves: [Wave] = []
        func collect(_ parent: WorkId, prefix: String) {
            for id in scopes.children[parent] ?? [] {
                guard let work = scopes.works[id], scopes.isOpenWork(work),
                      work.kind == .area || scopes.canScope(id) else { continue }
                let name = prefix + work.displayName
                waves.append(Wave(id: id, name: name))
                collect(id, prefix: name + "/")
            }
        }
        collect(root, prefix: "")
        return waves
    }

    static func load(location: ServerLocation) async throws -> Self {
        let works = try await ServerClient.read(.workLs(), location: location).decode(WorkList.self).works
        let scopes = WorkScopes(works: works)
        var projects = Self()
        for root in works where root.isRepository && root.ended == nil {
            // A repository planned here without a local checkout has no files to edit.
            guard let checkout = try? await ServerClient.read(.repoPath(id: root.id.rawValue), location: location)
                .decode(String.self) else { continue }
            projects.repositories[checkout] = waves(under: root.id, in: scopes)
        }
        return projects
    }
}
