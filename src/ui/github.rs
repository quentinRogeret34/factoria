use std::path::Path;
use std::process::Command;

use anyhow::{bail, Context, Result};
use serde_json::Value;

use crate::ofs::Factory;

#[derive(Debug, Clone)]
pub struct PullRequest {
    pub number: i64,
    pub title: String,
    pub head: String,
    pub author: String,
    pub draft: bool,
    pub review: String,
    pub checks: &'static str,
    pub url: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct BranchState {
    pub name: String,
    /// `None` when the branch does not exist on GitHub.
    pub commit: Option<Commit>,
    pub ci: Option<WorkflowRun>,
}

#[derive(Debug, Clone)]
pub struct Commit {
    pub sha: String,
    pub message: String,
    pub author: String,
    pub date: String,
    pub url: String,
}

#[derive(Debug, Clone)]
pub struct WorkflowRun {
    pub workflow: String,
    /// `conclusion` once completed, else `status` (queued, in_progress...).
    pub state: String,
    pub url: String,
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub repo: String,
    pub prs: Vec<PullRequest>,
    pub branches: Vec<BranchState>,
}

/// Branches to watch from `x-github.branches` in factory.yaml; empty means the repo's default branch.
pub fn tracked_branches(factory: &Factory) -> Vec<String> {
    factory
        .extensions
        .get("x-github")
        .and_then(|v| v.get("branches"))
        .and_then(|v| v.as_sequence())
        .map(|seq| {
            seq.iter()
                .filter_map(|b| b.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Reads PRs and branch health through the `gh` CLI, run inside the target repo so
/// `gh` resolves owner/repo from its remote.
pub fn fetch(repo_dir: &Path, branches: &[String]) -> Result<Snapshot> {
    fetch_with_env(repo_dir, branches, &[])
}

/// Same as [`fetch`], applying client/profile environment variables (e.g. `GH_CONFIG_DIR`, `GH_HOST`).
pub fn fetch_with_env(
    repo_dir: &Path,
    branches: &[String],
    env: &[(String, String)],
) -> Result<Snapshot> {
    let info = gh(
        repo_dir,
        &["repo", "view", "--json", "nameWithOwner,defaultBranchRef"],
        env,
    )?;
    let repo = str_of(&info["nameWithOwner"]);
    let default_branch = [str_of(&info["defaultBranchRef"]["name"])];
    let branches = if branches.is_empty() {
        &default_branch[..]
    } else {
        branches
    };

    let prs = gh(
        repo_dir,
        &[
            "pr", "list", "--state", "open", "--limit", "30", "--json",
            "number,title,headRefName,author,isDraft,reviewDecision,statusCheckRollup,url,updatedAt",
        ],
        env,
    )?
    .as_array()
    .cloned()
    .unwrap_or_default()
    .iter()
    .map(|p| PullRequest {
        number: p["number"].as_i64().unwrap_or_default(),
        title: str_of(&p["title"]),
        head: str_of(&p["headRefName"]),
        author: str_of(&p["author"]["login"]),
        draft: p["isDraft"].as_bool().unwrap_or(false),
        review: str_of(&p["reviewDecision"]),
        checks: rollup(p["statusCheckRollup"].as_array().map(Vec::as_slice).unwrap_or(&[])),
        url: str_of(&p["url"]),
        updated_at: str_of(&p["updatedAt"]),
    })
    .collect();

    let branches = branches
        .iter()
        .map(|name| {
            let commit = gh(
                repo_dir,
                &["api", &format!("repos/{repo}/commits/{name}")],
                env,
            )
            .ok()
            .map(|c| Commit {
                sha: str_of(&c["sha"]).chars().take(7).collect(),
                message: str_of(&c["commit"]["message"])
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_string(),
                author: str_of(&c["commit"]["author"]["name"]),
                date: str_of(&c["commit"]["committer"]["date"]),
                url: str_of(&c["html_url"]),
            });
            let ci = gh(
                repo_dir,
                &[
                    "run",
                    "list",
                    "--branch",
                    name,
                    "--limit",
                    "1",
                    "--json",
                    "workflowName,status,conclusion,url",
                ],
                env,
            )
            .ok()
            .and_then(|runs| runs.as_array().and_then(|a| a.first().cloned()))
            .map(|r| WorkflowRun {
                workflow: str_of(&r["workflowName"]),
                state: Some(str_of(&r["conclusion"]))
                    .filter(|c| !c.is_empty())
                    .unwrap_or_else(|| str_of(&r["status"])),
                url: str_of(&r["url"]),
            });
            BranchState {
                name: name.clone(),
                commit,
                ci,
            }
        })
        .collect();

    Ok(Snapshot {
        repo,
        prs,
        branches,
    })
}

fn gh(dir: &Path, args: &[&str], env: &[(String, String)]) -> Result<Value> {
    let mut cmd = Command::new("gh");
    cmd.args(args).current_dir(dir);
    for (k, v) in env {
        if v.is_empty() {
            cmd.env_remove(k);
        } else {
            cmd.env(k, v);
        }
    }
    let out = cmd
        .output()
        .context("failed to run gh (is the GitHub CLI installed?)")?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(serde_json::from_str(&text).unwrap_or_else(|_| Value::String(text.into_owned())))
}

fn str_of(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

/// Collapses a PR's check list into passing / failing / pending / "" (no checks).
pub fn rollup(checks: &[Value]) -> &'static str {
    if checks.is_empty() {
        return "";
    }
    let outcome = |c: &Value| {
        let s = c["conclusion"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or(c["state"].as_str())
            .unwrap_or("");
        s.to_ascii_uppercase()
    };
    if checks.iter().any(|c| {
        matches!(
            outcome(c).as_str(),
            "FAILURE" | "ERROR" | "CANCELLED" | "TIMED_OUT" | "ACTION_REQUIRED"
        )
    }) {
        "failing"
    } else if checks
        .iter()
        .all(|c| matches!(outcome(c).as_str(), "SUCCESS" | "NEUTRAL" | "SKIPPED"))
    {
        "passing"
    } else {
        "pending"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rollup_prioritizes_failures_then_pending() {
        assert_eq!(rollup(&[]), "");
        assert_eq!(
            rollup(&[
                json!({"conclusion": "SUCCESS"}),
                json!({"state": "SUCCESS"})
            ]),
            "passing"
        );
        assert_eq!(
            rollup(&[
                json!({"conclusion": "SUCCESS"}),
                json!({"status": "IN_PROGRESS", "conclusion": ""})
            ]),
            "pending"
        );
        assert_eq!(
            rollup(&[
                json!({"state": "PENDING"}),
                json!({"conclusion": "FAILURE"})
            ]),
            "failing"
        );
    }
}
