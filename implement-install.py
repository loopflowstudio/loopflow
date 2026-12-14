from pathlib import Path
def change(a,b,n=1):
    global s
    assert s.count(a)==n,(a,s.count(a))
    s=s.replace(a,b)
def save():
    p.write_text(s)
p=Path("rust/loopflow/src/lf/mod.rs")
s=p.read_text()
change('        /// Follow the newest green main build (needs `gh` auth)', '''        /// Hold the Machine for verification before migration until `lf server resume`
        #[arg(long, global = true, env = "LF_INSTALL_HOLD", value_parser = clap::builder::BoolishValueParser::new())]
        hold: bool,
        /// Follow the newest green main build (needs `gh` auth)''')
change('                    stable: false,\n                    cmd: None','                    stable: false,\n                    hold: false,\n                    cmd: None',2)
save()
p=Path("rust/loopflow/src/bin/lf.rs")
s=p.read_text()
change('                stable,\n                cmd,','                stable,\n                hold,\n                cmd,')
change('install::run(stream, cmd.as_ref(), cli.json)','install::run(stream, cmd.as_ref(), *hold, cli.json)')
save()
p=Path("rust/loopflow-execution/src/installation/server.rs")
s=p.read_text()
change('''    fence.stop_server()?;
    match mode {
        ServerStart::Held => {
            let held_at = time::OffsetDateTime::now_utc()
                .format(&time::format_description::well_known::Rfc3339)?;
            let mut bytes = serde_json::to_vec(&Hold { held_at })?;
            bytes.push(b'\\n');
            crate::config::files::atomic_write(&home.join(HOLD), &bytes)?;
        }
        ServerStart::Normal => {''','''    match mode {
        ServerStart::Held => fence.hold()?,
        ServerStart::Normal => {
            fence.stop_server()?;''')
change('    /// Stop supervised and detached servers, then hold admission until selection commits.', '''    /// Drain an existing normal server, then keep every subsequent start held.
    /// A promotion keeps this fence until the candidate owns the store.
    pub fn hold(&mut self) -> Result<()> {
        self.stop_server()?;
        if start_mode(&self.home)? == ServerStart::Held {
            return Ok(());
        }
        let held_at = time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)?;
        let mut bytes = serde_json::to_vec(&Hold { held_at })?;
        bytes.push(b'\\n');
        crate::config::files::atomic_write(&self.home.join(HOLD), &bytes)
    }

    /// Stop supervised and detached servers, then hold admission until selection commits.''')
change('    pub fn stop_server(&mut self) -> Result<()> {','''    pub fn stop_server(&mut self) -> Result<()> {
        if self.admission.is_some() {
            return Ok(());
        }''')
save()
p=Path("rust/loopflow/src/lf/commands/install.rs")
s=p.read_text()
change('pub fn run(stream: Option<Stream>, command: Option<&InstallCommand>, json: bool)', 'pub fn run(stream: Option<Stream>, command: Option<&InstallCommand>, hold: bool, json: bool)')
change('    let private_bin = select_private_bin()?;', '''    let private_bin = select_private_bin()?;
    if hold && private_bin.is_some() && matches!(command, None | Some(InstallCommand::Promote { .. })) {
        anyhow::bail!("private installs only copy the CLI. Use `lf server hold` in the selected Home");
    }''')
change('published::install(stream, private_bin.as_deref())','published::install(stream, private_bin.as_deref(), hold)')
change('            *sync_skills,\n            *preview,','            *sync_skills,\n            *preview,\n            hold,')
change('    if !receipt.app_was_running {','''    if !receipt.app_was_running || installation::server::start_mode(
        receipt.target.store.parent().context("switch store has no Machine home")?
    )? == installation::server::ServerStart::Held {''')
change('''fn plan_switch_fence(receipt: &mut SwitchReceipt) -> Result<Option<EpochFence>> {
    let Some(target_planning_epoch) = installation::pending_planning_epoch(&receipt.target.store)?
    else {
        return Ok(None);
    };
    let fence = lock_switch_server(&receipt.target.store)?;''','''fn hold_installation(store: &Path) -> Result<EpochFence> {
    let mut fence = lock_switch_server(store)?;
    fence.hold()?;
    eprintln!("Machine held for verification. Run `lf server resume` after verification.");
    Ok(fence)
}

fn plan_switch_fence(receipt: &mut SwitchReceipt, hold: Option<EpochFence>) -> Result<Option<EpochFence>> {
    let Some(target_planning_epoch) = installation::pending_planning_epoch(&receipt.target.store)?
    else {
        return Ok(hold);
    };
    let fence = match hold {
        Some(fence) => fence,
        None => lock_switch_server(&receipt.target.store)?,
    };''')
change('    preview_only: bool,\n) -> Result<Option<PromotedBuild>>', '    preview_only: bool,\n    hold: bool,\n) -> Result<Option<PromotedBuild>>')
change('    if prior.is_none() && store_path.exists() {','''    // Cover the already-installed path too. Matching bytes do not mean a
    // running server has observed the hold. Never restart the prior build.
    let hold = hold.then(|| hold_installation(&store_path)).transpose()?;
    if prior.is_none() && store_path.exists() {''')
change('    let fence = plan_switch_fence(&mut switch)?;', '    let fence = plan_switch_fence(&mut switch, hold)?;')
change('''    let fence = match fence {
        Some(fence) => Some(advance_fenced_store(
            &root,
            &mut switch,
            fence,
            fenced_switch_verdict,
        )?),
        None => {
            advance_switch_store(&root, &mut switch, &preview.verdict)?;
            None
        }
    };''','''    let fence = advance_installation(&root, &mut switch, fence, &preview.verdict)?;''')
change('fn fenced_switch_verdict(','''fn advance_installation(root: &Path, switch: &mut SwitchReceipt, fence: Option<EpochFence>, verdict: &Verdict) -> Result<Option<EpochFence>> {
    if switch.server_fence.is_some() {
        let fence = fence.context("planning epoch change requires a server fence")?;
        return advance_fenced_store(root, switch, fence, fenced_switch_verdict).map(Some);
    }
    advance_switch_store(root, switch, verdict)?;
    Ok(fence)
}

fn fenced_switch_verdict(''')
change('''fn promote(artifacts: PromotionArtifacts<'_>, sync_skills: bool, preview_only: bool) -> Result<()> {
    recover_switch(None)?;''','''fn promote(artifacts: PromotionArtifacts<'_>, sync_skills: bool, preview_only: bool, hold: bool) -> Result<()> {
    // An unrelated interrupted switch can advance a different candidate before
    // this one is validated. A held promotion requires a settled installation.
    if !hold {
        recover_switch(None)?;
    }''')
change('promote_from_installation(artifacts, &current, preview_only)?','promote_from_installation(artifacts, &current, preview_only, hold)?')
save()
p=Path("rust/loopflow/src/lf/commands/install/epoch_fence_tests.rs")
s=p.read_text()
change('plan_switch_fence(&mut self.receipt)?'.replace('?','.unwrap()'),'plan_switch_fence(&mut self.receipt, None).unwrap()')
save()
p=Path("rust/loopflow/src/lf/commands/install/published.rs")
s=p.read_text()
change('install(switch: Option<Stream>, private_bin: Option<&Path>)','install(switch: Option<Stream>, private_bin: Option<&Path>, hold: bool)')
change('    if !private {\n        super::recover_switch(None)?;', '    if !private && !hold {\n        super::recover_switch(None)?;')
change('main_build(&directory, private)?','main_build(&directory, private, hold)?')
change('install_release(stream, &directory, private)?','install_release(stream, &directory, private, hold)?')
change('fn install_release(stream: Stream, directory: &Path, private: bool)','fn install_release(stream: Stream, directory: &Path, private: bool, hold: bool)')
change('        println!("{stream} {tag} is not newer', '''        if hold {
            super::hold_installation(&loopflow_execution::store::production_database_path())?;
        }
        println!("{stream} {tag} is not newer''')
change('promote_build(&cli, directory, app.as_deref().map(|app| (app, app)))?', 'promote_build(&cli, directory, app.as_deref().map(|app| (app, app)), hold)?')
change('        RELEASE_INSTALLER,','        RELEASE_INSTALLER,\n        hold,')
change('        true,\n        false,\n    )?;', '        true,\n        false,\n        false,\n    )?;')
change('fn main_build(directory: &Path, private: bool)','fn main_build(directory: &Path, private: bool, hold: bool)')
change('source.as_deref().zip(app.as_deref()))?', 'source.as_deref().zip(app.as_deref()), hold)?')
change('fn promote_build(candidate: &Path, directory: &Path, app: Option<(&Path, &Path)>)','fn promote_build(candidate: &Path, directory: &Path, app: Option<(&Path, &Path)>, hold: bool)')
change('        .arg("--sync-skills");','''        .arg("--sync-skills");
    if hold {
        promote.arg("--hold");
    }''')
change('    installer: &[u8],', '    installer: &[u8],\n    hold: bool,')
change('    let status = command.status().context("start the published installer")?;', '''    if hold {
        command.arg("--hold");
    }
    let status = command.status().context("start the published installer")?;''')
change('temp.path(), "v9.9.9", payload)', 'temp.path(), "v9.9.9", payload, false)',3)
change('                    payload,\n                )','                    payload,\n                    false,\n                )')
change('super::promote_build(&cli, temp.path(), None)','super::promote_build(&cli, temp.path(), None, false)')
change('temp.path(), &tag, payload)', 'temp.path(), &tag, payload, false)')
save()
