from pathlib import Path
import subprocess
p=Path('swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift')
old=p.read_text()
s=old.replace('arguments: Surface.all)', 'arguments: Surface.all.filter { $0.scene == .live })')
s=s.replace('''                        case .work, .repoScope, .workScope, .nestedScope, .collapsedScope, .fresh, .live, .kickoff, .land:''','''                        case .live:
                            let laptop = try #require(workWindow.store.localMachineId)
                            let state = try #require(workWindow.store.machines[laptop]?.state)
                            let checkout = try #require(state.works.flatMap { $0.workspaces }.first)
                            let place = ViewAddress.Place.workspace(machineId: laptop, id: checkout.id)
                            workWindow.navigate(to: .init(place: place))
                            workWindow.showCompanion(.brief)
                            visible = checkout.branch
                        case .work, .repoScope, .workScope, .nestedScope, .collapsedScope, .fresh, .kickoff, .land:''')
assert 'visible = checkout.branch' in s and 'arguments: Surface.all.filter' in s
try:
    p.write_text(s)
    subprocess.run(['uv','run','python','scripts/loopflow-dev.py','screenshots','--themes','Loopflow Dark,Loopflow Light,Terracotta'],check=True)
finally:
    if p.read_text()==s: p.write_text(old)
