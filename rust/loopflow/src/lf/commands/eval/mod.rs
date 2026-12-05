//! Native `lf eval` command: Eval / Config / Experiment execution, validation, judging, and adoption.

pub mod judge;
pub mod model;
pub mod sandbox;

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{bail, Context, Result};
use regex::Regex;
use serde_json::{json, Value as JsonValue};

use crate::lf::{Cli, EvalCommand};

use self::judge::{apply_winning_config, format_markdown_report, grade_and_report};
use self::model::{discover_evals, load_experiment, Eval};
use self::sandbox::{reprobe_replicate, run_replicate, validate_eval};

fn resolve_repo_dir(repo: Option<&Path>) -> Result<PathBuf> {
    let dir = match repo {
        Some(p) => p.to_path_buf(),
        None => std::env::current_dir().context("read current directory")?,
    };
    fs::canonicalize(&dir).with_context(|| format!("resolve repo directory {}", dir.display()))
}

pub fn run(_cli: &Cli, cmd: &EvalCommand) -> Result<()> {
    match cmd {
        EvalCommand::Report { out } => {
            let scorecard_path = out.join("scorecard.json");
            let report: JsonValue = serde_json::from_str(
                &fs::read_to_string(&scorecard_path)
                    .with_context(|| format!("read {}", scorecard_path.display()))?,
            )
            .with_context(|| format!("parse {}", scorecard_path.display()))?;
            print!("{}", format_markdown_report(&report));
            Ok(())
        }
        EvalCommand::Validate {
            evals,
            experiment,
            repo,
        } => {
            let repo_dir = resolve_repo_dir(repo.as_deref())?;
            let eval_list: Vec<Eval> = if let Some(exp_path) = experiment {
                load_experiment(exp_path)?.evals
            } else if !evals.is_empty() {
                discover_evals(evals)?
            } else {
                discover_evals(&[repo_dir.join(".lf/evals")])?
            };
            let mut results = Vec::with_capacity(eval_list.len());
            for ev in &eval_list {
                results.push(validate_eval(ev, &repo_dir)?);
            }
            println!("{}", serde_json::to_string_pretty(&results)?);
            if results.iter().any(|r| !r.valid) {
                bail!("one or more evals failed validation");
            }
            Ok(())
        }
        EvalCommand::List { experiment } => {
            let exp = load_experiment(experiment)?;
            let payload = json!({
                "experiment": exp.name,
                "replicates": exp.replicates,
                "judge_agent": exp.judge_agent,
                "win_rule": exp.win_rule,
                "evals": exp.evals.iter().map(|e| json!({
                    "id": e.id,
                    "tier": e.tier,
                    "task": e.task,
                    "judge": e.judge,
                    "scale": e.scale,
                    "base_commit": e.base_commit,
                    "reference_commit": e.reference_commit,
                    "checkpoints": e.prompts.len(),
                })).collect::<Vec<_>>(),
                "configs": exp.configs.iter().map(|c| json!({
                    "name": c.name,
                    "task_override": c.task_override,
                    "settings": c.settings,
                    "soul": c.soul.is_some(),
                    "overlay_files": c.overlay_files.keys().collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
            });
            println!("{}", serde_json::to_string_pretty(&payload)?);
            Ok(())
        }
        EvalCommand::Run {
            experiment,
            out,
            repo,
            evals,
            configs,
            replicates,
            workers,
        } => {
            let exp = load_experiment(experiment)?;
            let repo_dir = resolve_repo_dir(repo.as_deref())?;
            let selected_evals: Vec<&Eval> = exp
                .evals
                .iter()
                .filter(|e| evals.is_empty() || evals.iter().any(|id| id == &e.id))
                .collect();
            let selected_configs: Vec<&model::Config> = exp
                .configs
                .iter()
                .filter(|c| configs.is_empty() || configs.iter().any(|n| n == &c.name))
                .collect();
            let reps = replicates.unwrap_or(exp.replicates);
            fs::create_dir_all(out)?;

            let mut jobs = VecDeque::new();
            for ev in &selected_evals {
                for cfg in &selected_configs {
                    for rep in 1..=reps {
                        jobs.push_back((*ev, *cfg, rep));
                    }
                }
            }
            let total = jobs.len();
            let worker_count = (*workers).max(1).min(total.max(1));
            println!("Running {total} isolated trials (workers={worker_count})...");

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
                        if let Err(err) = run_replicate(&exp, &repo_dir, ev, cfg, rep, out) {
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
            Ok(())
        }
        EvalCommand::Reprobe {
            experiment,
            out,
            evals,
            workers,
        } => {
            let exp = load_experiment(experiment)?;
            let eval_map: BTreeMap<&str, &Eval> =
                exp.evals.iter().map(|e| (e.id.as_str(), e)).collect();
            let cfg_names: BTreeMap<&str, ()> =
                exp.configs.iter().map(|c| (c.name.as_str(), ())).collect();
            let rep_re = Regex::new(r"^(.+)_r(\d+)$").expect("valid rep regex");

            let mut jobs = VecDeque::new();
            if out.is_dir() {
                let mut eval_dirs: Vec<PathBuf> = fs::read_dir(out)?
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
                    let mut run_dirs: Vec<PathBuf> = fs::read_dir(&eval_dir)?
                        .filter_map(|e| e.ok().map(|entry| entry.path()))
                        .filter(|p| p.is_dir() && p.join("repo").is_dir())
                        .collect();
                    run_dirs.sort();
                    for run_dir in run_dirs {
                        let Some(dir_name) = run_dir.file_name().and_then(|n| n.to_str()) else {
                            continue;
                        };
                        let Some(caps) = rep_re.captures(dir_name) else {
                            continue;
                        };
                        let cfg_name = caps[1].to_string();
                        if !cfg_names.contains_key(cfg_name.as_str()) {
                            continue;
                        }
                        let rep: usize = caps[2].parse().unwrap_or(1);
                        jobs.push_back((ev, cfg_name, rep, run_dir));
                    }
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
                        let Some((ev, cfg_name, rep, run_dir)) = job else {
                            break;
                        };
                        if let Err(err) = reprobe_replicate(ev, &run_dir, exp_name, &cfg_name, rep)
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
            experiment,
            out,
            workers,
        } => {
            let exp = load_experiment(experiment)?;
            let report = grade_and_report(&exp, out, *workers)?;
            println!("\n{}", format_markdown_report(&report));
            Ok(())
        }
        EvalCommand::Apply {
            experiment,
            out,
            repo,
            commit,
            publish,
            lf_bin,
        } => {
            let exp = load_experiment(experiment)?;
            let repo_dir = resolve_repo_dir(repo.as_deref())?;
            let result = apply_winning_config(
                &exp,
                &out.join("scorecard.json"),
                &repo_dir,
                *commit,
                *publish,
                lf_bin.as_deref(),
            )?;
            println!("{}", serde_json::to_string_pretty(&result)?);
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
        apply_winning_config, evaluate_win_rule, format_markdown_report, parse_judge_json,
        sanitize_diff,
    };
    use super::model::{
        apply_config_to_repo, discover_evals, load_eval, load_experiment, load_memory_bodies,
        merge_configs, Config, EvalScale, WinRule,
    };
    use super::sandbox::{
        capture_clean_diff, compute_slop_metrics, git, normalize_probe_json, validate_eval,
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
    fn load_eval_and_experiment_with_base_configs() {
        let tmp = tempfile::tempdir().unwrap();
        let eval_dir = tmp.path().join("evals/hot_scan");
        fs::create_dir_all(&eval_dir).unwrap();
        fs::write(eval_dir.join("01.md"), "step 1").unwrap();
        fs::write(eval_dir.join("02.md"), "step 2").unwrap();
        fs::write(
            eval_dir.join("eval.yaml"),
            r#"
id: hot_scan
tier: large
task: implement
judge: eval-judge
checkpoints: [01.md, 02.md]
base_config:
  agent: claude:sonnet
  settings:
    context.budgets.memory_tokens: 4000
"#,
        )
        .unwrap();

        let exp_file = tmp.path().join("exp.yaml");
        fs::write(
            &exp_file,
            r#"
name: skill-routing
evals: [evals/hot_scan]
replicates: 2
judge_agent: codex
base_config:
  settings:
    context.budgets.memory_tokens: 2000
configs:
  - name: baseline
    settings:
      skills.implement.agent: claude:sonnet
  - name: codex-impl
    settings:
      skills.implement.agent: codex
    soul: "Be brief.\n"
win_rule:
  baseline: baseline
  min_median_delta: 0.05
"#,
        )
        .unwrap();

        let ev = load_eval(&eval_dir).unwrap();
        assert_eq!(ev.id, "hot_scan");
        assert_eq!(ev.task, "implement");
        assert_eq!(ev.judge, "eval-judge");
        assert_eq!(ev.prompts.len(), 2);
        assert_eq!(
            ev.base_config.as_ref().unwrap().agent.as_deref(),
            Some("claude:sonnet")
        );

        let exp = load_experiment(&exp_file).unwrap();
        assert_eq!(exp.name, "skill-routing");
        assert_eq!(exp.replicates, 2);
        assert_eq!(exp.evals.len(), 1);
        assert_eq!(exp.configs.len(), 2);

        // Precedence: eval.base_config < experiment.base_config < candidate config
        let effective = merge_configs(
            &[
                ev.base_config.as_ref(),
                exp.base_config.as_ref(),
                Some(&exp.configs[1]),
            ],
            None,
        )
        .unwrap();
        assert_eq!(effective.agent.as_deref(), Some("claude:sonnet"));
        assert_eq!(
            effective.settings.get("context.budgets.memory_tokens"),
            Some(&YamlValue::from(2000))
        );
        assert_eq!(
            effective.settings.get("skills.implement.agent"),
            Some(&YamlValue::from("codex"))
        );
        assert_eq!(effective.soul.as_deref(), Some("Be brief.\n"));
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
        let err = discover_evals(&[tmp.path().to_path_buf()]).unwrap_err();
        assert!(err.to_string().contains("duplicate eval id"));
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

        let ev = load_eval(&eval_dir).unwrap();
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
        fs::create_dir_all(repo.join(".lf")).unwrap();
        fs::write(repo.join(".lf/config.yaml"), "agent: claude:opus\n").unwrap();

        let eval_dir = tmp.path().join("ev");
        fs::create_dir_all(&eval_dir).unwrap();
        fs::write(eval_dir.join("prompt.md"), "fix it").unwrap();
        fs::write(eval_dir.join("eval.yaml"), "id: e1\nprompt: prompt.md\n").unwrap();

        let exp_file = tmp.path().join("exp.yaml");
        fs::write(
            &exp_file,
            r#"
name: routing-test
evals: [ev]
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
    soul: "Stay concise.\n"
    overlay_files:
      .lf/skills/custom.md: "Do the thing.\n"
win_rule:
  baseline: baseline
"#,
        )
        .unwrap();

        let exp = load_experiment(&exp_file).unwrap();
        let scorecard = tmp.path().join("scorecard.json");
        fs::write(
            &scorecard,
            serde_json::to_string(&json!({
                "experiment": "routing-test",
                "summary": {
                    "by_config": {
                        "baseline": {
                            "n": 3, "median_score": 0.70, "median_probe": 0.71,
                            "median_judge": 0.67, "median_net_loc": 20, "median_seconds": 30,
                            "total_cost_usd": 1.0,
                        },
                        "codex-impl": {
                            "n": 3, "median_score": 0.90, "median_probe": 0.93,
                            "median_judge": 0.83, "median_net_loc": 12, "median_seconds": 25,
                            "total_cost_usd": 0.9,
                        },
                    }
                },
                "outcome": {
                    "baseline": "baseline",
                    "winner": "codex-impl",
                    "comparisons": [{
                        "config": "codex-impl",
                        "vs_baseline": "baseline",
                        "median_delta": 0.20,
                        "worst_eval_regression": 0.0,
                        "wins": true,
                    }],
                },
            }))
            .unwrap(),
        )
        .unwrap();

        let out = apply_winning_config(&exp, &scorecard, &repo, true, false, None).unwrap();
        assert_eq!(out["applied"], json!(true));
        assert_eq!(out["winner"], json!("codex-impl"));
        assert!(out["commit"].as_str().is_some());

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
        let mut settings = BTreeMap::new();
        settings.insert(
            "skills.implement.agent".to_string(),
            YamlValue::from("codex"),
        );
        let cfg = Config {
            name: "c".to_string(),
            root: tmp.path().to_path_buf(),
            lf_bin: None,
            agent: None,
            task_override: None,
            settings,
            soul: None,
            overlay_files: BTreeMap::new(),
            wave: None,
            memory_file: None,
            memory_entries: Vec::new(),
            timeout_seconds: 600,
        };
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
    fn capture_clean_diff_excludes_symlinks_and_caches() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let start = init_repo(&repo);
        let ext = tmp.path().join("external_venv");
        fs::create_dir_all(&ext).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&ext, repo.join(".venv")).unwrap();
        fs::create_dir_all(repo.join("target")).unwrap();
        fs::write(repo.join("target/artifact.bin"), "bin").unwrap();
        fs::write(repo.join("new.py"), "def added() -> int:\n    return 1\n").unwrap();

        let diff = capture_clean_diff(&repo, &start, &[]).unwrap();
        assert!(diff.contains("new.py"));
        assert!(!diff.contains(".venv"));
        assert!(!diff.contains("target/artifact.bin"));
        let slop = compute_slop_metrics(&diff);
        assert_eq!(slop.files_changed, 1);
        assert_eq!(slop.lines_added, 2);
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

        // Unit scale normalizes score/max into [0, 1]; unbounded keeps raw >= 0.
        assert_eq!(
            normalize_probe_json(&json!({"score": 3, "max": 4}), EvalScale::Unit).score,
            Some(0.75)
        );
        assert_eq!(
            normalize_probe_json(&json!({"score": 185.5}), EvalScale::Unbounded).score,
            Some(185.5)
        );

        let summary = json!({
            "by_config": {
                "minimal": {
                    "n": 6, "median_score": 0.80, "median_probe": 0.78,
                    "median_judge": 0.84, "median_net_loc": 40, "median_seconds": 30,
                    "total_cost_usd": 1.0,
                },
                "domain": {
                    "n": 6, "median_score": 0.92, "median_probe": 0.94,
                    "median_judge": 0.88, "median_net_loc": 42, "median_seconds": 32,
                    "total_cost_usd": 1.1,
                },
            },
            "by_eval_config": {
                "e1:minimal": {"median_score": 0.80},
                "e1:domain": {"median_score": 0.92},
            },
        });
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
        assert_eq!(outcome["winner"], json!("domain"));
        let md = format_markdown_report(&json!({
            "experiment": "demo",
            "summary": summary,
            "outcome": outcome,
        }));
        assert!(md.contains("| `domain` |"));
        assert!(md.contains("**Winner:** `domain`"));

        // Unbounded [0, inf) score (higher is still better)
        let perf_summary = json!({
            "by_config": {
                "base": {"median_score": 120.0, "total_cost_usd": 1.0},
                "fast": {"median_score": 185.0, "total_cost_usd": 1.0},
            },
            "by_eval_config": {
                "qps:base": {"median_score": 120.0},
                "qps:fast": {"median_score": 185.0},
            },
        });
        let perf_out = evaluate_win_rule(
            &perf_summary,
            &WinRule {
                baseline: Some("base".to_string()),
                min_median_delta: 10.0,
                max_eval_regression: 5.0,
                max_cost_ratio: None,
            },
            &["base".to_string(), "fast".to_string()],
        );
        assert_eq!(perf_out["winner"], json!("fast"));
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
        let cfg = Config {
            name: "rt-mem".to_string(),
            root: tmp.path().to_path_buf(),
            lf_bin: None,
            agent: None,
            task_override: None,
            settings: BTreeMap::new(),
            soul: None,
            overlay_files: BTreeMap::new(),
            wave: Some("runtime".to_string()),
            memory_file: Some("memory.json".to_string()),
            memory_entries: vec!["inline extra".to_string()],
            timeout_seconds: 600,
        };
        assert_eq!(
            load_memory_bodies(&cfg).unwrap(),
            vec!["runtime active", "repo active", "inline extra"]
        );
    }
}
