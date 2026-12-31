import pathlib,subprocess
p=pathlib.Path('swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift')
source=p.read_text()
# The screenshot command has no per-scene argument. Limit its input for this run.
target='arguments: Surface.all)'
assert source.count(target)==1
focused=source.replace(target, 'arguments: Surface.all.filter { $0.scene == .workNoticeAbandonRetained })')
p.write_text(focused)
try:
    subprocess.run(['uv','run','python','scripts/loopflow-dev.py','screenshots','--themes','Loopflow Dark,Loopflow Light,Terracotta','--output','.lf/scratch/desktop-abandon'],check=True)
finally:
    if p.read_text()==focused:
        p.write_text(source)
