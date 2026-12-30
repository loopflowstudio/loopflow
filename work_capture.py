from pathlib import Path
import subprocess
path=Path('swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift')
all_cases='arguments: Surface.all)'
selected='arguments: [Surface.work])'
original=path.read_text()
assert original.count(all_cases)==1 and selected not in original
try:
    path.write_text(original.replace(all_cases,selected))
    subprocess.run(['uv','run','python','scripts/loopflow-dev.py','screenshots','--output','.lf/scratch/screenshots/work'],check=True)
finally:
    path.write_text(path.read_text().replace(selected,all_cases))
