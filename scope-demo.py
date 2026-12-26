from pathlib import Path
import os, subprocess, tempfile
lf=Path("target/debug/lf").resolve()
with tempfile.TemporaryDirectory(dir=Path(".lf/scratch").resolve()) as home:
    root=Path(home)
    env={"PATH":os.environ["PATH"],"HOME":home,"LF_HOME":home+"/.lf","GIT_CONFIG_NOSYSTEM":"1"}
    def command(*args):
        r=subprocess.run(args,cwd=root,env=env,text=True,capture_output=True,timeout=15)
        if r.returncode:
            raise SystemExit(r.stderr or r.stdout)
        return r.stdout
    for name in ("included","other"):
        command("git","init","-q",name)
        command("git","-C",name,"-c","user.name=Fixture","-c","user.email=test@example.invalid","commit","--allow-empty","-qm","Fixture")
    for paths in (["included","other"],["included"]):
        command(lf,"config","set","--global","portfolio","{mode: manual, paths: ["+", ".join(str(root/p) for p in paths)+"]}")
    listing=command(lf,"work","ls","--all")
    print(listing.replace(home,"~"))
    assert 'Set aside (1)' in listing and f'Not in the manual list ({root}/other).' in listing
