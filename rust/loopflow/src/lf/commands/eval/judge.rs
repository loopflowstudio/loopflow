//! Blinded Judge Skill execution, win-rule evaluation, Markdown reporting, and winner adoption.

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use regex::Regex;
use serde_json::{json, Map as JsonMap, Value as JsonValue};
use sha2::{Digest, Sha256};

use super::model::{apply_config_to_repo, resolve_path, Eval, EvalScale, Experiment, WinRule};
use super::sandbox::{
    clamp_nonneg, clamp_unit, clean_command, git, resolve_lf_bin, run_with_timeout, tail_chars,
    ProbeResult, ReplicateResult, SlopMetrics,
};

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
    diff_text: &str,
    transcript_tail: &str,
    probes: &ProbeResult,
    slop: &SlopMetrics,
    experiment: &Experiment,
) -> Result<JsonValue> {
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
            serde_json::to_string_pretty(probes)?
        ),
        format!(
            "## Structural metrics\n```json\n{}\n```",
            serde_json::to_string_pretty(slop)?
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

    let mut judge_skill = ev.judge.clone();
    let local_judge = resolve_path(&ev.root, &ev.judge);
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

    let lf_bin = resolve_lf_bin(experiment.judge_lf_bin.as_deref());
    let home_str = judge_home.to_string_lossy().into_owned();
    let mut cmd = Command::new(&lf_bin);
    cmd.arg("-b").current_dir(td.path());
    if let Some(ref agent) = experiment.judge_agent {
        cmd.args(["-a", agent]);
    }
    cmd.args(["skill", &judge_skill, &message]);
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

/// Compare candidate configs against baseline and pick the winner (higher is always better).
pub fn evaluate_win_rule(
    summary: &JsonValue,
    rule: &WinRule,
    config_order: &[String],
) -> JsonValue {
    if config_order.is_empty() {
        return json!({"baseline": null, "winner": null, "comparisons": []});
    }
    let baseline = match rule.baseline.as_deref() {
        Some(b) if config_order.iter().any(|c| c == b) => b.to_string(),
        _ => config_order[0].clone(),
    };
    let by_config = summary.get("by_config").and_then(|v| v.as_object());
    let by_eval_config = summary.get("by_eval_config").and_then(|v| v.as_object());

    let base_stats = by_config.and_then(|m| m.get(&baseline));
    let base_med = base_stats
        .and_then(|s| s.get("median_score"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let base_cost = base_stats
        .and_then(|s| s.get("total_cost_usd"))
        .and_then(|v| v.as_f64());

    let mut comparisons = Vec::new();
    let mut winner = baseline.clone();
    let mut winner_med = base_med;

    for cfg in config_order {
        if *cfg == baseline {
            continue;
        }
        let cfg_stats = by_config.and_then(|m| m.get(cfg));
        let cfg_med = cfg_stats
            .and_then(|s| s.get("median_score"))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let delta = round_dp(cfg_med - base_med, 4);

        let mut worst_reg = 0.0f64;
        if let Some(ec_map) = by_eval_config {
            for (key, row) in ec_map {
                let Some((eval_id, cfg_name)) = key.split_once(':') else {
                    continue;
                };
                if cfg_name != cfg {
                    continue;
                }
                if let Some(base_row) = ec_map.get(&format!("{eval_id}:{baseline}")) {
                    let b_med = base_row
                        .get("median_score")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0);
                    let c_med = row
                        .get("median_score")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0);
                    worst_reg = worst_reg.max(b_med - c_med);
                }
            }
        }

        let cfg_cost = cfg_stats
            .and_then(|s| s.get("total_cost_usd"))
            .and_then(|v| v.as_f64());
        let cost_ok = match (rule.max_cost_ratio, base_cost, cfg_cost) {
            (Some(max_ratio), Some(bc), Some(cc)) if bc > 0.0 => (cc / bc) <= max_ratio,
            _ => true,
        };

        let passes =
            delta >= rule.min_median_delta && worst_reg <= rule.max_eval_regression && cost_ok;
        comparisons.push(json!({
            "config": cfg,
            "vs_baseline": baseline,
            "median_delta": delta,
            "worst_eval_regression": round_dp(worst_reg, 4),
            "cost_ok": cost_ok,
            "wins": passes,
        }));
        if passes && cfg_med > winner_med {
            winner = cfg.clone();
            winner_med = cfg_med;
        }
    }

    json!({
        "baseline": baseline,
        "winner": winner,
        "comparisons": comparisons,
    })
}

/// Run each eval's blinded Judge Skill over completed replicates and write `scorecard.json`.
pub fn grade_and_report(
    experiment: &Experiment,
    out_root: &Path,
    workers: usize,
) -> Result<JsonValue> {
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

    let order = deterministic_shuffle(records.len(), 20261204);
    let mut blind_key = BTreeMap::new();
    let mut jobs = VecDeque::with_capacity(order.len());
    for (idx, rec_idx) in order.into_iter().enumerate() {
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
    let judge_scores: Mutex<BTreeMap<String, JsonValue>> = Mutex::new(BTreeMap::new());
    let first_err: Mutex<Option<anyhow::Error>> = Mutex::new(None);
    let worker_count = workers.max(1).min(records.len().max(1));

    std::thread::scope(|s| {
        for _ in 0..worker_count {
            s.spawn(|| loop {
                let job = {
                    let mut q = queue.lock().expect("job queue lock");
                    q.pop_front()
                };
                let Some((cand_id, rec_idx)) = job else {
                    break;
                };
                let rec = &records[rec_idx];
                match run_judge_skill(
                    &cand_id,
                    rec.ev,
                    &rec.diff,
                    &rec.tail,
                    &rec.meta.probes,
                    &rec.meta.slop,
                    experiment,
                ) {
                    Ok(res) => {
                        let score = res.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0);
                        let notes = res.get("notes").and_then(|v| v.as_str()).unwrap_or("");
                        println!("  [{cand_id}] judge={score:.3} {}", head_chars(notes, 85));
                        judge_scores
                            .lock()
                            .expect("judge scores lock")
                            .insert(cand_id, res);
                    }
                    Err(err) => {
                        let mut slot = first_err.lock().expect("error slot lock");
                        if slot.is_none() {
                            *slot = Some(err);
                        }
                    }
                }
            });
        }
    });

    if let Some(err) = first_err.into_inner().expect("error slot") {
        return Err(err);
    }
    let judge_scores = judge_scores.into_inner().expect("judge scores");

    struct Row {
        eval: String,
        config: String,
        score: f64,
        probe: Option<f64>,
        judge_score: f64,
        net_lines: i64,
        wall_seconds: f64,
        cost_usd: Option<f64>,
        json: JsonValue,
    }

    let mut rows = Vec::with_capacity(blind_key.len());
    for (cid, info) in &blind_key {
        let eval_id = info["eval"].as_str().expect("eval id");
        let cfg_name = info["config"].as_str().expect("config name");
        let rep = info["rep"].as_u64().expect("rep number");
        let rdir = out_root.join(eval_id).join(format!("{cfg_name}_r{rep}"));
        let meta: ReplicateResult =
            serde_json::from_str(&fs::read_to_string(rdir.join("result.json"))?)?;
        let j = judge_scores
            .get(cid)
            .cloned()
            .unwrap_or_else(|| json!({"candidate": cid, "score": 0.0}));
        let j_score = clamp_unit(j.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0));
        let p_score = meta.probes.score;
        let ev_obj = eval_map[eval_id];
        let combined = match (ev_obj.scale, p_score) {
            (EvalScale::Unbounded, Some(p)) => clamp_nonneg(p),
            (EvalScale::Unit, Some(p)) => clamp_unit(0.7 * p + 0.3 * j_score),
            (_, None) => j_score,
        };
        let mut row_json = serde_json::to_value(&meta)?;
        if let Some(obj) = row_json.as_object_mut() {
            obj.insert("candidate".to_string(), json!(cid));
            obj.insert("judge".to_string(), j);
            obj.insert("score".to_string(), json!(combined));
        }
        rows.push(Row {
            eval: eval_id.to_string(),
            config: cfg_name.to_string(),
            score: combined,
            probe: p_score,
            judge_score: j_score,
            net_lines: meta.slop.net_lines,
            wall_seconds: meta.wall_seconds,
            cost_usd: meta.cost_usd,
            json: row_json,
        });
    }

    let config_names: Vec<String> = experiment
        .configs
        .iter()
        .map(|c| c.name.clone())
        .filter(|name| rows.iter().any(|r| r.config == *name))
        .collect();

    let mut by_config = JsonMap::new();
    let mut by_eval_config = JsonMap::new();
    for cfg_name in &config_names {
        let c_rows: Vec<&Row> = rows.iter().filter(|r| r.config == *cfg_name).collect();
        let scores: Vec<f64> = c_rows.iter().map(|r| r.score).collect();
        let probe_vals: Vec<f64> = c_rows.iter().filter_map(|r| r.probe).collect();
        let judge_vals: Vec<f64> = c_rows.iter().map(|r| r.judge_score).collect();
        let net_locs: Vec<f64> = c_rows.iter().map(|r| r.net_lines as f64).collect();
        let times: Vec<f64> = c_rows.iter().map(|r| r.wall_seconds).collect();
        let costs: Vec<f64> = c_rows.iter().filter_map(|r| r.cost_usd).collect();

        by_config.insert(
            cfg_name.clone(),
            json!({
                "n": c_rows.len(),
                "median_score": round_dp(median(&scores), 4),
                "mean_score": round_dp(mean(&scores), 4),
                "median_probe": (!probe_vals.is_empty()).then(|| round_dp(median(&probe_vals), 4)),
                "median_judge": round_dp(median(&judge_vals), 4),
                "median_net_loc": median(&net_locs),
                "median_seconds": round_dp(median(&times), 1),
                "total_cost_usd": (!costs.is_empty()).then(|| round_dp(costs.iter().sum(), 3)),
            }),
        );

        for ev in &experiment.evals {
            let ec_rows: Vec<&Row> = c_rows.iter().copied().filter(|r| r.eval == ev.id).collect();
            if !ec_rows.is_empty() {
                let ec_scores: Vec<f64> = ec_rows.iter().map(|r| r.score).collect();
                let ec_probes: Vec<Option<f64>> = ec_rows.iter().map(|r| r.probe).collect();
                let ec_judges: Vec<f64> = ec_rows.iter().map(|r| r.judge_score).collect();
                by_eval_config.insert(
                    format!("{}:{cfg_name}", ev.id),
                    json!({
                        "scores": ec_scores,
                        "probes": ec_probes,
                        "judges": ec_judges,
                        "median_score": round_dp(median(&ec_scores), 4),
                    }),
                );
            }
        }
    }

    let summary = json!({
        "by_config": by_config,
        "by_eval_config": by_eval_config,
    });
    let outcome = evaluate_win_rule(&summary, &experiment.win_rule, &config_names);
    let replicate_values: Vec<JsonValue> = rows.into_iter().map(|r| r.json).collect();
    let report = json!({
        "experiment": experiment.name,
        "summary": summary,
        "outcome": outcome,
        "replicates": replicate_values,
    });
    fs::write(
        out_root.join("scorecard.json"),
        serde_json::to_string_pretty(&report)? + "\n",
    )?;
    Ok(report)
}

/// Format a `scorecard.json` payload as a concise Markdown table and win verdict.
pub fn format_markdown_report(report: &JsonValue) -> String {
    let exp_name = report
        .get("experiment")
        .and_then(|v| v.as_str())
        .unwrap_or("experiment");
    let mut lines = vec![
        format!("# Experiment Scorecard: {exp_name}"),
        String::new(),
        "| Config | n | Median Score | Probe | Judge | Median Net LOC | Median Time | Total Cost |"
            .to_string(),
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |".to_string(),
    ];
    if let Some(by_config) = report
        .get("summary")
        .and_then(|s| s.get("by_config"))
        .and_then(|v| v.as_object())
    {
        for (cfg, stats) in by_config {
            let n = stats.get("n").and_then(|v| v.as_u64()).unwrap_or(0);
            let med = stats
                .get("median_score")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let probe = stats
                .get("median_probe")
                .and_then(|v| v.as_f64())
                .map(|p| format!("{p:.3}"))
                .unwrap_or_else(|| "n/a".to_string());
            let judge = stats
                .get("median_judge")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let net_loc = stats
                .get("median_net_loc")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let secs = stats
                .get("median_seconds")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let cost = stats
                .get("total_cost_usd")
                .and_then(|v| v.as_f64())
                .map(|c| format!("${c:.3}"))
                .unwrap_or_else(|| "n/a".to_string());
            lines.push(format!(
                "| `{cfg}` | {n} | **{med:.3}** | {probe} | {judge:.3} | {net_loc:+.0} | {secs:.1}s | {cost} |"
            ));
        }
    }

    let outcome = report.get("outcome");
    let winner = outcome
        .and_then(|o| o.get("winner"))
        .and_then(|v| v.as_str())
        .unwrap_or("none");
    let baseline = outcome
        .and_then(|o| o.get("baseline"))
        .and_then(|v| v.as_str())
        .unwrap_or("none");
    lines.push(String::new());
    lines.push(format!("**Winner:** `{winner}` (baseline `{baseline}`)"));
    if let Some(comparisons) = outcome
        .and_then(|o| o.get("comparisons"))
        .and_then(|v| v.as_array())
    {
        for comp in comparisons {
            let cfg = comp.get("config").and_then(|v| v.as_str()).unwrap_or("");
            let vs = comp
                .get("vs_baseline")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let delta = comp
                .get("median_delta")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let reg = comp
                .get("worst_eval_regression")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let status = if comp.get("wins").and_then(|v| v.as_bool()).unwrap_or(false) {
                "WIN"
            } else {
                "KEEP BASELINE"
            };
            lines.push(format!(
                "- `{cfg}` vs `{vs}`: delta={delta:+.3}, worst_regression={reg:.3} → **{status}**"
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
    lf_bin: Option<&str>,
) -> Result<JsonValue> {
    let report: JsonValue = serde_json::from_str(&fs::read_to_string(scorecard_path)?)
        .with_context(|| format!("parse {}", scorecard_path.display()))?;
    let outcome = report.get("outcome");
    let winner_name = outcome
        .and_then(|o| o.get("winner"))
        .and_then(|v| v.as_str());
    let baseline_name = outcome
        .and_then(|o| o.get("baseline"))
        .and_then(|v| v.as_str());

    let Some(winner_name) = winner_name else {
        return Ok(json!({
            "applied": false,
            "winner": null,
            "baseline": baseline_name,
            "reason": "no candidate beat baseline under win_rule",
        }));
    };
    if Some(winner_name) == baseline_name {
        return Ok(json!({
            "applied": false,
            "winner": winner_name,
            "baseline": baseline_name,
            "reason": "no candidate beat baseline under win_rule",
        }));
    }

    let Some(winner) = experiment.configs.iter().find(|c| c.name == winner_name) else {
        bail!("winning config {winner_name:?} not found in experiment");
    };

    let touched = apply_config_to_repo(winner, repo)?;
    if touched.is_empty() {
        return Ok(json!({
            "applied": false,
            "winner": winner_name,
            "baseline": baseline_name,
            "reason": "winning config has no repo-installable settings, soul, or overlay files",
        }));
    }

    let summary_md = format_markdown_report(&report);
    let title = format!(
        "Adopt winning Loopflow config `{}` from experiment `{}`",
        winner.name, experiment.name
    );
    let mut result = json!({
        "applied": true,
        "winner": winner_name,
        "baseline": baseline_name,
        "touched_files": touched,
    });

    if commit || publish {
        let mut add_args = vec!["add", "--"];
        add_args.extend(touched.iter().map(String::as_str));
        git(repo, &add_args)?;
        let msg = format!("{title}\n\n{summary_md}");
        git(repo, &["commit", "-m", &msg])?;
        let sha = git(repo, &["rev-parse", "HEAD"])?.trim().to_string();
        result["commit"] = json!(sha);
    }

    if publish {
        let bin = resolve_lf_bin(lf_bin);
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
        result["publish_output"] = json!(String::from_utf8_lossy(&out.stdout).trim());
    }

    Ok(result)
}
