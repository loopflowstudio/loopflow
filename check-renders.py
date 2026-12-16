from pathlib import Path
import os, tempfile, subprocess, sys
p=Path('swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift')
original=p.read_text()
focused=original.replace('surfaces: [Surface] = Surface.all','surfaces: [Surface] = Surface.portfolio')
assert focused != original
with tempfile.TemporaryDirectory() as d, open('.lf/scratch/compress-renders.log','w') as log:
    env={k:v for k,v in os.environ.items() if not k.startswith('LF_')}
    env.update(HOME=d,CFFIXED_USER_HOME=d)
    try:
        p.write_text(focused)
        result=subprocess.run([sys.executable,'scripts/loopflow-dev.py','screenshots','--output','.lf/scratch/compress-renders'],stdin=subprocess.DEVNULL,stdout=log,stderr=subprocess.STDOUT,env=env)
    finally:
        if p.read_text()==focused: p.write_text(original)
    sys.exit(result.returncode)
