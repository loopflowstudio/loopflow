import Loopflow
import LoopflowDesign
import SwiftUI

struct WorkCrewDrawer: View {
    @Bindable var window: WorkWindow
    let scope: WorkId

    var body: some View {
        let tree = window.store.projection
        let crew = tree.crew(of: scope)
        let activity = crew.reduce(into: WorkTreeProjection.Rollup()) { $0.include($1) }
        CrewDrawer(crew, id: \.value.workId, facts: activity.statusFacts, expanded: $window.state.crewExpanded) { report in
            let execution = report.value
            let place = ViewAddress.Place.work(execution.workId)
            return CrewRow(tree.title(for: place), mark: execution.statusMark, sentence: execution.sentence,
                           machine: report.machine == window.store.localMachineId ? nil : window.store.machineName(report.machine)) {
                window.navigate(to: .init(place: place))
            }
        }
    }
}
