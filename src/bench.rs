//! Benchmark suite execution and ref-vs-ref comparison (Milestone M5).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ofs::{self, BenchmarkTask, Factory, StartingRepoRef};
use crate::runner::{self, GatePolicy};
use crate::scorers::{self, ScoreOutput};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchTaskResult {
    pub task: String,
    pub factory_ref: String,
    pub run_id: String,
    pub status: String,
    pub score: f64,
    pub max: f64,
    pub cost_usd: f64,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub scores: Vec<ScoreOutput>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchSuiteResult {
    pub factory_name: String,
    pub suite: String,
    pub factory_ref: String,
    pub tasks: Vec<BenchTaskResult>,
}

struct BenchWorktreeGuard {
    repo: PathBuf,
    worktree: PathBuf,
    branch: String,
    active: bool,
}

impl BenchWorktreeGuard {
    fn new(repo: PathBuf, worktree: PathBuf, branch: String) -> Self {
        Self {
            repo,
            worktree,
            branch,
            active: true,
        }
    }

    fn cleanup(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        let _ = runner::remove_worktree(&self.repo, &self.worktree);
        if self.worktree.exists() {
            let _ = fs::remove_dir_all(&self.worktree);
        }
        let _ = Command::new("git")
            .arg("-C")
            .arg(&self.repo)
            .args(["branch", "-D", &self.branch])
            .output();
    }
}

impl Drop for BenchWorktreeGuard {
    fn drop(&mut self) {
        self.cleanup();
    }
}

/// Export `factory_repo` at `git_ref` into a directory under `cache_root` using `git archive`,
/// so the factory repository's working tree and checked-out branch are never disturbed.
///
/// If `targets.local.yaml` exists in `factory_repo` (typically gitignored) and is not present
/// in the archive, it is copied into the exported directory so local target paths still resolve.
pub fn checkout_factory_ref(
    factory_repo: &Path,
    git_ref: &str,
    cache_root: &Path,
) -> Result<PathBuf> {
    let rev_spec = format!("{git_ref}^{{commit}}");
    let rev_out = Command::new("git")
        .arg("-C")
        .arg(factory_repo)
        .args(["rev-parse", "--verify", &rev_spec])
        .output()
        .with_context(|| {
            format!(
                "failed to run git rev-parse for '{}' in {}",
                git_ref,
                factory_repo.display()
            )
        })?;

    if !rev_out.status.success() {
        bail!(
            "git ref '{}' not found in {}: {}",
            git_ref,
            factory_repo.display(),
            String::from_utf8_lossy(&rev_out.stderr).trim()
        );
    }

    let sha = String::from_utf8_lossy(&rev_out.stdout).trim().to_string();
    let short_sha = &sha[..sha.len().min(12)];
    let ref_slug = sanitize_path_component(git_ref);
    let factory_slug = factory_repo
        .file_name()
        .and_then(|n| n.to_str())
        .map(sanitize_path_component)
        .unwrap_or_else(|| "factory".to_string());

    let refs_root = cache_root.join("factory-refs").join(&factory_slug);
    fs::create_dir_all(&refs_root).with_context(|| {
        format!(
            "failed to create factory-refs cache dir {}",
            refs_root.display()
        )
    })?;

    let dest = refs_root.join(format!("{}-{}", ref_slug, short_sha));
    if dest.exists() {
        fs::remove_dir_all(&dest).with_context(|| {
            format!(
                "failed to clean existing factory ref dir {}",
                dest.display()
            )
        })?;
    }
    fs::create_dir_all(&dest)?;

    let tar_path = refs_root.join(format!("archive-{}.tar", Uuid::new_v4()));
    let archive_out = Command::new("git")
        .arg("-C")
        .arg(factory_repo)
        .args(["archive", "--format=tar", "--output"])
        .arg(&tar_path)
        .arg(&sha)
        .output()
        .with_context(|| {
            format!(
                "failed to run git archive for '{}' in {}",
                git_ref,
                factory_repo.display()
            )
        })?;

    if !archive_out.status.success() {
        let _ = fs::remove_file(&tar_path);
        bail!(
            "git archive failed for '{}' in {}: {}",
            git_ref,
            factory_repo.display(),
            String::from_utf8_lossy(&archive_out.stderr).trim()
        );
    }

    let tar_out = Command::new("tar")
        .arg("-xf")
        .arg(&tar_path)
        .arg("-C")
        .arg(&dest)
        .output()
        .with_context(|| format!("failed to extract archive {}", tar_path.display()))?;

    let _ = fs::remove_file(&tar_path);

    if !tar_out.status.success() {
        bail!(
            "tar extract failed for '{}': {}",
            git_ref,
            String::from_utf8_lossy(&tar_out.stderr).trim()
        );
    }

    // The archive holds the whole repository; the factory may be one of its subfolders.
    let prefix_out = Command::new("git")
        .arg("-C")
        .arg(factory_repo)
        .args(["rev-parse", "--show-prefix"])
        .output()
        .context("failed to run git rev-parse --show-prefix")?;
    let dest = dest.join(String::from_utf8_lossy(&prefix_out.stdout).trim());

    // Preserve gitignored `targets.local.yaml` from the source factory directory.
    let src_targets = factory_repo.join("targets.local.yaml");
    let dst_targets = dest.join("targets.local.yaml");
    if src_targets.exists() && !dst_targets.exists() {
        fs::copy(&src_targets, &dst_targets).with_context(|| {
            format!(
                "failed to copy targets.local.yaml to {}",
                dst_targets.display()
            )
        })?;
    }

    Ok(dest)
}

/// Run a benchmark suite against `factory_path` (optionally checked out at `factory_ref`).
pub fn run_benchmark_suite(
    factory_path: &Path,
    suite_name: &str,
    factory_ref: Option<&str>,
    lfactory_bin: &Path,
    data_root: &Path,
    cache_root: &Path,
) -> Result<BenchSuiteResult> {
    run_benchmark_suite_with_profile(
        factory_path,
        suite_name,
        factory_ref,
        lfactory_bin,
        data_root,
        cache_root,
        &[],
        None,
    )
}

/// Same as [`run_benchmark_suite`], applying client/profile `env` and optional `model_override`.
#[allow(clippy::too_many_arguments)]
pub fn run_benchmark_suite_with_profile(
    factory_path: &Path,
    suite_name: &str,
    factory_ref: Option<&str>,
    lfactory_bin: &Path,
    data_root: &Path,
    cache_root: &Path,
    env: &[(String, String)],
    model_override: Option<&str>,
) -> Result<BenchSuiteResult> {
    let (effective_factory_dir, resolved_ref) = match factory_ref {
        Some(git_ref) => {
            let dir = checkout_factory_ref(factory_path, git_ref, cache_root)?;
            (dir, git_ref.to_string())
        }
        None => {
            let label = detect_git_ref(factory_path).unwrap_or_else(|| "working-tree".to_string());
            (factory_path.to_path_buf(), label)
        }
    };

    let factory = ofs::load_factory(&effective_factory_dir).map_err(|errs| {
        let joined = errs
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ");
        anyhow!(
            "failed to load factory at {}: {}",
            effective_factory_dir.display(),
            joined
        )
    })?;

    let suite = factory.benchmarks.get(suite_name).ok_or_else(|| {
        let avail: Vec<&str> = factory.benchmarks.keys().map(String::as_str).collect();
        anyhow!(
            "benchmark suite '{}' not found in factory '{}' (available: [{}])",
            suite_name,
            factory.name,
            avail.join(", ")
        )
    })?;

    let gate_policy = parse_gate_policy(suite.x_gate_policy.as_deref())?;
    let mut task_results = Vec::with_capacity(suite.tasks.len());

    for (task_slug, task) in &suite.tasks {
        let (target_repo, base_sha) = resolve_task_target(&factory, task).with_context(|| {
            format!(
                "failed to resolve target repository for benchmark task '{}'",
                task_slug
            )
        })?;

        let run_id = Uuid::new_v4().to_string();
        let session_id = Uuid::new_v4().to_string();
        let branch = format!(
            "bench/{}-{}",
            runner::slugify_branch(task_slug),
            &run_id[..8]
        );
        let worktree_dir = data_root
            .join("bench-worktrees")
            .join(&factory.name)
            .join(&run_id);

        let wt_info =
            runner::create_worktree(&target_repo, &worktree_dir, &branch, base_sha.as_deref())
                .with_context(|| {
                    format!(
                        "failed to create benchmark worktree for task '{}' in {}",
                        task_slug,
                        target_repo.display()
                    )
                })?;

        let mut wt_guard =
            BenchWorktreeGuard::new(target_repo.clone(), wt_info.path.clone(), branch);

        let mut gen_cfg =
            runner::generate_run_config(&factory, &run_id, &session_id, lfactory_bin, cache_root)?;
        gen_cfg.env = env.to_vec();
        gen_cfg.model = model_override
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_string);

        let headless = runner::run_headless(
            &factory,
            &run_id,
            &session_id,
            &task.prompt,
            &wt_info.path,
            &gen_cfg,
            gate_policy,
        )
        .with_context(|| format!("headless run failed for benchmark task '{}'", task_slug))?;

        let scores = run_suite_scorers(
            &factory,
            suite.scorers.as_deref(),
            &wt_info.path,
            &wt_info.base_sha,
            headless.transcript_path.as_deref(),
            env,
            model_override,
        )
        .with_context(|| format!("scorers failed for benchmark task '{}'", task_slug))?;

        let total_score: f64 = scores.iter().map(|s| s.score).sum();
        let total_max: f64 = scores.iter().map(|s| s.max).sum();

        wt_guard.cleanup();

        task_results.push(BenchTaskResult {
            task: task_slug.clone(),
            factory_ref: resolved_ref.clone(),
            run_id,
            status: headless.status,
            score: total_score,
            max: total_max,
            cost_usd: headless.cost_usd,
            tokens_in: headless.tokens_in,
            tokens_out: headless.tokens_out,
            scores,
        });
    }

    Ok(BenchSuiteResult {
        factory_name: factory.name,
        suite: suite.slug.clone(),
        factory_ref: resolved_ref,
        tasks: task_results,
    })
}

/// Format a human-readable ref A vs ref B benchmark comparison table with score and cost deltas.
pub fn format_comparison_table(a: &BenchSuiteResult, b: &BenchSuiteResult) -> String {
    let a_map: BTreeMap<&str, &BenchTaskResult> =
        a.tasks.iter().map(|t| (t.task.as_str(), t)).collect();
    let b_map: BTreeMap<&str, &BenchTaskResult> =
        b.tasks.iter().map(|t| (t.task.as_str(), t)).collect();

    let mut task_names: Vec<&str> = Vec::new();
    for t in &a.tasks {
        task_names.push(t.task.as_str());
    }
    for t in &b.tasks {
        if !a_map.contains_key(t.task.as_str()) {
            task_names.push(t.task.as_str());
        }
    }

    let col_a_score = format!("{} score", a.factory_ref);
    let col_b_score = format!("{} score", b.factory_ref);
    let col_a_cost = format!("{} cost", a.factory_ref);
    let col_b_cost = format!("{} cost", b.factory_ref);

    let headers = [
        "Task".to_string(),
        col_a_score,
        col_b_score,
        "Score Delta".to_string(),
        col_a_cost,
        col_b_cost,
        "Cost Delta".to_string(),
    ];

    let mut rows: Vec<[String; 7]> = Vec::new();
    let mut tot_a_score = 0.0;
    let mut tot_a_max = 0.0;
    let mut tot_b_score = 0.0;
    let mut tot_b_max = 0.0;
    let mut tot_a_cost = 0.0;
    let mut tot_b_cost = 0.0;

    for task in task_names {
        let ra = a_map.get(task).copied();
        let rb = b_map.get(task).copied();

        let (sa, ma, ca) = ra
            .map(|r| (r.score, r.max, r.cost_usd))
            .unwrap_or((0.0, 0.0, 0.0));
        let (sb, mb, cb) = rb
            .map(|r| (r.score, r.max, r.cost_usd))
            .unwrap_or((0.0, 0.0, 0.0));

        tot_a_score += sa;
        tot_a_max += ma;
        tot_b_score += sb;
        tot_b_max += mb;
        tot_a_cost += ca;
        tot_b_cost += cb;

        rows.push([
            task.to_string(),
            format!("{:.2}/{:.2}", sa, ma),
            format!("{:.2}/{:.2}", sb, mb),
            format!("{:+.2}", sb - sa),
            format!("${:.4}", ca),
            format!("${:.4}", cb),
            format_signed_usd(cb - ca),
        ]);
    }

    let total_row = [
        "TOTAL".to_string(),
        format!("{:.2}/{:.2}", tot_a_score, tot_a_max),
        format!("{:.2}/{:.2}", tot_b_score, tot_b_max),
        format!("{:+.2}", tot_b_score - tot_a_score),
        format!("${:.4}", tot_a_cost),
        format!("${:.4}", tot_b_cost),
        format_signed_usd(tot_b_cost - tot_a_cost),
    ];

    let mut widths = [0usize; 7];
    for i in 0..7 {
        widths[i] = headers[i].len().max(total_row[i].len());
        for row in &rows {
            widths[i] = widths[i].max(row[i].len());
        }
    }

    let mut out = String::new();
    out.push_str(&format!(
        "Benchmark comparison: {} / {} ({} vs {})\n",
        a.factory_name, a.suite, a.factory_ref, b.factory_ref
    ));
    out.push_str(&format_row(&headers, &widths));
    out.push_str(&format_sep(&widths));
    for row in &rows {
        out.push_str(&format_row(row, &widths));
    }
    out.push_str(&format_sep(&widths));
    out.push_str(&format_row(&total_row, &widths));
    out
}

fn format_signed_usd(delta: f64) -> String {
    if delta < 0.0 {
        format!("-${:.4}", delta.abs())
    } else {
        format!("+${:.4}", delta)
    }
}

fn format_row(cols: &[String; 7], widths: &[usize; 7]) -> String {
    let mut line = String::from("|");
    for i in 0..7 {
        if i == 0 {
            line.push_str(&format!(" {:<width$} |", cols[i], width = widths[i]));
        } else {
            line.push_str(&format!(" {:>width$} |", cols[i], width = widths[i]));
        }
    }
    line.push('\n');
    line
}

fn format_sep(widths: &[usize; 7]) -> String {
    let mut line = String::from("|");
    for w in widths {
        line.push_str(&format!("-{}-|", "-".repeat(*w)));
    }
    line.push('\n');
    line
}

fn parse_gate_policy(raw: Option<&str>) -> Result<GatePolicy> {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        None | Some("approve") => Ok(GatePolicy::Approve),
        Some("fail") => Ok(GatePolicy::Fail),
        Some(other) => bail!(
            "unsupported x-gate-policy '{}'; expected 'approve' or 'fail'",
            other
        ),
    }
}

fn run_suite_scorers(
    factory: &Factory,
    suite_scorers: Option<&[String]>,
    worktree: &Path,
    base_ref: &str,
    transcript_path: Option<&Path>,
    env: &[(String, String)],
    model_override: Option<&str>,
) -> Result<Vec<ScoreOutput>> {
    if let Some(slugs) = suite_scorers {
        if !slugs.is_empty() {
            let default_model = factory
                .scorer_defaults
                .as_ref()
                .and_then(|d| d.model.as_deref())
                .or_else(|| {
                    factory
                        .worker_defaults
                        .as_ref()
                        .and_then(|d| d.model.as_deref())
                });
            let mut results = Vec::with_capacity(slugs.len());
            for slug in slugs {
                let scorer = factory.scorers.get(slug).ok_or_else(|| {
                    anyhow!(
                        "benchmark suite references unknown scorer '{}' in factory '{}'",
                        slug,
                        factory.name
                    )
                })?;
                let model = model_override
                    .filter(|m| !m.trim().is_empty())
                    .or(scorer.model.as_deref())
                    .or(default_model);
                results.push(scorers::run_scorer_with_env(
                    scorer,
                    worktree,
                    base_ref,
                    transcript_path,
                    model,
                    env,
                )?);
            }
            return Ok(results);
        }
    }
    scorers::run_all_scorers_with_profile(
        factory,
        worktree,
        base_ref,
        transcript_path,
        env,
        model_override,
    )
}

fn resolve_task_target(
    factory: &Factory,
    task: &BenchmarkTask,
) -> Result<(PathBuf, Option<String>)> {
    let mut repo_name = task.repository.clone();
    let mut base_sha = task.base_sha.clone();

    if (repo_name.is_none() || base_sha.is_none()) && !task.starting_repo_refs.is_empty() {
        if let Some(first) = task.starting_repo_refs.first() {
            match first {
                StartingRepoRef::Object { repo, git_ref, .. } => {
                    if repo_name.is_none() {
                        repo_name = Some(repo.clone());
                    }
                    if base_sha.is_none() {
                        base_sha = Some(git_ref.clone());
                    }
                }
                StartingRepoRef::Shorthand(spec) => {
                    let (lhs, rhs) = match spec.rsplit_once('@') {
                        Some((l, r)) => (l, Some(r.to_string())),
                        None => (spec.as_str(), None),
                    };
                    let parsed_repo = lhs
                        .rsplit(['/', ':'])
                        .next()
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string);
                    if repo_name.is_none() {
                        repo_name = parsed_repo;
                    }
                    if base_sha.is_none() {
                        base_sha = rhs;
                    }
                }
            }
        }
    }

    if repo_name.is_none() && factory.repositories.len() == 1 {
        repo_name = Some(factory.repositories[0].name.clone());
    }

    let repo_name = repo_name.ok_or_else(|| {
        anyhow!(
            "benchmark task '{}' does not specify a repository",
            task.slug
        )
    })?;

    let targets = factory.targets.as_ref().ok_or_else(|| {
        anyhow!(
            "factory '{}' has no targets.local.yaml to resolve repository '{}'",
            factory.name,
            repo_name
        )
    })?;

    let repo_path = targets.repositories.get(&repo_name).ok_or_else(|| {
        anyhow!(
            "repository '{}' not mapped in targets.local.yaml for factory '{}'",
            repo_name,
            factory.name
        )
    })?;

    Ok((repo_path.clone(), base_sha))
}

fn detect_git_ref(path: &Path) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn sanitize_path_component(input: &str) -> String {
    let mut out = String::new();
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "ref".to_string()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_comparison_table_with_deltas() {
        let a = BenchSuiteResult {
            factory_name: "lamy".to_string(),
            suite: "sql-refacto".to_string(),
            factory_ref: "v1".to_string(),
            tasks: vec![
                BenchTaskResult {
                    task: "billing-repo".to_string(),
                    factory_ref: "v1".to_string(),
                    run_id: "r1".to_string(),
                    status: "done".to_string(),
                    score: 1.5,
                    max: 2.0,
                    cost_usd: 0.12,
                    tokens_in: 1000,
                    tokens_out: 200,
                    scores: vec![],
                },
                BenchTaskResult {
                    task: "invoice-repo".to_string(),
                    factory_ref: "v1".to_string(),
                    run_id: "r2".to_string(),
                    status: "done".to_string(),
                    score: 1.0,
                    max: 2.0,
                    cost_usd: 0.10,
                    tokens_in: 800,
                    tokens_out: 150,
                    scores: vec![],
                },
            ],
        };
        let b = BenchSuiteResult {
            factory_name: "lamy".to_string(),
            suite: "sql-refacto".to_string(),
            factory_ref: "v2".to_string(),
            tasks: vec![
                BenchTaskResult {
                    task: "billing-repo".to_string(),
                    factory_ref: "v2".to_string(),
                    run_id: "r3".to_string(),
                    status: "done".to_string(),
                    score: 2.0,
                    max: 2.0,
                    cost_usd: 0.10,
                    tokens_in: 900,
                    tokens_out: 180,
                    scores: vec![],
                },
                BenchTaskResult {
                    task: "invoice-repo".to_string(),
                    factory_ref: "v2".to_string(),
                    run_id: "r4".to_string(),
                    status: "done".to_string(),
                    score: 1.75,
                    max: 2.0,
                    cost_usd: 0.15,
                    tokens_in: 1100,
                    tokens_out: 210,
                    scores: vec![],
                },
            ],
        };

        let table = format_comparison_table(&a, &b);
        assert!(table.contains("billing-repo"));
        assert!(table.contains("invoice-repo"));
        assert!(table.contains("TOTAL"));
        assert!(table.contains("+1.25"));
        assert!(table.contains("+$0.0300"));
    }
}
