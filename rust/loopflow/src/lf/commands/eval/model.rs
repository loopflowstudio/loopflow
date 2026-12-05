//! Core data model and YAML loaders for `lf eval`.
//!
//! Three concepts:
//! - `Eval`: Task (skill or `graph:<name>`, prompt(s), `base_commit`, optional `holdout`) + Judge skill + optional fixed `base_config`.
//! - `Config`: Loopflow configuration overlay (`settings`, `soul`, `overlay_files`, `wave`/memory, optional `task_override` or `lf_bin`).
//! - `Experiment`: Evals + candidate Configs + optional held-constant `base_config` + `WinRule`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use serde_yaml_ng::{Mapping, Value as YamlValue};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EvalScale {
    /// Continuous `[0.0, 1.0]`, where `1.0` is good.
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
}

/// One reusable eval: Task + Judge skill + optional fixed `base_config`.
#[derive(Debug, Clone)]
pub struct Eval {
    pub id: String,
    pub root: PathBuf,
    pub tier: String,
    pub task: String,
    pub judge: String,
    pub prompts: Vec<PathBuf>,
    pub base_commit: Option<String>,
    pub reference_commit: Option<String>,
    pub holdout_dir: Option<PathBuf>,
    pub probe_cmd: Option<String>,
    pub cache_paths: Vec<String>,
    pub symlink_paths: Vec<String>,
    pub setup_cmd: Option<String>,
    pub base_config: Option<Config>,
    pub scale: EvalScale,
}

/// One Loopflow configuration to test and optionally install if it wins.
#[derive(Debug, Clone)]
pub struct Config {
    pub name: String,
    pub root: PathBuf,
    pub lf_bin: Option<String>,
    pub agent: Option<String>,
    pub task_override: Option<String>,
    pub settings: BTreeMap<String, YamlValue>,
    pub soul: Option<String>,
    pub overlay_files: BTreeMap<String, String>,
    pub wave: Option<String>,
    pub memory_file: Option<String>,
    pub memory_entries: Vec<String>,
    pub timeout_seconds: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct WinRule {
    pub baseline: Option<String>,
    pub min_median_delta: f64,
    pub max_eval_regression: f64,
    pub max_cost_ratio: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct Experiment {
    pub name: String,
    pub root: PathBuf,
    pub evals: Vec<Eval>,
    pub configs: Vec<Config>,
    pub base_config: Option<Config>,
    pub replicates: usize,
    pub judge_agent: Option<String>,
    pub judge_lf_bin: Option<String>,
    pub win_rule: WinRule,
}

#[derive(Debug, Deserialize)]
struct RawEval {
    id: Option<String>,
    tier: Option<String>,
    task: Option<String>,
    judge: Option<String>,
    prompt: Option<String>,
    checkpoints: Option<Vec<String>>,
    base_commit: Option<String>,
    reference_commit: Option<String>,
    holdout_dir: Option<String>,
    probe_cmd: Option<String>,
    cache_paths: Option<Vec<String>>,
    symlink_paths: Option<Vec<String>>,
    setup_cmd: Option<String>,
    base_config: Option<YamlValue>,
    scale: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawConfig {
    name: Option<String>,
    lf_bin: Option<String>,
    agent: Option<String>,
    task_override: Option<String>,
    settings: Option<BTreeMap<String, YamlValue>>,
    soul: Option<String>,
    overlay_files: Option<BTreeMap<String, String>>,
    wave: Option<String>,
    memory_file: Option<String>,
    memory_entries: Option<Vec<String>>,
    timeout_seconds: Option<u64>,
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
    judge_lf_bin: Option<String>,
    win_rule: Option<RawWinRule>,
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

pub fn load_eval(path: &Path) -> Result<Eval> {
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
    let base_config = match raw.base_config {
        Some(val) => Some(load_config_value(&val, &base, Some(&format!("{id}:base")))?),
        None => None,
    };

    Ok(Eval {
        id,
        root: base,
        tier: raw.tier.unwrap_or_else(|| "medium".to_string()),
        task: raw.task.unwrap_or_else(|| "implement".to_string()),
        judge: raw.judge.unwrap_or_else(|| "eval-judge".to_string()),
        prompts,
        base_commit: raw.base_commit,
        reference_commit: raw.reference_commit,
        holdout_dir,
        probe_cmd: raw.probe_cmd,
        cache_paths: raw.cache_paths.unwrap_or_default(),
        symlink_paths: raw.symlink_paths.unwrap_or_default(),
        setup_cmd: raw.setup_cmd,
        base_config,
        scale,
    })
}

pub fn discover_evals(paths: &[PathBuf]) -> Result<Vec<Eval>> {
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
            let ev = load_eval(&eval_file)?;
            if !seen.insert(ev.id.clone()) {
                bail!("duplicate eval id: {}", ev.id);
            }
            found.push(ev);
        }
    }
    Ok(found)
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
        lf_bin: raw.lf_bin,
        agent: raw.agent,
        task_override: raw.task_override,
        settings: raw.settings.unwrap_or_default(),
        soul: raw.soul,
        overlay_files: raw.overlay_files.unwrap_or_default(),
        wave: raw.wave,
        memory_file: raw.memory_file,
        memory_entries: raw.memory_entries.unwrap_or_default(),
        timeout_seconds: raw.timeout_seconds.unwrap_or(600),
    })
}

pub fn load_experiment(path: &Path) -> Result<Experiment> {
    let exp_path = fs::canonicalize(path).with_context(|| format!("resolve {}", path.display()))?;
    let base = exp_path
        .parent()
        .expect("experiment file has parent")
        .to_path_buf();
    let content =
        fs::read_to_string(&exp_path).with_context(|| format!("read {}", exp_path.display()))?;
    let raw: RawExperiment = serde_yaml_ng::from_str(&content)
        .with_context(|| format!("parse {}", exp_path.display()))?;

    let eval_paths: Vec<PathBuf> = raw
        .evals
        .unwrap_or_default()
        .iter()
        .map(|e| resolve_path(&base, e))
        .collect();
    let evals = discover_evals(&eval_paths)?;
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
        evals,
        configs,
        base_config,
        replicates: raw.replicates.unwrap_or(3),
        judge_agent: raw.judge_agent,
        judge_lf_bin: raw.judge_lf_bin,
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
    let mut lf_bin = None;
    let mut agent = None;
    let mut task_override = None;
    let mut soul = None;
    let mut wave = None;
    let mut memory_file = None;
    let mut timeout_seconds = 600;

    for cfg in &present {
        for (k, v) in &cfg.settings {
            settings.insert(k.clone(), v.clone());
        }
        for (rel, src) in &cfg.overlay_files {
            overlay_files.insert(rel.clone(), read_path_or_inline(&cfg.root, src)?);
        }
        if let Some(ref s) = cfg.soul {
            soul = Some(read_path_or_inline(&cfg.root, s)?);
        }
        if cfg.lf_bin.is_some() {
            lf_bin = cfg.lf_bin.clone();
        }
        if cfg.agent.is_some() {
            agent = cfg.agent.clone();
        }
        if cfg.task_override.is_some() {
            task_override = cfg.task_override.clone();
        }
        if cfg.wave.is_some() {
            wave = cfg.wave.clone();
        }
        if let Some(ref mf) = cfg.memory_file {
            memory_file = Some(resolve_path(&cfg.root, mf).to_string_lossy().into_owned());
        }
        memory_entries.extend(cfg.memory_entries.iter().cloned());
        if cfg.timeout_seconds != 600 {
            timeout_seconds = cfg.timeout_seconds;
        }
    }

    Ok(Config {
        name: name
            .map(str::to_string)
            .unwrap_or_else(|| last.name.clone()),
        root: last.root.clone(),
        lf_bin,
        agent,
        task_override,
        settings,
        soul,
        overlay_files,
        wave,
        memory_file,
        memory_entries,
        timeout_seconds,
    })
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

/// Install a Config's settings, SOUL.md, and overlay files into `repo`.
pub fn apply_config_to_repo(config: &Config, repo: &Path) -> Result<Vec<String>> {
    let mut touched = Vec::new();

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
        touched.push(cfg_rel.to_string());
    }

    if let Some(ref soul) = config.soul {
        let soul_rel = ".lf/SOUL.md";
        let soul_path = repo.join(soul_rel);
        if let Some(parent) = soul_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&soul_path, read_path_or_inline(&config.root, soul)?)?;
        touched.push(soul_rel.to_string());
    }

    for (rel, src) in &config.overlay_files {
        let dst = repo.join(rel);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&dst, read_path_or_inline(&config.root, src)?)?;
        touched.push(rel.clone());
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
