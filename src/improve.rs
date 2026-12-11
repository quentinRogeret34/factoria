//! Self-improvement loop (Milestone M6).
//!
//! Creates a temporary worktree of the factory repo on a new `improve/<date>` branch,
//! runs headless `claude -p` to propose edits strictly within `skills/`, `workers/`,
//! and `stages/`, enforces that safety boundary before committing, removes the temp
//! worktree without ever merging into `main`, and benchmarks `base_ref` vs the new
//! branch when a benchmark suite is available.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{anyhow, Context, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::bench::{run_benchmark_suite_with_profile, BenchSuiteResult};
use crate::ofs;
use crate::scorers::ScoreOutput;

const ALLOWED_PREFIXES: &[&str] = &["skills/", "workers/", "stages/"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LowScoreRunInput {
    pub run_id: String,
    pub task: String,
    pub transcript_path: Option<PathBuf>,
    pub scores: Vec<ScoreOutput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFileStat {
    pub path: String,
    pub insertions: u64,
    pub deletions: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskDelta {
    pub task: String,
    pub base_score: f64,
    pub new_score: f64,
    pub max: f64,
    pub base_cost_usd: f64,
    pub new_cost_usd: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImproveProposal {
    pub id: String,
    pub factory_name: String,
    pub branch: String,
    pub base_ref: String,
    pub created_at: String,
    pub summary: String,
    pub changed_files: Vec<ChangedFileStat>,
    pub score_delta: f64,
    pub max_score: f64,
    pub cost_delta_usd: f64,
    pub task_deltas: Vec<TaskDelta>,
    pub diff: String,
}

struct WorktreeGuard {
    repo: PathBuf,
    worktree: PathBuf,
    active: bool,
}

impl WorktreeGuard {
    fn new(repo: PathBuf, worktree: PathBuf) -> Self {
        Self {
            repo,
            worktree,
            active: true,
        }
    }

    fn cleanup(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        let _ = Command::new("git")
            .args(["worktree", "remove", "--force"])
            .arg(&self.worktree)
            .current_dir(&self.repo)
            .output();
        if self.worktree.exists() {
            let _ = fs::remove_dir_all(&self.worktree);
        }
    }
}

impl Drop for WorktreeGuard {
    fn drop(&mut self) {
        self.cleanup();
    }
}

/// Run the self-improvement loop against `factory_repo`.
///
/// Never merges into `main` or modifies the base branch.
pub fn run_improve(
    factory_repo: &Path,
    low_runs: &[LowScoreRunInput],
    suite_name: Option<&str>,
    lfactory_bin: &Path,
    data_root: &Path,
    cache_root: &Path,
) -> Result<ImproveProposal> {
    run_improve_with_profile(
        factory_repo,
        low_runs,
        suite_name,
        lfactory_bin,
        data_root,
        cache_root,
        &[],
        None,
    )
}

/// Same as [`run_improve`], applying client/profile `env` and optional `model_override`.
#[allow(clippy::too_many_arguments)]
pub fn run_improve_with_profile(
    factory_repo: &Path,
    low_runs: &[LowScoreRunInput],
    suite_name: Option<&str>,
    lfactory_bin: &Path,
    data_root: &Path,
    cache_root: &Path,
    env: &[(String, String)],
    model_override: Option<&str>,
) -> Result<ImproveProposal> {
    let factory = ofs::load_factory(factory_repo).map_err(|errs| {
        let joined = errs
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ");
        anyhow!(
            "failed to load factory at {}: {}",
            factory_repo.display(),
            joined
        )
    })?;

    // The factory may sit in a subfolder of a repository holding several factories.
    let prefix = run_git(factory_repo, &["rev-parse", "--show-prefix"])
        .map(|p| p.trim().to_string())
        .map_err(|_| {
            anyhow!(
                "the factory folder {} is not in a git repository with at least one commit \
                 (improve proposes its edits on an improve/ branch). Run git init in it or in a \
                 parent folder holding several factories, add targets.local.yaml to .gitignore, then commit",
                factory_repo.display()
            )
        })?;

    let base_ref = detect_base_ref(factory_repo)?;
    let now = Utc::now();
    let created_at = now.to_rfc3339();
    let branch_scope = if prefix.is_empty() { String::new() } else { format!("{}/", factory.name) };
    let branch = choose_improve_branch(factory_repo, &branch_scope, &now)?;

    let worktrees_dir = cache_root.join("improve-worktrees");
    fs::create_dir_all(&worktrees_dir).with_context(|| {
        format!(
            "failed to create improve worktrees dir {}",
            worktrees_dir.display()
        )
    })?;
    let worktree_path = worktrees_dir.join(format!("improve-{}", Uuid::new_v4()));

    run_git(
        factory_repo,
        &[
            "worktree",
            "add",
            "-b",
            &branch,
            worktree_path
                .to_str()
                .ok_or_else(|| anyhow!("non-utf8 worktree path"))?,
            &base_ref,
        ],
    )
    .with_context(|| {
        format!(
            "failed to create factory worktree for branch '{}' at {}",
            branch,
            worktree_path.display()
        )
    })?;

    let mut guard = WorktreeGuard::new(factory_repo.to_path_buf(), worktree_path.clone());

    let prompt = build_improve_prompt(&factory.name, low_runs);
    let mut claude_cmd = Command::new("claude");
    for (k, v) in env {
        if v.is_empty() {
            claude_cmd.env_remove(k);
        } else {
            claude_cmd.env(k, v);
        }
    }
    claude_cmd
        .arg("-p")
        .arg(&prompt)
        .arg("--output-format")
        .arg("json")
        .current_dir(worktree_path.join(&prefix));
    if let Some(m) = model_override.filter(|m| !m.trim().is_empty()) {
        claude_cmd.arg("--model").arg(m);
    }
    let claude_output = claude_cmd
        .output()
        .context("failed to spawn `claude -p` for self-improvement")?;

    let claude_stdout = String::from_utf8_lossy(&claude_output.stdout).to_string();
    let claude_stderr = String::from_utf8_lossy(&claude_output.stderr).to_string();
    if !claude_output.status.success() {
        return Err(anyhow!(
            "`claude -p` for self-improvement exited with {}: stderr={}, stdout={}",
            claude_output.status,
            claude_stderr.trim(),
            claude_stdout.trim()
        ));
    }

    // Uncommit anything the agent may have committed so the safety boundary applies uniformly.
    run_git(&worktree_path, &["reset", "--mixed", &base_ref])
        .context("failed to reset worktree index to base_ref before safety check")?;

    // Enforce the safety boundary: revert/remove any modified or untracked file outside
    // skills/, workers/, stages/.
    let allowed_paths = enforce_safety_boundary(&worktree_path, &prefix)?;

    let raw_summary = extract_summary_from_claude(&claude_stdout);

    if !allowed_paths.is_empty() {
        let mut add_args: Vec<&str> = vec!["add", "-A", "--"];
        for p in &allowed_paths {
            add_args.push(p.as_str());
        }
        run_git(&worktree_path, &add_args).context("failed to stage allowed improve edits")?;

        let diff_cached = Command::new("git")
            .args(["diff", "--cached", "--quiet"])
            .current_dir(&worktree_path)
            .status()
            .context("failed to check staged diff")?;

        if !diff_cached.success() {
            let commit_msg = format!(
                "improve({}): {}",
                factory.name,
                first_line(&raw_summary, "apply proposed factory improvements")
            );
            run_git(
                &worktree_path,
                &[
                    "-c",
                    "user.name=lfactory",
                    "-c",
                    "user.email=lfactory@local",
                    "commit",
                    "-m",
                    &commit_msg,
                ],
            )
            .context("failed to commit improve branch changes")?;
        }
    }

    // Remove the temporary worktree; the `improve/<date>` branch stays in `factory_repo`.
    guard.cleanup();

    let rev_range = format!("{}..{}", base_ref, branch);
    let changed_files = collect_changed_files(factory_repo, &rev_range)?;
    let diff = run_git(factory_repo, &["diff", &rev_range, "--", "."])?;

    let summary = if !raw_summary.trim().is_empty() {
        raw_summary
    } else if changed_files.is_empty() {
        "No allowed factory changes proposed.".to_string()
    } else {
        format!(
            "Updated {} file(s) on {}",
            changed_files.len(),
            branch
        )
    };

    // Benchmark `base_ref` vs `branch` if a suite is specified or present in the factory.
    let resolved_suite = suite_name
        .map(str::to_string)
        .or_else(|| factory.benchmarks.keys().next().cloned());

    let (task_deltas, score_delta, max_score, cost_delta_usd) =
        if let Some(suite) = resolved_suite {
            if factory.benchmarks.contains_key(&suite) {
                let base_bench = run_benchmark_suite_with_profile(
                    factory_repo,
                    &suite,
                    Some(&base_ref),
                    lfactory_bin,
                    data_root,
                    cache_root,
                    env,
                    model_override,
                )
                .with_context(|| {
                    format!(
                        "failed to run baseline benchmark suite '{}' on '{}'",
                        suite, base_ref
                    )
                })?;

                let new_bench = run_benchmark_suite_with_profile(
                    factory_repo,
                    &suite,
                    Some(&branch),
                    lfactory_bin,
                    data_root,
                    cache_root,
                    env,
                    model_override,
                )
                .with_context(|| {
                    format!(
                        "failed to run candidate benchmark suite '{}' on '{}'",
                        suite, branch
                    )
                })?;

                compute_bench_deltas(&base_bench, &new_bench)
            } else {
                (Vec::new(), 0.0, 0.0, 0.0)
            }
        } else {
            (Vec::new(), 0.0, 0.0, 0.0)
        };

    Ok(ImproveProposal {
        id: Uuid::new_v4().to_string(),
        factory_name: factory.name,
        branch,
        base_ref,
        created_at,
        summary,
        changed_files,
        score_delta,
        max_score,
        cost_delta_usd,
        task_deltas,
        diff,
    })
}

fn detect_base_ref(repo: &Path) -> Result<String> {
    let branch = run_git(repo, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    let trimmed = branch.trim();
    if trimmed.is_empty() || trimmed == "HEAD" {
        let sha = run_git(repo, &["rev-parse", "HEAD"])?;
        Ok(sha.trim().to_string())
    } else {
        Ok(trimmed.to_string())
    }
}

fn choose_improve_branch(repo: &Path, scope: &str, now: &chrono::DateTime<Utc>) -> Result<String> {
    let date_candidate = format!("improve/{scope}{}", now.format("%Y-%m-%d"));
    if !git_branch_exists(repo, &date_candidate)? {
        return Ok(date_candidate);
    }

    let ts_candidate = format!("improve/{scope}{}", now.format("%Y-%m-%d-%H%M%S"));
    if !git_branch_exists(repo, &ts_candidate)? {
        return Ok(ts_candidate);
    }

    let short_id = &Uuid::new_v4().to_string()[..8];
    Ok(format!(
        "improve/{scope}{}-{}",
        now.format("%Y-%m-%d-%H%M%S"),
        short_id
    ))
}

fn git_branch_exists(repo: &Path, branch: &str) -> Result<bool> {
    let ref_name = format!("refs/heads/{}", branch);
    let status = Command::new("git")
        .args(["show-ref", "--verify", "--quiet", &ref_name])
        .current_dir(repo)
        .status()
        .context("failed to run `git show-ref`")?;
    Ok(status.success())
}

fn build_improve_prompt(factory_name: &str, low_runs: &[LowScoreRunInput]) -> String {
    let mut prompt = String::new();
    prompt.push_str(&format!(
        "You are improving the '{}' software factory definition based on low-scoring runs.\n\n",
        factory_name
    ));
    prompt.push_str(
        "IMPORTANT SAFETY RULES:\n\
         - You may ONLY edit or create files under `skills/`, `workers/`, and `stages/`.\n\
         - Do NOT modify `factory.yaml`, `scorers/`, `benchmarks/`, `targets.local.yaml`, or any other path.\n\
         - Do NOT run `git commit`, `git push`, or `git merge`.\n\n",
    );

    if low_runs.is_empty() {
        prompt.push_str("No specific low-score runs were supplied; review `skills/`, `workers/`, and `stages/` for clarity improvements.\n");
    } else {
        prompt.push_str("Low-scoring runs to address:\n");
        for run in low_runs {
            prompt.push_str(&format!(
                "\n### Run `{}` — Task: {}\n",
                run.run_id, run.task
            ));
            if let Some(tp) = &run.transcript_path {
                prompt.push_str(&format!("Transcript: {}\n", tp.display()));
            }
            for score in &run.scores {
                prompt.push_str(&format!(
                    "- Scorer `{}`: {:.2}/{:.2} — {}\n",
                    score.scorer, score.score, score.max, score.rationale
                ));
                for v in &score.violations {
                    prompt.push_str(&format!(
                        "  * violation at {}:{}: {}\n",
                        v.file, v.line, v.rule
                    ));
                }
            }
        }
    }

    prompt.push_str(
        "\nMake targeted edits in `skills/`, `workers/`, or `stages/` to prevent these failures, \
         then provide a concise one-paragraph summary of what you changed.\n",
    );
    prompt
}

/// `path` is relative to the repository root; `prefix` is the factory folder inside it
/// (`""` or `lamy/`). Anything outside that factory, other factories included, is refused.
fn is_allowed_path(path: &str, prefix: &str) -> bool {
    let normalized = path.trim_start_matches("./");
    if normalized.contains("..") {
        return false;
    }
    let Some(normalized) = normalized.strip_prefix(prefix) else {
        return false;
    };
    ALLOWED_PREFIXES
        .iter()
        .any(|prefix| normalized.starts_with(prefix))
}

/// Inspects `git status --porcelain -z -uall`, reverts/removes any path outside
/// `skills/`, `workers/`, `stages/`, and returns the list of allowed changed paths.
fn enforce_safety_boundary(worktree: &Path, prefix: &str) -> Result<Vec<String>> {
    let out = Command::new("git")
        .args(["status", "--porcelain", "-z", "-uall"])
        .current_dir(worktree)
        .output()
        .context("failed to run `git status --porcelain`")?;

    if !out.status.success() {
        return Err(anyhow!(
            "git status failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }

    let entries = parse_porcelain_z(&out.stdout);
    let mut allowed = Vec::new();

    for (xy, path) in entries {
        if is_allowed_path(&path, prefix) {
            allowed.push(path);
        } else if xy == "??" {
            let full = worktree.join(&path);
            if full.is_dir() {
                let _ = fs::remove_dir_all(&full);
            } else if full.exists() {
                let _ = fs::remove_file(&full);
            }
        } else {
            let _ = Command::new("git")
                .args(["checkout", "HEAD", "--", &path])
                .current_dir(worktree)
                .output();
            let full = worktree.join(&path);
            // If file was newly added to index and not in HEAD, remove it.
            let in_head = Command::new("git")
                .args(["cat-file", "-e", &format!("HEAD:{}", path)])
                .current_dir(worktree)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !in_head && full.exists() {
                let _ = fs::remove_file(&full);
            }
        }
    }

    Ok(allowed)
}

fn parse_porcelain_z(bytes: &[u8]) -> Vec<(String, String)> {
    let mut result = Vec::new();
    let mut parts = bytes.split(|&b| b == 0).peekable();
    while let Some(part) = parts.next() {
        if part.len() < 4 {
            continue;
        }
        let s = String::from_utf8_lossy(part);
        let xy = s[..2].to_string();
        let path = s[3..].to_string();
        // Renames/copies emit a second NUL-terminated path (the source path).
        if xy.starts_with('R') || xy.starts_with('C') {
            let _ = parts.next();
        }
        result.push((xy, path));
    }
    result
}

fn collect_changed_files(repo: &Path, rev_range: &str) -> Result<Vec<ChangedFileStat>> {
    let stdout = run_git(repo, &["diff", "--numstat", rev_range, "--", "."])?;
    let mut stats = Vec::new();
    for line in stdout.lines() {
        let mut cols = line.split('\t');
        let (Some(ins), Some(del), Some(path)) = (cols.next(), cols.next(), cols.next()) else {
            continue;
        };
        let insertions = ins.parse::<u64>().unwrap_or(0);
        let deletions = del.parse::<u64>().unwrap_or(0);
        stats.push(ChangedFileStat {
            path: path.to_string(),
            insertions,
            deletions,
        });
    }
    Ok(stats)
}

fn extract_summary_from_claude(stdout: &str) -> String {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
        if let Some(res) = val.get("result").and_then(|v| v.as_str()) {
            return res.trim().to_string();
        }
    }
    trimmed.to_string()
}

fn first_line<'a>(text: &'a str, fallback: &'a str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or(fallback);
    if line.len() > 72 {
        let mut end = 72;
        while end > 0 && !line.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}...", &line[..end])
    } else {
        line.to_string()
    }
}

fn compute_bench_deltas(
    base: &BenchSuiteResult,
    new: &BenchSuiteResult,
) -> (Vec<TaskDelta>, f64, f64, f64) {
    let base_map: BTreeMap<&str, _> = base.tasks.iter().map(|t| (t.task.as_str(), t)).collect();
    let new_map: BTreeMap<&str, _> = new.tasks.iter().map(|t| (t.task.as_str(), t)).collect();

    let mut all_tasks: Vec<&str> = Vec::new();
    for t in &base.tasks {
        all_tasks.push(t.task.as_str());
    }
    for t in &new.tasks {
        if !base_map.contains_key(t.task.as_str()) {
            all_tasks.push(t.task.as_str());
        }
    }

    let mut deltas = Vec::with_capacity(all_tasks.len());
    let mut total_score_delta = 0.0;
    let mut total_max = 0.0;
    let mut total_cost_delta = 0.0;

    for task in all_tasks {
        let b = base_map.get(task).copied();
        let n = new_map.get(task).copied();
        let base_score = b.map(|x| x.score).unwrap_or(0.0);
        let new_score = n.map(|x| x.score).unwrap_or(0.0);
        let max = n
            .map(|x| x.max)
            .or_else(|| b.map(|x| x.max))
            .unwrap_or(0.0);
        let base_cost_usd = b.map(|x| x.cost_usd).unwrap_or(0.0);
        let new_cost_usd = n.map(|x| x.cost_usd).unwrap_or(0.0);

        total_score_delta += new_score - base_score;
        total_max += max;
        total_cost_delta += new_cost_usd - base_cost_usd;

        deltas.push(TaskDelta {
            task: task.to_string(),
            base_score,
            new_score,
            max,
            base_cost_usd,
            new_cost_usd,
        });
    }

    (deltas, total_score_delta, total_max, total_cost_delta)
}

fn run_git(cwd: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .with_context(|| format!("failed to spawn git {:?} in {}", args, cwd.display()))?;
    if !out.status.success() {
        return Err(anyhow!(
            "git {:?} failed in {} ({}): {}",
            args,
            cwd.display(),
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_path_checks() {
        assert!(is_allowed_path("skills/phpstan/SKILL.md", ""));
        assert!(is_allowed_path("workers/implementer/worker.md", ""));
        assert!(is_allowed_path("stages/migrate.md", ""));
        assert!(!is_allowed_path("factory.yaml", ""));
        assert!(!is_allowed_path("scorers/conventions/scorer.md", ""));
        assert!(!is_allowed_path("benchmarks/sql-refacto/suite.yaml", ""));
        assert!(!is_allowed_path("skills/../factory.yaml", ""));
        assert!(is_allowed_path("lamy/stages/migrate.md", "lamy/"));
        assert!(!is_allowed_path("other/stages/migrate.md", "lamy/"));
        assert!(!is_allowed_path("stages/migrate.md", "lamy/"));
    }
}
