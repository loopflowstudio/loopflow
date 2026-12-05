//! Native `lf eval` command: name-driven Evals, Configs, Experiments, and managed Runs.

pub mod judge;
pub mod model;
pub mod sandbox;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{bail, Context, Result};
use regex::Regex;
use serde::Serialize;
use serde_yaml_ng::Value as YamlValue;

use crate::lf::{Cli, EvalCommand};

use self::judge::{apply_winning_config, format_markdown_report, grade_and_report, Scorecard};
use self::model::{
    allocate_run_dir, build_vs_configs, build_working_tree_config, discover_all_evals,
    discover_all_experiments, experiment_from_manifest, load_eval_defaults, load_experiment,
    merge_configs, now_unix_secs, parse_cli_setting, read_run_manifest, resolve_eval_spec,
    resolve_experiment_path, resolve_run_dir, validate_homogeneous_scales, write_run_manifest,
    Config, Eval, EvalScale, Experiment, RunManifest, WinRule,
};
use self::sandbox::{reprobe_replicate, run_replicate, validate_eval};

#[derive(Debug, Serialize)]
struct EvalRow {
    id: String,
    scale: EvalScale,
    probe: bool,
    judge: Option<String>,
    checkpoints: usize,
    base_commit: Option<String>,
    reference_commit: Option<String>,
}

#[derive(Debug, Serialize)]
struct ExperimentRow {
    name: String,
    evals: Vec<String>,
    configs: Vec<String>,
    replicates: usize,
}

#[derive(Debug, Serialize)]
struct ListOutput {
    evals: Vec<EvalRow>,
    experiments: Vec<ExperimentRow>,
}

#[derive(Debug, Serialize)]
struct ConfigRow {
    name: String,
    skill: Option<String>,
    settings: BTreeMap<String, YamlValue>,
    overlay_files: Vec<String>,
}

#[derive(Debug, Serialize)]
struct ExperimentDetail {
    kind: &'static str,
    name: String,
    replicates: usize,
    judge_agent: Option<String>,
    win_rule: WinRule,
    evals: Vec<EvalRow>,
    configs: Vec<ConfigRow>,
}

#[derive(Debug, Serialize)]
struct EvalDetail {
    kind: &'static str,
    eval: EvalRow,
    judge_weight: f64,
    cache_paths: Vec<String>,
    symlink_paths: Vec<String>,
    timeout_seconds: Option<u64>,
}

fn eval_row(ev: &Eval) -> EvalRow {
    EvalRow {
        id: ev.id.clone(),
        scale: ev.scale,
        probe: ev.probe_cmd.is_some(),
        judge: ev.judge.clone(),
        checkpoints: ev.prompts.len(),
        base_commit: ev.base_commit.clone(),
        reference_commit: ev.reference_commit.clone(),
    }
}

fn build_cli_override_config(
    cli: &Cli,
    repo: &Path,
    graph: Option<&str>,
    skill: Option<&str>,
) -> Result<Option<Config>> {
    if cli.agent.is_none() && cli.settings.is_empty() && graph.is_none() && skill.is_none() {
        return Ok(None);
    }
    let mut cfg = Config::empty("cli", repo.to_path_buf());
    for raw in &cli.settings {
        let (k, v) = parse_cli_setting(raw)?;
        cfg.settings.insert(k, v);
    }
    if let Some(ref agent) = cli.agent {
        cfg.settings
            .insert("agent".to_string(), YamlValue::String(agent.clone()));
    }
    if let Some(g) = graph {
        cfg.settings
            .insert("graph".to_string(), YamlValue::String(g.to_string()));
    }
    if let Some(s) = skill {
        cfg.skill = Some(s.to_string());
    }
    Ok(Some(cfg))
}

fn apply_override_to_experiment(exp: &mut Experiment, cli_override: Option<&Config>) -> Result<()> {
    let Some(ov) = cli_override else {
        return Ok(());
    };
    let merged = match exp.base_config.as_ref() {
        Some(base) => merge_configs(&[Some(base), Some(ov)], Some(&base.name))?,
        None => ov.clone(),
    };
    exp.base_config = Some(merged);
    // Also apply explicit CLI graph/skill/agent overrides on top of candidate configs so
    // `lf eval run ... -a codex --skill implement` always takes effect.
    for cfg in &mut exp.configs {
        *cfg = merge_configs(&[Some(cfg), Some(ov)], Some(&cfg.name))?;
    }
    Ok(())
}

pub fn run(cli: &Cli, cmd: &EvalCommand, repo: &Path) -> Result<()> {
    let repo_dir =
        fs::canonicalize(repo).with_context(|| format!("resolve repo {}", repo.display()))?;

    match cmd {
        EvalCommand::List { json } => {
            let evals = discover_all_evals(&repo_dir)?;
            let exp_paths = discover_all_experiments(&repo_dir)?;
            let mut experiments = Vec::new();
            for p in exp_paths {
                if let Ok(exp) = load_experiment(&p, &repo_dir) {
                    experiments.push(ExperimentRow {
                        name: exp.name,
                        evals: exp.evals.iter().map(|e| e.id.clone()).collect(),
                        configs: exp.configs.iter().map(|c| c.name.clone()).collect(),
                        replicates: exp.replicates,
                    });
                }
            }
            let out = ListOutput {
                evals: evals.iter().map(eval_row).collect(),
                experiments,
            };
            if *json {
                println!("{}", serde_json::to_string_pretty(&out)?);
            } else {
                if out.evals.is_empty() && out.experiments.is_empty() {
                    println!("No evals or experiments found under .lf/evals/.");
                    return Ok(());
                }
                if !out.evals.is_empty() {
                    println!("Evals:");
                    for e in &out.evals {
                        let probe = if e.probe { "probe" } else { "no-probe" };
                        let judge = e.judge.as_deref().unwrap_or("none");
                        println!(
                            "  {:<32} {:<10} {:<10} judge={}",
                            e.id,
                            e.scale.as_str(),
                            probe,
                            judge
                        );
                    }
                }
                if !out.experiments.is_empty() {
                    if !out.evals.is_empty() {
                        println!();
                    }
                    println!("Experiments:");
                    for exp in &out.experiments {
                        println!(
                            "  {:<32} {} evals × {} configs (r={})",
                            exp.name,
                            exp.evals.len(),
                            exp.configs.len(),
                            exp.replicates
                        );
                    }
                }
            }
            Ok(())
        }
        EvalCommand::Show { target, json } => {
            if let Some(exp_path) = resolve_experiment_path(&repo_dir, target) {
                let exp = load_experiment(&exp_path, &repo_dir)?;
                let detail = ExperimentDetail {
                    kind: "experiment",
                    name: exp.name.clone(),
                    replicates: exp.replicates,
                    judge_agent: exp.judge_agent.clone(),
                    win_rule: exp.win_rule.clone(),
                    evals: exp.evals.iter().map(eval_row).collect(),
                    configs: exp
                        .configs
                        .iter()
                        .map(|c| ConfigRow {
                            name: c.name.clone(),
                            skill: c.skill.clone(),
                            settings: c.settings.clone(),
                            overlay_files: c.overlay_files.keys().cloned().collect(),
                        })
                        .collect(),
                };
                if *json {
                    println!("{}", serde_json::to_string_pretty(&detail)?);
                } else {
                    println!(
                        "Experiment: {} (replicates={}, judge_agent={})",
                        detail.name,
                        detail.replicates,
                        detail.judge_agent.as_deref().unwrap_or("default")
                    );
                    println!(
                        "Evals: {}",
                        detail
                            .evals
                            .iter()
                            .map(|e| e.id.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                    println!(
                        "Configs: {}",
                        detail
                            .configs
                            .iter()
                            .map(|c| c.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                }
                return Ok(());
            }

            let defaults = load_eval_defaults(&repo_dir)?;
            let mut found = resolve_eval_spec(&repo_dir, &repo_dir, target, Some(&defaults))?;
            if found.len() != 1 {
                bail!(
                    "target {target:?} matched {} evals; name a single eval or experiment",
                    found.len()
                );
            }
            let ev = found.remove(0);
            let detail = EvalDetail {
                kind: "eval",
                eval: eval_row(&ev),
                judge_weight: ev.judge_weight,
                cache_paths: ev.cache_paths,
                symlink_paths: ev.symlink_paths,
                timeout_seconds: ev.timeout_seconds,
            };
            if *json {
                println!("{}", serde_json::to_string_pretty(&detail)?);
            } else {
                println!(
                    "Eval: {} (scale={}, probe={}, judge={})",
                    detail.eval.id,
                    detail.eval.scale.as_str(),
                    detail.eval.probe,
                    detail.eval.judge.as_deref().unwrap_or("none")
                );
                if let Some(ref base) = detail.eval.base_commit {
                    println!("  base_commit:      {base}");
                }
                if let Some(ref rf) = detail.eval.reference_commit {
                    println!("  reference_commit: {rf}");
                }
            }
            Ok(())
        }
        EvalCommand::Validate { targets, json } => {
            let defaults = load_eval_defaults(&repo_dir)?;
            let eval_list = if targets.is_empty() {
                discover_all_evals(&repo_dir)?
            } else {
                let mut collected = Vec::new();
                let mut seen = BTreeSet::new();
                for target in targets {
                    let batch = if let Some(exp_path) = resolve_experiment_path(&repo_dir, target) {
                        load_experiment(&exp_path, &repo_dir)?.evals
                    } else {
                        resolve_eval_spec(&repo_dir, &repo_dir, target, Some(&defaults))?
                    };
                    for ev in batch {
                        if seen.insert(ev.id.clone()) {
                            collected.push(ev);
                        }
                    }
                }
                collected
            };
            if eval_list.is_empty() {
                bail!("no evals found to validate");
            }
            let mut results = Vec::with_capacity(eval_list.len());
            for ev in &eval_list {
                results.push(validate_eval(ev, &repo_dir)?);
            }
            if *json {
                println!("{}", serde_json::to_string_pretty(&results)?);
            } else {
                for r in &results {
                    let status = if r.valid { "PASS" } else { "FAIL" };
                    if let Some(ref skipped) = r.skipped {
                        println!("  {status}  {:<32} ({skipped})", r.id);
                    } else if let Some(ref err) = r.error {
                        println!("  {status}  {:<32} ({err})", r.id);
                    } else {
                        let base_s = r
                            .base_probe
                            .as_ref()
                            .and_then(|p| p.score)
                            .map(|s| format!("{s:.3}"))
                            .unwrap_or_else(|| "n/a".to_string());
                        let ref_s = r
                            .reference_probe
                            .as_ref()
                            .and_then(|p| p.score)
                            .map(|s| format!("{s:.3}"))
                            .unwrap_or_else(|| "n/a".to_string());
                        println!("  {status}  {:<32} base={base_s} ref={ref_s}", r.id);
                    }
                }
            }
            if results.iter().any(|r| !r.valid) {
                bail!("one or more evals failed validation");
            }
            Ok(())
        }
        EvalCommand::Run {
            targets,
            vs,
            graph,
            skill,
            configs,
            replicates,
            workers,
            out,
            no_grade,
            judge_agent,
            json,
        } => {
            let defaults = load_eval_defaults(&repo_dir)?;
            let is_single_experiment = targets.len() == 1
                && vs.is_none()
                && resolve_experiment_path(&repo_dir, &targets[0]).is_some();

            let (mut exp, mode) = if is_single_experiment {
                let exp_path =
                    resolve_experiment_path(&repo_dir, &targets[0]).expect("checked above");
                (load_experiment(&exp_path, &repo_dir)?, "experiment")
            } else {
                let mut evals = Vec::new();
                let mut seen = BTreeSet::new();
                for t in targets {
                    let batch = if let Some(exp_path) = resolve_experiment_path(&repo_dir, t) {
                        load_experiment(&exp_path, &repo_dir)?.evals
                    } else {
                        resolve_eval_spec(&repo_dir, &repo_dir, t, Some(&defaults))?
                    };
                    for ev in batch {
                        if seen.insert(ev.id.clone()) {
                            evals.push(ev);
                        }
                    }
                }
                if evals.is_empty() {
                    bail!("targets {:?} resolved zero evals", targets);
                }
                let run_name = if evals.len() == 1 {
                    evals[0].id.clone()
                } else {
                    format!("{}-evals", evals.len())
                };
                validate_homogeneous_scales(&evals, &run_name)?;
                let (cfgs, mode, default_reps, win_rule) = if let Some(ref base_ref) = vs {
                    let mut rule = WinRule::default_rule();
                    rule.baseline = Some(base_ref.clone());
                    (build_vs_configs(&repo_dir, base_ref)?, "vs", 1, rule)
                } else {
                    (
                        vec![build_working_tree_config(&repo_dir, "current")?],
                        "eval",
                        1,
                        WinRule::default_rule(),
                    )
                };
                (
                    Experiment {
                        name: run_name,
                        root: repo_dir.clone(),
                        source_path: None,
                        evals,
                        configs: cfgs,
                        base_config: None,
                        replicates: default_reps,
                        judge_agent: None,
                        win_rule,
                    },
                    mode,
                )
            };

            if let Some(ja) = judge_agent {
                exp.judge_agent = Some(ja.clone());
            }
            if !configs.is_empty() {
                exp.configs
                    .retain(|c| configs.iter().any(|name| name == &c.name));
                if exp.configs.is_empty() {
                    bail!("--configs {:?} matched no configs in {}", configs, exp.name);
                }
            }
            let cli_override =
                build_cli_override_config(cli, &repo_dir, graph.as_deref(), skill.as_deref())?;
            apply_override_to_experiment(&mut exp, cli_override.as_ref())?;
            let reps = replicates.unwrap_or(exp.replicates);
            exp.replicates = reps;

            let (run_id, run_dir) = allocate_run_dir(&repo_dir, &exp.name, out.as_deref())?;
            let manifest = RunManifest {
                run_id: run_id.clone(),
                created_at_unix: now_unix_secs(),
                repo: repo_dir.clone(),
                name: exp.name.clone(),
                mode: mode.to_string(),
                experiment_path: exp.source_path.clone(),
                eval_paths: exp.evals.iter().map(|e| e.root.clone()).collect(),
                configs: exp.configs.clone(),
                base_config: exp.base_config.clone(),
                replicates: reps,
                judge_agent: exp.judge_agent.clone(),
                win_rule: exp.win_rule.clone(),
            };
            write_run_manifest(&run_dir, &manifest)?;

            let mut jobs = VecDeque::new();
            for ev in &exp.evals {
                for cfg in &exp.configs {
                    for rep in 1..=reps {
                        jobs.push_back((ev, cfg, rep));
                    }
                }
            }
            let total = jobs.len();
            let worker_count = (*workers).max(1).min(total.max(1));
            println!(
                "Run {run_id} ({total} isolated trials, workers={worker_count}) → {}",
                run_dir.display()
            );

            let queue = Mutex::new(jobs);
            let first_err: Mutex<Option<anyhow::Error>> = Mutex::new(None);
            std::thread::scope(|s| {
                for _ in 0..worker_count {
                    s.spawn(|| loop {
                        let job = {
                            let mut q = queue.lock().expect("run queue lock");
                            q.pop_front()
                        };
                        let Some((ev, cfg, rep)) = job else {
                            break;
                        };
                        if let Err(err) = run_replicate(&exp, &repo_dir, ev, cfg, rep, &run_dir) {
                            let mut slot = first_err.lock().expect("run error lock");
                            if slot.is_none() {
                                *slot = Some(err);
                            }
                        }
                    });
                }
            });
            if let Some(err) = first_err.into_inner().expect("run error slot") {
                return Err(err);
            }

            let scorecard = grade_and_report(&exp, &run_dir, *workers, !*no_grade)?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&scorecard)?);
            } else {
                println!("\n{}", format_markdown_report(&scorecard));
                println!("Run ID: {run_id}");
            }
            Ok(())
        }
        EvalCommand::Reprobe {
            run,
            evals,
            workers,
        } => {
            let run_dir = resolve_run_dir(&repo_dir, run.as_deref())?;
            let manifest = read_run_manifest(&run_dir)?;
            let exp = experiment_from_manifest(&manifest)?;
            let eval_map: BTreeMap<&str, &Eval> =
                exp.evals.iter().map(|e| (e.id.as_str(), e)).collect();
            let cfg_names: BTreeSet<&str> = exp.configs.iter().map(|c| c.name.as_str()).collect();
            let rep_re = Regex::new(r"^(.+)_r(\d+)$").expect("valid rep regex");

            let mut jobs = VecDeque::new();
            let mut eval_dirs: Vec<PathBuf> = fs::read_dir(&run_dir)?
                .filter_map(|e| e.ok().map(|entry| entry.path()))
                .filter(|p| p.is_dir())
                .collect();
            eval_dirs.sort();
            for eval_dir in eval_dirs {
                let Some(eval_name) = eval_dir.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let Some(&ev) = eval_map.get(eval_name) else {
                    continue;
                };
                if !evals.is_empty() && !evals.iter().any(|id| id == eval_name) {
                    continue;
                }
                let mut rep_dirs: Vec<PathBuf> = fs::read_dir(&eval_dir)?
                    .filter_map(|e| e.ok().map(|entry| entry.path()))
                    .filter(|p| p.is_dir() && p.join("repo").is_dir())
                    .collect();
                rep_dirs.sort();
                for rep_dir in rep_dirs {
                    let Some(dir_name) = rep_dir.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    let Some(caps) = rep_re.captures(dir_name) else {
                        continue;
                    };
                    let cfg_name = caps[1].to_string();
                    if !cfg_names.contains(cfg_name.as_str()) {
                        continue;
                    }
                    let rep: usize = caps[2].parse().unwrap_or(1);
                    jobs.push_back((ev, cfg_name, rep, rep_dir));
                }
            }

            let worker_count = (*workers).max(1).min(jobs.len().max(1));
            let queue = Mutex::new(jobs);
            let first_err: Mutex<Option<anyhow::Error>> = Mutex::new(None);
            let exp_name = &exp.name;
            std::thread::scope(|s| {
                for _ in 0..worker_count {
                    s.spawn(|| loop {
                        let job = {
                            let mut q = queue.lock().expect("reprobe queue lock");
                            q.pop_front()
                        };
                        let Some((ev, cfg_name, rep, rep_dir)) = job else {
                            break;
                        };
                        if let Err(err) = reprobe_replicate(ev, &rep_dir, exp_name, &cfg_name, rep)
                        {
                            let mut slot = first_err.lock().expect("reprobe error lock");
                            if slot.is_none() {
                                *slot = Some(err);
                            }
                        }
                    });
                }
            });
            if let Some(err) = first_err.into_inner().expect("reprobe error slot") {
                return Err(err);
            }
            Ok(())
        }
        EvalCommand::Grade {
            run,
            workers,
            judge_agent,
            json,
        } => {
            let run_dir = resolve_run_dir(&repo_dir, run.as_deref())?;
            let manifest = read_run_manifest(&run_dir)?;
            let mut exp = experiment_from_manifest(&manifest)?;
            if let Some(ja) = judge_agent {
                exp.judge_agent = Some(ja.clone());
            }
            let scorecard = grade_and_report(&exp, &run_dir, *workers, true)?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&scorecard)?);
            } else {
                println!("\n{}", format_markdown_report(&scorecard));
            }
            Ok(())
        }
        EvalCommand::Report { run, json } => {
            let run_dir = resolve_run_dir(&repo_dir, run.as_deref())?;
            let scorecard_path = run_dir.join("scorecard.json");
            let scorecard: Scorecard = serde_json::from_str(
                &fs::read_to_string(&scorecard_path)
                    .with_context(|| format!("read {}", scorecard_path.display()))?,
            )
            .with_context(|| format!("parse {}", scorecard_path.display()))?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&scorecard)?);
            } else {
                print!("{}", format_markdown_report(&scorecard));
            }
            Ok(())
        }
        EvalCommand::Apply {
            run,
            commit,
            publish,
            json,
        } => {
            let run_dir = resolve_run_dir(&repo_dir, run.as_deref())?;
            let manifest = read_run_manifest(&run_dir)?;
            let exp = experiment_from_manifest(&manifest)?;
            let result = apply_winning_config(
                &exp,
                &run_dir.join("scorecard.json"),
                &repo_dir,
                *commit,
                *publish,
            )?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&result)?);
            } else if result.applied {
                println!(
                    "Applied winning config `{}` ({}): {}",
                    result.winner.as_deref().unwrap_or(""),
                    result.commit.as_deref().unwrap_or("uncommitted"),
                    result.touched_files.join(", ")
                );
            } else {
                println!(
                    "No config applied: {}",
                    result.reason.as_deref().unwrap_or("no winner")
                );
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::Path;

    use serde_json::json;
    use serde_yaml_ng::Value as YamlValue;

    use super::judge::{
        apply_winning_config, combine_scores, evaluate_win_rule, format_markdown_report,
        parse_judge_json, sanitize_diff, ConfigComparison, ConfigSummary, EvalConfigSummary,
        Scorecard, ScorecardSummary, WinOutcome,
    };
    use super::model::{
        apply_config_to_repo, build_vs_configs, discover_evals, experiment_from_manifest,
        load_eval, load_eval_defaults, load_experiment, load_memory_bodies, merge_configs,
        read_run_manifest, write_run_manifest, Config, EvalScale, RunManifest, WinRule,
    };
    use super::sandbox::{
        capture_clean_diff, clone_at_ref, compute_slop_metrics, git, normalize_probe_json,
        validate_eval,
    };

    fn init_repo(path: &Path) -> String {
        fs::create_dir_all(path).unwrap();
        git(path, &["init", "--initial-branch=main"]).unwrap();
        git(path, &["config", "user.email", "eval@loopflow.invalid"]).unwrap();
        git(path, &["config", "user.name", "Eval"]).unwrap();
        fs::write(
            path.join("app.py"),
            "def greet(name: str) -> str:\n    return f'hi {name}'\n",
        )
        .unwrap();
        git(path, &["add", "."]).unwrap();
        git(path, &["commit", "-m", "init"]).unwrap();
        git(path, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string()
    }

    #[test]
    fn load_eval_defaults_id_resolution_and_config_precedence() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        fs::create_dir_all(repo.join(".lf/evals/hot_scan")).unwrap();
        fs::create_dir_all(repo.join(".lf/evals/experiments")).unwrap();

        fs::write(
            repo.join(".lf/evals/defaults.yaml"),
            "cache_paths: [target]\nsymlink_paths: [.venv]\ntimeout_seconds: 900\n",
        )
        .unwrap();
        fs::write(repo.join(".lf/evals/hot_scan/01.md"), "step 1").unwrap();
        fs::write(repo.join(".lf/evals/hot_scan/02.md"), "step 2").unwrap();
        fs::write(
            repo.join(".lf/evals/hot_scan/eval.yaml"),
            r#"
id: hot_scan
checkpoints: [01.md, 02.md]
base_config:
  skill: implement
  settings:
    agent: claude:sonnet
    context.budgets.memory_tokens: 4000
"#,
        )
        .unwrap();

        let exp_file = repo.join(".lf/evals/experiments/routing.yaml");
        fs::write(
            &exp_file,
            r#"
name: skill-routing
evals: [hot_scan]
replicates: 2
judge_agent: codex
base_config:
  settings:
    context.budgets.memory_tokens: 2000
configs:
  - name: baseline
    settings:
      skills.implement.agent: claude:sonnet
  - name: codex-graph
    settings:
      graph: build-lean
      skills.implement.agent: codex
    timeout_seconds: 600
    overlay_files:
      .lf/SOUL.md: "Be brief.\n"
win_rule:
  baseline: baseline
  min_median_delta: 0.05
"#,
        )
        .unwrap();

        let defaults = load_eval_defaults(&repo).unwrap();
        let ev = load_eval(&repo.join(".lf/evals/hot_scan"), Some(&defaults)).unwrap();
        assert_eq!(ev.id, "hot_scan");
        assert_eq!(ev.judge.as_deref(), Some("eval-judge"));
        assert_eq!(ev.cache_paths, vec!["target"]);
        assert_eq!(ev.symlink_paths, vec![".venv"]);
        assert_eq!(ev.timeout_seconds, Some(900));
        assert_eq!(ev.prompts.len(), 2);

        let exp = load_experiment(&exp_file, &repo).unwrap();
        assert_eq!(exp.name, "skill-routing");
        assert_eq!(exp.replicates, 2);
        assert_eq!(exp.evals.len(), 1);
        assert_eq!(exp.configs.len(), 2);

        // Precedence: eval.base_config < experiment.base_config < candidate config.
        // Setting `settings.graph` on candidate clears inherited `skill: implement`,
        // and `timeout_seconds: 600` cleanly overrides `900` (no sentinel bug).
        let effective = merge_configs(
            &[
                ev.base_config.as_ref(),
                exp.base_config.as_ref(),
                Some(&exp.configs[1]),
            ],
            None,
        )
        .unwrap();
        assert_eq!(effective.skill, None);
        assert_eq!(
            effective.settings.get("graph"),
            Some(&YamlValue::from("build-lean"))
        );
        assert_eq!(
            effective.settings.get("agent"),
            Some(&YamlValue::from("claude:sonnet"))
        );
        assert_eq!(
            effective.settings.get("context.budgets.memory_tokens"),
            Some(&YamlValue::from(2000))
        );
        assert_eq!(effective.timeout_seconds, Some(600));
        assert_eq!(
            effective
                .overlay_files
                .get(".lf/SOUL.md")
                .map(String::as_str),
            Some("Be brief.\n")
        );
    }

    #[test]
    fn unbounded_defaults_to_no_judge_and_experiments_reject_mixed_scales() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let unit_dir = repo.join(".lf/evals/unit_ev");
        let perf_dir = repo.join(".lf/evals/perf_ev");
        fs::create_dir_all(&unit_dir).unwrap();
        fs::create_dir_all(&perf_dir).unwrap();
        fs::write(unit_dir.join("prompt.md"), "fix").unwrap();
        fs::write(unit_dir.join("eval.yaml"), "id: unit_ev\njudge: none\n").unwrap();
        fs::write(perf_dir.join("prompt.md"), "speed up").unwrap();
        fs::write(
            perf_dir.join("eval.yaml"),
            "id: perf_ev\nscale: unbounded\n",
        )
        .unwrap();

        let unit = load_eval(&unit_dir, None).unwrap();
        let perf = load_eval(&perf_dir, None).unwrap();
        assert_eq!(unit.judge, None);
        assert_eq!(perf.judge, None);
        assert_eq!(perf.scale, EvalScale::Unbounded);

        let exp_file = repo.join(".lf/evals/experiments/mixed.yaml");
        fs::create_dir_all(exp_file.parent().unwrap()).unwrap();
        fs::write(
            &exp_file,
            "name: mixed\nevals: [unit_ev, perf_ev]\nconfigs:\n  - name: a\n",
        )
        .unwrap();
        let err = load_experiment(&exp_file, &repo).unwrap_err();
        assert!(err.to_string().contains("mixes eval scales"));
    }

    #[test]
    fn discover_evals_rejects_duplicate_ids() {
        let tmp = tempfile::tempdir().unwrap();
        for d in ["a", "b"] {
            let p = tmp.path().join(d);
            fs::create_dir_all(&p).unwrap();
            fs::write(p.join("prompt.md"), "do it").unwrap();
            fs::write(p.join("eval.yaml"), "id: dup\nprompt: prompt.md\n").unwrap();
        }
        let err = discover_evals(&[tmp.path().to_path_buf()], None).unwrap_err();
        assert!(err.to_string().contains("duplicate eval id"));
    }

    #[test]
    fn clone_at_ref_prunes_future_refs_and_pins_origin_main_to_base() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let base_sha = init_repo(&repo);
        fs::write(repo.join("app.py"), "secret_answer = 42\n").unwrap();
        git(&repo, &["add", "app.py"]).unwrap();
        git(&repo, &["commit", "-m", "reference solution"]).unwrap();
        git(&repo, &["tag", "v-solution"]).unwrap();

        let checkout = tmp.path().join("sandbox");
        clone_at_ref(&repo, &checkout, &base_sha).unwrap();

        let head = git(&checkout, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();
        let origin_main = git(&checkout, &["rev-parse", "refs/remotes/origin/main"])
            .unwrap()
            .trim()
            .to_string();
        assert_eq!(head, base_sha);
        assert_eq!(origin_main, base_sha);
        // Neither `main` nor `v-solution` survives in the sandbox.
        let refs = git(&checkout, &["for-each-ref", "--format=%(refname)"]).unwrap();
        assert!(!refs.contains("refs/heads/main"));
        assert!(!refs.contains("refs/tags/v-solution"));
        assert!(refs.contains("refs/heads/eval/run"));
    }

    #[test]
    fn validate_eval_verifies_base_fails_and_reference_passes() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let base_sha = init_repo(&repo);
        fs::write(
            repo.join("app.py"),
            "def greet(name: str) -> str:\n    return f'hello {name}'\n",
        )
        .unwrap();
        git(&repo, &["add", "app.py"]).unwrap();
        git(&repo, &["commit", "-m", "fix greeting"]).unwrap();
        let ref_sha = git(&repo, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();

        let eval_dir = tmp.path().join("ev");
        let holdout = eval_dir.join("holdout");
        fs::create_dir_all(&holdout).unwrap();
        fs::write(eval_dir.join("prompt.md"), "Say hello instead of hi.").unwrap();
        fs::write(
            holdout.join("probe.sh"),
            "#!/bin/sh\nif grep -q 'hello ' \"$1/app.py\"; then\n  echo '{\"score\": 1.0, \"checks\": {\"compiled\": true, \"baseline_ok\": true}}'\nelse\n  echo '{\"score\": 0.0, \"checks\": {\"compiled\": true, \"baseline_ok\": true}}'\nfi\n",
        )
        .unwrap();
        fs::write(
            eval_dir.join("eval.yaml"),
            format!(
                "id: greet_fix\nbase_commit: {base_sha}\nreference_commit: {ref_sha}\nprobe_cmd: \"sh {{holdout}}/probe.sh {{repo}}\"\n"
            ),
        )
        .unwrap();

        let ev = load_eval(&eval_dir, None).unwrap();
        let res = validate_eval(&ev, &repo).unwrap();
        assert!(res.valid);
        assert_eq!(res.base_probe.unwrap().score, Some(0.0));
        assert_eq!(res.reference_probe.unwrap().score, Some(1.0));
    }

    #[test]
    fn apply_winning_config_installs_only_candidate_delta_and_commits() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        init_repo(&repo);
        fs::create_dir_all(repo.join(".lf/evals/e1")).unwrap();
        fs::create_dir_all(repo.join(".lf/evals/experiments")).unwrap();
        fs::write(repo.join(".lf/config.yaml"), "agent: claude:opus\n").unwrap();
        fs::write(repo.join(".lf/evals/e1/prompt.md"), "fix it").unwrap();
        fs::write(repo.join(".lf/evals/e1/eval.yaml"), "id: e1\n").unwrap();

        let exp_file = repo.join(".lf/evals/experiments/routing-test.yaml");
        fs::write(
            &exp_file,
            r#"
name: routing-test
evals: [e1]
base_config:
  settings:
    agent: claude:sonnet
configs:
  - name: baseline
    settings:
      skills.implement.agent: claude:sonnet
  - name: codex-impl
    settings:
      skills.implement.agent: codex
    overlay_files:
      .lf/SOUL.md: "Stay concise.\n"
      .lf/skills/custom.md: "Do the thing.\n"
win_rule:
  baseline: baseline
"#,
        )
        .unwrap();

        let exp = load_experiment(&exp_file, &repo).unwrap();
        let mut by_config = BTreeMap::new();
        by_config.insert(
            "baseline".to_string(),
            ConfigSummary {
                n: 3,
                median_score: 0.70,
                mean_score: 0.70,
                median_probe: Some(0.71),
                median_judge: Some(0.67),
                median_net_loc: 20.0,
                median_seconds: 30.0,
                total_cost_usd: Some(1.0),
            },
        );
        by_config.insert(
            "codex-impl".to_string(),
            ConfigSummary {
                n: 3,
                median_score: 0.90,
                mean_score: 0.90,
                median_probe: Some(0.93),
                median_judge: Some(0.83),
                median_net_loc: 12.0,
                median_seconds: 25.0,
                total_cost_usd: Some(0.9),
            },
        );
        let scorecard = Scorecard {
            experiment: "routing-test".to_string(),
            scale: EvalScale::Unit,
            summary: ScorecardSummary {
                by_config,
                by_eval_config: BTreeMap::new(),
            },
            outcome: WinOutcome {
                baseline: Some("baseline".to_string()),
                winner: Some("codex-impl".to_string()),
                comparisons: vec![ConfigComparison {
                    config: "codex-impl".to_string(),
                    vs_baseline: "baseline".to_string(),
                    median_delta: 0.20,
                    worst_eval_regression: 0.0,
                    cost_ok: true,
                    wins: true,
                }],
            },
            replicates: Vec::new(),
        };
        let sc_path = tmp.path().join("scorecard.json");
        fs::write(&sc_path, serde_json::to_string_pretty(&scorecard).unwrap()).unwrap();

        let out = apply_winning_config(&exp, &sc_path, &repo, true, false).unwrap();
        assert!(out.applied);
        assert_eq!(out.winner.as_deref(), Some("codex-impl"));
        assert!(out.commit.is_some());

        // Keeps repo's `agent: claude:opus` (base_config's sonnet NOT leaked) and adds winning delta.
        let cfg: YamlValue =
            serde_yaml_ng::from_str(&fs::read_to_string(repo.join(".lf/config.yaml")).unwrap())
                .unwrap();
        assert_eq!(cfg["agent"], YamlValue::from("claude:opus"));
        assert_eq!(
            cfg["skills"]["implement"]["agent"],
            YamlValue::from("codex")
        );
        assert_eq!(
            fs::read_to_string(repo.join(".lf/SOUL.md")).unwrap(),
            "Stay concise.\n"
        );
        assert_eq!(
            fs::read_to_string(repo.join(".lf/skills/custom.md")).unwrap(),
            "Do the thing.\n"
        );
    }

    #[test]
    fn apply_config_to_repo_preserves_siblings() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        fs::create_dir_all(repo.join(".lf")).unwrap();
        fs::write(
            repo.join(".lf/config.yaml"),
            "skills:\n  review:\n    agent: claude:opus\n",
        )
        .unwrap();
        let mut cfg = Config::empty("c", tmp.path().to_path_buf());
        cfg.settings.insert(
            "skills.implement.agent".to_string(),
            YamlValue::from("codex"),
        );
        let touched = apply_config_to_repo(&cfg, &repo).unwrap();
        assert_eq!(touched, vec![".lf/config.yaml"]);
        let loaded: YamlValue =
            serde_yaml_ng::from_str(&fs::read_to_string(repo.join(".lf/config.yaml")).unwrap())
                .unwrap();
        assert_eq!(
            loaded["skills"]["review"]["agent"],
            YamlValue::from("claude:opus")
        );
        assert_eq!(
            loaded["skills"]["implement"]["agent"],
            YamlValue::from("codex")
        );
    }

    #[test]
    fn capture_clean_diff_excludes_symlinks_caches_and_compiled_scratch_html() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let start = init_repo(&repo);
        let ext = tmp.path().join("external_venv");
        fs::create_dir_all(&ext).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&ext, repo.join(".venv")).unwrap();
        fs::create_dir_all(repo.join("target")).unwrap();
        fs::write(repo.join("target/artifact.bin"), "bin").unwrap();
        fs::create_dir_all(repo.join(".lf/scratch")).unwrap();
        fs::write(
            repo.join(".lf/scratch/concept-review.page.html"),
            "<h1>Findings</h1>\n",
        )
        .unwrap();
        fs::write(
            repo.join(".lf/scratch/concept-review.html"),
            "<html>40KB compiled page</html>\n",
        )
        .unwrap();
        fs::write(repo.join("new.py"), "def added() -> int:\n    return 1\n").unwrap();

        let diff = capture_clean_diff(&repo, &start, &[]).unwrap();
        assert!(diff.contains("new.py"));
        assert!(diff.contains("concept-review.page.html"));
        assert!(!diff.contains("40KB compiled page"));
        assert!(!diff.contains(".venv"));
        assert!(!diff.contains("target/artifact.bin"));
        let slop = compute_slop_metrics(&diff);
        assert_eq!(slop.files_changed, 2);
    }

    #[test]
    fn build_vs_configs_snapshots_ref_vs_working_tree_dot_lf() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        init_repo(&repo);
        fs::create_dir_all(repo.join(".lf/evals/e1")).unwrap();
        fs::write(repo.join(".lf/SOUL.md"), "base soul\n").unwrap();
        fs::write(repo.join(".lf/evals/e1/prompt.md"), "ignored eval\n").unwrap();
        git(&repo, &["add", ".lf"]).unwrap();
        git(&repo, &["commit", "-m", "add .lf"]).unwrap();

        fs::write(repo.join(".lf/SOUL.md"), "new soul\n").unwrap();
        let cfgs = build_vs_configs(&repo, "main").unwrap();
        assert_eq!(cfgs.len(), 2);
        assert_eq!(cfgs[0].name, "main");
        assert_eq!(
            cfgs[0].overlay_files.get(".lf/SOUL.md").map(String::as_str),
            Some("base soul\n")
        );
        assert!(!cfgs[0].overlay_files.contains_key(".lf/evals/e1/prompt.md"));
        assert_eq!(cfgs[1].name, "working-tree");
        assert_eq!(
            cfgs[1].overlay_files.get(".lf/SOUL.md").map(String::as_str),
            Some("new soul\n")
        );
    }

    #[test]
    fn run_manifest_round_trip_reconstructs_experiment() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        fs::create_dir_all(repo.join(".lf/evals/e1")).unwrap();
        fs::write(repo.join(".lf/evals/e1/prompt.md"), "do work").unwrap();
        fs::write(repo.join(".lf/evals/e1/eval.yaml"), "id: e1\n").unwrap();

        let run_dir = tmp.path().join("run");
        fs::create_dir_all(&run_dir).unwrap();
        let manifest = RunManifest {
            run_id: "20261204-190000-e1".to_string(),
            created_at_unix: 1_700_000_000,
            repo: repo.clone(),
            name: "e1".to_string(),
            mode: "eval".to_string(),
            experiment_path: None,
            eval_paths: vec![repo.join(".lf/evals/e1")],
            configs: vec![Config::empty("current", repo.clone())],
            base_config: None,
            replicates: 1,
            judge_agent: None,
            win_rule: WinRule::default_rule(),
        };
        write_run_manifest(&run_dir, &manifest).unwrap();
        let loaded = read_run_manifest(&run_dir).unwrap();
        let exp = experiment_from_manifest(&loaded).unwrap();
        assert_eq!(exp.name, "e1");
        assert_eq!(exp.evals.len(), 1);
        assert_eq!(exp.configs.len(), 1);
    }

    #[test]
    fn sanitize_parse_judge_scales_and_win_rule() {
        let raw = "commit fa583ab904123456\n# from domain-only config\n+x = 1\n";
        let sanitized = sanitize_diff(raw, &["domain-only".to_string()]);
        assert!(!sanitized.contains("fa583ab904"));
        assert!(!sanitized.contains("domain-only"));

        let parsed = parse_judge_json(
            &serde_json::to_string(&json!({
                "ownership": 0.9,
                "failure_bounds": 0.8,
                "load_and_deletion": 1.0,
                "score": 0.0,
                "notes": "clean",
            }))
            .unwrap(),
            "cand_01",
        );
        assert_eq!(parsed["score"], json!(0.9));
        assert_eq!(parsed["candidate"], json!("cand_01"));

        assert_eq!(
            normalize_probe_json(&json!({"score": 3, "max": 4}), EvalScale::Unit).score,
            Some(0.75)
        );
        assert_eq!(
            normalize_probe_json(&json!({"score": 185.5}), EvalScale::Unbounded).score,
            Some(185.5)
        );
        assert_eq!(
            combine_scores(EvalScale::Unit, Some(1.0), Some(0.5), 0.2),
            0.9
        );
        assert_eq!(combine_scores(EvalScale::Unit, Some(0.8), None, 0.3), 0.8);
        assert_eq!(
            combine_scores(EvalScale::Unbounded, Some(185.5), None, 0.3),
            185.5
        );

        let mut by_config = BTreeMap::new();
        by_config.insert(
            "minimal".to_string(),
            ConfigSummary {
                n: 6,
                median_score: 0.80,
                mean_score: 0.80,
                median_probe: Some(0.78),
                median_judge: Some(0.84),
                median_net_loc: 40.0,
                median_seconds: 30.0,
                total_cost_usd: Some(1.0),
            },
        );
        by_config.insert(
            "domain".to_string(),
            ConfigSummary {
                n: 6,
                median_score: 0.92,
                mean_score: 0.92,
                median_probe: Some(0.94),
                median_judge: Some(0.88),
                median_net_loc: 42.0,
                median_seconds: 32.0,
                total_cost_usd: Some(1.1),
            },
        );
        let mut by_eval_config = BTreeMap::new();
        by_eval_config.insert(
            "e1:minimal".to_string(),
            EvalConfigSummary {
                scores: vec![0.80],
                probes: vec![Some(0.78)],
                judges: vec![Some(0.84)],
                median_score: 0.80,
            },
        );
        by_eval_config.insert(
            "e1:domain".to_string(),
            EvalConfigSummary {
                scores: vec![0.92],
                probes: vec![Some(0.94)],
                judges: vec![Some(0.88)],
                median_score: 0.92,
            },
        );
        let summary = ScorecardSummary {
            by_config,
            by_eval_config,
        };
        let outcome = evaluate_win_rule(
            &summary,
            &WinRule {
                baseline: Some("minimal".to_string()),
                min_median_delta: 0.02,
                max_eval_regression: 0.01,
                max_cost_ratio: None,
            },
            &["minimal".to_string(), "domain".to_string()],
        );
        assert_eq!(outcome.winner.as_deref(), Some("domain"));
        let md = format_markdown_report(&Scorecard {
            experiment: "demo".to_string(),
            scale: EvalScale::Unit,
            summary,
            outcome,
            replicates: Vec::new(),
        });
        assert!(md.contains("| `domain` |"));
        assert!(md.contains("**Winner:** `domain`"));

        // Unbounded [0, inf) score (higher is still better)
        let mut perf_by_cfg = BTreeMap::new();
        perf_by_cfg.insert(
            "base".to_string(),
            ConfigSummary {
                n: 3,
                median_score: 120.0,
                mean_score: 120.0,
                median_probe: Some(120.0),
                median_judge: None,
                median_net_loc: 0.0,
                median_seconds: 10.0,
                total_cost_usd: Some(1.0),
            },
        );
        perf_by_cfg.insert(
            "fast".to_string(),
            ConfigSummary {
                n: 3,
                median_score: 185.0,
                mean_score: 185.0,
                median_probe: Some(185.0),
                median_judge: None,
                median_net_loc: 0.0,
                median_seconds: 10.0,
                total_cost_usd: Some(1.0),
            },
        );
        let mut perf_ec = BTreeMap::new();
        perf_ec.insert(
            "qps:base".to_string(),
            EvalConfigSummary {
                scores: vec![120.0],
                probes: vec![Some(120.0)],
                judges: vec![None],
                median_score: 120.0,
            },
        );
        perf_ec.insert(
            "qps:fast".to_string(),
            EvalConfigSummary {
                scores: vec![185.0],
                probes: vec![Some(185.0)],
                judges: vec![None],
                median_score: 185.0,
            },
        );
        let perf_out = evaluate_win_rule(
            &ScorecardSummary {
                by_config: perf_by_cfg,
                by_eval_config: perf_ec,
            },
            &WinRule {
                baseline: Some("base".to_string()),
                min_median_delta: 10.0,
                max_eval_regression: 5.0,
                max_cost_ratio: None,
            },
            &["base".to_string(), "fast".to_string()],
        );
        assert_eq!(perf_out.winner.as_deref(), Some("fast"));
    }

    #[test]
    fn load_memory_bodies_filters_wave_and_retired() {
        let tmp = tempfile::tempdir().unwrap();
        let snap = tmp.path().join("memory.json");
        fs::write(
            &snap,
            serde_json::to_string(&json!({
                "entries": [
                    {
                        "body": "runtime active",
                        "owner": {"kind": "wave", "id": "w1"},
                        "owner_name": "runtime",
                        "retired_at": null,
                    },
                    {
                        "body": "runtime retired",
                        "owner": {"kind": "wave", "id": "w1"},
                        "owner_name": "runtime",
                        "retired_at": 1700000000,
                    },
                    {
                        "body": "apps active",
                        "owner": {"kind": "wave", "id": "w2"},
                        "owner_name": "apps",
                        "retired_at": null,
                    },
                    {
                        "body": "task note",
                        "owner": {"kind": "task", "id": "t1"},
                        "owner_name": "LOO-1",
                        "retired_at": null,
                    },
                    {
                        "body": "repo active",
                        "owner": {"kind": "repository", "id": "r1"},
                        "owner_name": "loopflow",
                        "retired_at": null,
                    },
                ]
            }))
            .unwrap(),
        )
        .unwrap();
        let mut cfg = Config::empty("rt-mem", tmp.path().to_path_buf());
        cfg.wave = Some("runtime".to_string());
        cfg.memory_file = Some("memory.json".to_string());
        cfg.memory_entries = vec!["inline extra".to_string()];
        assert_eq!(
            load_memory_bodies(&cfg).unwrap(),
            vec!["runtime active", "repo active", "inline extra"]
        );
    }
}
