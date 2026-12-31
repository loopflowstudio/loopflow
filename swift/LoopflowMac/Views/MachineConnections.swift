import LoopflowDesign
import Loopflow
import SwiftUI

/// The `machine.ls` field that says a rental was given back.
struct ListedMachine: Decodable, Sendable {
    let id: String
    let rentalEnded: String?

    private enum CodingKeys: String, CodingKey { case id, rentalEnded = "rental_ended" }

    init(from decoder: Decoder) throws {
        let box = try decoder.container(keyedBy: CodingKeys.self)
        id = try box.decode(String.self, forKey: .id)
        rentalEnded = try box.decode(String?.self, forKey: .rentalEnded)
    }
}

enum MachineConnectionHealth: Sendable {
    case checking, reachable, error(FailureText), endedRental(String)

    /// An ended rental leaves the `machines.state` roster, so the listing says it first.
    init(id: String, listed: ListedMachine?, reading: MachineReadingValue<MachineState>?) {
        if let ended = listed?.rentalEnded {
            self = .endedRental(ended)
            return
        }
        switch reading {
        case .live: self = .reachable
        case .cached(_, let value):
            let read = value.observedAt.date
            self = .error(.sentence("Not answering; last read \(read.formatted(date: .abbreviated, time: .shortened))"))
        case .unreachable(_, let reason): self = .error(.machine(reason))
        case nil: self = .error(.sentence("Machine \(id) is no longer registered"))
        }
    }
}

struct MachineConnectionRow: View {
    let name: String
    let health: MachineConnectionHealth

    @Environment(\.palette) private var palette

    var body: some View {
        switch health {
        case .checking:
            SettingRow(name) { ProgressView("Checking…").controlSize(.small) }
        case .reachable:
            SettingRow(name) { Text("Reachable").foregroundStyle(palette.textSecondary) }
        case .error(let failure):
            SettingRow(name) {} details: {
                InlineCallout("Connection error", failure: failure)
            }
        case .endedRental(let detail):
            SettingRow(name) {} details: {
                InlineCallout("Ended rental", detail: detail, tone: .neutral)
            }
        }
    }

}

struct MachineConnections: View {
    let location: ServerLocation
    let declaration: ConfigurationScope.Authored?
    @State private var refreshID = UUID()
    @State var connections = MachineConnectionChecks()

    var body: some View {
        SettingsGroup("Connection health") {
            if let failure = connections.failure {
                InlineCallout("Connections unavailable", failure: failure)
            } else if let machines = connections.machines {
                if machines.isEmpty { StateView("No registered remote Machines", compact: true) }
                ForEach(machines.keys.sorted(), id: \.self) { name in
                    MachineConnectionRow(name: name, health: machines[name].flatMap { connections.health[$0.id] } ?? .checking)
                }
            } else { ProgressView("Loading connections") }
            Button("Refresh connections") { refreshID = UUID() }
        }
        .task(id: Check(declaration: declaration, refreshID: refreshID)) {
            guard let declaration else { return }
            while !Task.isCancelled {
                await connections.refresh(declaration, location: location)
                do { try await Task.sleep(for: .seconds(30)) } catch { return }
            }
        }
    }
    private struct Check: Hashable { let declaration: ConfigurationScope.Authored?; let refreshID: UUID }
}

@MainActor @Observable
final class MachineConnectionChecks {
    struct Connection: Decodable { let id: String }
    private(set) var machines: [String: Connection]?
    private(set) var health: [String: MachineConnectionHealth] = [:]
    private(set) var failure: FailureText?

    func refresh(_ declaration: ConfigurationScope.Authored, location: ServerLocation) async {
        do {
            let listed: [String: Connection]
            switch declaration {
            case .absent: listed = [:]
            case .present(let value):
                listed = try JSONDecoder().decode([String: Connection].self, from: JSONEncoder().encode(value))
            }
            try Task.checkCancellation()
            machines = listed
            failure = nil
            let ids = Set(listed.values.map(\.id))
            health = health.filter { ids.contains($0.key) }
            guard !ids.isEmpty else { return }
            do {
                async let listing = ServerClient.read(.machineLs, location: location).decode([ListedMachine].self)
                async let fleet = ServerClient.read(.machinesState(), location: location)
                    .decode(FleetState.self).machines
                let (rows, readings) = try await (listing, fleet)
                try Task.checkCancellation()
                health = Dictionary(uniqueKeysWithValues: ids.map { id in
                    (id, MachineConnectionHealth(id: id,
                        listed: rows.first { $0.id == id },
                        reading: readings.first { $0.machine == id }?.reading))
                })
            } catch {
                if !Task.isCancelled {
                    let failure = FailureText(error)
                    health = Dictionary(uniqueKeysWithValues: ids.map { ($0, .error(failure)) })
                }
            }
        } catch {
            if !Task.isCancelled { failure = FailureText(error) }
        }
    }
}
