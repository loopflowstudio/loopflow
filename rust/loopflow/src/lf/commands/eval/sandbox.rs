//! Isolated sandboxes, holdout probes, zero-LLM validation, and replicate execution.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as JsonValue};
use serde_yaml_ng::Value as YamlValue;

use super::model::{
    apply_config_to_repo, load_memory_bodies, merge_configs, Config, Eval, EvalScale, Experiment,
};

const IGNORED_DIFF_PREFIXES: &[&str] = &[
    ".venv",
    "target",
    ".lf/prompts",
    ".lf/tmp",
    "node_modules",
    ".build",
    "DerivedData",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProbeResult {
    pub score: Option<f64>,
    pub checks: JsonValue,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SlopMetrics {
    pub files_changed: usize,
    pub lines_added: usize,
    pub lines_removed: usize,
    pub net_lines: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckpointRecord {
    pub checkpoint: usize,
    pub exit_code: String,
    pub wall_seconds: f64,
    pub slop: SlopMetrics,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub probes: Option<ProbeResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplicateResult {
    pub experiment: String,
    pub eval: String,
    pub target: String,
    pub judge: Option<String>,
    pub config: String,
    pub wave: Option<String>,
    pub memory_entries_seeded: usize,
    pub memory_bytes_seeded: usize,
    pub rep: usize,
    pub start_sha: String,
    pub exit_code: String,
    pub wall_seconds: f64,
    pub cost_usd: Option<f64>,
    pub num_turns: Option<usize>,
    pub slop: SlopMetrics,
    pub probes: ProbeResult,
    pub checkpoints: Vec<CheckpointRecord>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ValidationResult {
    pub id: String,
    pub valid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_commit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference_commit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_probe: Option<ProbeResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference_probe: Option<ProbeResult>,
}

pub fn clamp_unit(value: f64) -> f64 {
    (value.clamp(0.0, 1.0) * 10_000.0).round() / 10_000.0
}

pub fn clamp_nonneg(value: f64) -> f64 {
    (value.max(0.0) * 10_000.0).round() / 10_000.0
}

pub fn default_lf_bin() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("lf"))
}

pub fn resolve_lf_bin(override_bin: Option<&str>) -> PathBuf {
    match override_bin {
        Some(raw) if !raw.is_empty() && raw != "lf" => PathBuf::from(raw),
        _ => default_lf_bin(),
    }
}

pub fn clean_command(cmd: &mut Command, extra_env: &[(&str, &str)]) {
    let remove: Vec<String> = std::env::vars_os()
        .filter_map(|(k, _)| {
            let s = k.to_string_lossy();
            (s.starts_with("LF_")
                || s.starts_with("LOOPFLOW_")
                || s.starts_with("CLAUDE")
                || s.starts_with("CODEX"))
            .then(|| s.into_owned())
        })
        .collect();
    for key in remove {
        cmd.env_remove(key);
    }
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
}

pub fn git(cwd: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("run git {:?}", args))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("git {:?} failed: {}", args, stderr.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Clone `repo` at `git_ref` onto an isolated `eval/run` branch and prune every other ref
/// so future commits (including `reference_commit`) cannot leak via `main`, tags, or `cmd: sync`.
pub fn clone_at_ref(repo: &Path, checkout: &Path, git_ref: &str) -> Result<()> {
    let status = Command::new("git")
        .args([
            "clone",
            "--quiet",
            "--local",
            "--no-checkout",
            &repo.to_string_lossy(),
            &checkout.to_string_lossy(),
        ])
        .stdin(Stdio::null())
        .status()
        .context("git clone --local")?;
    if !status.success() {
        bail!("git clone --local failed for {}", repo.display());
    }

    git(checkout, &["remote", "remove", "origin"])?;
    git(
        checkout,
        &["checkout", "--quiet", "-B", "eval/run", git_ref],
    )?;

    let refs = git(checkout, &["for-each-ref", "--format=%(refname)"])?;
    for refname in refs.lines() {
        let r = refname.trim();
        if r.is_empty() || r == "refs/heads/eval/run" {
            continue;
        }
        let _ = git(checkout, &["update-ref", "-d", r]);
    }

    let head = git(checkout, &["rev-parse", "HEAD"])?.trim().to_string();
    git(checkout, &["update-ref", "refs/remotes/origin/main", &head])?;
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if ty.is_symlink() {
            let target = fs::read_link(&from)?;
            #[cfg(unix)]
            std::os::unix::fs::symlink(target, to)?;
        } else if ty.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

pub fn attach_caches(repo: &Path, checkout: &Path, ev: &Eval) -> Result<()> {
    for rel in &ev.cache_paths {
        let src = repo.join(rel);
        let dst = checkout.join(rel);
        if src.exists() && !dst.exists() {
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)?;
            }
            let src_s = src.to_string_lossy();
            let dst_s = dst.to_string_lossy();
            let src_q = shlex::try_quote(&src_s).unwrap_or_default();
            let dst_q = shlex::try_quote(&dst_s).unwrap_or_default();
            // Prefer copy-on-write clones: APFS `cp -cR` on macOS, `--reflink=auto` on Linux.
            let script = if cfg!(target_os = "macos") {
                format!("cp -cR {src_q} {dst_q}")
            } else {
                format!("cp --reflink=auto -a {src_q} {dst_q}")
            };
            let cow = Command::new("sh")
                .args(["-c", &script])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if !cow.is_ok_and(|s| s.success()) {
                if src.is_dir() {
                    copy_dir_recursive(&src, &dst)?;
                } else {
                    fs::copy(&src, &dst)?;
                }
            }
        }
    }
    for rel in &ev.symlink_paths {
        let src = repo.join(rel);
        let dst = checkout.join(rel);
        if src.exists() && !dst.exists() {
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)?;
            }
            let target = fs::canonicalize(&src)?;
            #[cfg(unix)]
            std::os::unix::fs::symlink(&target, &dst)?;
        }
    }
    Ok(())
}

pub fn stage_sandbox(
    repo: &Path,
    ev: &Eval,
    effective: &Config,
    run_dir: &Path,
) -> Result<(PathBuf, PathBuf, String)> {
    if run_dir.exists() {
        fs::remove_dir_all(run_dir)?;
    }
    fs::create_dir_all(run_dir)?;
    let checkout = run_dir.join("repo");
    let lf_home = run_dir.join("lf_home");
    fs::create_dir_all(&lf_home)?;

    let git_ref = ev.base_commit.as_deref().unwrap_or("HEAD");
    clone_at_ref(repo, &checkout, git_ref)?;

    let overlaid = apply_config_to_repo(effective, &checkout)?;
    if !overlaid.is_empty() {
        let mut add_args = vec!["add", "--force", "--"];
        let refs: Vec<&str> = overlaid.iter().map(String::as_str).collect();
        add_args.extend(refs);
        git(&checkout, &add_args)?;
        git(
            &checkout,
            &[
                "-c",
                "user.name=eval",
                "-c",
                "user.email=eval@localhost",
                "commit",
                "--quiet",
                "--allow-empty",
                "--message",
                "eval config overlay",
            ],
        )?;
    }

    let start_sha = git(&checkout, &["rev-parse", "HEAD"])?.trim().to_string();
    // Advance origin/main to start_sha so `cmd: sync` stays a clean no-op and
    // `git diff origin/main` isolates only the agent's changes.
    git(
        &checkout,
        &["update-ref", "refs/remotes/origin/main", &start_sha],
    )?;
    attach_caches(repo, &checkout, ev)?;

    if let Some(home) = dirs::home_dir() {
        let real_accounts = home.join(".lf/accounts");
        if real_accounts.exists() {
            #[cfg(unix)]
            let _ = std::os::unix::fs::symlink(&real_accounts, lf_home.join("accounts"));
        }
    }

    if let Some(ref setup) = ev.setup_cmd {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", setup])
            .current_dir(&checkout)
            .stdin(Stdio::null());
        clean_command(&mut cmd, &[("LF_HOME", &lf_home.to_string_lossy())]);
        let status = cmd.status().context("run setup_cmd")?;
        if !status.success() {
            bail!("setup_cmd exited with {status}");
        }
    }

    Ok((checkout, lf_home, start_sha))
}

fn seed_lf_memory(
    checkout: &Path,
    lf_home: &Path,
    config: &Config,
    bodies: &[String],
) -> Result<(usize, usize)> {
    if bodies.is_empty() && config.wave.is_none() {
        return Ok((0, 0));
    }
    let lf_bin = resolve_lf_bin(config.lf_bin.as_deref());
    let home_str = lf_home.to_string_lossy().into_owned();
    if let Some(ref wave) = config.wave {
        let mut cmd = Command::new(&lf_bin);
        cmd.args(["work", "create"]);
        if let Some((parent, name)) = wave.rsplit_once('/') {
            cmd.args(["--parent", parent, "--name", name]);
        } else {
            cmd.args(["--name", wave]);
        }
        cmd.current_dir(checkout)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        clean_command(&mut cmd, &[("LF_HOME", &home_str)]);
        let _ = cmd.status();
    }
    if bodies.is_empty() {
        return Ok((0, 0));
    }
    let scope: Vec<&str> = match config.wave.as_deref() {
        Some(w) => vec!["--work", w],
        None => vec!["--repository"],
    };
    let mut total_bytes = 0usize;
    for body in bodies {
        let mut cmd = Command::new(&lf_bin);
        cmd.args(["memory", "add"])
            .args(&scope)
            .current_dir(checkout)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        clean_command(&mut cmd, &[("LF_HOME", &home_str)]);
        let mut child = cmd.spawn().context("spawn lf memory add")?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(body.as_bytes())?;
        }
        let out = child.wait_with_output()?;
        if !out.status.success() {
            bail!(
                "lf memory add failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        total_bytes += body.len();
    }
    Ok((bodies.len(), total_bytes))
}

fn is_compiled_scratch_page(rel: &str) -> bool {
    rel.starts_with(".lf/scratch/") && rel.ends_with(".html") && !rel.ends_with(".page.html")
}

pub fn capture_clean_diff(
    checkout: &Path,
    start_sha: &str,
    extra_ignore: &[String],
) -> Result<String> {
    let mut ignored: BTreeSet<&str> = IGNORED_DIFF_PREFIXES.iter().copied().collect();
    for item in extra_ignore {
        ignored.insert(item.as_str());
    }

    let untracked = git(checkout, &["ls-files", "--others", "--exclude-standard"])?;
    let to_intent: Vec<&str> = untracked
        .lines()
        .filter(|p| {
            !p.is_empty()
                && !is_compiled_scratch_page(p)
                && !ignored
                    .iter()
                    .any(|ig| *p == *ig || p.starts_with(&format!("{ig}/")))
                && !checkout
                    .join(p)
                    .symlink_metadata()
                    .is_ok_and(|m| m.file_type().is_symlink())
        })
        .collect();
    if !to_intent.is_empty() {
        let mut args = vec!["add", "-N", "--"];
        args.extend(to_intent);
        git(checkout, &args)?;
    }

    // Also exclude any tracked compiled `.lf/scratch/*.html` (keep `.page.html`).
    let mut exclude_specs: Vec<String> =
        ignored.iter().map(|ig| format!(":(exclude){ig}")).collect();
    let scratch_dir = checkout.join(".lf/scratch");
    if scratch_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(&scratch_dir) {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    let rel = format!(".lf/scratch/{name}");
                    if is_compiled_scratch_page(&rel) {
                        exclude_specs.push(format!(":(exclude){rel}"));
                    }
                }
            }
        }
    }

    let mut args: Vec<&str> = vec!["diff", "--no-color", start_sha, "--", "."];
    args.extend(exclude_specs.iter().map(String::as_str));
    git(checkout, &args)
}

pub fn compute_slop_metrics(diff_text: &str) -> SlopMetrics {
    let mut added = 0usize;
    let mut removed = 0usize;
    let mut files = BTreeSet::new();
    for line in diff_text.lines() {
        if let Some(path) = line.strip_prefix("+++ b/") {
            files.insert(path.to_string());
        } else if line.starts_with('+') && !line.starts_with("+++") {
            added += 1;
        } else if line.starts_with('-') && !line.starts_with("---") {
            removed += 1;
        }
    }
    SlopMetrics {
        files_changed: files.len(),
        lines_added: added,
        lines_removed: removed,
        net_lines: added as i64 - removed as i64,
    }
}

pub fn normalize_probe_json(parsed: &JsonValue, scale: EvalScale) -> ProbeResult {
    let raw_score = parsed.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let raw_max = parsed.get("max").and_then(|v| v.as_f64());
    let score = match scale {
        EvalScale::Unit => match raw_max {
            Some(m) if m > 0.0 => clamp_unit(raw_score / m),
            _ => clamp_unit(raw_score),
        },
        EvalScale::Unbounded => clamp_nonneg(raw_score),
    };
    let checks = parsed.get("checks").cloned().unwrap_or_else(|| json!({}));
    ProbeResult {
        score: Some(score),
        checks,
    }
}

pub fn run_holdout_probe(
    ev: &Eval,
    checkout: &Path,
    checkpoint: Option<usize>,
) -> Result<ProbeResult> {
    let Some(ref probe_cmd) = ev.probe_cmd else {
        return Ok(ProbeResult {
            score: None,
            checks: json!({}),
        });
    };
    let tmp = tempfile::Builder::new()
        .prefix("lf-eval-holdout-")
        .tempdir()?;
    let holdout_copy = tmp.path().join("holdout");
    if let Some(ref src) = ev.holdout_dir {
        if src.is_dir() {
            copy_dir_recursive(src, &holdout_copy)?;
        } else {
            fs::create_dir_all(&holdout_copy)?;
        }
    } else {
        fs::create_dir_all(&holdout_copy)?;
    }
    let cp = checkpoint.unwrap_or(ev.prompts.len());
    let rendered = probe_cmd
        .replace("{holdout}", &holdout_copy.to_string_lossy())
        .replace("{repo}", &checkout.to_string_lossy())
        .replace("{checkpoint}", &cp.to_string());

    let mut cmd = Command::new("sh");
    cmd.args(["-c", &rendered])
        .current_dir(checkout)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    clean_command(&mut cmd, &[]);
    let out = cmd.output().context("run holdout probe")?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();

    let json_re = Regex::new(r"(?s)\{.*\}\s*$").expect("valid json regex");
    if let Some(m) = json_re.find(&stdout) {
        if let Ok(parsed) = serde_json::from_str::<JsonValue>(m.as_str()) {
            if parsed.get("score").is_some() {
                return Ok(normalize_probe_json(&parsed, ev.scale));
            }
        }
    }

    let tail_out = tail_chars(&stdout, 500);
    let tail_err = tail_chars(&stderr, 500);
    Ok(ProbeResult {
        score: Some(if out.status.success() { 1.0 } else { 0.0 }),
        checks: json!({
            "exit_code": out.status.code(),
            "stdout_tail": tail_out,
            "stderr_tail": tail_err,
        }),
    })
}

pub fn tail_chars(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        s.chars().skip(count - max_chars).collect()
    }
}

/// Verify holdout fails at `base_commit` and passes at `reference_commit`.
pub fn validate_eval(ev: &Eval, repo: &Path) -> Result<ValidationResult> {
    if ev.probe_cmd.is_none() {
        return Ok(ValidationResult {
            id: ev.id.clone(),
            valid: true,
            skipped: Some("no probe_cmd (judge-only eval)".to_string()),
            error: None,
            base_commit: ev.base_commit.clone(),
            reference_commit: ev.reference_commit.clone(),
            base_probe: None,
            reference_probe: None,
        });
    }
    let (Some(ref base_ref), Some(ref ref_commit)) = (&ev.base_commit, &ev.reference_commit) else {
        return Ok(ValidationResult {
            id: ev.id.clone(),
            valid: false,
            skipped: None,
            error: Some("validate requires both base_commit and reference_commit".to_string()),
            base_commit: ev.base_commit.clone(),
            reference_commit: ev.reference_commit.clone(),
            base_probe: None,
            reference_probe: None,
        });
    };

    let tmp = tempfile::Builder::new()
        .prefix(&format!("lf-eval-validate-{}-", ev.id))
        .tempdir()?;
    let base_checkout = tmp.path().join("base");
    clone_at_ref(repo, &base_checkout, base_ref)?;
    attach_caches(repo, &base_checkout, ev)?;
    let base_probe = run_holdout_probe(ev, &base_checkout, None)?;

    let ref_checkout = tmp.path().join("reference");
    clone_at_ref(repo, &ref_checkout, ref_commit)?;
    attach_caches(repo, &ref_checkout, ev)?;
    let ref_probe = run_holdout_probe(ev, &ref_checkout, None)?;

    let base_score = base_probe.score.unwrap_or(0.0);
    let ref_score = ref_probe.score.unwrap_or(0.0);
    let (base_failed, ref_passed) = match ev.scale {
        EvalScale::Unit => (base_score < 1.0, ref_score >= 1.0),
        EvalScale::Unbounded => (true, ref_score > base_score),
    };
    let compiled = base_probe
        .checks
        .get("compiled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let baseline_ok = base_probe
        .checks
        .get("baseline_ok")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let valid = base_failed && ref_passed && compiled && baseline_ok;

    Ok(ValidationResult {
        id: ev.id.clone(),
        valid,
        skipped: None,
        error: None,
        base_commit: Some(base_ref.clone()),
        reference_commit: Some(ref_commit.clone()),
        base_probe: Some(base_probe),
        reference_probe: Some(ref_probe),
    })
}

fn read_lf_home_telemetry(lf_home: &Path) -> (Option<f64>, Option<usize>) {
    let db = lf_home.join("history.db");
    if !db.is_file() {
        return (None, None);
    }
    let Ok(conn) = rusqlite::Connection::open_with_flags(
        &db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return (None, None);
    };
    let mut stmt = match conn.prepare("SELECT cost_usd FROM turns") {
        Ok(s) => s,
        Err(_) => return (None, None),
    };
    let rows = match stmt.query_map([], |r| r.get::<_, Option<f64>>(0)) {
        Ok(r) => r,
        Err(_) => return (None, None),
    };
    let mut turns = 0usize;
    let mut total_cost = 0.0f64;
    let mut has_cost = false;
    for cost in rows.flatten() {
        turns += 1;
        if let Some(c) = cost {
            total_cost += c;
            has_cost = true;
        }
    }
    let cost = has_cost.then(|| (total_cost * 10_000.0).round() / 10_000.0);
    (cost, (turns > 0).then_some(turns))
}

pub(super) fn run_with_timeout(
    cmd: &mut Command,
    timeout: Duration,
    stdout_path: &Path,
    stderr_path: &Path,
) -> Result<String> {
    let stdout_file = fs::File::create(stdout_path)?;
    let stderr_file = fs::File::create(stderr_path)?;
    cmd.stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file));
    let mut child = cmd.spawn().context("spawn lf eval task")?;
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status
                .code()
                .map(|c| c.to_string())
                .unwrap_or_else(|| "signal".to_string()));
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Ok("timeout".to_string());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn resolve_default_graph(checkout: &Path, config: &Config) -> String {
    if let Some(g) = config.settings.get("graph").and_then(|v| v.as_str()) {
        if !g.trim().is_empty() {
            return g.trim().to_string();
        }
    }
    let cfg_path = checkout.join(".lf/config.yaml");
    if let Ok(text) = fs::read_to_string(&cfg_path) {
        if let Ok(YamlValue::Mapping(map)) = serde_yaml_ng::from_str::<YamlValue>(&text) {
            if let Some(g) = map
                .get(YamlValue::String("graph".to_string()))
                .and_then(|v| v.as_str())
            {
                if !g.trim().is_empty() {
                    return g.trim().to_string();
                }
            }
        }
    }
    "code".to_string()
}

pub fn run_replicate(
    experiment: &Experiment,
    repo: &Path,
    ev: &Eval,
    config: &Config,
    rep: usize,
    out_root: &Path,
) -> Result<ReplicateResult> {
    let effective = merge_configs(
        &[
            ev.base_config.as_ref(),
            experiment.base_config.as_ref(),
            Some(config),
        ],
        Some(&config.name),
    )?;
    let run_dir = out_root
        .join(&ev.id)
        .join(format!("{}_r{rep}", config.name));
    let (checkout, lf_home, start_sha) = stage_sandbox(repo, ev, &effective, &run_dir)?;
    let memory_bodies = load_memory_bodies(&effective)?;
    let (mem_count, mem_bytes) = seed_lf_memory(&checkout, &lf_home, &effective, &memory_bodies)?;

    let lf_bin = resolve_lf_bin(effective.lf_bin.as_deref());
    let home_str = lf_home.to_string_lossy().into_owned();
    let timeout_secs = effective
        .timeout_seconds
        .or(ev.timeout_seconds)
        .unwrap_or(600);
    let target_label = match effective.skill.as_deref() {
        Some(skill) => format!("skill:{skill}"),
        None => format!("graph:{}", resolve_default_graph(&checkout, &effective)),
    };

    let mut checkpoints = Vec::new();
    let mut total_wall = 0.0f64;
    let mut final_exit = "0".to_string();

    for (idx, prompt_path) in ev.prompts.iter().enumerate() {
        let cp_num = idx + 1;
        let prompt_text = fs::read_to_string(prompt_path)?;
        let transcript = run_dir.join(format!("transcript_cp{cp_num}.jsonl"));
        let stderr_log = run_dir.join(format!("stderr_cp{cp_num}.log"));

        let mut cmd = Command::new(&lf_bin);
        cmd.arg("-b").current_dir(&checkout);
        if let Some(ref wave) = effective.wave {
            cmd.args(["--work", wave]);
        }
        let mut settings = serde_yaml_ng::Value::Mapping(Default::default());
        for (key, value) in &effective.settings {
            let typed = loopflow_execution::config::keys::typed_key(key);
            loopflow_execution::config::settings::insert(
                &mut settings,
                &typed.split('.').collect::<Vec<_>>(),
                value.clone(),
            );
        }
        let settings = serde_yaml_ng::to_string(&settings)?;
        if let Some(skill) = target_label.strip_prefix("skill:") {
            cmd.args(loopflow_execution::engine::graph::run_argv(
                loopflow_execution::definition::DefinitionKind::Skill,
                skill,
                Some(&prompt_text),
            ));
        } else if let Some(graph) = target_label.strip_prefix("graph:") {
            cmd.args(loopflow_execution::engine::graph::run_argv(
                loopflow_execution::definition::DefinitionKind::Graph,
                graph,
                Some(&prompt_text),
            ));
        }
        clean_command(
            &mut cmd,
            &[("LF_HOME", &home_str), ("LF_SETTINGS", &settings)],
        );

        let started = Instant::now();
        let exit_code = run_with_timeout(
            &mut cmd,
            Duration::from_secs(timeout_secs),
            &transcript,
            &stderr_log,
        )?;
        let elapsed = (started.elapsed().as_secs_f64() * 100.0).round() / 100.0;
        total_wall += elapsed;
        final_exit = exit_code.clone();

        let mut extra_ignore = ev.cache_paths.clone();
        extra_ignore.extend(ev.symlink_paths.iter().cloned());
        let cp_diff = capture_clean_diff(&checkout, &start_sha, &extra_ignore)?;
        let cp_slop = compute_slop_metrics(&cp_diff);
        let cp_probe = if ev.prompts.len() > 1 {
            Some(run_holdout_probe(ev, &checkout, Some(cp_num))?)
        } else {
            None
        };
        checkpoints.push(CheckpointRecord {
            checkpoint: cp_num,
            exit_code,
            wall_seconds: elapsed,
            slop: cp_slop,
            probes: cp_probe,
        });

        if cp_num < ev.prompts.len() {
            git(&checkout, &["add", "-A"])?;
            git(
                &checkout,
                &[
                    "-c",
                    "user.name=eval",
                    "-c",
                    "user.email=eval@localhost",
                    "commit",
                    "--quiet",
                    "--allow-empty",
                    "--message",
                    &format!("checkpoint {cp_num}"),
                ],
            )?;
        }
    }

    let mut extra_ignore = ev.cache_paths.clone();
    extra_ignore.extend(ev.symlink_paths.iter().cloned());
    let diff_text = capture_clean_diff(&checkout, &start_sha, &extra_ignore)?;
    fs::write(run_dir.join("diff.patch"), &diff_text)?;
    let slop = compute_slop_metrics(&diff_text);
    let probes = run_holdout_probe(ev, &checkout, None)?;
    let (cost_usd, num_turns) = read_lf_home_telemetry(&lf_home);

    let result = ReplicateResult {
        experiment: experiment.name.clone(),
        eval: ev.id.clone(),
        target: target_label,
        judge: ev.judge.clone(),
        config: config.name.clone(),
        wave: effective.wave.clone(),
        memory_entries_seeded: mem_count,
        memory_bytes_seeded: mem_bytes,
        rep,
        start_sha,
        exit_code: final_exit.clone(),
        wall_seconds: (total_wall * 100.0).round() / 100.0,
        cost_usd,
        num_turns,
        slop: slop.clone(),
        probes: probes.clone(),
        checkpoints,
    };
    fs::write(
        run_dir.join("result.json"),
        serde_json::to_string_pretty(&result)? + "\n",
    )?;
    let probe_str = probes
        .score
        .map(|s| format!("{s:.3}"))
        .unwrap_or_else(|| "n/a".to_string());
    let cost_str = cost_usd
        .map(|c| format!("${c:.3}"))
        .unwrap_or_else(|| "n/a".to_string());
    println!(
        "[{}][{} r{}] exit={} time={:.1}s probe={} net_loc={:+} cost={}",
        ev.id, config.name, rep, final_exit, total_wall, probe_str, slop.net_lines, cost_str
    );
    Ok(result)
}

pub fn reprobe_replicate(
    ev: &Eval,
    run_dir: &Path,
    experiment_name: &str,
    config_name: &str,
    rep: usize,
) -> Result<()> {
    let checkout = run_dir.join("repo");
    let lf_home = run_dir.join("lf_home");
    let result_path = run_dir.join("result.json");
    let mut prior: ReplicateResult = serde_json::from_str(&fs::read_to_string(&result_path)?)?;

    let mut extra_ignore = ev.cache_paths.clone();
    extra_ignore.extend(ev.symlink_paths.iter().cloned());
    let diff_text = capture_clean_diff(&checkout, &prior.start_sha, &extra_ignore)?;
    fs::write(run_dir.join("diff.patch"), &diff_text)?;
    let slop = compute_slop_metrics(&diff_text);
    let probes = run_holdout_probe(ev, &checkout, None)?;
    let (cost_usd, num_turns) = read_lf_home_telemetry(&lf_home);

    prior.experiment = experiment_name.to_string();
    prior.slop = slop.clone();
    prior.probes = probes.clone();
    if cost_usd.is_some() {
        prior.cost_usd = cost_usd;
    }
    if num_turns.is_some() {
        prior.num_turns = num_turns;
    }
    fs::write(&result_path, serde_json::to_string_pretty(&prior)? + "\n")?;
    let probe_str = probes
        .score
        .map(|s| format!("{s:.3}"))
        .unwrap_or_else(|| "n/a".to_string());
    println!(
        "[reprobe][{}][{} r{}] probe={} net_loc={:+}",
        ev.id, config_name, rep, probe_str, slop.net_lines
    );
    Ok(())
}
