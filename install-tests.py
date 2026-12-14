from pathlib import Path
p=Path("rust/loopflow/src/lf/commands/install.rs")
s=p.read_text()
i=s.index('    // Cover the already-installed path')
j=s.index('    if prior.is_none()',i)
s=s[:i]+s[j:]
s=s.replace('            if let Some(app) = artifacts.app_target {\n                converge_release_app(app);','''            // A matching executable can still be serving in normal mode.
            if hold {
                hold_installation(&store_path)?;
            }
            if let Some(app) = artifacts.app_target {
                converge_release_app(app);''')
s=s.replace('fn plan_switch_fence(receipt: &mut SwitchReceipt, hold: Option<EpochFence>) -> Result<Option<EpochFence>> {','''fn plan_switch_fence(receipt: &mut SwitchReceipt, hold: bool) -> Result<Option<EpochFence>> {
    let hold = hold.then(|| hold_installation(&receipt.target.store)).transpose()?;''')
s=s.replace('''    let fence = match hold {
        Some(fence) => fence,
        None => lock_switch_server(&receipt.target.store)?,
    };
    receipt.server_fence = Some(ServerFence {
        target_planning_epoch,
        was_running: fence.was_running()?,''', '''    // Never restore an older executable that may ignore the marker.
    let (fence, was_running) = match hold {
        Some(fence) => (fence, false),
        None => {
            let fence = lock_switch_server(&receipt.target.store)?;
            let running = fence.was_running()?;
            (fence, running)
        }
    };
    receipt.server_fence = Some(ServerFence {
        target_planning_epoch,
        was_running,''')
i=s.index('    let fence = plan_switch_fence(&mut switch, hold)?;')
j=s.index('    activate_switch_targets(',i)
s=s[:i]+'''    let in_place = artifacts.app_source.is_some() && artifacts.app_source == artifacts.app_target;
    let fence = advance_installation(&root, &mut switch, hold, in_place, &preview.verdict)?;
'''+s[j:]
s=s.replace('''fn advance_installation(root: &Path, switch: &mut SwitchReceipt, fence: Option<EpochFence>, verdict: &Verdict) -> Result<Option<EpochFence>> {
    if switch.server_fence.is_some() {''','''fn advance_installation(root: &Path, switch: &mut SwitchReceipt, hold: bool, in_place: bool, verdict: &Verdict) -> Result<Option<EpochFence>> {
    let fence = plan_switch_fence(switch, hold)?;
    installation::write_switch(root, switch)?;
    if !in_place {
        if let Err(error) = quiesce_switch_app(root, switch) {
            return Err(restore_after_error(root, switch, fence, error));
        }
    }
    if switch.server_fence.is_some() {''')
s=s.replace('''                "install switch {} became active while waiting for the promotion lock; rerun promotion to recover it",''','''                "install switch {} is unfinished. Recover that switch before starting a new promotion",''')
p.write_text(s)
p=Path("rust/loopflow/src/lf/commands/install/epoch_fence_tests.rs")
s=p.read_text().replace('plan_switch_fence(&mut self.receipt, None)','plan_switch_fence(&mut self.receipt, false)')
s+='''
#[test]
fn hold_precedes_same_epoch_advance_and_survives_candidate_failure() {
    let mut fixture = Rehearsal::new("workspace_shell_ownership");
    let mut old = fixture.start(&fixture.receipt.coordinator.sha256);
    let home = fixture.home.path();
    let switch = &mut fixture.receipt;
    let candidate = &switch.candidate.path;
    fs::write(candidate, r#"#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
test "$1 $2" = "install advance-switch"
test -s verification-hold
test ! -S "$(cat socket)"
touch observed-hold
exit 23
"#).unwrap();
    fs::set_permissions(candidate, fs::Permissions::from_mode(0o755)).unwrap();
    switch.candidate = ArtifactIdentity::capture(ArtifactRole::Cli, candidate).unwrap();
    switch.target.artifact_set.artifacts[0] = switch.candidate.clone();
    switch.target.artifact_set.content_sha256 = installation::artifact_set_sha256(&switch.candidate.path, None, None).unwrap();
    switch.target_published_fallback = Some(switch.target.artifact_set.clone());

    let error = advance_installation(&fixture.root, switch, true, false, &Verdict::PromoteAndMigrate).unwrap_err();
    assert!(home.join("observed-hold").exists(), "{error:#}");
    assert!(error.to_string().contains("23"), "{error:#}");
    assert_eq!(old.0.wait().unwrap().signal(), Some(libc::SIGTERM));
    assert!(switch.server_fence.is_none());
    assert!(installation::server::held_since(home).unwrap().is_some());
    assert!(!fixture.socket.exists());
}
'''
p.write_text(s)
p=Path("rust/loopflow/src/lf/commands/install/published.rs")
s=p.read_text()
i=s.index('    #[test]\n    fn installer_receives_the_pinned_release')
s=s[:i]+'''    #[test]
    fn hold_reaches_release_and_dev_candidates() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let payload = b"#!/bin/sh\\ntest \\"$*\\" = '--version v9.9.9 --hold'\\n";
        run_release_installer(dir, None, dir, "v9.9.9", payload, true).unwrap();

        let cli = dir.join("candidate");
        fs::write(&cli, r#"#!/bin/sh
test "$1 $2" = "install promote" && test "$6" = "--hold"
"#).unwrap();
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o755)).unwrap();
        super::promote_build(&cli, dir, None, true).unwrap();
    }

    #[test]
    fn install_hold_accepts_the_released_handoff_and_explicit_candidate() {
        use crate::lf::{Cli, Commands, InstallCommand, SelfCommand};
        use clap::Parser;

        let parse = |args: &[&str]| {
            let args = ["lf", "self", "install"].into_iter().chain(args.iter().copied());
            let Some(Commands::Self_ { cmd: SelfCommand::Install { hold, cmd, .. } }) =
                Cli::try_parse_from(args).unwrap().command
            else { panic!("expected install") };
            (hold, cmd)
        };
        if std::env::var("LF_INSTALL_HOLD").as_deref() == Ok("1") {
            // a9c2ac935 embeds an installer that forwards the environment only.
            assert!(matches!(parse(&["promote", "--cli-target", "/old/lf", "--sync-skills"]),
                (true, Some(InstallCommand::Promote { sync_skills: true, .. }))));
            return;
        }
        assert!(matches!(parse(&["--hold"]), (true, None)));
        assert!(matches!(parse(&["promote", "--hold", "--cli-target", "/old/lf"]),
            (true, Some(InstallCommand::Promote { .. }))));
        assert!(std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("{}::install_hold_accepts_the_released_handoff_and_explicit_candidate", module_path!().split_once("::").unwrap().1)])
            .env("LF_INSTALL_HOLD", "1").status().unwrap().success());
    }

'''+s[i:]
p.write_text(s)
p=Path("release/install.sh")
s=p.read_text().replace('  cli_only="${LF_INSTALL_CLI_ONLY:-0}"','''  cli_only="${LF_INSTALL_CLI_ONLY:-0}"
  hold="${LF_INSTALL_HOLD:-0}"''').replace('[--cli-only] [VERSION]','[--cli-only] [--hold] [VERSION]').replace('      --cli-only) cli_only="1"; shift ;;','''      --cli-only) cli_only="1"; shift ;;
      --hold) hold=1; shift ;;''')
s=s.replace('  stream_config="$lf_home/config.yaml"', '''  case "$hold" in
    0|1) ;;
    *) echo "LF_INSTALL_HOLD must be 0 or 1" >&2; exit 1 ;;
  esac
  if [ "$hold" = 1 ] && [ -n "$private_bin" ]; then
    echo "Private installs only copy the CLI. Use lf server hold in the selected Home." >&2
    exit 1
  fi
  stream_config="$lf_home/config.yaml"''')
s=s.replace('  if ! "$src" install recover-switch --help', '  if [ "$hold" = 0 ] && ! "$src" install recover-switch --help')
s=s.replace('  set -- install promote --cli-target "$dst"','''  set -- install promote --cli-target "$dst"
  if [ "$hold" = 1 ]; then
    # An older candidate must reject the flag before it can migrate the store.
    set -- "$@" --hold
  fi''')
p.write_text(s)
