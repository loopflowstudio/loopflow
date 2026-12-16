import os, subprocess, sys, tempfile
from pathlib import Path
for theme in sys.argv[1:]:
    output=Path('.lf/scratch')/theme.lower().replace(' ','-')
    with tempfile.TemporaryDirectory() as d, output.with_suffix('.log').open('w') as log:
        env={k:v for k,v in os.environ.items() if not k.startswith("LF_")}
        env.update(HOME=d,CFFIXED_USER_HOME=d)
        result=subprocess.run([sys.executable,'scripts/loopflow-dev.py','screenshots','--skip-build','--themes',theme,'--output',str(output)],stdin=subprocess.DEVNULL,stdout=log,stderr=subprocess.STDOUT,env=env)
    print(theme,result.returncode,flush=True)
