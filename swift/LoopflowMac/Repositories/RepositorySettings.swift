import Loopflow
import Observation

@MainActor @Observable
final class RepositorySettings {
    struct Tracker {
        let provider: String?
        let hub: HubCarrier?

        static func read(_ transport: any WorkTransport, repository: WorkId, checkout: String?) async throws -> Self {
            if let checkout {
                let status = try await transport.trackerStatus(at: checkout)
                return Self(provider: status.tracker, hub: status.hub)
            }
            let source = try await transport.setting("repo.tracker", in: repository)
            guard case .string(let provider) = source.value?["provider"] else {
                return Self(provider: nil, hub: nil)
            }
            return Self(provider: provider, hub: nil)
        }
    }

    let repository: WorkId
    let checkout: String?
    private let transport: any WorkTransport
    private(set) var agent = Reading<ConfigExplain>.loading
    private(set) var machine = Reading<ConfigExplain>.loading
    private(set) var tracker = Reading<Tracker>.loading
    private(set) var saving = false
    private(set) var saveError: FailureText?
    private var revision = 0

    init(_ seat: RepositorySeat, transport: any WorkTransport) {
        repository = seat.id
        checkout = seat.checkout
        self.transport = transport
    }

    func load() async {
        let request = revision
        let transport = self.transport
        let repository = self.repository
        let checkout = self.checkout
        async let defaultAgent = agent.refreshed { try await transport.setting("agent", in: repository) }
        async let destination = machine.refreshed { try await transport.setting("machine.tasks", in: repository) }
        async let status = tracker.refreshed {
            try await Tracker.read(transport, repository: repository, checkout: checkout)
        }
        let preferences = await (defaultAgent, destination)
        if !Task.isCancelled, revision == request, !saving {
            (agent, machine) = preferences
        }
        let tracking = await status
        if !Task.isCancelled { tracker = tracking }
    }

    func save(_ value: String?, for setting: ConfigExplain) async {
        guard !saving else { return }
        saving = true
        saveError = nil
        defer {
            revision += 1
            saving = false
        }
        do {
            let next = try await transport.setSetting(value, for: setting.key, in: repository)
            if setting.key == "agent" { agent = .available(next) }
            else { machine = .available(next) }
        } catch {
            saveError = FailureText(error)
        }
    }
}

extension ConfigExplain {
    var winningLayer: ConfigLayer? {
        layers.first { if case .set = $0.value { true } else { false } }
    }

    var stringValue: String? {
        if case .string(let text) = value { return text }
        return nil
    }

    var repositoryProvenance: String? {
        if case .repoFile = winningLayer?.source { return "Set in the repository’s config file" }
        return nil
    }
}
