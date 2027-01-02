//! Stream installs (green main builds and published releases) and the
//! machine-local schedule that follows the recorded stream.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use loopflow_execution::build_identity::{self, revision_pin};
use loopflow_execution::installation;
use reqwest::blocking::Client;

use clap::ValueEnum;

use crate::lf::InstallFrequency;

const REPOSITORY: &str = "loopflowstudio/loopflow";
const RELEASES: &str = "https://github.com/loopflowstudio/loopflow/releases";
const RELEASE_INSTALLER: &[u8] = include_bytes!("../../../../../../release/install.sh");
/// Packages every green main commit (`.github/workflows/main-packages.yml`).
const MAIN_PACKAGES: &str = "main-packages.yml";
/// The artifact holding that run's signed, notarized Loopflow.dmg.
const MAIN_APP: &str = "Loopflow-dmg";

/// The build line an install follows (`release/README.md`, Streams).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    /// The newest green main build.
    Dev,
    /// The newest published release or candidate.
    Preview,
    /// GitHub's Latest stable release.
    Stable,
}

impl Stream {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dev => "dev",
            Self::Preview => "preview",
            Self::Stable => "stable",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        [Self::Dev, Self::Preview, Self::Stable]
            .into_iter()
            .find(|stream| stream.as_str() == name)
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Selection<'a> {
    Stream(Stream),
    Release(&'a str),
    Revision(&'a str),
}

pub fn parse_release_pin(value: &str) -> Result<String, String> {
    build_identity::release_tag(value)
        .map(|tag| format!("v{tag}"))
        .ok_or_else(|| "expected a release tag, such as v0.17.0 or v0.17.0-rc.1".into())
}

pub fn parse_revision_pin(value: &str) -> Result<String, String> {
    revision_pin(value)
        .then(|| value.to_ascii_lowercase())
        .ok_or_else(|| "expected 7 to 40 hexadecimal characters".into())
}

/// A pin replaces one build. Only explicitly choosing a stream records it.
pub(super) fn install(
    selection: Option<Selection<'_>>,
    private_bin: Option<&Path>,
    hold: bool,
) -> Result<()> {
    let private = private_bin.is_some();
    if !private && !hold {
        super::recover_switch(None)?;
    }
    let directory = install_dir(private_bin)?;
    let home = loopflow_execution::store::lf_home_dir();
    let target = match selection {
        Some(target) => target,
        None => Selection::Stream(recorded_stream(&home)?.unwrap_or(Stream::Stable)),
    };
    let install_main = |pin: Option<&str>| {
        let root = (!private).then(installation::root).transpose()?;
        let store = loopflow_execution::store::production_database_path();
        main_build(pin, &directory, root.as_deref(), &store, hold)
    };
    let updated = match target {
        Selection::Release(tag) => {
            install_release_tag(&http_client()?, tag, &directory, private, hold)?;
            true
        }
        Selection::Revision(pin) => {
            let revision = resolve_revision(pin)?;
            install_main(Some(&revision))?
        }
        Selection::Stream(stream) => {
            eprintln!("Checking the {} stream…", stream.as_str());
            if stream == Stream::Dev {
                install_main(None)?
            } else {
                install_release(stream, &directory, private, hold)?
            }
        }
    };
    if let Some(Selection::Stream(stream)) = selection {
        record_stream(&home, stream)?;
        println!(
            "stream: {} (recorded in {})",
            stream.as_str(),
            home.join("config.yaml").display()
        );
    }
    if private {
        println!("Run it with LF_HOME={}", home.display());
    } else if updated {
        schedule_after_install(schedule(None))?;
    }
    Ok(())
}

fn kept_release_version(cli: &Path, tag: &str, private: bool) -> Result<Option<String>> {
    let release = version_key(tag.strip_prefix('v').unwrap_or(tag))
        .with_context(|| format!("unrecognized Loopflow release tag: {tag}"))?;
    let Ok(entry) = fs::symlink_metadata(cli) else {
        return Ok(None);
    };
    if private && !entry.is_file() {
        return Ok(None);
    }
    let Some(output) = inspect(cli, &["--version"]).filter(|output| output.status.success()) else {
        return Ok(None);
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(build_identity::parse_version(&stdout)
        .filter(|version| version_key(version).is_some_and(|installed| installed > release))
        .map(str::to_owned))
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum ReleaseStage {
    Candidate(u64),
    Final,
}

/// Development builds include a revision and come after the tag they build on.
fn version_key(version: &str) -> Option<([u64; 3], ReleaseStage, bool)> {
    let (package, development) = version
        .split_once('+')
        .map_or((version, false), |(package, _)| (package, true));
    let (package, stage) = match package.split_once("-rc.") {
        Some((package, number)) => (package, ReleaseStage::Candidate(number.parse().ok()?)),
        None => (package, ReleaseStage::Final),
    };
    let mut parts = package.split('.');
    let numbers = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts
        .next()
        .is_none()
        .then_some((numbers, stage, development))
}

fn schedule_after_install(result: Result<()>) -> Result<()> {
    match result {
        Err(error) if error.is::<MissingCrontab>() => {
            eprintln!("Automatic updates and cleanup are unscheduled: {error}");
            Ok(())
        }
        other => other,
    }
}

/// The release a release stream is at: preview's newest, or stable's GitHub Latest.
fn stream_release(client: &Client, stream: Stream) -> Result<String> {
    if stream == Stream::Preview {
        let releases = client
            .get(format!(
                "https://api.github.com/repos/{REPOSITORY}/releases?per_page=20"
            ))
            .send()
            .context("look up the newest Loopflow release")?
            .error_for_status()?
            .text()?;
        return newest_release(&releases);
    }
    let latest = client
        .head(format!("{RELEASES}/latest"))
        .send()
        .context("look up the stable Loopflow release")?
        .error_for_status()?;
    release_tag(latest.url().path())
}

/// Returns whether the selected release was installed or repaired.
fn install_release(stream: Stream, directory: &Path, private: bool, hold: bool) -> Result<bool> {
    let client = http_client()?;
    let tag = stream_release(&client, stream)?;
    let stream = stream.as_str();
    let cli = directory.join("lf");
    let installed = if private {
        None
    } else {
        loopflow_execution::installation::installed_cli().ok()
    };
    if let Some(version) =
        kept_release_version(installed.as_deref().unwrap_or(&cli), &tag, private)?
    {
        if hold {
            super::hold_installation(&loopflow_execution::store::production_database_path())?;
        }
        println!("{stream} {tag} is not newer than the installed {version}; keeping it");
        return Ok(false);
    }
    install_release_tag(&client, &tag, directory, private, hold)?;
    Ok(true)
}

fn install_release_tag(
    client: &Client,
    tag: &str,
    directory: &Path,
    private: bool,
    hold: bool,
) -> Result<()> {
    let cli = directory.join("lf");
    if private {
        let temporary = tempfile::tempdir()?;
        let target = package_target(std::env::consts::OS, std::env::consts::ARCH)
            .context("no release package is built for this platform")?;
        let candidate = download_release_package(client, tag, target, false, temporary.path())?;
        return super::install_private_cli(&candidate, &cli);
    }
    let app = app_destination(&cli);
    if is_current(directory, tag, app.as_deref()) {
        // Matching files can still have an interrupted receipt or a stale gate.
        // Let the same promotion owner reconcile them before reporting success.
        promote_build(&cli, directory, app.as_deref().map(|app| (app, app)), hold)?;
        println!("{tag} is already installed.");
        return Ok(());
    }
    let temporary = tempfile::tempdir()?;
    run_release_installer(
        directory,
        app.as_deref(),
        temporary.path(),
        tag,
        RELEASE_INSTALLER,
        hold,
    )?;
    println!("release: {tag}\ninstalled: {}", cli.display());
    Ok(())
}

/// Record the installed Loopflow.app, which updated itself in place (Sparkle), as
/// this Machine's install: migrate the store and link `lf` into it, moving no
/// files. The app's first launch runs this through its own bundled `lf`.
pub(super) fn adopt() -> Result<()> {
    let current = fs::canonicalize(std::env::current_exe()?)?;
    let app = super::installed_app(&current);
    if fs::canonicalize(app.join("Contents/MacOS/lf")).ok() != Some(current.clone()) {
        println!(
            "{} is not {}'s lf; nothing to adopt",
            current.display(),
            app.display()
        );
        return Ok(());
    }
    super::promote(
        super::PromotionArtifacts {
            cli_target: &install_dir(None)?.join("lf"),
            app_source: Some(&app),
            app_target: Some(&app),
            legacy_app_target: None,
        },
        true,
        false,
        false,
    )?;
    schedule(None)
}

/// CLI-only omits initial Desktop setup; an existing app stays in the installation.
fn app_destination(cli: &Path) -> Option<PathBuf> {
    let installed = super::installed_app(cli);
    let app = std::env::var_os("LF_APPLICATIONS_DIR")
        .filter(|value| !value.is_empty())
        .map(|directory| PathBuf::from(directory).join("Loopflow.app"))
        .unwrap_or_else(|| installed.clone());
    (cfg!(target_os = "macos")
        && (std::env::var("LF_INSTALL_CLI_ONLY").as_deref() != Ok("1")
            || installed.exists()
            || app.exists()))
    .then_some(app)
}

fn http_client() -> Result<Client> {
    Ok(Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent(format!("lf/{}", crate::build_info::BUILD_VERSION))
        .build()?)
}

fn release_asset(client: &Client, tag: &str, name: &str) -> reqwest::blocking::RequestBuilder {
    client.get(format!("{RELEASES}/download/{tag}/{name}"))
}

/// The last release published, including prereleases.
fn newest_release(json: &str) -> Result<String> {
    #[derive(serde::Deserialize)]
    struct Release {
        tag_name: String,
        draft: bool,
        published_at: Option<String>,
    }
    let releases: Vec<Release> = serde_json::from_str(json).context("read the release list")?;
    releases
        .into_iter()
        .filter(|release| !release.draft && release.published_at.is_some())
        .max_by(|left, right| left.published_at.cmp(&right.published_at))
        .map(|release| release.tag_name)
        .ok_or_else(|| anyhow!("no published Loopflow release"))
}

/// The stream recorded in `home`'s config.yaml.
fn recorded_stream(home: &Path) -> Result<Option<Stream>> {
    let config = home.join("config.yaml");
    let Some(name) = loopflow_execution::config::files::read(&config)?
        .get("stream")
        .and_then(|value| value.as_str().map(str::to_string))
    else {
        return Ok(None);
    };
    Stream::parse(&name).map(Some).ok_or_else(|| {
        anyhow!(
            "{}: unknown stream `{name}`; choose one with `lf install --dev`, `--preview` or `--stable`",
            config.display()
        )
    })
}

fn record_stream(home: &Path, stream: Stream) -> Result<()> {
    loopflow_execution::config::files::update(&home.join("config.yaml"), |config| {
        config["stream"] = stream.as_str().into();
        Ok(())
    })
}

fn main_targets(cli: &Path) -> installation::ActivationTargets {
    let app = app_destination(cli);
    installation::ActivationTargets {
        cli: cli.to_path_buf(),
        daemon: None,
        legacy_app: app.as_deref().map(legacy_app_target),
        app,
    }
}

/// Install a green main build using the Machine's `gh` login.
fn main_build(
    pin: Option<&str>,
    directory: &Path,
    machine_root: Option<&Path>,
    store: &Path,
    hold: bool,
) -> Result<bool> {
    let target = package_target(std::env::consts::OS, std::env::consts::ARCH)
        .ok_or_else(|| anyhow!("no main package is built for this platform"))?;
    let (run, revision) = main_run(pin)?;
    let cli = directory.join("lf");
    let app = if let Some(root) = machine_root {
        let activation = main_targets(&cli);
        if super::published_revision_is_active(root, &revision, &activation, store) {
            if hold {
                super::hold_installation(store)?;
            }
            println!("main: {revision} is already installed.");
            return Ok(false);
        }
        activation.app
    } else {
        None
    };
    let temporary = tempfile::tempdir()?;
    let candidate = download_main_cli(run, target, temporary.path())?;
    // Check the artifact itself, not just the workflow run's commit metadata.
    let private = machine_root.is_none();
    if pin.is_some() || !private {
        let preflight = super::read_binary_preflight(&candidate)?;
        if let Some(pin) = pin {
            require_revision(&preflight.candidate.source_revision, pin)?;
        }
        if !private {
            preflight.require_promotable()?;
        }
    }
    if private {
        println!("main: {revision}");
        super::install_private_cli(&candidate, &cli)?;
        return Ok(true);
    }
    // Mounted until promotion has copied the app out of it.
    let image = app
        .as_ref()
        .map(|_| {
            let dmg = download_main_dmg(run, temporary.path())?;
            DiskImage::mount(&dmg, &temporary.path().join("mount"))
        })
        .transpose()?;
    let source = image.as_ref().map(DiskImage::app);
    promote_build(
        &candidate,
        directory,
        source.as_deref().zip(app.as_deref()),
        hold,
    )?;
    println!("main: {revision}\ninstalled: {}", cli.display());
    Ok(true)
}

fn resolve_revision(pin: &str) -> Result<String> {
    if pin.len() == 40 {
        return Ok(pin.to_owned());
    }
    let revision = gh(&[
        "api",
        &format!("repos/{REPOSITORY}/commits/{pin}"),
        "--jq",
        ".sha",
    ])
    .with_context(|| format!("resolve Loopflow revision {pin}"))?;
    let revision = revision.trim();
    anyhow::ensure!(
        build_identity::is_revision(revision) && revision.starts_with(pin),
        "GitHub did not resolve {pin} to a matching commit"
    );
    Ok(revision.to_owned())
}

pub(super) fn require_revision(installed: &str, expected: &str) -> Result<()> {
    anyhow::ensure!(
        installed == expected,
        "package reports revision {installed}, expected {expected}"
    );
    Ok(())
}

fn main_run(revision: Option<&str>) -> Result<(u64, String)> {
    let mut args = vec![
        "run",
        "list",
        "--repo",
        REPOSITORY,
        "--workflow",
        MAIN_PACKAGES,
        "--branch",
        "main",
        "--status",
        "success",
        "--limit",
        "1",
        "--json",
        "databaseId,headSha",
    ];
    if let Some(revision) = revision {
        args.extend(["--commit", revision]);
    }
    let run = newest_run(&gh(&args)?);
    if let Some(expected) = revision {
        let (id, actual) =
            run.with_context(|| format!("no green main package run for {expected}"))?;
        require_revision(&actual, expected)?;
        return Ok((id, actual));
    }
    run
}

/// Return this build's CLI for the target and stage Loopflow.dmg beside it
/// when the Machine also has the app.
pub(super) fn matching_package(
    os: &str,
    arch: &str,
    needs_app: bool,
    directory: &Path,
) -> Result<PathBuf> {
    let target =
        package_target(os, arch).with_context(|| format!("no Loopflow package for {os}/{arch}"))?;
    let version = crate::build_info::BUILD_VERSION;
    if crate::build_info::provenance().is_release() {
        if let Ok(tag) = parse_release_pin(version) {
            return download_release_package(&http_client()?, &tag, target, needs_app, directory);
        }
    }
    let revision = crate::build_info::source_revision();
    let download = || -> Result<PathBuf> {
        anyhow::ensure!(
            build_identity::is_revision(revision),
            "this executable has no published source revision"
        );
        let run = match option_env!("LOOPFLOW_MAIN_PACKAGE_RUN").filter(|run| !run.is_empty()) {
            Some(run) => run.parse()?,
            None => main_run(Some(revision))?.0,
        };
        let cli = download_main_cli(run, target, directory)?;
        if needs_app {
            download_main_dmg(run, directory)?;
        }
        Ok(cli)
    };
    match download() {
        Ok(package) => Ok(package),
        Err(error) if !needs_app && os == std::env::consts::OS && arch == std::env::consts::ARCH => {
            eprintln!("No CI package available for {revision}; transferring this executable ({error:#})");
            Ok(std::env::current_exe()?)
        }
        Err(error) => Err(error).with_context(|| format!(
            "CI packages for {revision} are unavailable for {os}/{arch}; update this Machine with `lf install --dev` first"
        )),
    }
}

fn download_release_package(
    client: &Client,
    tag: &str,
    target: &str,
    needs_app: bool,
    directory: &Path,
) -> Result<PathBuf> {
    let manifest = release_asset(client, tag, "SHA256SUMS")
        .send()?
        .error_for_status()?
        .text()?;
    let name = format!("lf-{target}.tar.gz");
    let asset = |name: &str| -> Result<()> {
        let expected = manifest_digest(&manifest, name)
            .with_context(|| format!("published SHA256SUMS does not name {name}"))?;
        let path = directory.join(name);
        let mut file = fs::File::create(&path)?;
        release_asset(client, tag, name)
            .timeout(Duration::from_secs(300))
            .send()?
            .error_for_status()?
            .copy_to(&mut file)?;
        let actual = loopflow_execution::installation::file_sha256(&path)?;
        anyhow::ensure!(
            actual == expected,
            "digest mismatch for {name}: expected {expected}, downloaded {actual}"
        );
        Ok(())
    };
    asset(&name)?;
    let cli = unpack_cli(directory, &name)?;
    if needs_app {
        asset("Loopflow.dmg")?;
    }
    Ok(cli)
}

fn download_main_cli(run: u64, target: &str, directory: &Path) -> Result<PathBuf> {
    let name = format!("lf-{target}");
    download_artifact(run, &name, directory)?;
    unpack_cli(directory, &format!("{name}.tar.gz"))
}

fn download_main_dmg(run: u64, directory: &Path) -> Result<PathBuf> {
    download_artifact(run, MAIN_APP, directory)?;
    Ok(directory.join("Loopflow.dmg"))
}

fn unpack_cli(directory: &Path, name: &str) -> Result<PathBuf> {
    checked(
        Command::new("tar")
            .current_dir(directory)
            .args(["-xzf", name, "lf"]),
    )?;
    Ok(directory.join("lf"))
}

fn legacy_app_target(app: &Path) -> PathBuf {
    app.with_file_name("Concerto.app")
}

fn promote_build(
    candidate: &Path,
    directory: &Path,
    app: Option<(&Path, &Path)>,
    hold: bool,
) -> Result<()> {
    let mut promote = Command::new(candidate);
    super::isolate_candidate_command(&mut promote);
    promote
        .args(["install", "promote", "--cli-target"])
        .arg(directory.join("lf"))
        .arg("--sync-skills");
    if hold {
        promote.arg("--hold");
    }
    if let Some((source, target)) = app {
        promote
            .arg("--app-source")
            .arg(source)
            .arg("--app-target")
            .arg(target)
            .arg("--legacy-app-target")
            .arg(legacy_app_target(target));
    }
    let status = promote.status().context("start installation promotion")?;
    if !status.success() {
        bail!(
            "installation promotion failed ({status}); fix the error above and rerun `lf install`"
        );
    }
    Ok(())
}

/// The signed, notarized Loopflow.dmg a main packages run built, mounted
/// read-only and checked the way `install.sh` checks a release's.
struct DiskImage {
    mount: PathBuf,
}

impl DiskImage {
    fn mount(dmg: &Path, mount: &Path) -> Result<Self> {
        fs::create_dir(mount)?;
        checked(Command::new("/usr/bin/hdiutil").arg("verify").arg(dmg))?;
        checked(
            Command::new("/usr/bin/hdiutil")
                .args(["attach", "-nobrowse", "-readonly", "-mountpoint"])
                .arg(mount)
                .arg(dmg),
        )?;
        let image = Self {
            mount: mount.to_path_buf(),
        };
        let app = image.app();
        if !app.is_dir() {
            bail!("{} does not contain Loopflow.app", dmg.display());
        }
        checked(
            Command::new("/usr/bin/codesign")
                .args(["--verify", "--deep", "--strict"])
                .arg(&app),
        )?;
        checked(
            Command::new("/usr/sbin/spctl")
                .args(["--assess", "--type", "execute"])
                .arg(&app),
        )?;
        Ok(image)
    }

    fn app(&self) -> PathBuf {
        self.mount.join("Loopflow.app")
    }
}

impl Drop for DiskImage {
    fn drop(&mut self) {
        let _ = Command::new("/usr/bin/hdiutil")
            .args(["detach", "-quiet"])
            .arg(&self.mount)
            .status();
    }
}

pub(super) fn checked(command: &mut Command) -> Result<()> {
    let output = command
        .output()
        .with_context(|| format!("start {:?}", command.get_program()))?;
    if !output.status.success() {
        bail!(
            "{:?} failed ({}): {}",
            command.get_program(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

/// The package name CI gives this platform's `lf`.
fn package_target(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("macos", "aarch64") => Some("aarch64-apple-darwin"),
        ("macos", "x86_64") => Some("x86_64-apple-darwin"),
        ("linux", "x86_64") => Some("x86_64-unknown-linux-gnu"),
        ("linux", "aarch64") => Some("aarch64-unknown-linux-gnu"),
        _ => None,
    }
}

fn newest_run(json: &str) -> Result<(u64, String)> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Run {
        database_id: u64,
        head_sha: String,
    }
    let runs: Vec<Run> = serde_json::from_str(json).context("read the main package runs")?;
    let run = runs
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("no green main build has packages yet"))?;
    Ok((run.database_id, run.head_sha))
}

fn download_artifact(run: u64, name: &str, directory: &Path) -> Result<()> {
    eprintln!("Downloading {name}…");
    // gh draws its progress indicator when it inherits the terminal.
    let status = Command::new("gh")
        .args([
            "run",
            "download",
            &run.to_string(),
            "--repo",
            REPOSITORY,
            "--name",
            name,
            "--dir",
        ])
        .arg(directory)
        .status()
        .with_context(|| format!("start gh to download {name}"))?;
    if !status.success() {
        bail!("download of {name} failed ({status})");
    }
    Ok(())
}

fn gh(args: &[&str]) -> Result<String> {
    let output = Command::new("gh")
        .args(args)
        .output()
        .context("downloading CI packages needs `gh`; install it and run `gh auth login`")?;
    if !output.status.success() {
        bail!(
            "gh {} failed: {}",
            args[..2].join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8(output.stdout)?)
}

fn release_tag(path: &str) -> Result<String> {
    let tag = path
        .strip_prefix("/loopflowstudio/loopflow/releases/tag/")
        .filter(|tag| tag.starts_with('v') && tag.len() > 1 && !tag.contains('/'))
        .ok_or_else(|| anyhow!("latest release did not resolve to a pinned release tag: {path}"))?;
    Ok(tag.to_string())
}

fn install_dir(private_bin: Option<&Path>) -> Result<PathBuf> {
    if let Some(directory) = std::env::var_os("LF_INSTALL_DIR").filter(|value| !value.is_empty()) {
        let directory = PathBuf::from(directory);
        let directory = match directory.strip_prefix("~") {
            Ok(relative) => dirs::home_dir()
                .context("cannot determine the installation home")?
                .join(relative),
            Err(_) => directory,
        };
        return Ok(std::env::current_dir()?.join(directory));
    }
    if let Some(directory) = private_bin {
        return Ok(std::env::current_dir()?.join(directory));
    }
    let home = dirs::home_dir().context("cannot determine the installation home")?;
    if let Some(binary) = loopflow_execution::os_process::which_on_path(Path::new("lf")) {
        if let Some(parent) = binary.parent() {
            if parent == home.join(".local/bin") || parent == home.join(".lf/bin") {
                return Ok(parent.to_path_buf());
            }
        }
    }
    Ok(home.join(".local/bin"))
}

fn is_current(directory: &Path, tag: &str, app: Option<&Path>) -> bool {
    let version = tag.trim_start_matches('v');
    let Ok(lf) = fs::canonicalize(directory.join("lf")) else {
        return false;
    };
    // The public entry must name the bundled helper. Once paired, one preflight
    // checks their shared build and store compatibility; promotion reconciles receipts.
    if app.is_some_and(|app| !has_release_app(app, version, &lf)) {
        return false;
    }
    inspect(&lf, &["--version"]).is_some_and(|output| {
        output.status.success()
            && String::from_utf8_lossy(&output.stdout).trim() == format!("lf {version}")
    }) && inspect(&lf, &["install", "preflight", "--json"])
        .filter(|output| output.status.success())
        .and_then(|output| serde_json::from_slice::<super::BinaryPreflight>(&output.stdout).ok())
        .is_some_and(|preflight| preflight.is_exact())
}

// Installed binaries can be stale or broken; update detection must not hang.
fn inspect(program: &Path, args: &[&str]) -> Option<Output> {
    loopflow_execution::runtime::block_on(async {
        let mut command = Command::new(program);
        super::isolate_candidate_command(&mut command);
        command.args(args);
        tokio::time::timeout(
            Duration::from_secs(30),
            tokio::process::Command::from(command)
                .kill_on_drop(true)
                .output(),
        )
        .await
        .ok()?
        .ok()
    })
}

pub(super) fn app_info(app: &Path) -> Option<serde_json::Value> {
    inspect(
        Path::new("/usr/bin/plutil"),
        &[
            "-convert",
            "json",
            "-o",
            "-",
            &app.join("Contents/Info.plist").to_string_lossy(),
        ],
    )
    .filter(|output| output.status.success())
    .and_then(|output| serde_json::from_slice(&output.stdout).ok())
}

fn has_release_app(app: &Path, version: &str, resolved_cli: &Path) -> bool {
    let helper = app.join("Contents/MacOS/lf");
    app_info(app).is_some_and(|info| info["CFBundleShortVersionString"] == version)
        && ["Loopflow", "lf"].iter().all(|name| {
            fs::metadata(app.join("Contents/MacOS").join(name)).is_ok_and(|metadata| {
                metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
            })
        })
        && fs::canonicalize(&helper).is_ok_and(|path| path == resolved_cli)
}

fn manifest_digest<'a>(manifest: &'a str, name: &str) -> Option<&'a str> {
    manifest.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        let digest = fields.next()?;
        (fields.next()?.trim_start_matches('*') == name).then_some(digest)
    })
}

fn run_release_installer(
    directory: &Path,
    app: Option<&Path>,
    temporary: &Path,
    tag: &str,
    installer: &[u8],
    hold: bool,
) -> Result<()> {
    // The invoking lf supplies the store check even when installing an older release.
    // The script verifies the package assets against the selected release's manifest.
    let path = temporary.join("install.sh");
    fs::write(&path, installer)?;
    let mut command = Command::new("/bin/sh");
    command
        .arg(path)
        .args(["--version", tag])
        .env("LF_INSTALL_DIR", directory)
        .env("LF_INSTALL_CLI_ONLY", if app.is_some() { "0" } else { "1" });
    if let Some(app) = app {
        command.env(
            "LF_APPLICATIONS_DIR",
            app.parent().context("app destination has no parent")?,
        );
    }
    if hold {
        command.arg("--hold");
    }
    let status = command.status().context("start the published installer")?;
    if !status.success() {
        bail!(
            "published installation failed ({status}); fix the error above and rerun `lf install`"
        );
    }
    Ok(())
}

/// Run `lf install` on the recorded stream on a schedule: `frequency`, else the
/// installed schedule's own, else daily. Every install sets it, so a Machine
/// updates itself without being asked.
pub(super) fn schedule(frequency: Option<InstallFrequency>) -> Result<()> {
    let home = dirs::home_dir().context("cannot determine the installation home")?;
    let binary = install_dir(None)?.join("lf");
    let logs = loopflow_execution::store::lf_home_dir().join("logs");
    fs::create_dir_all(&logs)?;
    if cfg!(target_os = "macos") {
        launchd_schedule(&home, &binary, &logs, frequency)?;
        launchd_cleanup(&home, &binary, &logs)?;
        retire_launchd(&home, RETIRED_RENEWAL_LABEL)
    } else if cfg!(target_os = "linux") {
        cron_schedule(&home, &binary, &logs, frequency)
    } else {
        bail!("automatic cleanup needs launchd on macOS or cron on Linux")
    }
}

/// Earlier installs renewed rental Claude logins every 2 hours with the
/// since-deleted `lf machine credentials renew`; scheduling removes that job.
const RETIRED_RENEWAL_LABEL: &str = "com.loopflow.rental-renewal";
const RETIRED_RENEWAL_CRON_MARKER: &str = "# loopflow rental renewal";

/// The frequency whose rendered schedule is already installed, else daily.
fn installed_frequency(installed: impl Fn(InstallFrequency) -> bool) -> InstallFrequency {
    InstallFrequency::value_variants()
        .iter()
        .copied()
        .find(|frequency| installed(*frequency))
        .unwrap_or(InstallFrequency::Daily)
}

fn cadence(frequency: InstallFrequency) -> &'static str {
    match frequency {
        InstallFrequency::Weekly => "weekly (Monday at 09:00 local time)",
        InstallFrequency::Daily => "daily (09:00 local time)",
        InstallFrequency::Hourly => "hourly",
        InstallFrequency::FiveMinutes => "every five minutes",
    }
}

fn launchd_schedule(
    home: &Path,
    binary: &Path,
    logs: &Path,
    frequency: Option<InstallFrequency>,
) -> Result<()> {
    let path = home.join("Library/LaunchAgents/com.loopflow.refresh.plist");
    let current = fs::read_to_string(&path).ok();
    let frequency = frequency.unwrap_or_else(|| {
        installed_frequency(|frequency| {
            current.as_deref().is_some_and(|current| {
                current.contains(&format!(
                    "<key>StartCalendarInterval</key>{}",
                    schedule_calendar(frequency)
                ))
            })
        })
    });
    let payload = schedule_plist(binary, logs, frequency);
    if !install_launchd(home, "com.loopflow.refresh", &payload)? {
        println!("Installation already scheduled: {}", path.display());
        return Ok(());
    }
    println!(
        "Installation scheduled at login and {}: {}; logs: {}",
        cadence(frequency),
        path.display(),
        logs.join("refresh.log").display()
    );
    Ok(())
}

/// Write and (re)load the LaunchAgent `name` unless `payload` is already loaded;
/// `true` when it changed.
fn install_launchd(home: &Path, name: &str, payload: &str) -> Result<bool> {
    let path = home.join(format!("Library/LaunchAgents/{name}.plist"));
    fs::create_dir_all(path.parent().expect("launch agent has a parent"))?;
    let current = fs::read_to_string(&path).ok();
    let uid = Command::new("id")
        .arg("-u")
        .output()
        .context("read launchd user")?;
    if !uid.status.success() {
        bail!("cannot determine launchd user");
    }
    let domain = format!("gui/{}", String::from_utf8_lossy(&uid.stdout).trim());
    let label = format!("{domain}/{name}");
    let loaded = Command::new("launchctl")
        .args(["print", &label])
        .output()?
        .status
        .success();
    if loaded && current.as_deref() == Some(payload) {
        return Ok(false);
    }
    if loaded
        && !Command::new("launchctl")
            .args(["bootout", &label])
            .status()?
            .success()
    {
        bail!("could not unload the previous {name} schedule; rerun `lf install schedule`");
    }
    fs::write(&path, payload)?;
    if !Command::new("launchctl")
        .args(["bootstrap", &domain])
        .arg(&path)
        .status()?
        .success()
    {
        bail!("could not load the {name} schedule; rerun `lf install schedule`");
    }
    Ok(true)
}

/// Unload and delete the LaunchAgent `name` when an earlier install left it.
fn retire_launchd(home: &Path, name: &str) -> Result<()> {
    let path = home.join(format!("Library/LaunchAgents/{name}.plist"));
    if !path.exists() {
        return Ok(());
    }
    let uid = Command::new("id")
        .arg("-u")
        .output()
        .context("read launchd user")?;
    if !uid.status.success() {
        bail!("cannot determine launchd user");
    }
    let label = format!("gui/{}/{name}", String::from_utf8_lossy(&uid.stdout).trim());
    let loaded = Command::new("launchctl")
        .args(["print", &label])
        .output()?
        .status
        .success();
    if loaded
        && !Command::new("launchctl")
            .args(["bootout", &label])
            .status()?
            .success()
    {
        bail!("could not unload the retired {name} job; rerun `lf install schedule`");
    }
    fs::remove_file(&path)?;
    println!("Removed the retired {name} job");
    Ok(())
}

/// `lf machine cleanup` every minute, separate from the update schedule.
fn launchd_cleanup(home: &Path, binary: &Path, logs: &Path) -> Result<()> {
    let payload = cleanup_plist(home, binary, logs);
    if install_launchd(home, "com.loopflow.cleanup", &payload)? {
        println!(
            "Cleanup scheduled every minute; logs: {}",
            logs.join("workspace-retirement.log").display()
        );
    }
    Ok(())
}

const CLEANUP_CRON_MARKER: &str = "# loopflow cleanup schedule";

fn cleanup_plist(home: &Path, binary: &Path, logs: &Path) -> String {
    let binary = plist_path(binary);
    let machine = plist_path(&home.join(".lf"));
    let log = plist_path(&logs.join("workspace-retirement.log"));
    let home = plist_path(home);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>com.loopflow.cleanup</string>
<key>ProgramArguments</key><array><string>{binary}</string><string>machine</string><string>cleanup</string></array>
<key>EnvironmentVariables</key><dict><key>LF_HOME</key><string>{machine}</string><key>HOME</key><string>{home}</string></dict>
<key>WorkingDirectory</key><string>{machine}</string>
<key>RunAtLoad</key><true/>
<key>StartInterval</key><integer>60</integer>
<key>StandardOutPath</key><string>{log}</string><key>StandardErrorPath</key><string>{log}</string>
</dict></plist>
"#
    )
}

fn cleanup_cron_line(home: &Path, binary: &Path, logs: &Path) -> String {
    format!(
        "* * * * * cd {} && LF_HOME={} {} machine cleanup >> {} 2>&1 {CLEANUP_CRON_MARKER}",
        cron_quote(&home.join(".lf").to_string_lossy()),
        cron_quote(&home.join(".lf").to_string_lossy()),
        cron_quote(&binary.to_string_lossy()),
        cron_quote(&logs.join("workspace-retirement.log").to_string_lossy())
    )
}

/// Marks the one crontab line `lf install schedule` owns.
const CRON_MARKER: &str = "# loopflow install schedule";

fn cron_schedule(
    home: &Path,
    binary: &Path,
    logs: &Path,
    frequency: Option<InstallFrequency>,
) -> Result<()> {
    let current = read_crontab()?;
    let frequency = frequency.unwrap_or_else(|| {
        installed_frequency(|frequency| {
            let line = cron_line(home, binary, logs, frequency);
            current.lines().any(|entry| {
                entry.ends_with(CRON_MARKER)
                    && entry
                        .split_whitespace()
                        .take(5)
                        .eq(line.split_whitespace().take(5))
            })
        })
    });
    let table = cron_table(
        &cron_table(
            &cron_without(&current, RETIRED_RENEWAL_CRON_MARKER),
            CRON_MARKER,
            &cron_line(home, binary, logs, frequency),
        ),
        CLEANUP_CRON_MARKER,
        &cleanup_cron_line(home, binary, logs),
    );
    if table == current {
        println!("Installation and cleanup already scheduled in your crontab");
        return Ok(());
    }
    write_crontab(&table)?;
    println!(
        "Installation scheduled {} in your crontab; logs: {}",
        cadence(frequency),
        logs.join("refresh.log").display()
    );
    Ok(())
}

#[derive(Debug, thiserror::Error)]
#[error("crontab is missing; install cron and run `lf install schedule`")]
struct MissingCrontab;

fn read_crontab() -> Result<String> {
    let listed = match Command::new("crontab").arg("-l").output() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(MissingCrontab.into())
        }
        result => result.context("list crontab")?,
    };
    // `crontab -l` fails when the user has no crontab yet.
    Ok(if listed.status.success() {
        String::from_utf8(listed.stdout)?
    } else {
        String::new()
    })
}

fn write_crontab(table: &str) -> Result<()> {
    let mut child = Command::new("crontab")
        .arg("-")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .context("start crontab")?;
    std::io::Write::write_all(
        child.stdin.as_mut().expect("crontab stdin is piped"),
        table.as_bytes(),
    )?;
    if !child.wait()?.success() {
        bail!("could not install the schedules; rerun `lf install schedule`");
    }
    Ok(())
}

fn cron_line(home: &Path, binary: &Path, logs: &Path, frequency: InstallFrequency) -> String {
    let when = match frequency {
        InstallFrequency::Weekly => "0 9 * * 1",
        InstallFrequency::Daily => "0 9 * * *",
        InstallFrequency::Hourly => "0 * * * *",
        InstallFrequency::FiveMinutes => "*/5 * * * *",
    };
    cron_entry(
        when,
        home,
        binary,
        "install",
        &logs.join("refresh.log"),
        CRON_MARKER,
    )
}

/// One crontab line running the installed `lf <command>` with its install
/// directory and PATH, appending to `log`, owned by `marker`.
fn cron_entry(
    when: &str,
    home: &Path,
    binary: &Path,
    command: &str,
    log: &Path,
    marker: &str,
) -> String {
    let bin = binary.parent().expect("installation binary has a parent");
    format!(
        "{when} LF_INSTALL_DIR={} PATH={} {} {command} >> {} 2>&1 {marker}",
        cron_quote(&bin.to_string_lossy()),
        cron_quote(&format!(
            "{}:{}/.cargo/bin:/usr/local/bin:/usr/bin:/bin",
            bin.display(),
            home.display()
        )),
        cron_quote(&binary.to_string_lossy()),
        cron_quote(&log.to_string_lossy())
    )
}

fn cron_quote(value: &str) -> String {
    // Cron consumes percent escapes before the shell parses its quoted words.
    format!("'{}'", value.replace('\'', "'\"'\"'")).replace('%', "\\%")
}

/// `current` without its `marker` line; other entries stay.
fn cron_without(current: &str, marker: &str) -> String {
    current
        .lines()
        .filter(|entry| !entry.ends_with(marker))
        .map(|entry| format!("{entry}\n"))
        .collect()
}

/// `current` with its `marker` line replaced by `line`; other entries stay.
fn cron_table(current: &str, marker: &str, line: &str) -> String {
    let mut table = cron_without(current, marker);
    table.push_str(line);
    table.push('\n');
    table
}

fn schedule_calendar(frequency: InstallFrequency) -> String {
    match frequency {
        InstallFrequency::Weekly => "<dict><key>Weekday</key><integer>1</integer><key>Hour</key><integer>9</integer><key>Minute</key><integer>0</integer></dict>".to_string(),
        InstallFrequency::Daily => "<dict><key>Hour</key><integer>9</integer><key>Minute</key><integer>0</integer></dict>".to_string(),
        InstallFrequency::Hourly => "<dict><key>Minute</key><integer>0</integer></dict>".to_string(),
        InstallFrequency::FiveMinutes => format!(
            "<array>{}</array>",
            (0..60).step_by(5).map(|minute| format!(
                "<dict><key>Minute</key><integer>{minute}</integer></dict>"
            )).collect::<String>()
        ),
    }
}

fn plist_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn schedule_plist(binary: &Path, logs: &Path, frequency: InstallFrequency) -> String {
    launch_agent_plist(
        "com.loopflow.refresh",
        binary,
        &["install"],
        &logs.join("refresh.log"),
        &format!(
            "<key>RunAtLoad</key><true/>\n<key>StartCalendarInterval</key>{}",
            schedule_calendar(frequency)
        ),
    )
}

/// A LaunchAgent running the installed `lf args…` with its install directory
/// first on `PATH`, logging to `log`; `timing` holds its schedule keys.
fn launch_agent_plist(
    label: &str,
    binary: &Path,
    args: &[&str],
    log: &Path,
    timing: &str,
) -> String {
    let program: String = std::iter::once(plist_path(binary))
        .chain(args.iter().map(|arg| arg.to_string()))
        .map(|arg| format!("<string>{arg}</string>"))
        .collect();
    let bin = plist_path(binary.parent().expect("installation binary has a parent"));
    let log = plist_path(log);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>{label}</string>
<key>ProgramArguments</key><array>{program}</array>
<key>EnvironmentVariables</key><dict><key>LF_INSTALL_DIR</key><string>{bin}</string><key>PATH</key><string>{bin}:/usr/bin:/bin:/usr/sbin:/sbin</string></dict>
{timing}
<key>StandardOutPath</key><string>{log}</string>
<key>StandardErrorPath</key><string>{log}</string>
</dict></plist>
"#
    )
}

#[cfg(test)]
mod tests {
    use super::super::{
        activate_cli_targets, artifact_tests::advancing_switch, commit_cli_symlink,
        installation_artifact_set, CandidateIdentity,
    };
    use super::installation::{self, InstallSource, SwitchReceipt};
    #[cfg(target_os = "macos")]
    use super::{checked, launchd_schedule, DiskImage, RETIRED_RENEWAL_LABEL};
    use super::{
        cron_table, cron_without, is_current, newest_release, newest_run, package_target,
        record_stream, recorded_stream, release_tag, run_release_installer, InstallFrequency,
        Stream, CRON_MARKER, RETIRED_RENEWAL_CRON_MARKER,
    };
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    #[cfg(target_os = "macos")]
    use std::process::Command;

    const MAIN_SHA: &str = "5c9c22ac36f327d11368654218902a63f3f88b1b";

    fn binary(path: &Path, name: &str) -> CandidateIdentity {
        let candidate = CandidateIdentity {
            source_revision: MAIN_SHA.into(),
            ..CandidateIdentity::current()
        };
        let preflight = serde_json::json!({
            "candidate": candidate,
            "compatibility": {"kind": "current", "frontier": candidate.latest_known_migration},
            "verdict": {"kind": "promote"},
        });
        fs::write(path, format!(
            "#!/bin/sh\ncase \"$*\" in\n  --version) echo '{name} 9.9.9' ;;\n  'install preflight --json') echo '{preflight}' ;;\n  *) exit 2 ;;\nesac\n"
        )).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        candidate
    }

    #[test]
    fn a_release_stream_keeps_a_newer_installed_build() {
        let temp = tempfile::tempdir().unwrap();
        let cli = temp.path().join("lf");
        let candidate = "v0.16.10-rc.2";
        let final_tag = "v0.16.10";
        assert_eq!(
            super::kept_release_version(&cli, candidate, true).unwrap(),
            None
        );
        for (tag, version, keep) in [
            (final_tag, "0.16.9+abc", false),
            (final_tag, "0.16.10", false),
            (final_tag, "0.16.10+abc (build abc on v0.16.10)", true),
            (final_tag, "0.16.11", true),
            (final_tag, "0.16.10-rc.2+abc", false),
            (candidate, "0.16.10-rc.1", false),
            (candidate, "0.16.10-rc.2", false),
            (candidate, "0.16.10-rc.2+abc", true),
            (candidate, "0.16.10-rc.10", true),
            (candidate, "0.16.10", true),
        ] {
            fs::write(&cli, format!("#!/bin/sh\nprintf '%s\\n' 'lf {version}'\n")).unwrap();
            fs::set_permissions(&cli, fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(
                super::kept_release_version(&cli, tag, true)
                    .unwrap()
                    .as_deref(),
                keep.then(|| version.split_whitespace().next().unwrap()),
                "{version} against {tag}"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn scheduling_preserves_existing_cadence_when_install_location_changes() {
        let _lock = loopflow_execution::journal::test_env_lock();
        let _restore = crate::test_ambient::EnvGuard::clear(&["PATH"]);
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join("bin");
        fs::create_dir(&bin).unwrap();
        std::os::unix::fs::symlink("/usr/bin/id", bin.join("id")).unwrap();
        let launchctl = bin.join("launchctl");
        fs::write(&launchctl, "#!/bin/sh\n[ \"$1\" != print ]\n").unwrap();
        fs::set_permissions(&launchctl, fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("PATH", &bin);
        let path = temp
            .path()
            .join("Library/LaunchAgents/com.loopflow.refresh.plist");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let payload = super::schedule_plist(
            &bin.join("lf"),
            temp.path(),
            crate::lf::InstallFrequency::Hourly,
        );
        fs::write(
            &path,
            payload.replace(&bin.display().to_string(), "/previous/bin"),
        )
        .unwrap();
        super::launchd_schedule(temp.path(), &bin.join("lf"), temp.path(), None).unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), payload);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn schedule_is_independent_of_checkout_and_retains_its_cadence() {
        use crate::lf::InstallFrequency;

        let _lock = loopflow_execution::journal::test_env_lock();
        let _restore = crate::test_ambient::EnvGuard::clear(&["PATH"]);
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join("bin");
        fs::create_dir(&bin).unwrap();
        std::os::unix::fs::symlink("/usr/bin/id", bin.join("id")).unwrap();
        let launchctl = bin.join("launchctl");
        fs::write(&launchctl, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&launchctl, fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("PATH", &bin);
        let binary = temp.path().join("installed & current/lf");
        let path = temp
            .path()
            .join("Library/LaunchAgents/com.loopflow.refresh.plist");
        for (frequency, expected) in [
            (
                InstallFrequency::Daily,
                serde_json::json!({"Hour": 9, "Minute": 0}),
            ),
            (InstallFrequency::Hourly, serde_json::json!({"Minute": 0})),
            (
                InstallFrequency::Weekly,
                serde_json::json!({"Weekday": 1, "Hour": 9, "Minute": 0}),
            ),
            (
                InstallFrequency::FiveMinutes,
                serde_json::json!([
                    {"Minute": 0}, {"Minute": 5}, {"Minute": 10}, {"Minute": 15},
                    {"Minute": 20}, {"Minute": 25}, {"Minute": 30}, {"Minute": 35},
                    {"Minute": 40}, {"Minute": 45}, {"Minute": 50}, {"Minute": 55}
                ]),
            ),
        ] {
            super::launchd_schedule(temp.path(), &binary, temp.path(), Some(frequency)).unwrap();
            let output = Command::new("/usr/bin/plutil")
                .args(["-convert", "json", "-o", "-"])
                .arg(&path)
                .output()
                .unwrap();
            assert!(output.status.success());
            let plist: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(plist["StartCalendarInterval"], expected);
            assert_eq!(
                plist["EnvironmentVariables"]["LF_INSTALL_DIR"],
                binary.parent().unwrap().to_str().unwrap()
            );
            assert_eq!(
                plist["ProgramArguments"],
                serde_json::json!([binary, "install"])
            );
            assert!(plist.get("WorkingDirectory").is_none());
            assert_eq!(plist["RunAtLoad"], true);
            let modified = fs::metadata(&path).unwrap().modified().unwrap();
            super::launchd_schedule(temp.path(), &binary, temp.path(), None).unwrap();
            assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn cli_only_skips_setup_but_keeps_an_existing_app() {
        let _lock = loopflow_execution::journal::test_env_lock();
        let _restore =
            crate::test_ambient::EnvGuard::clear(&["LF_INSTALL_CLI_ONLY", "LF_APPLICATIONS_DIR"]);
        let temp = tempfile::tempdir().unwrap();
        std::env::set_var("LF_INSTALL_CLI_ONLY", "1");
        std::env::set_var("LF_APPLICATIONS_DIR", temp.path());
        assert!(super::app_destination(&temp.path().join("lf")).is_none());
        let payload =
            b"#!/bin/sh\nprintf '%s' \"$LF_INSTALL_CLI_ONLY\" > \"$LF_INSTALL_DIR/mode\"\n";
        run_release_installer(temp.path(), None, temp.path(), "v9.9.9", payload, false).unwrap();
        assert_eq!(fs::read_to_string(temp.path().join("mode")).unwrap(), "1");
        fs::create_dir(temp.path().join("Loopflow.app")).unwrap();
        let app = super::app_destination(&temp.path().join("lf"));
        assert!(app.is_some());
        run_release_installer(
            temp.path(),
            app.as_deref(),
            temp.path(),
            "v9.9.9",
            payload,
            false,
        )
        .unwrap();
        assert_eq!(fs::read_to_string(temp.path().join("mode")).unwrap(), "0");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn ordinary_and_scheduled_updates_pass_the_custom_destination_to_the_installer() {
        let _lock = loopflow_execution::journal::test_env_lock();
        let _restore = crate::test_ambient::EnvGuard::clear(&[
            "LF_INSTALL_CLI_ONLY",
            "LF_APPLICATIONS_DIR",
            "LF_INSTALL_DIR",
        ]);
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("bin");
        fs::create_dir(&directory).unwrap();
        let app = temp.path().join("Custom Tools/Loopflow.app");
        let helper = app.join("Contents/MacOS/lf");
        fs::create_dir_all(helper.parent().unwrap()).unwrap();
        fs::write(&helper, "old helper").unwrap();
        std::os::unix::fs::symlink(
            "../Custom Tools/Loopflow.app/Contents/MacOS/lf",
            directory.join("lf"),
        )
        .unwrap();
        let app = app.canonicalize().unwrap();
        let payload = br##"#!/bin/sh
set -eu
[ "$LF_INSTALL_CLI_ONLY" = 0 ]
printf updated > "$LF_APPLICATIONS_DIR/Loopflow.app/Contents/MacOS/lf"
"##;
        let plist = temp.path().join("schedule.plist");
        fs::write(
            &plist,
            super::schedule_plist(
                &directory.join("lf"),
                temp.path(),
                crate::lf::InstallFrequency::Daily,
            ),
        )
        .unwrap();
        let output = Command::new("/usr/bin/plutil")
            .args(["-convert", "json", "-o", "-"])
            .arg(&plist)
            .output()
            .unwrap();
        assert!(output.status.success());
        let schedule: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        for scheduled in [false, true] {
            for cli_only in ["0", "1"] {
                std::env::set_var(
                    "LF_INSTALL_DIR",
                    if scheduled {
                        schedule["EnvironmentVariables"]["LF_INSTALL_DIR"]
                            .as_str()
                            .unwrap()
                    } else {
                        directory.to_str().unwrap()
                    },
                );
                std::env::set_var("LF_INSTALL_CLI_ONLY", cli_only);
                let directory = super::install_dir(None).unwrap();
                let destination = super::app_destination(&directory.join("lf"));
                assert_eq!(destination.as_deref(), Some(app.as_path()));
                fs::write(&helper, "old helper").unwrap();
                run_release_installer(
                    &directory,
                    destination.as_deref(),
                    temp.path(),
                    "v9.9.9",
                    payload,
                    false,
                )
                .unwrap();
                assert_eq!(fs::read_to_string(&helper).unwrap(), "updated");
                assert_eq!(
                    directory.join("lf").canonicalize().unwrap(),
                    helper.canonicalize().unwrap()
                );
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn explicit_destination_wins_without_splitting_an_existing_cli_only_install() {
        let _lock = loopflow_execution::journal::test_env_lock();
        let _restore =
            crate::test_ambient::EnvGuard::clear(&["LF_INSTALL_CLI_ONLY", "LF_APPLICATIONS_DIR"]);
        let temp = tempfile::tempdir().unwrap();
        let installed = temp.path().join("Old/Loopflow.app/Contents/MacOS/lf");
        fs::create_dir_all(installed.parent().unwrap()).unwrap();
        fs::write(&installed, "old helper").unwrap();
        let cli = temp.path().join("lf");
        std::os::unix::fs::symlink(&installed, &cli).unwrap();
        let destination = temp.path().join("New/Loopflow.app");
        std::env::set_var("LF_INSTALL_CLI_ONLY", "1");
        std::env::set_var("LF_APPLICATIONS_DIR", destination.parent().unwrap());
        assert_eq!(super::app_destination(&cli), Some(destination.clone()));
        // A detached public entry still discovers an explicitly located app.
        fs::remove_file(&cli).unwrap();
        fs::write(&cli, "detached").unwrap();
        fs::create_dir_all(&destination).unwrap();
        assert_eq!(super::app_destination(&cli), Some(destination));
    }

    #[test]
    fn an_installed_build_cannot_report_success_when_promotion_fails() {
        let temp = tempfile::tempdir().unwrap();
        let cli = temp.path().join("lf");
        fs::write(&cli, "#!/bin/sh\nexit 23\n").unwrap();
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o755)).unwrap();
        let error = super::promote_build(&cli, temp.path(), None, false).unwrap_err();
        assert!(error.to_string().contains("installation promotion failed"));
    }

    #[test]
    fn installed_release_needs_only_the_verified_cli() {
        let temp = tempfile::tempdir().unwrap();
        let known = binary(&temp.path().join("lf"), "lf");
        assert!(is_current(temp.path(), "v9.9.9", None));
        assert!(!is_current(temp.path(), "v9.9.10", None));
        let script = fs::read_to_string(temp.path().join("lf")).unwrap();
        fs::write(
            temp.path().join("lf"),
            script.replace("\"current\"", "\"exact\""),
        )
        .unwrap();
        assert!(is_current(temp.path(), "v9.9.9", None));
        fs::write(
            temp.path().join("lf"),
            script.replace(
                &format!("\"frontier\":\"{}\"", known.latest_known_migration),
                "\"frontier\":\"newer_migration\"",
            ),
        )
        .unwrap();
        assert!(!is_current(temp.path(), "v9.9.9", None));
        fs::write(
            temp.path().join("lf"),
            script.replace("\"current\"", "\"behind\"").replace(
                &format!("\"frontier\":\"{}\"", known.latest_known_migration),
                "\"applied_frontier\":\"newer_migration\"",
            ),
        )
        .unwrap();
        assert!(!is_current(temp.path(), "v9.9.9", None));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn launchd_schedule_preserves_frequency_and_reuses_its_job() {
        use loopflow_execution::config::environment::EnvVarGuard;
        use std::os::unix::fs::symlink;

        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let bin = home.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        symlink("/usr/bin/id", bin.join("id")).unwrap();
        let launchctl = bin.join("launchctl");
        fs::write(&launchctl, "#!/bin/sh\ncase $1 in\nprint) test -f \"$HOME/loaded\";;\nbootstrap) : > \"$HOME/loaded\";;\nbootout) /bin/rm \"$HOME/loaded\";;\nesac\n").unwrap();
        fs::set_permissions(&launchctl, fs::Permissions::from_mode(0o755)).unwrap();
        let _home = EnvVarGuard::set("HOME", home.path().to_str().unwrap());
        let _path = EnvVarGuard::set("PATH", bin.to_str().unwrap());
        let binary = home.path().join("installed & current/lf");
        let logs = home.path().join("logs");
        let path = home
            .path()
            .join("Library/LaunchAgents/com.loopflow.refresh.plist");
        let run = |frequency| launchd_schedule(home.path(), &binary, &logs, frequency).unwrap();
        let read_plist = || -> serde_json::Value {
            let output = Command::new("/usr/bin/plutil")
                .args(["-convert", "json", "-o", "-"])
                .arg(&path)
                .output()
                .unwrap();
            assert!(output.status.success());
            serde_json::from_slice(&output.stdout).unwrap()
        };
        run(None);
        let plist = read_plist();
        assert_eq!(
            plist["ProgramArguments"],
            serde_json::json!([binary, "install"])
        );
        assert!(plist.get("WorkingDirectory").is_none());
        assert_eq!(plist["RunAtLoad"], true);
        assert_eq!(
            plist["StartCalendarInterval"],
            serde_json::json!({"Hour": 9, "Minute": 0})
        );
        for (frequency, expected) in [
            (
                InstallFrequency::Daily,
                serde_json::json!({"Hour": 9, "Minute": 0}),
            ),
            (InstallFrequency::Hourly, serde_json::json!({"Minute": 0})),
            (
                InstallFrequency::FiveMinutes,
                serde_json::json!([
                    {"Minute": 0}, {"Minute": 5}, {"Minute": 10}, {"Minute": 15},
                    {"Minute": 20}, {"Minute": 25}, {"Minute": 30}, {"Minute": 35},
                    {"Minute": 40}, {"Minute": 45}, {"Minute": 50}, {"Minute": 55}
                ]),
            ),
            (
                InstallFrequency::Weekly,
                serde_json::json!({"Weekday": 1, "Hour": 9, "Minute": 0}),
            ),
        ] {
            run(Some(frequency));
            assert_eq!(read_plist()["StartCalendarInterval"], expected);
            assert!(home.path().join("loaded").exists());
            let modified = fs::metadata(&path).unwrap().modified().unwrap();
            run(None);
            assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
            fs::remove_file(home.path().join("loaded")).unwrap();
            run(None);
            assert!(home.path().join("loaded").exists());
            assert_eq!(read_plist()["StartCalendarInterval"], expected);
        }
    }

    #[test]
    fn cleanup_schedule_keeps_one_minute_job_separate_from_updates() {
        let home = Path::new("/home/person's % home");
        let binary = home.join("bin/lf");
        let logs = home.join(".lf/logs");
        let update = super::cron_line(home, &binary, &logs, InstallFrequency::Daily);
        let cleanup = super::cleanup_cron_line(home, &binary, &logs);
        let current = "MAILTO=me\n0 0 * * * backup\n";
        let table = |current: &str, update: &str| {
            let updated = cron_table(current, CRON_MARKER, update);
            cron_table(&updated, super::CLEANUP_CRON_MARKER, &cleanup)
        };
        let first = table(current, &update);
        assert_eq!(first, format!("{current}{update}\n{cleanup}\n"));
        assert_eq!(table(&first, &update), first);
        let hourly = super::cron_line(home, &binary, &logs, InstallFrequency::Hourly);
        assert_eq!(
            table(&first, &hourly),
            format!("{current}{hourly}\n{cleanup}\n")
        );
        assert!(cleanup.starts_with("* * * * * "));
        assert!(cleanup.contains(" machine cleanup "));
        assert!(cleanup.contains("LF_HOME="));
        // Both commands quote paths for the shell after cron unescapes percent.
        for line in [&update, &cleanup] {
            assert!(line.contains("\\%"));
            let words = shlex::split(&line.replace("\\%", "%")).unwrap();
            assert!(words.contains(&binary.to_string_lossy().into_owned()));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn cleanup_schedule_pins_machine_and_reloads_only_when_needed() {
        use loopflow_execution::config::environment::EnvVarGuard;
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let bin = home.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink("/usr/bin/id", bin.join("id")).unwrap();
        fs::write(bin.join("launchctl"), "#!/bin/sh\ncase $1 in\nprint) test -f \"$HOME/loaded\";;\nbootstrap) : > \"$HOME/loaded\";;\nbootout) /bin/rm \"$HOME/loaded\";;\nesac\n").unwrap();
        fs::set_permissions(bin.join("launchctl"), fs::Permissions::from_mode(0o755)).unwrap();
        let _home = EnvVarGuard::set("HOME", home.path().to_str().unwrap());
        let _path = EnvVarGuard::set("PATH", bin.to_str().unwrap());
        let binary = home.path().join("installed & current/lf");
        let payload = super::cleanup_plist(home.path(), &binary, &home.path().join(".lf/logs"));
        let path = home
            .path()
            .join("Library/LaunchAgents/com.loopflow.cleanup.plist");
        let run = || super::install_launchd(home.path(), "com.loopflow.cleanup", &payload).unwrap();
        run();
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        for _ in 0..3 {
            run();
        }
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
        let output = Command::new("/usr/bin/plutil")
            .args(["-convert", "json", "-o", "-"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(output.status.success());
        let plist: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            plist["ProgramArguments"],
            serde_json::json!([binary, "machine", "cleanup"])
        );
        assert_eq!(
            plist["EnvironmentVariables"]["LF_HOME"],
            home.path().join(".lf").to_str().unwrap()
        );
        assert_eq!(plist["StartInterval"], 60);
        assert_eq!(plist["RunAtLoad"], true);
        assert!(plist.get("KeepAlive").is_none());
        fs::remove_file(home.path().join("loaded")).unwrap();
        run();
        assert!(home.path().join("loaded").exists());
    }

    #[test]
    fn hold_reaches_release_and_dev_candidates() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let payload = b"#!/bin/sh\ntest \"$*\" = '--version v9.9.9 --hold'\n";
        run_release_installer(dir, None, dir, "v9.9.9", payload, true).unwrap();

        let cli = dir.join("candidate");
        fs::write(
            &cli,
            r#"#!/bin/sh
test "$1 $2" = "install promote" && test "$6" = "--hold"
"#,
        )
        .unwrap();
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o755)).unwrap();
        super::promote_build(&cli, dir, None, true).unwrap();
    }

    #[test]
    fn installer_receives_the_pinned_release() {
        let temp = tempfile::tempdir().unwrap();
        let payload = b"#!/bin/sh\nprintf '%s' \"$2\" > \"$LF_INSTALL_DIR/installed\"\n";
        let tag = release_tag("/loopflowstudio/loopflow/releases/tag/v9.9.9").unwrap();
        run_release_installer(temp.path(), None, temp.path(), &tag, payload, false).unwrap();
        assert_eq!(
            fs::read_to_string(temp.path().join("installed")).unwrap(),
            "v9.9.9"
        );
        assert!(release_tag("/loopflowstudio/loopflow/releases/latest").is_err());
    }

    #[test]
    fn automatic_scheduling_recognizes_an_absent_crontab() {
        use loopflow_execution::config::environment::EnvVarGuard;
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _path = EnvVarGuard::set("PATH", home.path().to_str().unwrap());
        let schedule = || super::cron_schedule(home.path(), Path::new("lf"), home.path(), None);
        assert!(schedule().unwrap_err().is::<super::MissingCrontab>());
        super::schedule_after_install(schedule()).unwrap();
        let crontab = home.path().join("crontab");
        fs::write(&crontab, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&crontab, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(super::schedule_after_install(schedule()).is_err());
    }

    fn write_main_app(bin: &Path) {
        let macos = bin.join("Loopflow.app/Contents/MacOS");
        fs::create_dir_all(&macos).unwrap();
        fs::copy(bin.join("selected"), macos.join("lf")).unwrap();
        fs::write(macos.join("Loopflow"), "Desktop").unwrap();
    }

    fn with_main_install(has_app: bool, check: impl FnOnce(&Path, &Path, SwitchReceipt)) {
        use loopflow_execution::config::environment::EnvVarGuard;

        let _lock = loopflow_execution::journal::test_env_lock();
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().canonicalize().unwrap();
        let root = bin.join("install");
        let gh = bin.join("gh");
        fs::write(
            &gh,
            format!(
                r#"#!/bin/sh
echo "$*" >> '{}/calls'
case "$1 $2" in
    'run list') echo '[{{"databaseId":42,"headSha":"{MAIN_SHA}"}}]' ;;
    'run download') exit 42 ;;
    *) exit 1 ;;
esac
"#,
                bin.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
        let _path = EnvVarGuard::set("PATH", &format!("{}:/usr/bin:/bin", bin.display()));
        let _apps = EnvVarGuard::set("LF_APPLICATIONS_DIR", bin.to_str().unwrap());
        let _cli_only = EnvVarGuard::set("LF_INSTALL_CLI_ONLY", "1");

        let cli = bin.join("selected");
        let candidate = binary(&cli, "lf");
        if has_app {
            write_main_app(&bin);
        }
        let activation = super::main_targets(&bin.join("lf"));
        assert_eq!(activation.app.is_some(), has_app);
        let target = installation::InstallSelection {
            installation_id: "published-main".into(),
            source: InstallSource::Published,
            artifact_set: installation_artifact_set(
                &root,
                InstallSource::Published,
                &candidate,
                &cli,
                activation.app.as_deref(),
            )
            .unwrap(),
            store: bin.join("loopflow.db"),
        };
        activate_cli_targets(&root, &cli, &activation).unwrap();
        let mut receipt = advancing_switch(target, activation);
        receipt.phase = installation::SwitchPhase::Settled;
        receipt.active_selection_committed = true;
        check(&bin, &root, receipt);
    }

    fn settle(root: &Path, receipt: &SwitchReceipt) {
        let active = installation::active_install_from_switch(receipt);
        installation::write_switch(root, receipt).unwrap();
        installation::settle_switch(root, receipt, &active).unwrap();
    }

    fn expect_download(bin: &Path, root: &Path) {
        let error = super::main_build(None, bin, Some(root), &bin.join("loopflow.db"), false)
            .unwrap_err()
            .to_string();
        assert!(
            error.starts_with("download of lf-") && error.contains("42"),
            "{error}"
        );
    }

    #[test]
    fn main_skips_only_a_settled_and_linked_revision() {
        with_main_install(false, |bin, root, receipt| {
            expect_download(bin, root);
            let active = installation::active_install_from_switch(&receipt);
            installation::write_active(root, &active).unwrap();
            expect_download(bin, root);
            settle(root, &receipt);
            fs::remove_file(bin.join("calls")).unwrap();
            let store = &receipt.target.store;
            for pin in [None, Some(MAIN_SHA)] {
                assert!(!super::main_build(pin, bin, Some(root), store, false).unwrap());
            }
            let calls = fs::read_to_string(bin.join("calls")).unwrap();
            assert_eq!(calls.lines().count(), 2);
            assert!(calls.lines().all(|call| call.starts_with("run list ")));
            assert!(calls.contains(&format!("--commit {MAIN_SHA}")));

            let private = super::main_build(None, bin, None, store, false).unwrap_err();
            assert!(private.to_string().starts_with("download of lf-"));

            let public = bin.join("lf");
            commit_cli_symlink(&public, &bin.join("gh")).unwrap();
            expect_download(bin, root);
            commit_cli_symlink(&public, &bin.join("selected")).unwrap();
            let role = installation::ArtifactRole::Cli;
            fs::remove_file(installation::entry_gate_path(root, &role).unwrap()).unwrap();
            expect_download(bin, root);
            installation::install_entry_gate(root, &role, &bin.join("selected")).unwrap();
            installation::write_switch(root, &receipt).unwrap();
            expect_download(bin, root);
        });
    }

    #[test]
    fn main_holds_an_active_revision_without_downloading() {
        use installation::server::{start_mode, StartMode};

        with_main_install(false, |bin, root, receipt| {
            settle(root, &receipt);
            assert_eq!(start_mode(bin).unwrap(), StartMode::Normal);
            assert!(!super::main_build(
                Some(MAIN_SHA),
                bin,
                Some(root),
                &receipt.target.store,
                true,
            )
            .unwrap());
            assert_eq!(start_mode(bin).unwrap(), StartMode::Held);
            let calls = fs::read_to_string(bin.join("calls")).unwrap();
            assert_eq!(calls.lines().count(), 1);
            assert!(calls.starts_with("run list "));
        });
    }

    #[test]
    fn main_downloads_for_a_different_revision_store_or_source() {
        with_main_install(false, |bin, root, receipt| {
            let mut other = receipt.clone();
            other.id = "other-build".into();
            other.target.artifact_set.source_revision = "a".repeat(40);
            other.target_published_fallback = Some(other.target.artifact_set.clone());
            settle(root, &other);
            expect_download(bin, root);

            let mut other = receipt.clone();
            other.id = "other-store".into();
            other.target.store = bin.join("other.db");
            settle(root, &other);
            expect_download(bin, root);

            let mut dev = receipt;
            dev.prior = Some(other.target);
            dev.published_fallback = dev.target_published_fallback.take();
            dev.target.source = InstallSource::Development;
            dev.target.artifact_set.source = InstallSource::Development;
            settle(root, &dev);
            expect_download(bin, root);
        });
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn main_requires_the_selected_app_and_no_legacy_bundle() {
        with_main_install(true, |bin, root, receipt| {
            settle(root, &receipt);
            // The stream check trusts the record, leaving tree verification to promotion.
            fs::write(bin.join("Loopflow.app/Contents/resource"), "changed").unwrap();
            assert!(
                !super::main_build(None, bin, Some(root), &receipt.target.store, false).unwrap()
            );
            let legacy = bin.join("Concerto.app");
            fs::create_dir(&legacy).unwrap();
            expect_download(bin, root);
            fs::remove_dir(legacy).unwrap();

            // Match the public link to the requested layout in both mismatch cases.
            fs::remove_dir_all(bin.join("Loopflow.app")).unwrap();
            commit_cli_symlink(&bin.join("lf"), &bin.join("selected")).unwrap();
            expect_download(bin, root);
        });
        with_main_install(false, |bin, root, receipt| {
            settle(root, &receipt);
            write_main_app(bin);
            commit_cli_symlink(&bin.join("lf"), &bin.join("Loopflow.app/Contents/MacOS/lf"))
                .unwrap();
            expect_download(bin, root);
        });
    }

    #[test]
    fn pinned_revision_installs_only_the_requested_build_without_switching_streams() {
        use loopflow_execution::config::environment::EnvVarGuard;
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let revision = MAIN_SHA;
        let target = package_target(std::env::consts::OS, std::env::consts::ARCH).unwrap();
        let artifact = format!("lf-{target}");
        let archive = format!("{artifact}.tar.gz");
        let candidate = root.join("lf");
        binary(&candidate, "lf");
        let script = fs::read_to_string(&candidate).unwrap();
        let pack = |script: &str| {
            fs::write(&candidate, script).unwrap();
            assert!(std::process::Command::new("/usr/bin/tar")
                .current_dir(root)
                .args(["-czf", &archive, "lf"])
                .status()
                .unwrap()
                .success());
        };
        pack(&script);
        let gh = root.join("gh");
        fs::write(
            &gh,
            format!(
                r#"#!/bin/sh
case "$1 $2" in
    'api repos/loopflowstudio/loopflow/commits/5c9c22ac3') echo '{revision}' ;;
    'run list')
        case " $* " in
            *' --commit {revision} '*) echo '[{{"databaseId":42,"headSha":"{revision}"}}]' ;;
            *) exit 3 ;;
        esac ;;
    'run download')
        [ "$3 $6 $7" = '42 --name {artifact}' ] || exit 4
        exec /bin/cp '{archive}' "$9/" ;;
    *) exit 1 ;;
esac
"#,
                archive = root.join(&archive).display()
            ),
        )
        .unwrap();
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
        let _path = EnvVarGuard::set("PATH", &format!("{}:/usr/bin:/bin", root.display()));
        let _home = EnvVarGuard::set("LF_HOME", root.to_str().unwrap());
        let destination = root.join("bin");
        let _directory = EnvVarGuard::set("LF_INSTALL_DIR", destination.to_str().unwrap());
        let config = root.join("config.yaml");
        let settings = "stream: preview\nrepo_root: /src\n";
        fs::write(&config, settings).unwrap();
        let install = || {
            super::install(
                Some(super::Selection::Revision("5c9c22ac3")),
                Some(&destination),
                false,
            )
        };
        install().unwrap();
        assert_eq!(fs::read_to_string(destination.join("lf")).unwrap(), script);
        assert_eq!(fs::read_to_string(&config).unwrap(), settings);

        pack(&script.replace(revision, "different-revision"));
        let error = install().unwrap_err().to_string();
        assert!(
            error.contains("package reports revision different-revision"),
            "{error}"
        );
        assert_eq!(fs::read_to_string(destination.join("lf")).unwrap(), script);
        assert_eq!(fs::read_to_string(&config).unwrap(), settings);
    }

    #[test]
    fn an_unpublished_build_can_only_transfer_itself_to_a_matching_cli_install() {
        use loopflow_execution::config::environment::EnvVarGuard;
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let temp = tempfile::tempdir().unwrap();
        // No gh in PATH: a checkout's CI package is unavailable.
        let _path = EnvVarGuard::set("PATH", temp.path().to_str().unwrap());
        let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
        let package = super::matching_package(os, arch, false, temp.path()).unwrap();
        assert_eq!(package, std::env::current_exe().unwrap());
        assert!(super::matching_package(os, arch, true, temp.path()).is_err());
        let other_os = if os == "macos" { "linux" } else { "macos" };
        assert!(super::matching_package(other_os, arch, false, temp.path()).is_err());
    }

    #[test]
    fn main_installs_the_newest_green_run_for_this_platform() {
        let runs = r#"[{"databaseId":42,"headSha":"5c9c22ac36f327d11368654218902a63f3f88b1b"}]"#;
        assert_eq!(
            newest_run(runs).unwrap(),
            (42, "5c9c22ac36f327d11368654218902a63f3f88b1b".to_string())
        );
        assert!(newest_run("[]")
            .unwrap_err()
            .to_string()
            .contains("no green main build"));
        assert!(package_target(std::env::consts::OS, std::env::consts::ARCH)
            .is_some_and(|target| target.contains(std::env::consts::ARCH)));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_main_build_app_without_a_developer_id_signature_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let macos = source.join("Loopflow.app/Contents/MacOS");
        fs::create_dir_all(&macos).unwrap();
        binary(&macos.join("Loopflow"), "Loopflow");
        let dmg = temp.path().join("Loopflow.dmg");
        checked(
            Command::new("/usr/bin/hdiutil")
                .args(["create", "-quiet", "-format", "UDZO", "-srcfolder"])
                .arg(&source)
                .arg(&dmg),
        )
        .unwrap();
        let mount = temp.path().join("mount");
        let error = DiskImage::mount(&dmg, &mount).err().unwrap().to_string();
        assert!(error.contains("codesign"), "{error}");
        assert!(!mount.join("Loopflow.app").exists());
    }

    #[test]
    fn a_switch_is_recorded_beside_other_machine_settings() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join(".lf");
        let config = home.join("config.yaml");
        assert_eq!(recorded_stream(&home).unwrap(), None);
        fs::create_dir_all(&home).unwrap();
        fs::write(&config, "repo_root: /src\n").unwrap();
        record_stream(&home, Stream::Preview).unwrap();
        assert_eq!(recorded_stream(&home).unwrap(), Some(Stream::Preview));
        record_stream(&home, Stream::Dev).unwrap();
        assert_eq!(recorded_stream(&home).unwrap(), Some(Stream::Dev));
        assert!(fs::read_to_string(&config)
            .unwrap()
            .contains("repo_root: /src"));
        fs::write(&config, "stream: nightly\n").unwrap();
        assert!(recorded_stream(&home)
            .unwrap_err()
            .to_string()
            .contains("unknown stream `nightly`"));
    }

    #[test]
    fn preview_is_the_newest_published_release() {
        let releases = r#"[
            {"tag_name":"v0.17.0","draft":true,"prerelease":false,"published_at":null},
            {"tag_name":"v0.16.2","draft":false,"prerelease":false,"published_at":"2026-12-01T12:00:00Z"},
            {"tag_name":"v0.17.0-rc.1","draft":false,"prerelease":true,"published_at":"2026-12-02T12:00:00Z"}
        ]"#;
        assert_eq!(newest_release(releases).unwrap(), "v0.17.0-rc.1");
        assert!(newest_release("[]").is_err());
    }

    #[test]
    fn the_cron_schedule_replaces_only_its_own_line() {
        let ours = format!("0 9 * * 1 lf install {CRON_MARKER}");
        let current = format!("MAILTO=me\n*/10 * * * * backup\n{ours}\n");
        let daily = format!("0 9 * * * lf install {CRON_MARKER}");
        assert_eq!(
            cron_table(&current, CRON_MARKER, &daily),
            format!("MAILTO=me\n*/10 * * * * backup\n{daily}\n")
        );
        assert_eq!(cron_table("", CRON_MARKER, &daily), format!("{daily}\n"));
        // An earlier install's rental renewal line goes; the rest stays.
        let renewal =
            format!("0 */2 * * * lf machine credentials renew {RETIRED_RENEWAL_CRON_MARKER}");
        assert_eq!(
            cron_without(
                &format!("{daily}\n{renewal}\n"),
                RETIRED_RENEWAL_CRON_MARKER
            ),
            format!("{daily}\n")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn scheduling_removes_the_retired_rental_renewal_job() {
        use loopflow_execution::config::environment::EnvVarGuard;
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let bin = home.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink("/usr/bin/id", bin.join("id")).unwrap();
        fs::write(bin.join("launchctl"), "#!/bin/sh\ncase $1 in\nprint) test -f \"$HOME/loaded\";;\nbootout) /bin/rm \"$HOME/loaded\";;\nesac\n").unwrap();
        fs::set_permissions(bin.join("launchctl"), fs::Permissions::from_mode(0o755)).unwrap();
        let _home = EnvVarGuard::set("HOME", home.path().to_str().unwrap());
        let _path = EnvVarGuard::set("PATH", bin.to_str().unwrap());
        // Nothing installed: nothing to do.
        super::retire_launchd(home.path(), RETIRED_RENEWAL_LABEL).unwrap();
        let agents = home.path().join("Library/LaunchAgents");
        fs::create_dir_all(&agents).unwrap();
        let plist = agents.join(format!("{RETIRED_RENEWAL_LABEL}.plist"));
        fs::write(&plist, "<plist/>").unwrap();
        fs::write(home.path().join("loaded"), "").unwrap();
        super::retire_launchd(home.path(), RETIRED_RENEWAL_LABEL).unwrap();
        assert!(!plist.exists());
        assert!(!home.path().join("loaded").exists(), "the job stays loaded");
    }

    #[test]
    fn failed_installer_remains_a_failure() {
        let temp = tempfile::tempdir().unwrap();
        let payload = b"#!/bin/sh\nexit 23\n";
        let error = run_release_installer(temp.path(), None, temp.path(), "v9.9.9", payload, false)
            .unwrap_err();
        assert!(error.to_string().contains("published installation failed"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn current_cli_does_not_hide_a_missing_stale_or_incomplete_app() {
        let temp = tempfile::tempdir().unwrap();
        binary(&temp.path().join("lf"), "lf");
        let applications = temp.path().join("Applications");
        let current = || {
            is_current(
                temp.path(),
                "v9.9.9",
                Some(&applications.join("Loopflow.app")),
            )
        };
        assert!(!current());
        let contents = applications.join("Loopflow.app/Contents");
        fs::create_dir_all(contents.join("MacOS")).unwrap();
        for name in ["Loopflow", "lf"] {
            binary(&contents.join("MacOS").join(name), name);
        }
        fs::remove_file(temp.path().join("lf")).unwrap();
        std::os::unix::fs::symlink(contents.join("MacOS/lf"), temp.path().join("lf")).unwrap();
        for (version, expected) in [("9.9.8", false), ("9.9.9", true)] {
            fs::write(contents.join("Info.plist"), format!(
                "<plist version=\"1.0\"><dict><key>CFBundleShortVersionString</key><string>{version}</string><key>CFBundleVersion</key><string>9009009999</string></dict></plist>"
            )).unwrap();
            assert_eq!(current(), expected);
        }
        let helper = contents.join("MacOS/lf");
        let original = fs::read_to_string(&helper).unwrap();
        fs::write(
            &helper,
            original.replace("\"promote\"", "\"reject\",\"reasons\":[\"newer store\"]"),
        )
        .unwrap();
        assert!(!current());
        fs::write(&helper, &original).unwrap();
        // Same marketing version on an independently promoted CLI cannot hide
        // a different build still installed in Desktop.
        fs::remove_file(temp.path().join("lf")).unwrap();
        binary(&temp.path().join("lf"), "lf");
        fs::write(&helper, original.replace(MAIN_SHA, "different-build")).unwrap();
        assert!(!current());
        fs::write(&helper, &original).unwrap();
        assert!(
            !current(),
            "even matching independent files must repair the public link"
        );
        fs::remove_file(temp.path().join("lf")).unwrap();
        std::os::unix::fs::symlink(&helper, temp.path().join("lf")).unwrap();
        assert!(current());
        fs::remove_file(contents.join("MacOS/Loopflow")).unwrap();
        assert!(!current());
        fs::write(contents.join("Info.plist"), "invalid plist").unwrap();
        assert!(!current());
    }
}
