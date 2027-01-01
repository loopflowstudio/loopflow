import subprocess
from pathlib import Path
harness=Path("swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift")
source=harness.read_text()
subset=source.replace('arguments: Surface.all)', 'arguments: Surface.all.filter { $0.name.hasPrefix("queued-") })')
assert subset != source
try:
    harness.write_text(subset)
    subprocess.run(["uv","run","python","scripts/loopflow-dev.py","screenshots","--output",".lf/scratch/compressed-shots"], check=True)
finally:
    if harness.read_text()==subset:
        harness.write_text(source)
