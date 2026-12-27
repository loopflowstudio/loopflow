import Loopflow

extension WorkStore {
    func review(_ work: WorkId, after: WorkId?, checkpoints: [ReviewPageItem]) async -> ReviewContents {
        let ids = Array(machines.keys)
        return await ReviewContents.load(
            machines: ids, live: Set(ids.filter { isLive($0) }), local: localMachineId,
            checkpoints: checkpoints, parentName: { projection.work($0)?.displayName }
        ) { [transport] machine in
            try await transport.workReview(work, after: after, on: machine)
        }
    }
}

extension WorkTreeProjection {
    func reviewCheckpoints(in root: WorkId) -> [ReviewPageItem] {
        var pointers: [ReviewPageItem] = []
        for (id, reports) in states {
            for report in reports where report.cachedAt == nil && !report.value.checkpoints.isEmpty {
                guard includes(id, under: root) else { continue }
                pointers += report.value.reviewCheckpoints(machine: report.machine, title: work(id)?.title)
            }
        }
        return pointers
    }
}
