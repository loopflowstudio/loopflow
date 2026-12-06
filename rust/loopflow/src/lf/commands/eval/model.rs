//! Core data model, repo-local discovery, config merging, and run manifests for `lf eval`.
//!
//! Three concepts:
//! - `Eval` (`.lf/evals/<id>/eval.yaml`): problem prompt(s), starting state (`base_commit`),
//!   and scoring (`holdout/` + `probe_cmd`, `scale`, optional `judge`). Never specifies how to solve it.
//! - `Config`: Loopflow configuration (`settings`, `overlay_files`, optional `skill`, `wave`/memory).
//!   Varies how problems get solved — including `settings.graph` — and maps 1:1 to `lf eval apply`.
//! - `Experiment` (`.lf/evals/experiments/<name>.yaml`): named eval IDs × candidate Configs + `WinRule`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use serde_yaml_ng::{Mapping, Value as YamlValue};
use sha2::{Digest, Sha256};

const IGNORED_DOT_LF_PREFIXES: &[&str] = &[
    ".lf/evals",
    ".lf/prompts",
    ".lf/scratch",
    ".lf/tmp",
    ".lf/eval-runs",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EvalScale {
    /// Continuous `[0.0, 1.0]`, where `1.0` is best.
    Unit,
    /// Continuous `[0.0, inf)`, where higher is always better.
    Unbounded,
}

impl EvalScale {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "unit" => Ok(Self::Unit),
            "unbounded" => Ok(Self::Unbounded),
            other => bail!("unsupported scale {other:?} (use 'unit' or 'unbounded')"),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Unit => "unit",
            Self::Unbounded => "unbounded",
        }
    }
}

/// Repo-wide eval environment defaults loaded from `.lf/evals/defaults.yaml`.
#[derive(Debug, Clone, Default)]
pub struct EvalDefaults {
    pub cache_paths: Vec<String>,
    pub symlink_paths: Vec<String>,
    pub setup_cmd: Option<String>,
    pub timeout_seconds: Option<u64>,
    pub base_config: Option<Config>,
}

/// One reusable eval: problem prompt(s) + starting state + scoring.
#[derive(Debug, Clone)]
pub struct Eval {
    pub id: String,
    pub root: PathBuf,
    pub prompts: Vec<PathBuf>,
    pub base_commit: Option<String>,
    pub reference_commit: Option<String>,
    pub holdout_dir: Option<PathBuf>,
    pub probe_cmd: Option<String>,
    pub scale: EvalScale,
    pub judge: Option<String>,
    pub judge_weight: f64,
    pub cache_paths: Vec<String>,
    pub symlink_paths: Vec<String>,
    pub setup_cmd: Option<String>,
    pub timeout_seconds: Option<u64>,
    pub base_config: Option<Config>,
}

/// One Loopflow configuration to evaluate and optionally install if it wins.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub name: String,
    pub root: PathBuf,
    pub skill: Option<String>,
    pub settings: BTreeMap<String, YamlValue>,
    pub overlay_files: BTreeMap<String, String>,
    pub wave: Option<String>,
    pub memory_file: Option<String>,
    pub memory_entries: Vec<String>,
    pub timeout_seconds: Option<u64>,
    pub lf_bin: Option<String>,
}

impl Config {
    pub fn empty(name: impl Into<String>, root: PathBuf) -> Self {
        Self {
            name: name.into(),
            root,
            skill: None,
            settings: BTreeMap::new(),
            overlay_files: BTreeMap::new(),
            wave: None,
            memory_file: None,
            memory_entries: Vec::new(),
            timeout_seconds: None,
            lf_bin: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WinRule {
    pub baseline: Option<String>,
    pub min_median_delta: f64,
    pub max_eval_regression: f64,
    pub max_cost_ratio: Option<f64>,
}

impl WinRule {
    pub fn default_rule() -> Self {
        Self {
            baseline: None,
            min_median_delta: 0.02,
            max_eval_regression: 0.01,
            max_cost_ratio: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Experiment {
    pub name: String,
    pub root: PathBuf,
    pub source_path: Option<PathBuf>,
    pub evals: Vec<Eval>,
    pub configs: Vec<Config>,
    pub base_config: Option<Config>,
    pub replicates: usize,
    pub judge_agent: Option<String>,
    pub win_rule: WinRule,
}

/// Saved in `<run_dir>/run.json` so `report`, `reprobe`, `grade`, and `apply`
/// need only a run ID (or nothing for latest).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunManifest {
    pub run_id: String,
    pub created_at_unix: u64,
    pub repo: PathBuf,
    pub name: String,
    pub mode: String,
    pub experiment_path: Option<PathBuf>,
    pub eval_paths: Vec<PathBuf>,
    pub configs: Vec<Config>,
    pub base_config: Option<Config>,
    pub replicates: usize,
    pub judge_agent: Option<String>,
    pub win_rule: WinRule,
}

#[derive(Debug, Deserialize)]
struct RawEvalDefaults {
    cache_paths: Option<Vec<String>>,
    symlink_paths: Option<Vec<String>>,
    setup_cmd: Option<String>,
    timeout_seconds: Option<u64>,
    base_config: Option<YamlValue>,
}

#[derive(Debug, Deserialize)]
struct RawEval {
    id: Option<String>,
    prompt: Option<String>,
    checkpoints: Option<Vec<String>>,
    base_commit: Option<String>,
    reference_commit: Option<String>,
    holdout_dir: Option<String>,
    probe_cmd: Option<String>,
    scale: Option<String>,
    judge: Option<YamlValue>,
    judge_weight: Option<f64>,
    cache_paths: Option<Vec<String>>,
    symlink_paths: Option<Vec<String>>,
    setup_cmd: Option<String>,
    timeout_seconds: Option<u64>,
    base_config: Option<YamlValue>,
}

#[derive(Debug, Deserialize)]
struct RawConfig {
    name: Option<String>,
    skill: Option<String>,
    settings: Option<BTreeMap<String, YamlValue>>,
    overlay_files: Option<BTreeMap<String, String>>,
    wave: Option<String>,
    memory_file: Option<String>,
    memory_entries: Option<Vec<String>>,
    timeout_seconds: Option<u64>,
    lf_bin: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawWinRule {
    baseline: Option<String>,
    min_median_delta: Option<f64>,
    max_eval_regression: Option<f64>,
    max_cost_ratio: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct RawExperiment {
    name: Option<String>,
    evals: Option<Vec<String>>,
    configs: Option<Vec<YamlValue>>,
    base_config: Option<YamlValue>,
    replicates: Option<usize>,
    judge_agent: Option<String>,
    win_rule: Option<RawWinRule>,
}

pub fn evals_dir(repo: &Path) -> PathBuf {
    repo.join(".lf/evals")
}

pub fn experiments_dir(repo: &Path) -> PathBuf {
    repo.join(".lf/evals/experiments")
}

pub fn resolve_path(base: &Path, raw: &str) -> PathBuf {
    let p = Path::new(raw);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    }
}

pub fn read_path_or_inline(base: &Path, source_or_text: &str) -> Result<String> {
    if !source_or_text.contains('\n') {
        let candidate = resolve_path(base, source_or_text);
        if candidate.is_file() {
            return fs::read_to_string(&candidate)
                .with_context(|| format!("read {}", candidate.display()));
        }
    }
    Ok(source_or_text.to_string())
}

pub fn load_eval_defaults(repo: &Path) -> Result<EvalDefaults> {
    let path = evals_dir(repo).join("defaults.yaml");
    if !path.is_file() {
        return Ok(EvalDefaults::default());
    }
    let content = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let raw: RawEvalDefaults =
        serde_yaml_ng::from_str(&content).with_context(|| format!("parse {}", path.display()))?;
    let base = path.parent().expect("defaults.yaml has parent");
    let base_config = match raw.base_config {
        Some(val) => Some(load_config_value(&val, base, Some("defaults:base"))?),
        None => None,
    };
    Ok(EvalDefaults {
        cache_paths: raw.cache_paths.unwrap_or_default(),
        symlink_paths: raw.symlink_paths.unwrap_or_default(),
        setup_cmd: raw.setup_cmd,
        timeout_seconds: raw.timeout_seconds,
        base_config,
    })
}

fn parse_optional_judge(raw: Option<&YamlValue>, scale: EvalScale) -> Option<String> {
    match raw {
        None => match scale {
            EvalScale::Unit => Some("eval-judge".to_string()),
            EvalScale::Unbounded => None,
        },
        Some(YamlValue::Null) => None,
        Some(YamlValue::Bool(false)) => None,
        Some(YamlValue::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Some(other) => serde_yaml_ng::to_string(other)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
    }
}

pub fn load_eval(path: &Path, defaults: Option<&EvalDefaults>) -> Result<Eval> {
    let canonical =
        fs::canonicalize(path).with_context(|| format!("resolve {}", path.display()))?;
    let eval_file = if canonical.is_dir() {
        canonical.join("eval.yaml")
    } else {
        canonical
    };
    if !eval_file.is_file() {
        bail!("eval file not found: {}", eval_file.display());
    }
    let base = eval_file
        .parent()
        .expect("eval.yaml always has a parent directory")
        .to_path_buf();
    let content =
        fs::read_to_string(&eval_file).with_context(|| format!("read {}", eval_file.display()))?;
    let raw: RawEval = serde_yaml_ng::from_str(&content)
        .with_context(|| format!("parse {}", eval_file.display()))?;

    let prompts: Vec<PathBuf> = if let Some(checkpoints) = raw.checkpoints {
        checkpoints.iter().map(|p| resolve_path(&base, p)).collect()
    } else {
        let rel = raw.prompt.as_deref().unwrap_or("prompt.md");
        vec![resolve_path(&base, rel)]
    };
    if prompts.is_empty() || prompts.iter().any(|p| !p.is_file()) {
        bail!(
            "eval {} references missing prompt file(s): {:?}",
            eval_file.display(),
            prompts
        );
    }

    let holdout_dir = match raw.holdout_dir {
        Some(ref rel) => Some(resolve_path(&base, rel)),
        None => {
            let default_dir = base.join("holdout");
            default_dir.is_dir().then_some(default_dir)
        }
    };

    let id = raw.id.unwrap_or_else(|| {
        base.file_name()
            .expect("eval directory has name")
            .to_string_lossy()
            .into_owned()
    });
    let scale = match raw.scale.as_deref() {
        Some(s) => EvalScale::parse(s)?,
        None => EvalScale::Unit,
    };
    let judge = parse_optional_judge(raw.judge.as_ref(), scale);
    let judge_weight = raw.judge_weight.unwrap_or(0.3).clamp(0.0, 1.0);

    let eval_base_cfg = match raw.base_config {
        Some(val) => Some(load_config_value(&val, &base, Some(&format!("{id}:base")))?),
        None => None,
    };
    let base_config = match (defaults.and_then(|d| d.base_config.as_ref()), eval_base_cfg) {
        (Some(d), Some(e)) => Some(merge_configs(
            &[Some(d), Some(&e)],
            Some(&format!("{id}:base")),
        )?),
        (Some(d), None) => Some(d.clone()),
        (None, Some(e)) => Some(e),
        (None, None) => None,
    };

    let cache_paths = raw
        .cache_paths
        .unwrap_or_else(|| defaults.map(|d| d.cache_paths.clone()).unwrap_or_default());
    let symlink_paths = raw.symlink_paths.unwrap_or_else(|| {
        defaults
            .map(|d| d.symlink_paths.clone())
            .unwrap_or_default()
    });
    let setup_cmd = raw
        .setup_cmd
        .or_else(|| defaults.and_then(|d| d.setup_cmd.clone()));
    let timeout_seconds = raw
        .timeout_seconds
        .or_else(|| defaults.and_then(|d| d.timeout_seconds));

    Ok(Eval {
        id,
        root: base,
        prompts,
        base_commit: raw.base_commit,
        reference_commit: raw.reference_commit,
        holdout_dir,
        probe_cmd: raw.probe_cmd,
        scale,
        judge,
        judge_weight,
        cache_paths,
        symlink_paths,
        setup_cmd,
        timeout_seconds,
        base_config,
    })
}

pub fn discover_evals(paths: &[PathBuf], defaults: Option<&EvalDefaults>) -> Result<Vec<Eval>> {
    let mut found = Vec::new();
    let mut seen = BTreeSet::new();
    for path in paths {
        let resolved =
            fs::canonicalize(path).with_context(|| format!("resolve {}", path.display()))?;
        let mut candidates = Vec::new();
        if resolved.is_file() {
            candidates.push(resolved);
        } else if resolved.join("eval.yaml").is_file() {
            candidates.push(resolved.join("eval.yaml"));
        } else if resolved.is_dir() {
            let mut entries: Vec<PathBuf> = fs::read_dir(&resolved)
                .with_context(|| format!("read directory {}", resolved.display()))?
                .filter_map(|e| e.ok().map(|entry| entry.path()))
                .filter(|p| p.is_dir() && p.join("eval.yaml").is_file())
                .map(|p| p.join("eval.yaml"))
                .collect();
            entries.sort();
            candidates.extend(entries);
        }
        for eval_file in candidates {
            let ev = load_eval(&eval_file, defaults)?;
            if !seen.insert(ev.id.clone()) {
                bail!("duplicate eval id: {}", ev.id);
            }
            found.push(ev);
        }
    }
    Ok(found)
}

pub fn discover_all_evals(repo: &Path) -> Result<Vec<Eval>> {
    let dir = evals_dir(repo);
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let defaults = load_eval_defaults(repo)?;
    discover_evals(&[dir], Some(&defaults))
}

pub fn discover_all_experiments(repo: &Path) -> Result<Vec<PathBuf>> {
    let dir = experiments_dir(repo);
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut paths: Vec<PathBuf> = fs::read_dir(&dir)
        .with_context(|| format!("read {}", dir.display()))?
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|p| {
            p.is_file()
                && matches!(
                    p.extension().and_then(|e| e.to_str()),
                    Some("yaml") | Some("yml")
                )
        })
        .collect();
    paths.sort();
    Ok(paths)
}

pub fn resolve_experiment_path(repo: &Path, target: &str) -> Option<PathBuf> {
    let direct = Path::new(target);
    if direct.is_file() {
        return fs::canonicalize(direct).ok();
    }
    let exp_dir = experiments_dir(repo);
    for ext in ["yaml", "yml"] {
        let candidate = exp_dir.join(format!("{target}.{ext}"));
        if candidate.is_file() {
            return fs::canonicalize(candidate).ok();
        }
    }
    let exact = exp_dir.join(target);
    if exact.is_file() {
        return fs::canonicalize(exact).ok();
    }
    None
}

pub fn resolve_eval_spec(
    repo: &Path,
    base: &Path,
    spec: &str,
    defaults: Option<&EvalDefaults>,
) -> Result<Vec<Eval>> {
    if spec == "all" || spec == "*" {
        return discover_all_evals(repo);
    }
    let by_id = evals_dir(repo).join(spec);
    if by_id.join("eval.yaml").is_file() {
        return Ok(vec![load_eval(&by_id, defaults)?]);
    }
    let relative = resolve_path(base, spec);
    if relative.exists() {
        return discover_evals(&[relative], defaults);
    }
    let from_repo = resolve_path(repo, spec);
    if from_repo.exists() {
        return discover_evals(&[from_repo], defaults);
    }
    bail!(
        "eval {spec:?} not found (expected an ID in {} or a valid path)",
        evals_dir(repo).display()
    );
}

pub fn load_config_value(
    val: &YamlValue,
    base: &Path,
    default_name: Option<&str>,
) -> Result<Config> {
    if let Some(rel) = val.as_str() {
        let cfg_path = resolve_path(base, rel);
        let canonical = fs::canonicalize(&cfg_path)
            .with_context(|| format!("config file not found: {}", cfg_path.display()))?;
        let text = fs::read_to_string(&canonical)
            .with_context(|| format!("read {}", canonical.display()))?;
        let parsed: YamlValue = serde_yaml_ng::from_str(&text)
            .with_context(|| format!("parse {}", canonical.display()))?;
        let stem = canonical
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned());
        let parent = canonical
            .parent()
            .expect("config file has parent")
            .to_path_buf();
        return load_config_value(&parsed, &parent, stem.as_deref().or(default_name));
    }

    let raw: RawConfig = serde_yaml_ng::from_value(val.clone()).context("parse config")?;
    let name = raw
        .name
        .or_else(|| default_name.map(str::to_string))
        .unwrap_or_default();
    if name.is_empty() {
        bail!("config requires a 'name'");
    }
    Ok(Config {
        name,
        root: base.to_path_buf(),
        skill: raw.skill,
        settings: raw.settings.unwrap_or_default(),
        overlay_files: raw.overlay_files.unwrap_or_default(),
        wave: raw.wave,
        memory_file: raw.memory_file,
        memory_entries: raw.memory_entries.unwrap_or_default(),
        timeout_seconds: raw.timeout_seconds,
        lf_bin: raw.lf_bin,
    })
}

pub fn validate_homogeneous_scales(evals: &[Eval], exp_name: &str) -> Result<()> {
    let mut scales = BTreeSet::new();
    for ev in evals {
        scales.insert(ev.scale.as_str());
    }
    if scales.len() > 1 {
        bail!(
            "experiment {exp_name:?} mixes eval scales ({}); keep unit and unbounded evals in separate experiments",
            scales.into_iter().collect::<Vec<_>>().join(", ")
        );
    }
    Ok(())
}

pub fn load_experiment(path: &Path, repo: &Path) -> Result<Experiment> {
    let exp_path = fs::canonicalize(path).with_context(|| format!("resolve {}", path.display()))?;
    let base = exp_path
        .parent()
        .expect("experiment file has parent")
        .to_path_buf();
    let content =
        fs::read_to_string(&exp_path).with_context(|| format!("read {}", exp_path.display()))?;
    let raw: RawExperiment = serde_yaml_ng::from_str(&content)
        .with_context(|| format!("parse {}", exp_path.display()))?;

    let defaults = load_eval_defaults(repo)?;
    let mut evals = Vec::new();
    let mut seen = BTreeSet::new();
    for spec in raw.evals.unwrap_or_default() {
        for ev in resolve_eval_spec(repo, &base, &spec, Some(&defaults))? {
            if !seen.insert(ev.id.clone()) {
                bail!("duplicate eval id: {}", ev.id);
            }
            evals.push(ev);
        }
    }
    if evals.is_empty() {
        bail!("experiment {} resolved zero evals", exp_path.display());
    }

    let raw_configs = raw.configs.unwrap_or_default();
    if raw_configs.is_empty() {
        bail!(
            "experiment {} requires at least one config",
            exp_path.display()
        );
    }
    let mut configs = Vec::with_capacity(raw_configs.len());
    for item in &raw_configs {
        configs.push(load_config_value(item, &base, None)?);
    }

    let name = raw.name.unwrap_or_else(|| {
        exp_path
            .file_stem()
            .expect("experiment file has stem")
            .to_string_lossy()
            .into_owned()
    });
    validate_homogeneous_scales(&evals, &name)?;

    let base_config = match raw.base_config {
        Some(val) => Some(load_config_value(
            &val,
            &base,
            Some(&format!("{name}:base")),
        )?),
        None => None,
    };

    let win = raw.win_rule;
    let win_rule = WinRule {
        baseline: win.as_ref().and_then(|w| w.baseline.clone()),
        min_median_delta: win
            .as_ref()
            .and_then(|w| w.min_median_delta)
            .unwrap_or(0.02),
        max_eval_regression: win
            .as_ref()
            .and_then(|w| w.max_eval_regression)
            .unwrap_or(0.01),
        max_cost_ratio: win.as_ref().and_then(|w| w.max_cost_ratio),
    };

    Ok(Experiment {
        name,
        root: base,
        source_path: Some(exp_path),
        evals,
        configs,
        base_config,
        replicates: raw.replicates.unwrap_or(3),
        judge_agent: raw.judge_agent,
        win_rule,
    })
}

/// Merge Config layers in precedence order (later layers win).
/// Eagerly resolves relative paths against each layer's root.
pub fn merge_configs(layers: &[Option<&Config>], name: Option<&str>) -> Result<Config> {
    let present: Vec<&Config> = layers.iter().filter_map(|c| *c).collect();
    let Some(last) = present.last() else {
        bail!("merge_configs requires at least one Config");
    };

    let mut settings = BTreeMap::new();
    let mut overlay_files = BTreeMap::new();
    let mut memory_entries = Vec::new();
    let mut skill = None;
    let mut wave = None;
    let mut memory_file = None;
    let mut timeout_seconds = None;
    let mut lf_bin = None;

    for cfg in &present {
        for (k, v) in &cfg.settings {
            settings.insert(k.clone(), v.clone());
        }
        // Selecting a graph at a higher layer clears an inherited single-skill target
        // unless this layer also explicitly names a skill.
        if cfg.skill.is_some() {
            skill = cfg.skill.clone();
        } else if cfg.settings.contains_key("graph") {
            skill = None;
        }
        for (rel, src) in &cfg.overlay_files {
            overlay_files.insert(rel.clone(), read_path_or_inline(&cfg.root, src)?);
        }
        if cfg.wave.is_some() {
            wave = cfg.wave.clone();
        }
        if let Some(ref mf) = cfg.memory_file {
            memory_file = Some(resolve_path(&cfg.root, mf).to_string_lossy().into_owned());
        }
        memory_entries.extend(cfg.memory_entries.iter().cloned());
        if cfg.timeout_seconds.is_some() {
            timeout_seconds = cfg.timeout_seconds;
        }
        if cfg.lf_bin.is_some() {
            lf_bin = cfg.lf_bin.clone();
        }
    }

    Ok(Config {
        name: name
            .map(str::to_string)
            .unwrap_or_else(|| last.name.clone()),
        root: last.root.clone(),
        skill,
        settings,
        overlay_files,
        wave,
        memory_file,
        memory_entries,
        timeout_seconds,
        lf_bin,
    })
}

pub fn parse_cli_setting(raw: &str) -> Result<(String, YamlValue)> {
    let Some((key, val)) = raw.split_once('=') else {
        bail!("invalid --setting {raw:?} (expected KEY=YAML)");
    };
    let key = key.trim();
    if key.is_empty() {
        bail!("empty key in --setting {raw:?}");
    }
    let parsed: YamlValue =
        serde_yaml_ng::from_str(val).unwrap_or_else(|_| YamlValue::String(val.to_string()));
    Ok((key.to_string(), parsed))
}

fn is_ignored_dot_lf(rel: &str) -> bool {
    IGNORED_DOT_LF_PREFIXES
        .iter()
        .any(|prefix| rel == *prefix || rel.starts_with(&format!("{prefix}/")))
}

fn collect_working_dot_lf_files(repo: &Path) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    let dot_lf = repo.join(".lf");
    if !dot_lf.is_dir() {
        return Ok(out);
    }
    let mut stack = vec![dot_lf];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            let rel = path
                .strip_prefix(repo)
                .expect("path inside repo")
                .to_string_lossy()
                .replace('\\', "/");
            if is_ignored_dot_lf(&rel) {
                continue;
            }
            let ty = entry.file_type()?;
            if ty.is_dir() {
                stack.push(path);
            } else if ty.is_file() {
                if let Ok(text) = fs::read_to_string(&path) {
                    out.insert(rel, text);
                }
            }
        }
    }
    Ok(out)
}

fn collect_ref_dot_lf_files(repo: &Path, git_ref: &str) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    let list = Command::new("git")
        .args(["ls-tree", "-r", "--name-only", git_ref, "--", ".lf"])
        .current_dir(repo)
        .stdin(Stdio::null())
        .output()
        .context("git ls-tree .lf")?;
    if !list.status.success() {
        bail!(
            "cannot read .lf/ at ref {git_ref:?}: {}",
            String::from_utf8_lossy(&list.stderr).trim()
        );
    }
    for rel in String::from_utf8_lossy(&list.stdout).lines() {
        let rel = rel.trim();
        if rel.is_empty() || is_ignored_dot_lf(rel) {
            continue;
        }
        let spec = format!("{git_ref}:{rel}");
        let blob = Command::new("git")
            .args(["show", &spec])
            .current_dir(repo)
            .stdin(Stdio::null())
            .output()
            .with_context(|| format!("git show {spec}"))?;
        if blob.status.success() {
            if let Ok(text) = String::from_utf8(blob.stdout) {
                out.insert(rel.to_string(), text);
            }
        }
    }
    Ok(out)
}

/// Build two synthetic Configs comparing `<base_ref>`'s `.lf/` files against the
/// current working tree's `.lf/` files (e.g. `lf eval run delve_hang --vs main`).
pub fn build_vs_configs(repo: &Path, base_ref: &str) -> Result<Vec<Config>> {
    let mut base_cfg = Config::empty(base_ref, repo.to_path_buf());
    base_cfg.overlay_files = collect_ref_dot_lf_files(repo, base_ref)?;

    let mut head_cfg = Config::empty("working-tree", repo.to_path_buf());
    head_cfg.overlay_files = collect_working_dot_lf_files(repo)?;

    Ok(vec![base_cfg, head_cfg])
}

/// Build one Config reflecting the current working tree's `.lf/` files.
pub fn build_working_tree_config(repo: &Path, name: &str) -> Result<Config> {
    let mut cfg = Config::empty(name, repo.to_path_buf());
    cfg.overlay_files = collect_working_dot_lf_files(repo)?;
    Ok(cfg)
}

fn deep_set_dotted(map: &mut Mapping, dotted: &str, value: YamlValue) {
    let parts: Vec<&str> = dotted.split('.').collect();
    let mut cur = map;
    for part in &parts[..parts.len() - 1] {
        let key = YamlValue::String((*part).to_string());
        let entry = cur
            .entry(key)
            .or_insert_with(|| YamlValue::Mapping(Mapping::new()));
        if !entry.is_mapping() {
            *entry = YamlValue::Mapping(Mapping::new());
        }
        cur = entry
            .as_mapping_mut()
            .expect("entry was just guaranteed to be a mapping");
    }
    let leaf = YamlValue::String(parts[parts.len() - 1].to_string());
    cur.insert(leaf, value);
}

/// Install a Config's settings and overlay files into `repo`.
pub fn apply_config_to_repo(config: &Config, repo: &Path) -> Result<Vec<String>> {
    let mut touched = Vec::new();

    for (rel, src) in &config.overlay_files {
        let dst = repo.join(rel);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&dst, read_path_or_inline(&config.root, src)?)?;
        touched.push(rel.clone());
    }

    if !config.settings.is_empty() {
        let cfg_rel = ".lf/config.yaml";
        let cfg_path = repo.join(cfg_rel);
        if let Some(parent) = cfg_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut root_map = if cfg_path.is_file() {
            let text = fs::read_to_string(&cfg_path)?;
            match serde_yaml_ng::from_str::<YamlValue>(&text)? {
                YamlValue::Mapping(m) => m,
                _ => Mapping::new(),
            }
        } else {
            Mapping::new()
        };
        for (k, v) in &config.settings {
            deep_set_dotted(&mut root_map, k, v.clone());
        }
        let rendered = serde_yaml_ng::to_string(&YamlValue::Mapping(root_map))?;
        fs::write(&cfg_path, rendered)?;
        if !touched.iter().any(|p| p == cfg_rel) {
            touched.push(cfg_rel.to_string());
        }
    }

    Ok(touched)
}

/// Resolve active memory entry bodies from `config.memory_file` and `config.memory_entries`.
pub fn load_memory_bodies(config: &Config) -> Result<Vec<String>> {
    let mut bodies = Vec::new();
    if let Some(ref mf) = config.memory_file {
        let path = resolve_path(&config.root, mf);
        if !path.is_file() {
            bail!(
                "config {:?} memory_file not found: {}",
                config.name,
                path.display()
            );
        }
        let raw_text = fs::read_to_string(&path)?;
        let parsed: JsonValue = if path.extension().and_then(|e| e.to_str()) == Some("json") {
            serde_json::from_str(&raw_text)?
        } else {
            let y: YamlValue = serde_yaml_ng::from_str(&raw_text)?;
            serde_json::to_value(y)?
        };
        let entries = parsed
            .get("entries")
            .and_then(|v| v.as_array())
            .or_else(|| parsed.as_array());
        if let Some(items) = entries {
            for entry in items {
                if let Some(s) = entry.as_str() {
                    if !s.trim().is_empty() {
                        bodies.push(s.to_string());
                    }
                    continue;
                }
                let Some(obj) = entry.as_object() else {
                    continue;
                };
                if obj.get("retired_at").is_some_and(|v| !v.is_null()) {
                    continue;
                }
                let Some(body) = obj.get("body").and_then(|v| v.as_str()) else {
                    continue;
                };
                if body.trim().is_empty() {
                    continue;
                }
                if let Some(ref wave) = config.wave {
                    let kind = obj
                        .get("owner")
                        .and_then(|o| o.get("kind"))
                        .and_then(|k| k.as_str());
                    let owner_name = obj.get("owner_name").and_then(|n| n.as_str());
                    if kind == Some("wave") && owner_name != Some(wave.as_str()) {
                        continue;
                    }
                    if kind == Some("task") {
                        continue;
                    }
                }
                bodies.push(body.to_string());
            }
        }
    }
    for entry in &config.memory_entries {
        if !entry.trim().is_empty() {
            bodies.push(entry.clone());
        }
    }
    Ok(bodies)
}

pub fn encode_setting_value(value: &YamlValue) -> Result<String> {
    match value {
        YamlValue::String(s) => Ok(s.clone()),
        other => Ok(serde_yaml_ng::to_string(other)?.trim().to_string()),
    }
}

pub fn lf_home_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("LF_HOME") {
        if !custom.trim().is_empty() {
            return PathBuf::from(custom);
        }
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".lf")
}

pub fn runs_root(repo: &Path) -> PathBuf {
    let canonical = fs::canonicalize(repo).unwrap_or_else(|_| repo.to_path_buf());
    let name = canonical
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repo".to_string());
    let mut hasher = Sha256::new();
    hasher.update(canonical.to_string_lossy().as_bytes());
    let digest = hasher.finalize();
    let short = format!(
        "{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3]
    );
    lf_home_dir()
        .join("eval-runs")
        .join(format!("{name}-{short}"))
}

fn sanitize_slug(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        "run".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn allocate_run_dir(
    repo: &Path,
    label: &str,
    explicit_out: Option<&Path>,
) -> Result<(String, PathBuf)> {
    let stamp = Utc::now().format("%Y%m%d-%H%M%S");
    let run_id = format!("{stamp}-{}", sanitize_slug(label));
    let dir = match explicit_out {
        Some(out) => out.to_path_buf(),
        None => runs_root(repo).join(&run_id),
    };
    fs::create_dir_all(&dir)?;
    Ok((run_id, dir))
}

pub fn resolve_run_dir(repo: &Path, run_arg: Option<&str>) -> Result<PathBuf> {
    if let Some(arg) = run_arg {
        let direct = PathBuf::from(arg);
        if direct.is_dir() {
            return fs::canonicalize(direct).context("resolve run directory");
        }
        let root = runs_root(repo);
        let exact = root.join(arg);
        if exact.is_dir() {
            return Ok(exact);
        }
        if root.is_dir() {
            let mut matches: Vec<PathBuf> = fs::read_dir(&root)?
                .filter_map(|e| e.ok().map(|entry| entry.path()))
                .filter(|p| {
                    p.is_dir()
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.contains(arg))
                })
                .collect();
            matches.sort();
            if matches.len() == 1 {
                return Ok(matches.remove(0));
            }
            if matches.len() > 1 {
                bail!("ambiguous run selector {arg:?} ({} matches)", matches.len());
            }
        }
        bail!("eval run {arg:?} not found under {}", root.display());
    }

    let root = runs_root(repo);
    if !root.is_dir() {
        bail!("no eval runs found under {}", root.display());
    }
    let mut runs: Vec<PathBuf> = fs::read_dir(&root)?
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|p| {
            p.is_dir() && (p.join("run.json").is_file() || p.join("scorecard.json").is_file())
        })
        .collect();
    runs.sort();
    runs.pop()
        .with_context(|| format!("no eval runs found under {}", root.display()))
}

pub fn write_run_manifest(run_dir: &Path, manifest: &RunManifest) -> Result<()> {
    fs::write(
        run_dir.join("run.json"),
        serde_json::to_string_pretty(manifest)? + "\n",
    )?;
    Ok(())
}

pub fn read_run_manifest(run_dir: &Path) -> Result<RunManifest> {
    let path = run_dir.join("run.json");
    let raw = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    serde_json::from_str(&raw).with_context(|| format!("parse {}", path.display()))
}

pub fn experiment_from_manifest(manifest: &RunManifest) -> Result<Experiment> {
    let defaults = load_eval_defaults(&manifest.repo)?;
    let mut evals = Vec::with_capacity(manifest.eval_paths.len());
    for p in &manifest.eval_paths {
        evals.push(load_eval(p, Some(&defaults))?);
    }
    Ok(Experiment {
        name: manifest.name.clone(),
        root: manifest.repo.clone(),
        source_path: manifest.experiment_path.clone(),
        evals,
        configs: manifest.configs.clone(),
        base_config: manifest.base_config.clone(),
        replicates: manifest.replicates,
        judge_agent: manifest.judge_agent.clone(),
        win_rule: manifest.win_rule.clone(),
    })
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
