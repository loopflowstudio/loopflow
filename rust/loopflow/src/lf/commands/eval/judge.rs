//! Blinded Judge Skill execution, typed scorecards, win-rule evaluation, and winner adoption.

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map as JsonMap, Value as JsonValue};
use sha2::{Digest, Sha256};

use super::model::{apply_config_to_repo, resolve_path, Eval, EvalScale, Experiment, WinRule};
use super::sandbox::{
    clamp_nonneg, clamp_unit, clean_command, default_lf_bin, git, run_with_timeout, tail_chars,
    ProbeResult, ReplicateResult, SlopMetrics,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigSummary {
    pub n: usize,
    pub median_score: f64,
    pub mean_score: f64,
    pub median_probe: Option<f64>,
    pub median_judge: Option<f64>,
    pub median_net_loc: f64,
    pub median_seconds: f64,
    pub total_cost_usd: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalConfigSummary {
    pub scores: Vec<f64>,
    pub probes: Vec<Option<f64>>,
    pub judges: Vec<Option<f64>>,
    pub median_score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScorecardSummary {
    pub by_config: BTreeMap<String, ConfigSummary>,
    pub by_eval_config: BTreeMap<String, EvalConfigSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigComparison {
    pub config: String,
    pub vs_baseline: String,
    pub median_delta: f64,
    pub worst_eval_regression: f64,
    pub cost_ok: bool,
    pub wins: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WinOutcome {
    pub baseline: Option<String>,
    pub winner: Option<String>,
    pub comparisons: Vec<ConfigComparison>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GradedReplicate {
    pub candidate: Option<String>,
    pub eval: String,
    pub config: String,
    pub target: String,
    pub rep: usize,
    pub exit_code: String,
    pub wall_seconds: f64,
    pub cost_usd: Option<f64>,
    pub num_turns: Option<usize>,
    pub slop: SlopMetrics,
    pub probes: ProbeResult,
    pub judge: Option<JsonValue>,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scorecard {
    pub experiment: String,
    pub scale: EvalScale,
    pub summary: ScorecardSummary,
    pub outcome: WinOutcome,
    pub replicates: Vec<GradedReplicate>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyResult {
    pub applied: bool,
    pub winner: Option<String>,
    pub baseline: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub touched_files: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publish_output: Option<String>,
}

fn head_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn round_dp(value: f64, decimals: i32) -> f64 {
    let factor = 10_f64.powi(decimals);
    (value * factor).round() / factor
}

fn median(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        (sorted[mid - 1] + sorted[mid]) / 2.0
    }
}

fn mean(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.iter().sum::<f64>() / values.len() as f64
}

fn deterministic_shuffle(len: usize, seed: u64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..len).collect();
    for i in (1..len).rev() {
        let mut hasher = Sha256::new();
        hasher.update(seed.to_le_bytes());
        hasher.update((i as u64).to_le_bytes());
        let digest = hasher.finalize();
        let raw = u64::from_le_bytes([
            digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
        ]);
        let j = (raw as usize) % (i + 1);
        order.swap(i, j);
    }
    order
}

/// Strip commit hashes and candidate config names before showing diffs to a judge.
pub fn sanitize_diff(diff_text: &str, config_names: &[String]) -> String {
    let hash_re = Regex::new(r"\b[0-9a-f]{7,40}\b").expect("valid hash regex");
    let mut cleaned = hash_re.replace_all(diff_text, "<HASH>").into_owned();
    for name in config_names {
        if name.len() >= 4 {
            let pattern = format!("(?i){}", regex::escape(name));
            if let Ok(re) = Regex::new(&pattern) {
                cleaned = re.replace_all(&cleaned, "<REDACTED>").into_owned();
            }
        }
    }
    cleaned
}

/// Parse a Judge Skill's JSON output into a clamped `[0.0, 1.0]` scorecard object.
pub fn parse_judge_json(raw: &str, cand_id: &str) -> JsonValue {
    let json_re = Regex::new(r"(?s)\{.*\}").expect("valid json regex");
    let Some(m) = json_re.find(raw) else {
        return json!({
            "candidate": cand_id,
            "error": head_chars(raw, 300),
            "score": 0.0,
        });
    };
    let mut parsed: JsonMap<String, JsonValue> = match serde_json::from_str(m.as_str()) {
        Ok(JsonValue::Object(map)) => map,
        Ok(_) => {
            return json!({
                "candidate": cand_id,
                "error": format!("non-object judge json: {}", head_chars(raw, 200)),
                "score": 0.0,
            });
        }
        Err(err) => {
            return json!({
                "candidate": cand_id,
                "error": format!("{err}: {}", head_chars(raw, 200)),
                "score": 0.0,
            });
        }
    };

    let axes = ["ownership", "failure_bounds", "load_and_deletion"];
    let axis_vals: Option<Vec<f64>> = axes
        .iter()
        .map(|k| parsed.get(*k).and_then(|v| v.as_f64()).map(clamp_unit))
        .collect();
    if let Some(vals) = axis_vals {
        for (k, v) in axes.iter().zip(vals.iter()) {
            parsed.insert((*k).to_string(), json!(v));
        }
        parsed.insert("score".to_string(), json!(clamp_unit(mean(&vals))));
    } else {
        let raw_score = parsed.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0);
        parsed.insert("score".to_string(), json!(clamp_unit(raw_score)));
    }
    parsed.insert("candidate".to_string(), json!(cand_id));
    JsonValue::Object(parsed)
}

fn run_judge_skill(
    cand_id: &str,
    ev: &Eval,
    meta: &ReplicateResult,
    diff_text: &str,
    transcript_tail: &str,
    experiment: &Experiment,
) -> Result<JsonValue> {
    let judge_spec = ev.judge.as_deref().expect("filtered to evals with judge");
    let mut prompt_parts = Vec::with_capacity(ev.prompts.len());
    for p in &ev.prompts {
        prompt_parts.push(fs::read_to_string(p)?);
    }
    let task_prompt = prompt_parts.join("\n\n---\n\n");
    let config_names: Vec<String> = experiment.configs.iter().map(|c| c.name.clone()).collect();
    let sanitized_diff = head_chars(&sanitize_diff(diff_text, &config_names), 28_000);
    let sanitized_out = tail_chars(&sanitize_diff(transcript_tail, &config_names), 12_000);

    let mut packet = vec![
        format!("Candidate: `{cand_id}`"),
        format!("## Task brief\n{task_prompt}"),
        format!(
            "## Holdout probe results\n```json\n{}\n```",
            serde_json::to_string_pretty(&meta.probes)?
        ),
        format!(
            "## Structural metrics\n```json\n{}\n```",
            serde_json::to_string_pretty(&meta.slop)?
        ),
    ];
    if !sanitized_diff.trim().is_empty() {
        packet.push(format!(
            "## Anonymized diff\n```diff\n{sanitized_diff}\n```"
        ));
    } else if !sanitized_out.trim().is_empty() {
        packet.push(format!("## Anonymized output\n{sanitized_out}"));
    }
    let message = packet.join("\n\n");

    let td = tempfile::Builder::new()
        .prefix("lf-eval-judge-")
        .tempdir()?;
    let judge_home = td.path().join("lf_home");
    fs::create_dir_all(&judge_home)?;
    if let Some(home) = dirs::home_dir() {
        let real_accounts = home.join(".lf/accounts");
        if real_accounts.exists() {
            #[cfg(unix)]
            let _ = std::os::unix::fs::symlink(&real_accounts, judge_home.join("accounts"));
        }
    }

    let mut judge_skill = judge_spec.to_string();
    let local_judge = resolve_path(&ev.root, judge_spec);
    if local_judge.is_file() {
        let skill_name = local_judge
            .file_stem()
            .expect("judge skill file has stem")
            .to_string_lossy()
            .into_owned();
        let dst = td
            .path()
            .join(".lf/skills")
            .join(format!("{skill_name}.md"));
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&dst, fs::read_to_string(&local_judge)?)?;
        judge_skill = skill_name;
    }

    let lf_bin = default_lf_bin();
    let home_str = judge_home.to_string_lossy().into_owned();
    let mut cmd = Command::new(&lf_bin);
    cmd.arg("-b").current_dir(td.path());
    if let Some(ref agent) = experiment.judge_agent {
        cmd.args(["-a", agent]);
    }
    cmd.args(loopflow_execution::engine::graph::run_argv(
        loopflow_execution::definition::DefinitionKind::Skill,
        &judge_skill,
        Some(&message),
    ));
    clean_command(&mut cmd, &[("LF_HOME", &home_str)]);

    let stdout_path = td.path().join("judge.stdout");
    let stderr_path = td.path().join("judge.stderr");
    let _exit = run_with_timeout(
        &mut cmd,
        Duration::from_secs(240),
        &stdout_path,
        &stderr_path,
    )?;
    let stdout = fs::read_to_string(&stdout_path).unwrap_or_default();
    let stderr = fs::read_to_string(&stderr_path).unwrap_or_default();
    let raw = if !stdout.trim().is_empty() {
        stdout.trim()
    } else {
        stderr.trim()
    };
    Ok(parse_judge_json(raw, cand_id))
}

pub fn combine_scores(
    scale: EvalScale,
    probe: Option<f64>,
    judge: Option<f64>,
    judge_weight: f64,
) -> f64 {
    match scale {
        EvalScale::Unbounded => match (probe, judge) {
            (Some(p), _) => clamp_nonneg(p),
            (None, Some(j)) => clamp_unit(j),
            (None, None) => 0.0,
        },
        EvalScale::Unit => match (probe, judge) {
            (Some(p), Some(j)) => {
                let w = judge_weight.clamp(0.0, 1.0);
                clamp_unit((1.0 - w) * p + w * j)
            }
            (Some(p), None) => clamp_unit(p),
            (None, Some(j)) => clamp_unit(j),
            (None, None) => 0.0,
        },
    }
}

/// Compare candidate configs against baseline and pick the winner (higher is always better).
pub fn evaluate_win_rule(
    summary: &ScorecardSummary,
    rule: &WinRule,
    config_order: &[String],
) -> WinOutcome {
    if config_order.is_empty() {
        return WinOutcome {
            baseline: None,
            winner: None,
            comparisons: Vec::new(),
        };
    }
    let baseline = match rule.baseline.as_deref() {
        Some(b) if config_order.iter().any(|c| c == b) => b.to_string(),
        _ => config_order[0].clone(),
    };
    let Some(base_stats) = summary.by_config.get(&baseline) else {
        return WinOutcome {
            baseline: Some(baseline),
            winner: None,
            comparisons: Vec::new(),
        };
    };
    let base_med = base_stats.median_score;
    let base_cost = base_stats.total_cost_usd;

    let mut comparisons = Vec::new();
    let mut winner = baseline.clone();
    let mut winner_med = base_med;

    for cfg in config_order {
        if *cfg == baseline {
            continue;
        }
        let Some(cfg_stats) = summary.by_config.get(cfg) else {
            continue;
        };
        let cfg_med = cfg_stats.median_score;
        let delta = round_dp(cfg_med - base_med, 4);

        let mut worst_reg = 0.0f64;
        for (key, row) in &summary.by_eval_config {
            let Some((eval_id, cfg_name)) = key.split_once(':') else {
                continue;
            };
            if cfg_name != cfg {
                continue;
            }
            if let Some(base_row) = summary.by_eval_config.get(&format!("{eval_id}:{baseline}")) {
                worst_reg = worst_reg.max(base_row.median_score - row.median_score);
            }
        }

        let cost_ok = match (rule.max_cost_ratio, base_cost, cfg_stats.total_cost_usd) {
            (Some(max_ratio), Some(bc), Some(cc)) if bc > 0.0 => (cc / bc) <= max_ratio,
            _ => true,
        };

        let passes =
            delta >= rule.min_median_delta && worst_reg <= rule.max_eval_regression && cost_ok;
        comparisons.push(ConfigComparison {
            config: cfg.clone(),
            vs_baseline: baseline.clone(),
            median_delta: delta,
            worst_eval_regression: round_dp(worst_reg, 4),
            cost_ok,
            wins: passes,
        });
        if passes && cfg_med > winner_med {
            winner = cfg.clone();
            winner_med = cfg_med;
        }
    }

    WinOutcome {
        baseline: Some(baseline),
        winner: Some(winner),
        comparisons,
    }
}

/// Grade completed replicates (skipping LLM judge when `run_judges` is false or `ev.judge` is None)
/// and write `scorecard.json`.
pub fn grade_and_report(
    experiment: &Experiment,
    out_root: &Path,
    workers: usize,
    run_judges: bool,
) -> Result<Scorecard> {
    let eval_map: BTreeMap<&str, &Eval> = experiment
        .evals
        .iter()
        .map(|e| (e.id.as_str(), e))
        .collect();

    let mut result_paths = Vec::new();
    if out_root.is_dir() {
        for eval_entry in fs::read_dir(out_root)? {
            let eval_dir = eval_entry?.path();
            if !eval_dir.is_dir() {
                continue;
            }
            for rep_entry in fs::read_dir(&eval_dir)? {
                let rep_dir = rep_entry?.path();
                let res_file = rep_dir.join("result.json");
                if res_file.is_file() {
                    result_paths.push(res_file);
                }
            }
        }
    }
    result_paths.sort();

    struct Record<'a> {
        ev: &'a Eval,
        meta: ReplicateResult,
        diff: String,
        tail: String,
    }

    let mut records = Vec::new();
    for res_path in result_paths {
        let meta: ReplicateResult = serde_json::from_str(&fs::read_to_string(&res_path)?)
            .with_context(|| format!("parse {}", res_path.display()))?;
        let Some(&ev) = eval_map.get(meta.eval.as_str()) else {
            continue;
        };
        let parent = res_path.parent().expect("result.json has parent");
        let diff_path = parent.join("diff.patch");
        let diff = if diff_path.is_file() {
            fs::read_to_string(&diff_path)?
        } else {
            String::new()
        };
        let mut transcripts: Vec<_> = fs::read_dir(parent)?
            .filter_map(|e| e.ok().map(|entry| entry.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("transcript_cp") && n.ends_with(".jsonl"))
            })
            .collect();
        transcripts.sort();
        let tail = match transcripts.last() {
            Some(tp) => {
                let raw = fs::read(tp).unwrap_or_default();
                tail_chars(&String::from_utf8_lossy(&raw), 12_000)
            }
            None => String::new(),
        };
        records.push(Record {
            ev,
            meta,
            diff,
            tail,
        });
    }

    // Only blind-shuffle and invoke judges for replicates that actually have a configured judge.
    let mut judge_scores_by_rec: BTreeMap<usize, (String, JsonValue)> = BTreeMap::new();
    if run_judges {
        let judge_indices: Vec<usize> = records
            .iter()
            .enumerate()
            .filter_map(|(i, rec)| rec.ev.judge.as_ref().map(|_| i))
            .collect();
        if !judge_indices.is_empty() {
            let order = deterministic_shuffle(judge_indices.len(), 20261204);
            let mut blind_key = BTreeMap::new();
            let mut jobs = VecDeque::with_capacity(order.len());
            for (idx, pos) in order.into_iter().enumerate() {
                let rec_idx = judge_indices[pos];
                let cand_id = format!("cand_{:02}", idx + 1);
                let rec = &records[rec_idx];
                blind_key.insert(
                    cand_id.clone(),
                    json!({
                        "eval": rec.ev.id,
                        "config": rec.meta.config,
                        "rep": rec.meta.rep,
                    }),
                );
                jobs.push_back((cand_id, rec_idx));
            }
            fs::write(
                out_root.join("blind_key.json"),
                serde_json::to_string_pretty(&blind_key)? + "\n",
            )?;

            let queue = Mutex::new(jobs);
            let results: Mutex<BTreeMap<usize, (String, JsonValue)>> = Mutex::new(BTreeMap::new());
            let first_err: Mutex<Option<anyhow::Error>> = Mutex::new(None);
            let worker_count = workers.max(1).min(judge_indices.len().max(1));

            std::thread::scope(|s| {
                for _ in 0..worker_count {
                    s.spawn(|| loop {
                        let job = {
                            let mut q = queue.lock().expect("judge queue lock");
                            q.pop_front()
                        };
                        let Some((cand_id, rec_idx)) = job else {
                            break;
                        };
                        let rec = &records[rec_idx];
                        match run_judge_skill(
                            &cand_id, rec.ev, &rec.meta, &rec.diff, &rec.tail, experiment,
                        ) {
                            Ok(res) => {
                                let score =
                                    res.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0);
                                let notes = res.get("notes").and_then(|v| v.as_str()).unwrap_or("");
                                println!(
                                    "  [{cand_id}] judge={score:.3} {}",
                                    head_chars(notes, 85)
                                );
                                results
                                    .lock()
                                    .expect("judge results lock")
                                    .insert(rec_idx, (cand_id, res));
                            }
                            Err(err) => {
                                let mut slot = first_err.lock().expect("judge error lock");
                                if slot.is_none() {
                                    *slot = Some(err);
                                }
                            }
                        }
                    });
                }
            });

            if let Some(err) = first_err.into_inner().expect("judge error slot") {
                return Err(err);
            }
            judge_scores_by_rec = results.into_inner().expect("judge results");
        }
    }

    let mut rows = Vec::with_capacity(records.len());
    for (rec_idx, rec) in records.into_iter().enumerate() {
        let (cand_id, judge_json, judge_score) = match judge_scores_by_rec.remove(&rec_idx) {
            Some((cid, j)) => {
                let s = clamp_unit(j.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0));
                (Some(cid), Some(j), Some(s))
            }
            None => (None, None, None),
        };
        let combined = combine_scores(
            rec.ev.scale,
            rec.meta.probes.score,
            judge_score,
            rec.ev.judge_weight,
        );
        rows.push(GradedReplicate {
            candidate: cand_id,
            eval: rec.ev.id.clone(),
            config: rec.meta.config,
            target: rec.meta.target,
            rep: rec.meta.rep,
            exit_code: rec.meta.exit_code,
            wall_seconds: rec.meta.wall_seconds,
            cost_usd: rec.meta.cost_usd,
            num_turns: rec.meta.num_turns,
            slop: rec.meta.slop,
            probes: rec.meta.probes,
            judge: judge_json,
            score: combined,
        });
    }

    let config_names: Vec<String> = experiment
        .configs
        .iter()
        .map(|c| c.name.clone())
        .filter(|name| rows.iter().any(|r| r.config == *name))
        .collect();

    let mut by_config = BTreeMap::new();
    let mut by_eval_config = BTreeMap::new();
    for cfg_name in &config_names {
        let c_rows: Vec<&GradedReplicate> = rows.iter().filter(|r| r.config == *cfg_name).collect();
        let scores: Vec<f64> = c_rows.iter().map(|r| r.score).collect();
        let probe_vals: Vec<f64> = c_rows.iter().filter_map(|r| r.probes.score).collect();
        let judge_vals: Vec<f64> = c_rows
            .iter()
            .filter_map(|r| {
                r.judge
                    .as_ref()
                    .and_then(|j| j.get("score"))
                    .and_then(|v| v.as_f64())
            })
            .collect();
        let net_locs: Vec<f64> = c_rows.iter().map(|r| r.slop.net_lines as f64).collect();
        let times: Vec<f64> = c_rows.iter().map(|r| r.wall_seconds).collect();
        let costs: Vec<f64> = c_rows.iter().filter_map(|r| r.cost_usd).collect();

        by_config.insert(
            cfg_name.clone(),
            ConfigSummary {
                n: c_rows.len(),
                median_score: round_dp(median(&scores), 4),
                mean_score: round_dp(mean(&scores), 4),
                median_probe: (!probe_vals.is_empty()).then(|| round_dp(median(&probe_vals), 4)),
                median_judge: (!judge_vals.is_empty()).then(|| round_dp(median(&judge_vals), 4)),
                median_net_loc: median(&net_locs),
                median_seconds: round_dp(median(&times), 1),
                total_cost_usd: (!costs.is_empty()).then(|| round_dp(costs.iter().sum(), 3)),
            },
        );

        for ev in &experiment.evals {
            let ec_rows: Vec<&GradedReplicate> =
                c_rows.iter().copied().filter(|r| r.eval == ev.id).collect();
            if !ec_rows.is_empty() {
                let ec_scores: Vec<f64> = ec_rows.iter().map(|r| r.score).collect();
                let ec_probes: Vec<Option<f64>> = ec_rows.iter().map(|r| r.probes.score).collect();
                let ec_judges: Vec<Option<f64>> = ec_rows
                    .iter()
                    .map(|r| {
                        r.judge
                            .as_ref()
                            .and_then(|j| j.get("score"))
                            .and_then(|v| v.as_f64())
                    })
                    .collect();
                by_eval_config.insert(
                    format!("{}:{cfg_name}", ev.id),
                    EvalConfigSummary {
                        median_score: round_dp(median(&ec_scores), 4),
                        scores: ec_scores,
                        probes: ec_probes,
                        judges: ec_judges,
                    },
                );
            }
        }
    }

    let summary = ScorecardSummary {
        by_config,
        by_eval_config,
    };
    let outcome = evaluate_win_rule(&summary, &experiment.win_rule, &config_names);
    let scale = experiment
        .evals
        .first()
        .map(|e| e.scale)
        .unwrap_or(EvalScale::Unit);
    let scorecard = Scorecard {
        experiment: experiment.name.clone(),
        scale,
        summary,
        outcome,
        replicates: rows,
    };
    fs::write(
        out_root.join("scorecard.json"),
        serde_json::to_string_pretty(&scorecard)? + "\n",
    )?;
    Ok(scorecard)
}

/// Format a `Scorecard` as a concise Markdown table and win verdict.
pub fn format_markdown_report(report: &Scorecard) -> String {
    let mut lines = vec![
        format!("# Eval Scorecard: {}", report.experiment),
        String::new(),
        "| Config | n | Median Score | Probe | Judge | Median Net LOC | Median Time | Total Cost |"
            .to_string(),
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |".to_string(),
    ];
    for (cfg, stats) in &report.summary.by_config {
        let probe = stats
            .median_probe
            .map(|p| format!("{p:.3}"))
            .unwrap_or_else(|| "n/a".to_string());
        let judge = stats
            .median_judge
            .map(|j| format!("{j:.3}"))
            .unwrap_or_else(|| "n/a".to_string());
        let cost = stats
            .total_cost_usd
            .map(|c| format!("${c:.3}"))
            .unwrap_or_else(|| "n/a".to_string());
        lines.push(format!(
            "| `{cfg}` | {} | **{:.3}** | {probe} | {judge} | {:+.0} | {:.1}s | {cost} |",
            stats.n, stats.median_score, stats.median_net_loc, stats.median_seconds
        ));
    }

    if !report.outcome.comparisons.is_empty() {
        let winner = report.outcome.winner.as_deref().unwrap_or("none");
        let baseline = report.outcome.baseline.as_deref().unwrap_or("none");
        lines.push(String::new());
        lines.push(format!("**Winner:** `{winner}` (baseline `{baseline}`)"));
        for comp in &report.outcome.comparisons {
            let status = if comp.wins { "WIN" } else { "KEEP BASELINE" };
            lines.push(format!(
                "- `{}` vs `{}`: delta={:+.3}, worst_regression={:.3} → **{status}**",
                comp.config, comp.vs_baseline, comp.median_delta, comp.worst_eval_regression
            ));
        }
    }
    lines.join("\n") + "\n"
}

/// Install ONLY the winning candidate Config into `repo` (never `base_config`),
/// and optionally commit and publish a PR via `lf publish`.
pub fn apply_winning_config(
    experiment: &Experiment,
    scorecard_path: &Path,
    repo: &Path,
    commit: bool,
    publish: bool,
) -> Result<ApplyResult> {
    let report: Scorecard = serde_json::from_str(
        &fs::read_to_string(scorecard_path)
            .with_context(|| format!("read {}", scorecard_path.display()))?,
    )
    .with_context(|| format!("parse {}", scorecard_path.display()))?;

    let winner_name = report.outcome.winner.clone();
    let baseline_name = report.outcome.baseline.clone();

    let Some(ref winner_str) = winner_name else {
        return Ok(ApplyResult {
            applied: false,
            winner: None,
            baseline: baseline_name,
            reason: Some("no candidate beat baseline under win_rule".to_string()),
            touched_files: Vec::new(),
            commit: None,
            publish_output: None,
        });
    };
    if winner_name == baseline_name {
        return Ok(ApplyResult {
            applied: false,
            winner: winner_name,
            baseline: baseline_name,
            reason: Some("no candidate beat baseline under win_rule".to_string()),
            touched_files: Vec::new(),
            commit: None,
            publish_output: None,
        });
    }

    let Some(winner) = experiment.configs.iter().find(|c| c.name == *winner_str) else {
        bail!("winning config {winner_str:?} not found in experiment");
    };

    let touched = apply_config_to_repo(winner, repo)?;
    if touched.is_empty() {
        return Ok(ApplyResult {
            applied: false,
            winner: winner_name,
            baseline: baseline_name,
            reason: Some(
                "winning config has no repo-installable settings or overlay files".to_string(),
            ),
            touched_files: Vec::new(),
            commit: None,
            publish_output: None,
        });
    }

    let summary_md = format_markdown_report(&report);
    let title = format!(
        "Adopt winning Loopflow config `{}` from experiment `{}`",
        winner.name, experiment.name
    );

    let mut commit_sha = None;
    if commit || publish {
        let mut add_args = vec!["add", "--"];
        add_args.extend(touched.iter().map(String::as_str));
        git(repo, &add_args)?;
        let msg = format!("{title}\n\n{summary_md}");
        git(repo, &["commit", "-m", &msg])?;
        commit_sha = Some(git(repo, &["rev-parse", "HEAD"])?.trim().to_string());
    }

    let mut publish_output = None;
    if publish {
        let bin = default_lf_bin();
        let out = Command::new(&bin)
            .args(["publish", "--title", &title, "--body", &summary_md])
            .current_dir(repo)
            .stdin(Stdio::null())
            .output()
            .context("run lf publish")?;
        if !out.status.success() {
            bail!(
                "lf publish failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        publish_output = Some(String::from_utf8_lossy(&out.stdout).trim().to_string());
    }

    Ok(ApplyResult {
        applied: true,
        winner: winner_name,
        baseline: baseline_name,
        reason: None,
        touched_files: touched,
        commit: commit_sha,
        publish_output,
    })
}
