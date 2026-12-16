import os, subprocess, sys, tempfile
with tempfile.TemporaryDirectory() as d, open('.lf/scratch/screenshots.log','w') as log:
    env={k:v for k,v in os.environ.items() if not k.startswith("LF_")}
    env.update(HOME=d,CFFIXED_USER_HOME=d)
    result=subprocess.run([sys.executable,'scripts/loopflow-dev.py','screenshots','--skip-build'],stdin=subprocess.DEVNULL,stdout=log,stderr=subprocess.STDOUT,env=env)
sys.exit(result.returncode)
