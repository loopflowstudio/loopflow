import os, subprocess, sys, tempfile
with tempfile.TemporaryDirectory() as d, open('.lf/scratch/p5-serial.log','w') as log:
    env={k:v for k,v in os.environ.items() if not k.startswith("LF_")}
    env.update(HOME=d,CFFIXED_USER_HOME=d,LF_HOME=d+'/.lf',LOOPFLOW_OUTLINER_BENCH='1')
    result=subprocess.run(['swift','test','--package-path','swift','--skip-build','--no-parallel','--disable-xctest','--disable-automatic-resolution','--filter',sys.argv[1]],stdin=subprocess.DEVNULL,stdout=log,stderr=subprocess.STDOUT,env=env)
sys.exit(result.returncode)
