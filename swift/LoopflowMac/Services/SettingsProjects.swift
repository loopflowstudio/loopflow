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

    /// Open Work that groups other Work: a tracker project, or anything with children.
    static func waves(under root: WorkId, in works: [Work]) -> [Wave] {
        let children = Dictionary(grouping: works.filter { $0.ended == nil }, by: \.parentId)
        func collect(_ parent: WorkId, path: [String]) -> [Wave] {
            (children[parent] ?? []).flatMap { work -> [Wave] in
                let path = path + [work.shortName ?? work.title]
                let nested = collect(work.id, path: path)
                guard work.tracker?.kind == "project" || children[work.id] != nil else { return nested }
                return [Wave(id: work.id, name: path.joined(separator: "/"))] + nested
            }
        }
        return collect(root, path: [])
    }

    static func load(location: ServerLocation) async throws -> Self {
        let works = try await ServerClient.read(.workLs(), location: location).decode(WorkList.self).works
        var projects = Self()
        for root in works where root.isRepository && root.ended == nil {
            // A repository planned here without a local checkout has no files to edit.
            guard let checkout = try? await ServerClient.read(.repoPath(id: root.id.rawValue), location: location)
                .decode(String.self) else { continue }
            projects.repositories[checkout] = waves(under: root.id, in: works)
        }
        return projects
    }
}
