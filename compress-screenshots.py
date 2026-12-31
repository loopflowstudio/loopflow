from pathlib import Path
import os, subprocess
p = Path("swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift")
s = p.read_text()
needle = "arguments: Surface.all)"
assert s.count(needle) == 1
try:
    p.write_text(s.replace(needle, 'arguments: Surface.all.filter { $0.name.hasPrefix("end-work-") || $0.scene == .sidebarTriage })'))
    for density in ("compact","comfortable"):
        cmd = ["uv","run","python","scripts/loopflow-dev.py","screenshots","--themes","Loopflow Dark,Loopflow Light,Terracotta","--output",f".lf/scratch/compress-{density}"]
        if density == "comfortable":
            cmd.append("--skip-build")
        subprocess.run(cmd,check=True,env=dict(os.environ,LOOPFLOW_SNAPSHOT_DENSITY=density))
finally:
    p.write_text(s)
