//! Scorer execution: deterministic (`x-command`) and LLM-as-a-judge (OFS v0.1 §5.7).

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::process::Command;

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};

use crate::ofs::{Factory, ScorerDoc, ScorerLabel};
use crate::runner;

/// Alias matching OFS scorer definition naming.
pub type ScorerDef = ScorerDoc;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Violation {
    pub file: String,
    pub line: u64,
    pub rule: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScoreOutput {
    pub scorer: String,
    pub score: f64,
    pub max: f64,
    pub rationale: String,
    #[serde(default)]
    pub violations: Vec<Violation>,
}

/// Optional run/benchmark context used to enforce OFS scorer scope (`workers`/`stages`/`scopeMode`),
/// `samplingRate`, and benchmark `successCriteria`.
#[derive(Debug, Clone, Default)]
pub struct ScoreContext<'a> {
    pub executed_stages: Option<&'a [String]>,
    pub executed_workers: Option<&'a [String]>,
    pub task_prompt: Option<&'a str>,
    pub success_criteria: Option<&'a str>,
    /// When true (automatic post-run scoring), honors OFS `samplingRate` (0 disables, <100 samples).
    pub respect_sampling: bool,
    /// Stable identifier used for deterministic sampling when `0 < samplingRate < 100`.
    pub run_id: Option<&'a str>,
}

#[derive(Debug, Deserialize)]
struct RawScorePayload {
    #[serde(default)]
    score: Option<f64>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    max: Option<f64>,
    #[serde(default)]
    rationale: String,
    #[serde(default)]
    violations: Vec<Violation>,
}

/// Check whether `scorer` applies under `ctx` per OFS v0.1 §5.7 (scope + samplingRate).
pub fn scorer_applies(scorer: &ScorerDef, ctx: &ScoreContext<'_>) -> bool {
    if ctx.respect_sampling {
        if scorer.sampling_rate <= 0.0 {
            return false;
        }
        if scorer.sampling_rate < 100.0 {
            let mut hasher = DefaultHasher::new();
            ctx.run_id.unwrap_or("run").hash(&mut hasher);
            scorer.slug.hash(&mut hasher);
            let bucket = (hasher.finish() % 10_000) as f64 / 100.0;
            if bucket >= scorer.sampling_rate {
                return false;
            }
        }
    }

    if scorer.scope_mode.as_deref() == Some("task") {
        return true;
    }
    if let Some(target_stages) = &scorer.stages {
        if let Some(exec_stages) = ctx.executed_stages {
            return exec_stages.iter().any(|s| target_stages.contains(s));
        }
        return true;
    }
    if let Some(target_workers) = &scorer.workers {
        if let Some(exec_workers) = ctx.executed_workers {
            return exec_workers.iter().any(|w| target_workers.contains(w));
        }
        return true;
    }
    true
}

/// Run a single scorer (either deterministic `x-command` or LLM-as-a-judge via the active harness).
pub fn run_scorer(
    scorer: &ScorerDef,
    worktree: &Path,
    base_ref: &str,
    transcript_path: Option<&Path>,
    model: Option<&str>,
) -> Result<ScoreOutput> {
    run_scorer_with_context(
        scorer,
        worktree,
        base_ref,
        transcript_path,
        model,
        &[],
        &ScoreContext::default(),
    )
}

/// Same as [`run_scorer`], applying client/profile environment variables to the subprocess.
pub fn run_scorer_with_env(
    scorer: &ScorerDef,
    worktree: &Path,
    base_ref: &str,
    transcript_path: Option<&Path>,
    model: Option<&str>,
    env: &[(String, String)],
) -> Result<ScoreOutput> {
    run_scorer_with_context(
        scorer,
        worktree,
        base_ref,
        transcript_path,
        model,
        env,
        &ScoreContext::default(),
    )
}

/// Run a single scorer with full OFS run/benchmark context (`task_prompt`, `success_criteria`).
#[allow(clippy::too_many_arguments)]
pub fn run_scorer_with_context(
    scorer: &ScorerDef,
    worktree: &Path,
    base_ref: &str,
    transcript_path: Option<&Path>,
    model: Option<&str>,
    env: &[(String, String)],
    ctx: &ScoreContext<'_>,
) -> Result<ScoreOutput> {
    let default_max = infer_default_max(scorer);
    if let Some(cmd) = scorer.x_command.as_deref() {
        run_command_scorer(
            scorer,
            cmd,
            worktree,
            base_ref,
            transcript_path,
            default_max,
            env,
        )
    } else {
        let resolved_model = model.or(scorer.model.as_deref());
        run_llm_scorer(
            scorer,
            worktree,
            base_ref,
            transcript_path,
            resolved_model,
            default_max,
            env,
            ctx,
        )
    }
}

/// Run all scorers defined in a factory against `worktree`.
pub fn run_all_scorers(
    factory: &Factory,
    worktree: &Path,
    base_ref: &str,
    transcript_path: Option<&Path>,
) -> Result<Vec<ScoreOutput>> {
    run_applicable_scorers(
        factory,
        worktree,
        base_ref,
        transcript_path,
        &[],
        None,
        &ScoreContext::default(),
    )
}

/// Same as [`run_all_scorers`], applying client/profile `env` and optional `model_override`.
pub fn run_all_scorers_with_profile(
    factory: &Factory,
    worktree: &Path,
    base_ref: &str,
    transcript_path: Option<&Path>,
    env: &[(String, String)],
    model_override: Option<&str>,
) -> Result<Vec<ScoreOutput>> {
    run_applicable_scorers(
        factory,
        worktree,
        base_ref,
        transcript_path,
        env,
        model_override,
        &ScoreContext::default(),
    )
}

/// Run every scorer applicable under `ctx`, respecting OFS §4 inheritance
/// (`scorer.model` -> `scorerDefaults.model`, never `workerDefaults.model`) and §5.7 scope/sampling.
#[allow(clippy::too_many_arguments)]
pub fn run_applicable_scorers(
    factory: &Factory,
    worktree: &Path,
    base_ref: &str,
    transcript_path: Option<&Path>,
    env: &[(String, String)],
    model_override: Option<&str>,
    ctx: &ScoreContext<'_>,
) -> Result<Vec<ScoreOutput>> {
    // OFS §4: Scorers inherit model from scorerDefaults ONLY, never from workerDefaults.
    let default_model = factory
        .scorer_defaults
        .as_ref()
        .and_then(|d| d.model.as_deref());

    let mut results = Vec::with_capacity(factory.scorers.len());
    for scorer in factory.scorers.values() {
        if !scorer_applies(scorer, ctx) {
            continue;
        }
        let resolved_model = model_override
            .filter(|m| !m.trim().is_empty())
            .or(scorer.model.as_deref())
            .or(default_model);
        let out = run_scorer_with_context(
            scorer,
            worktree,
            base_ref,
            transcript_path,
            resolved_model,
            env,
            ctx,
        )
        .with_context(|| format!("scorer '{}' failed", scorer.slug))?;
        results.push(out);
    }
    Ok(results)
}

/// Built-in OFS benchmark correctness scorer (§5.8 `correctnessScorer`), evaluating `successCriteria`.
#[allow(clippy::too_many_arguments)]
pub fn run_correctness_scorer(
    task_title: &str,
    task_prompt: &str,
    success_criteria: &str,
    worktree: &Path,
    base_ref: &str,
    transcript_path: Option<&Path>,
    model: Option<&str>,
    env: &[(String, String)],
) -> Result<ScoreOutput> {
    let synthetic = ScorerDoc {
        slug: "correctness".to_string(),
        name: format!("Correctness ({task_title})"),
        source_file: std::path::PathBuf::from("correctness"),
        description: Some("Built-in OFS benchmark correctness evaluator.".to_string()),
        output: "classification".to_string(),
        labels: vec![
            ScorerLabel {
                value: "pass".to_string(),
                score: 1.0,
                description: Some("Satisfies all task success criteria.".to_string()),
                extensions: Default::default(),
            },
            ScorerLabel {
                value: "partial".to_string(),
                score: 0.5,
                description: Some("Partially satisfies success criteria.".to_string()),
                extensions: Default::default(),
            },
            ScorerLabel {
                value: "fail".to_string(),
                score: 0.0,
                description: Some("Does not satisfy success criteria.".to_string()),
                extensions: Default::default(),
            },
        ],
        passing_score: 0.8,
        workers: None,
        stages: None,
        scope_mode: Some("task".to_string()),
        sampling_rate: 100.0,
        model: model.map(str::to_string),
        runner: None,
        secrets: None,
        mcp_servers: None,
        x_command: None,
        prompt: format!(
            "Verify whether the produced diff and run outputs satisfy the task's success criteria:\n\n{success_criteria}"
        ),
        extensions: Default::default(),
    };
    let ctx = ScoreContext {
        task_prompt: Some(task_prompt),
        success_criteria: Some(success_criteria),
        ..Default::default()
    };
    run_scorer_with_context(
        &synthetic,
        worktree,
        base_ref,
        transcript_path,
        model,
        env,
        &ctx,
    )
}

fn infer_default_max(scorer: &ScorerDef) -> f64 {
    if let Some(max_label) = scorer
        .labels
        .iter()
        .map(|l| l.score)
        .fold(None, |acc: Option<f64>, s| {
            Some(acc.map_or(s, |cur| cur.max(s)))
        })
    {
        if max_label > 0.0 {
            return max_label;
        }
    }
    1.0
}

fn apply_env_pairs(cmd: &mut Command, env: &[(String, String)]) {
    for (k, v) in env {
        if v.is_empty() {
            cmd.env_remove(k);
        } else {
            cmd.env(k, v);
        }
    }
}

fn run_command_scorer(
    scorer: &ScorerDef,
    cmd: &str,
    worktree: &Path,
    base_ref: &str,
    transcript_path: Option<&Path>,
    default_max: f64,
    env: &[(String, String)],
) -> Result<ScoreOutput> {
    let mut command = Command::new("sh");
    apply_env_pairs(&mut command, env);
    command
        .arg("-c")
        .arg(cmd)
        .current_dir(worktree)
        .env("LFACTORY_WORKTREE", worktree)
        .env("LFACTORY_BASE_REF", base_ref);

    if let Some(tp) = transcript_path {
        command.env("LFACTORY_TRANSCRIPT", tp);
    } else {
        command.env("LFACTORY_TRANSCRIPT", "");
    }

    let output = command.output().with_context(|| {
        format!(
            "failed to spawn x-command for scorer '{}': {}",
            scorer.slug, cmd
        )
    })?;

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();

    if !output.status.success() {
        return Err(anyhow!(
            "x-command for scorer '{}' exited with {}: stderr={}, stdout={}",
            scorer.slug,
            output.status,
            stderr.trim(),
            stdout.trim()
        ));
    }

    parse_score_json_with_labels(&stdout, &scorer.slug, default_max, &scorer.labels).with_context(
        || {
            format!(
                "failed to parse JSON output from x-command scorer '{}' (stdout: {})",
                scorer.slug,
                stdout.trim()
            )
        },
    )
}

#[allow(clippy::too_many_arguments)]
fn run_llm_scorer(
    scorer: &ScorerDef,
    worktree: &Path,
    base_ref: &str,
    transcript_path: Option<&Path>,
    model: Option<&str>,
    default_max: f64,
    env: &[(String, String)],
    ctx: &ScoreContext<'_>,
) -> Result<ScoreOutput> {
    let diff = collect_worktree_diff(worktree, base_ref);
    let prompt =
        build_llm_scorer_prompt(scorer, base_ref, transcript_path, &diff, default_max, ctx);

    let harness = runner::harness_from_env(env);
    let stdout = runner::run_harness_prompt(&harness, &prompt, worktree, model, env, false)
        .with_context(|| format!("LLM scorer '{}' failed", scorer.slug))?;

    parse_score_json_with_labels(&stdout, &scorer.slug, default_max, &scorer.labels).with_context(
        || {
            format!(
                "failed to parse JSON output from LLM scorer '{}' (stdout: {})",
                scorer.slug,
                stdout.trim()
            )
        },
    )
}

fn collect_worktree_diff(worktree: &Path, base_ref: &str) -> String {
    let range = format!("{}...HEAD", base_ref);
    let candidates: &[&[&str]] = &[&["diff", &range], &["diff", base_ref], &["diff"]];

    for args in candidates {
        if let Ok(out) = Command::new("git")
            .args(*args)
            .current_dir(worktree)
            .output()
        {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout).to_string();
                if !text.trim().is_empty() {
                    return truncate_diff(text, 100_000);
                }
            }
        }
    }

    "(no diff)".to_string()
}

fn truncate_diff(mut diff: String, max_bytes: usize) -> String {
    if diff.len() <= max_bytes {
        return diff;
    }
    let mut end = max_bytes;
    while end > 0 && !diff.is_char_boundary(end) {
        end -= 1;
    }
    diff.truncate(end);
    diff.push_str("\n... (diff truncated)\n");
    diff
}

fn build_llm_scorer_prompt(
    scorer: &ScorerDef,
    base_ref: &str,
    transcript_path: Option<&Path>,
    diff: &str,
    default_max: f64,
    ctx: &ScoreContext<'_>,
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "You are an automated code and process scorer: {} ({}).\n",
        scorer.name, scorer.slug
    ));
    if let Some(desc) = &scorer.description {
        out.push_str(&format!("Description: {}\n", desc));
    }
    if !scorer.labels.is_empty() {
        out.push_str(&format!(
            "\nScoring labels (passingScore: {}):\n",
            scorer.passing_score
        ));
        for l in &scorer.labels {
            let desc = l.description.as_deref().unwrap_or("");
            out.push_str(&format!("- {} (score {}): {}\n", l.value, l.score, desc));
        }
    }
    if let Some(task) = ctx.task_prompt.filter(|s| !s.trim().is_empty()) {
        out.push_str(&format!("\nTask prompt:\n{}\n", task.trim()));
    }
    if let Some(criteria) = ctx.success_criteria.filter(|s| !s.trim().is_empty()) {
        out.push_str(&format!("\nTask success criteria:\n{}\n", criteria.trim()));
    }
    out.push_str(&format!("\nRubric:\n{}\n", scorer.prompt.trim()));
    out.push_str(&format!("\nBase git ref: {}\n", base_ref));
    if let Some(tp) = transcript_path {
        out.push_str(&format!("Transcript path: {}\n", tp.display()));
    }
    out.push_str("\nGit diff:\n```diff\n");
    out.push_str(diff);
    out.push_str("\n```\n");
    out.push_str(&format!(
        "\nReturn ONLY a single JSON object (no markdown fences, no commentary) with this exact schema:\n\
         {{\"label\": \"<one of the scoring label values>\", \"score\": <matching number between 0 and {}>, \"max\": {}, \"rationale\": \"<string>\", \"violations\": [{{\"file\": \"<path>\", \"line\": <integer>, \"rule\": \"<string>\"}}]}}\n",
        default_max, default_max
    ));
    out
}

/// Parse a scorer response from either direct JSON or a Claude `--output-format json` envelope.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn parse_score_json(
    raw: &str,
    scorer_slug: &str,
    default_max: f64,
) -> Result<ScoreOutput> {
    parse_score_json_with_labels(raw, scorer_slug, default_max, &[])
}

pub(crate) fn parse_score_json_with_labels(
    raw: &str,
    scorer_slug: &str,
    default_max: f64,
    labels: &[ScorerLabel],
) -> Result<ScoreOutput> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("empty scorer output"));
    }

    // 1. Direct JSON object or Claude envelope JSON object.
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        if let Some(parsed) = extract_score_from_value(&value, scorer_slug, default_max, labels) {
            return Ok(parsed);
        }
    }

    // 2. Try parsing individual lines (e.g. stream-json / NDJSON), searching from last to first.
    for line in trimmed.lines().rev() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(line) {
            if let Some(parsed) = extract_score_from_value(&value, scorer_slug, default_max, labels)
            {
                return Ok(parsed);
            }
        }
    }

    // 3. Try extracting a JSON object from markdown fences or surrounding prose.
    if let Some(parsed) = extract_score_from_text(trimmed, scorer_slug, default_max, labels) {
        return Ok(parsed);
    }

    Err(anyhow!(
        "could not locate valid score JSON in output: {}",
        trimmed
    ))
}

fn extract_score_from_value(
    value: &serde_json::Value,
    scorer_slug: &str,
    default_max: f64,
    labels: &[ScorerLabel],
) -> Option<ScoreOutput> {
    // Direct payload: {"score": ..., ...} or {"label": "...", ...}
    if value.get("score").is_some() || value.get("label").is_some() {
        if let Ok(payload) = serde_json::from_value::<RawScorePayload>(value.clone()) {
            let score = payload.score.or_else(|| {
                payload.label.as_deref().and_then(|lbl| {
                    labels
                        .iter()
                        .find(|l| l.value.eq_ignore_ascii_case(lbl.trim()))
                        .map(|l| l.score)
                })
            });
            if let Some(score) = score {
                return Some(ScoreOutput {
                    scorer: scorer_slug.to_string(),
                    score,
                    max: payload.max.unwrap_or(default_max),
                    rationale: payload.rationale,
                    violations: payload.violations,
                });
            }
        }
    }

    // Claude CLI `--output-format json` envelope: {"type": "result", "result": "..."}
    if let Some(result_field) = value.get("result") {
        match result_field {
            serde_json::Value::String(s) => {
                if let Some(parsed) = extract_score_from_text(s, scorer_slug, default_max, labels) {
                    return Some(parsed);
                }
            }
            serde_json::Value::Object(_) => {
                if let Some(parsed) =
                    extract_score_from_value(result_field, scorer_slug, default_max, labels)
                {
                    return Some(parsed);
                }
            }
            _ => {}
        }
    }

    // Claude structured_output field if present
    if let Some(structured) = value.get("structured_output") {
        if let Some(parsed) = extract_score_from_value(structured, scorer_slug, default_max, labels)
        {
            return Some(parsed);
        }
    }

    None
}

fn extract_score_from_text(
    text: &str,
    scorer_slug: &str,
    default_max: f64,
    labels: &[ScorerLabel],
) -> Option<ScoreOutput> {
    let trimmed = text.trim();

    // Direct parse of the string itself.
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
        if let Some(parsed) = extract_score_from_value(&val, scorer_slug, default_max, labels) {
            return Some(parsed);
        }
    }

    // Strip markdown code fence if present.
    let stripped = strip_code_fences(trimmed);
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(stripped) {
        if let Some(parsed) = extract_score_from_value(&val, scorer_slug, default_max, labels) {
            return Some(parsed);
        }
    }

    // Locate the first balanced `{ ... }` substring that parses as a score payload.
    let bytes = trimmed.as_bytes();
    for (start, &b) in bytes.iter().enumerate() {
        if b != b'{' {
            continue;
        }
        if let Some(end) = find_balanced_object_end(trimmed, start) {
            let candidate = &trimmed[start..=end];
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(candidate) {
                if let Some(parsed) =
                    extract_score_from_value(&val, scorer_slug, default_max, labels)
                {
                    return Some(parsed);
                }
            }
        }
    }

    None
}

fn strip_code_fences(s: &str) -> &str {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix("```") {
        let rest = rest
            .strip_prefix("json")
            .or_else(|| rest.strip_prefix("JSON"))
            .unwrap_or(rest);
        let rest = rest.trim_start_matches(['\r', '\n']);
        if let Some(inner) = rest.strip_suffix("```") {
            return inner.trim();
        }
    }
    s
}

fn find_balanced_object_end(s: &str, start: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escape = false;

    for (rel_idx, ch) in s[start..].char_indices() {
        if in_string {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(start + rel_idx);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_direct_score_json() {
        let raw = r#"{"score": 0.75, "max": 1.0, "rationale": "good", "violations": [{"file": "src/a.php", "line": 12, "rule": "no-comments"}]}"#;
        let out = parse_score_json(raw, "conventions", 1.0).unwrap();
        assert_eq!(out.scorer, "conventions");
        assert_eq!(out.score, 0.75);
        assert_eq!(out.max, 1.0);
        assert_eq!(out.rationale, "good");
        assert_eq!(out.violations.len(), 1);
        assert_eq!(out.violations[0].file, "src/a.php");
        assert_eq!(out.violations[0].line, 12);
    }

    #[test]
    fn parses_label_only_score_json() {
        let labels = vec![
            ScorerLabel {
                value: "approve".into(),
                score: 1.0,
                description: None,
                extensions: Default::default(),
            },
            ScorerLabel {
                value: "block".into(),
                score: 0.0,
                description: None,
                extensions: Default::default(),
            },
        ];
        let raw = r#"{"label": "approve", "rationale": "clean"}"#;
        let out = parse_score_json_with_labels(raw, "quality", 1.0, &labels).unwrap();
        assert_eq!(out.score, 1.0);
        assert_eq!(out.max, 1.0);
    }

    #[test]
    fn parses_claude_envelope_with_fenced_json() {
        let raw = r#"{"type":"result","subtype":"success","result":"```json\n{\"score\": 1, \"max\": 1, \"rationale\": \"clean\", \"violations\": []}\n```"}"#;
        let out = parse_score_json(raw, "conventions", 1.0).unwrap();
        assert_eq!(out.score, 1.0);
        assert_eq!(out.max, 1.0);
        assert_eq!(out.rationale, "clean");
        assert!(out.violations.is_empty());
    }

    #[test]
    fn parses_claude_envelope_with_prose_around_json() {
        let raw = r#"{"type":"result","result":"Here is my evaluation:\n{\"score\": 0.5, \"rationale\": \"one comment\"}\nDone."}"#;
        let out = parse_score_json(raw, "conventions", 1.0).unwrap();
        assert_eq!(out.score, 0.5);
        assert_eq!(out.max, 1.0);
        assert_eq!(out.rationale, "one comment");
    }

    #[test]
    fn scorer_applies_respects_scope_and_sampling_rate() {
        let mut sc = ScorerDoc {
            slug: "plan-check".into(),
            name: "Plan Check".into(),
            source_file: std::path::PathBuf::from("scorers/plan-check/scorer.md"),
            description: None,
            output: "classification".into(),
            labels: vec![],
            passing_score: 0.8,
            workers: None,
            stages: Some(vec!["plan".into()]),
            scope_mode: None,
            sampling_rate: 0.0,
            model: None,
            runner: None,
            secrets: None,
            mcp_servers: None,
            x_command: None,
            prompt: "rubric".into(),
            extensions: Default::default(),
        };
        let stages_hit = vec!["plan".to_string(), "implement".to_string()];
        let stages_miss = vec!["implement".to_string()];

        // samplingRate == 0 skips automatic scoring, runs manual scoring when stage matches.
        assert!(!scorer_applies(
            &sc,
            &ScoreContext {
                executed_stages: Some(&stages_hit),
                respect_sampling: true,
                ..Default::default()
            }
        ));
        assert!(scorer_applies(
            &sc,
            &ScoreContext {
                executed_stages: Some(&stages_hit),
                respect_sampling: false,
                ..Default::default()
            }
        ));
        // Stage mismatch skips even when samplingRate == 100.
        sc.sampling_rate = 100.0;
        assert!(!scorer_applies(
            &sc,
            &ScoreContext {
                executed_stages: Some(&stages_miss),
                respect_sampling: true,
                ..Default::default()
            }
        ));
    }
}
