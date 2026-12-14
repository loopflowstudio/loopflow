from pathlib import Path
import subprocess as sp
import tempfile, runpy, hashlib
rev = "a9c2ac935a90d72d78d81a6095854ba65096763b"
def old(path):
    return sp.check_output(["git", "show", rev+":"+path],text=True)
def extract(text,name):
    return "fn "+name+"("+text.split("fn "+name+"(",1)[1].split("\n}",1)[0]+"\n}\n"
install=old('rust/loopflow/src/lf/commands/install.rs')
published=old('rust/loopflow/src/lf/commands/install/published.rs')
shell=old('release/install.sh')
assert 'const RELEASE_INSTALLER: &[u8] = include_bytes!("../../../../../../release/install.sh");' in published
assert 'main_run(None)?' in extract(published,'main_build')
assert 'RELEASE_INSTALLER,' in extract(published,'install_release')
stub=runpy.run_path('python/tests/test_shell_installer.py')
src="""
use std::{fs,path::Path,process::Command};
use anyhow::{Result,Context,anyhow,bail};
mod loopflow_execution {
    pub mod installation {pub const INSTALL_SWITCH_ENV: &str = "LF_INSTALL_SWITCH";}
    pub mod session_record {pub const CAPTURE_KEY_ENV: &str = "LF_CAPTURE_KEY";}
}
"""+extract(install,'isolate_candidate_command')
for name in ['release_tag','newest_release','newest_run','run_release_installer','promote_build']:
    src+=extract(published,name).replace("super::isolate_candidate_command","isolate_candidate_command")
src+="""
fn main()->Result<()> {
    let root = std::env::current_dir()?;
    let dir=root.join("dest");
    let app=root.join("Applications/Loopflow.app");
    let which=std::env::args().nth(1).unwrap();
    if which=="dev" {
        let (run,sha) = newest_run(r#"[{"databaseId":99,"headSha":"green-main"}]"#)?;
        assert_eq!((run,sha),(99,"green-main".into()));
        return promote_build(&root.join("main-cli"),&dir,Some((&root.join("main.app"),&app)));
    }
    let tag=if which=="stable" {
        release_tag("/loopflowstudio/loopflow/releases/tag/v9.9.9")?
    } else {
        newest_release(r#"[{"tag_name":"v9.9.10-rc.1","draft":false,"published_at":"2026-11-30"}]"#)?
    };
    run_release_installer(&dir,Some(&app),&root,&tag,include_bytes!("embedded.sh"))
}
"""
with tempfile.TemporaryDirectory() as tmp:
    base=Path(tmp).resolve()
    (base/'embedded.sh').write_text(shell)
    (base/'fixture.rs').write_text(src)
    deps=Path('target/debug/deps')
    args=['rustc','--edition=2021',str(base/'fixture.rs'),'-C','debuginfo=0','-L',f'dependency={deps}','-o',str(base/'fixture')]
    for crate in ['anyhow','serde','serde_json']:
        file=max(deps.glob('lib'+crate+'-*.rlib'),key=lambda f:f.stat().st_mtime)
        args+=['--extern',f'{crate}={file}']
    sp.run(args,check=True)
    for route in ['stable','preview','dev']:
        d=base/route
        d.mkdir()
        env=stub['private_env'].__wrapped__(d)
        env=stub['env'].__wrapped__(env,d)
        env.update(LF_INSTALL_CLI_ONLY='0',LF_INSTALL_HOLD='1',LFTEST_UNAME_SYSTEM='Darwin',LFTEST_UNAME_ARCH='arm64')
        (d/'Applications').mkdir()
        (d/'dest').mkdir()
        tar=d/'stub/tar'
        script=tar.read_text().replace('printf \'%s\\n\' "$*" >> "$LFTEST_PROMOTE_LOG"', '''printf '%s %s\\n' "${LF_INSTALL_HOLD:-unset}" "$*" >> "$LFTEST_PROMOTE_LOG"''')
        tar.write_text(script)
        (d/'main-cli').write_text(script.split("<<'LF'\n")[1].split("\nLF\n")[0])
        (d/'main-cli').chmod(0o755)
        sp.run([base/'fixture',route],env=env,cwd=d,check=True)
        args=(d/'promote.log').read_text().splitlines()[0].split()
        assert args[:4]==['1','install','promote','--cli-target'] and '--hold' not in args
        assert args[4]==str(d/'dest/lf') and args[args.index('--app-target')+1]==str(d/'Applications/Loopflow.app')
        if route!='dev':
            downloads=(d/'curl.log').read_text()
            assert 'install.sh' not in downloads and '/Loopflow.dmg' in downloads
            assert ('/v9.9.9/' if route=='stable' else '/v9.9.10-rc.1/') in downloads
            assert hashlib.sha256((d/'install.sh').read_bytes()).hexdigest()=='f362fb992eb0575ba195be6b8882f67341722c86e884026ce7dd16fa51b981b1'
        print(route, 'verified old selection, inherited hold without flag, CLI and paired app arguments')
