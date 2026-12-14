use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};

use crate::ofs::Factory;
pub use crate::runner::Forge;
use crate::runner::{
    self, detect_forge_with_hints, origin_remote_url, parse_remote_host_and_path, resolve_binary,
};
use crate::ui::settings::{ForgeAuthMode, ForgeConnection, ForgeKind};

#[derive(Debug, Clone)]
pub struct PullRequest {
    pub number: i64,
    pub title: String,
    pub head: String,
    pub target: String,
    pub body: String,
    pub author: String,
    pub draft: bool,
    pub review: String,
    pub checks: &'static str,
    pub url: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct Issue {
    pub number: i64,
    pub title: String,
    pub body: String,
    pub author: String,
    pub labels: Vec<String>,
    pub url: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct BranchState {
    pub name: String,
    /// `None` when the branch does not exist on the remote host.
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
pub struct LocalBranch {
    pub name: String,
    pub is_current: bool,
    pub sha: String,
    pub message: String,
    pub date: String,
    pub ahead: usize,
    pub behind: usize,
    pub has_upstream: bool,
    pub worktree: Option<PathBuf>,
}

#[derive(Debug, Clone, Default)]
pub struct LocalGitState {
    pub repo_dir: PathBuf,
    pub origin_url: String,
    pub host: String,
    pub repo_path: String,
    pub current_branch: String,
    pub default_branch: String,
    pub dirty: bool,
    pub branches: Vec<LocalBranch>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthMethod {
    ApiToken,
    Cli,
}

#[derive(Debug, Clone)]
pub struct RemoteSnapshot {
    pub forge: Forge,
    pub host: String,
    pub repo: String,
    pub web_url: String,
    pub username: String,
    pub auth_method: AuthMethod,
    pub prs: Vec<PullRequest>,
    pub issues: Vec<Issue>,
    pub branches: Vec<BranchState>,
}

/// Complete versioning snapshot: local Git state is ALWAYS populated, even when the remote host
/// is unreachable or unauthenticated (in which case `remote` carries a clean diagnostic error).
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub forge: Forge,
    pub host: String,
    pub repo: String,
    pub web_url: String,
    pub local: LocalGitState,
    pub remote: Result<RemoteSnapshot, String>,
}

/// Branches to watch from `x-versioning.branches` or `x-github.branches` in factory.yaml.
pub fn tracked_branches(factory: &Factory) -> Vec<String> {
    for key in ["x-versioning", "x-github"] {
        if let Some(seq) = factory
            .extensions
            .get(key)
            .and_then(|v| v.get("branches"))
            .and_then(|v| v.as_sequence())
        {
            let list: Vec<String> = seq
                .iter()
                .filter_map(|b| b.as_str().map(str::to_string))
                .collect();
            if !list.is_empty() {
                return list;
            }
        }
    }
    Vec::new()
}

/// Append `branch` to `x-versioning.branches` (or `x-github.branches` if already present) in `factory.yaml`.
pub fn add_tracked_branch(factory_path: &Path, branch: &str) -> Result<()> {
    let branch = branch.trim();
    if branch.is_empty() {
        bail!("Branch name cannot be empty");
    }
    let path = factory_path.join("factory.yaml");
    let raw = std::fs::read_to_string(&path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    let mut doc: serde_yaml::Mapping =
        serde_yaml::from_str(&raw).context("failed to parse factory.yaml")?;

    let target_key = if doc.contains_key(serde_yaml::Value::String("x-github".into()))
        && !doc.contains_key(serde_yaml::Value::String("x-versioning".into()))
    {
        "x-github"
    } else {
        "x-versioning"
    };

    let section = doc
        .entry(serde_yaml::Value::String(target_key.into()))
        .or_insert_with(|| serde_yaml::Value::Mapping(serde_yaml::Mapping::new()));
    let Some(map) = section.as_mapping_mut() else {
        bail!("{target_key} in factory.yaml is not a mapping");
    };
    let branches_entry = map
        .entry(serde_yaml::Value::String("branches".into()))
        .or_insert_with(|| serde_yaml::Value::Sequence(Vec::new()));
    let Some(seq) = branches_entry.as_sequence_mut() else {
        bail!("{target_key}.branches in factory.yaml is not a list");
    };
    if !seq.iter().any(|v| v.as_str() == Some(branch)) {
        seq.push(serde_yaml::Value::String(branch.to_string()));
    }
    let out = serde_yaml::to_string(&doc).context("serialize factory.yaml")?;
    std::fs::write(&path, out).with_context(|| format!("failed to write {}", path.display()))?;
    Ok(())
}

/// Inspect local git status, branches (ahead/behind) and worktrees. Never touches the network.
pub fn inspect_local_git(repo_dir: &Path) -> LocalGitState {
    let mut state = LocalGitState {
        repo_dir: repo_dir.to_path_buf(),
        ..Default::default()
    };
    if !repo_dir.is_dir() {
        return state;
    }

    if let Some(url) = origin_remote_url(repo_dir) {
        if let Some((host, path)) = parse_remote_host_and_path(&url) {
            state.host = host;
            state.repo_path = path;
        }
        state.origin_url = url;
    }

    state.current_branch =
        git_stdout(repo_dir, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();

    state.default_branch = git_stdout(repo_dir, &["symbolic-ref", "refs/remotes/origin/HEAD"])
        .and_then(|s| s.strip_prefix("refs/remotes/origin/").map(str::to_string))
        .unwrap_or_else(|| {
            for cand in ["main", "master"] {
                if git_stdout(
                    repo_dir,
                    &[
                        "show-ref",
                        "--verify",
                        "--quiet",
                        &format!("refs/heads/{cand}"),
                    ],
                )
                .is_some()
                {
                    return cand.to_string();
                }
            }
            state.current_branch.clone()
        });

    state.dirty =
        git_stdout(repo_dir, &["status", "--porcelain"]).is_some_and(|s| !s.trim().is_empty());

    // Map branch name -> worktree path (excluding main repo checkout itself).
    let canonical_repo = std::fs::canonicalize(repo_dir).unwrap_or_else(|_| repo_dir.to_path_buf());
    let mut worktrees: HashMap<String, PathBuf> = HashMap::new();
    if let Some(wt_out) = git_stdout(repo_dir, &["worktree", "list", "--porcelain"]) {
        let mut cur_path: Option<PathBuf> = None;
        for line in wt_out.lines() {
            if let Some(p) = line.strip_prefix("worktree ") {
                cur_path = Some(PathBuf::from(p.trim()));
            } else if let Some(b) = line.strip_prefix("branch refs/heads/") {
                if let Some(ref p) = cur_path {
                    let canon = std::fs::canonicalize(p).unwrap_or_else(|_| p.clone());
                    if canon != canonical_repo {
                        worktrees.insert(b.trim().to_string(), p.clone());
                    }
                }
            } else if line.trim().is_empty() {
                cur_path = None;
            }
        }
    }

    // List local branches ordered by most recent commit.
    let fmt = "%(refname:short)\x1f%(objectname:short)\x1f%(committerdate:iso-strict)\x1f%(upstream:short)\x1f%(subject)";
    if let Some(out) = git_stdout(
        repo_dir,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            &format!("--format={fmt}"),
            "refs/heads",
        ],
    ) {
        for line in out.lines() {
            let parts: Vec<&str> = line.splitn(5, '\x1f').collect();
            if parts.len() < 5 {
                continue;
            }
            let name = parts[0].trim().to_string();
            let sha = parts[1].trim().to_string();
            let date = parts[2].trim().to_string();
            let upstream = parts[3].trim();
            let message = parts[4].trim().to_string();
            let has_upstream = !upstream.is_empty();

            let (ahead, behind) = if has_upstream {
                ahead_behind(repo_dir, &name, upstream)
            } else if !state.default_branch.is_empty() && name != state.default_branch {
                ahead_behind(repo_dir, &name, &state.default_branch)
            } else {
                (0, 0)
            };

            state.branches.push(LocalBranch {
                is_current: name == state.current_branch,
                worktree: worktrees.get(&name).cloned(),
                name,
                sha,
                message,
                date,
                ahead,
                behind,
                has_upstream,
            });
        }
    }

    state
}

fn ahead_behind(repo_dir: &Path, branch: &str, base: &str) -> (usize, usize) {
    let spec = format!("{base}...{branch}");
    let Some(out) = git_stdout(repo_dir, &["rev-list", "--left-right", "--count", &spec]) else {
        return (0, 0);
    };
    let mut parts = out.split_whitespace();
    let behind = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let ahead = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    (ahead, behind)
}

fn git_stdout(repo_dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo_dir)
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Push a local branch to `origin` (`git push -u origin <branch>`).
pub fn push_branch(repo_dir: &Path, branch: &str, env: &[(String, String)]) -> Result<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo_dir)
        .args(["push", "-u", "origin", branch]);
    for (k, v) in env {
        if v.is_empty() {
            cmd.env_remove(k);
        } else {
            cmd.env(k, v);
        }
    }
    let out = cmd.output().context("failed to run git push")?;
    if !out.status.success() {
        bail!(
            "git push failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(format!("Pushed {branch} to origin"))
}

/// Remove a Factoria worktree for `branch` cleanly.
pub fn cleanup_worktree(repo_dir: &Path, worktree: &Path) -> Result<String> {
    runner::remove_worktree(repo_dir, worktree)?;
    Ok(format!("Removed worktree {}", worktree.display()))
}

/// Fetch both local Git state and remote Forge data (PRs/MRs, Issues, tracked branches/CI).
/// Local Git is always populated; remote errors are returned in `Snapshot.remote`.
pub fn fetch_full(
    repo_dir: &Path,
    branches: &[String],
    code_forges: &[String],
    conn: Option<&ForgeConnection>,
    profile_env: &[(String, String)],
) -> Result<Snapshot> {
    let local = inspect_local_git(repo_dir);
    let merged_env = merge_forge_env(conn, profile_env);
    let forge = match conn {
        Some(c) => match c.kind {
            ForgeKind::GitHub => Forge::GitHub,
            ForgeKind::GitLab => Forge::GitLab,
        },
        None => detect_forge_with_hints(repo_dir, code_forges, &merged_env),
    };
    let host = conn
        .map(|c| ForgeConnection::normalized_host(&c.host))
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| {
            if !local.host.is_empty() {
                local.host.clone()
            } else {
                match forge {
                    Forge::GitHub => "github.com".to_string(),
                    Forge::GitLab => "gitlab.com".to_string(),
                }
            }
        });
    let repo_fallback = local.repo_path.clone();
    let web_url_fallback = if !host.is_empty() && !repo_fallback.is_empty() {
        format!("https://{host}/{repo_fallback}")
    } else {
        String::new()
    };

    let token = conn
        .filter(|c| c.auth == ForgeAuthMode::ApiToken)
        .map(|c| c.token.trim().to_string())
        .filter(|t| !t.is_empty())
        .or_else(|| {
            merged_env
                .iter()
                .find(|(k, _)| k == "LFACTORY_FORGE_TOKEN")
                .map(|(_, v)| v.trim().to_string())
                .filter(|t| !t.is_empty())
        });

    let remote_res = if let Some(tok) = token {
        if repo_fallback.is_empty() {
            Err("Could not determine owner/repository from git remote 'origin'.".to_string())
        } else {
            match forge {
                Forge::GitLab => fetch_gitlab_rest(&host, &repo_fallback, &tok, branches)
                    .map_err(|e| e.to_string()),
                Forge::GitHub => fetch_github_rest(&host, &repo_fallback, &tok, branches)
                    .map_err(|e| e.to_string()),
            }
        }
    } else {
        match forge {
            Forge::GitHub => {
                fetch_github_cli(repo_dir, &host, branches, &merged_env).map_err(|e| e.to_string())
            }
            Forge::GitLab => {
                fetch_gitlab_cli(repo_dir, &host, &repo_fallback, branches, &merged_env)
                    .map_err(|e| e.to_string())
            }
        }
    };

    let (repo, web_url) = match &remote_res {
        Ok(r) => (r.repo.clone(), r.web_url.clone()),
        Err(_) => (repo_fallback, web_url_fallback),
    };

    Ok(Snapshot {
        forge,
        host,
        repo,
        web_url,
        local,
        remote: remote_res,
    })
}

/// Test a Forge connection (either API Token REST or CLI) and return a readable status string.
pub fn test_connection(
    conn: &ForgeConnection,
    repo_dir: &Path,
    profile_env: &[(String, String)],
) -> Result<String> {
    let host = ForgeConnection::normalized_host(&conn.host);
    if host.is_empty() {
        bail!("Host cannot be empty");
    }
    let local = inspect_local_git(repo_dir);
    let repo_path = local.repo_path;
    let merged_env = merge_forge_env(Some(conn), profile_env);

    match conn.auth {
        ForgeAuthMode::ApiToken => {
            let tok = conn.token.trim();
            if tok.is_empty() {
                bail!("Personal Access Token is required for API Token mode");
            }
            match conn.kind {
                ForgeKind::GitLab => {
                    let user = gitlab_rest_get(&host, "/user", tok)?;
                    let username = str_of(&user["username"]);
                    let proj_info = if !repo_path.is_empty() {
                        let enc = url_encode(&repo_path);
                        let p = gitlab_rest_get(&host, &format!("/projects/{enc}"), tok)?;
                        format!(" · {}", str_of(&p["path_with_namespace"]))
                    } else {
                        String::new()
                    };
                    Ok(format!(
                        "Connected as @{username}{proj_info} ({host} · GitLab REST v4)"
                    ))
                }
                ForgeKind::GitHub => {
                    let user = github_rest_get(&host, "/user", tok)?;
                    let username = str_of(&user["login"]);
                    let proj_info = if !repo_path.is_empty() {
                        let p = github_rest_get(&host, &format!("/repos/{repo_path}"), tok)?;
                        format!(" · {}", str_of(&p["full_name"]))
                    } else {
                        String::new()
                    };
                    Ok(format!(
                        "Connected as @{username}{proj_info} ({host} · GitHub REST)"
                    ))
                }
            }
        }
        ForgeAuthMode::Cli => match conn.kind {
            ForgeKind::GitLab => {
                let path = if !repo_path.is_empty() {
                    format!("projects/{}", url_encode(&repo_path))
                } else {
                    "projects/:id".to_string()
                };
                let info =
                    cli_with_host("glab", Some(&host), repo_dir, &["api", &path], &merged_env)?;
                let repo = str_of(&info["path_with_namespace"]);
                let user =
                    cli_with_host("glab", Some(&host), repo_dir, &["api", "user"], &merged_env)
                        .ok()
                        .map(|u| str_of(&u["username"]))
                        .filter(|u| !u.is_empty())
                        .unwrap_or_else(|| "glab".to_string());
                Ok(format!("Connected as @{user} · {repo} ({host} · glab CLI)"))
            }
            ForgeKind::GitHub => {
                let info = cli_with_host(
                    "gh",
                    None,
                    repo_dir,
                    &["repo", "view", "--json", "nameWithOwner"],
                    &merged_env,
                )?;
                let repo = str_of(&info["nameWithOwner"]);
                let user = cli_with_host("gh", None, repo_dir, &["api", "user"], &merged_env)
                    .ok()
                    .map(|u| str_of(&u["login"]))
                    .filter(|u| !u.is_empty())
                    .unwrap_or_else(|| "gh".to_string());
                Ok(format!("Connected as @{user} · {repo} ({host} · gh CLI)"))
            }
        },
    }
}

/// Create a Pull Request (GitHub) or Merge Request (GitLab), optionally pushing the source branch first.
#[allow(clippy::too_many_arguments)]
pub fn create_pull_request(
    repo_dir: &Path,
    code_forges: &[String],
    conn: Option<&ForgeConnection>,
    profile_env: &[(String, String)],
    head: &str,
    base: &str,
    title: &str,
    body: &str,
    draft: bool,
    push_first: bool,
) -> Result<String> {
    let merged_env = merge_forge_env(conn, profile_env);
    if push_first {
        push_branch(repo_dir, head, &merged_env)?;
    }

    let local = inspect_local_git(repo_dir);
    let forge = match conn {
        Some(c) => match c.kind {
            ForgeKind::GitHub => Forge::GitHub,
            ForgeKind::GitLab => Forge::GitLab,
        },
        None => detect_forge_with_hints(repo_dir, code_forges, &merged_env),
    };
    let host = conn
        .map(|c| ForgeConnection::normalized_host(&c.host))
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| local.host.clone());
    let token = conn
        .filter(|c| c.auth == ForgeAuthMode::ApiToken)
        .map(|c| c.token.trim().to_string())
        .filter(|t| !t.is_empty());

    let effective_title = if draft && forge == Forge::GitLab && !title.starts_with("Draft:") {
        format!("Draft: {title}")
    } else {
        title.to_string()
    };

    if let Some(tok) = token {
        if local.repo_path.is_empty() {
            bail!("Could not determine owner/repository from git remote 'origin'.");
        }
        return match forge {
            Forge::GitLab => {
                let enc = url_encode(&local.repo_path);
                let res = gitlab_rest_post(
                    &host,
                    &format!("/projects/{enc}/merge_requests"),
                    &tok,
                    &json!({
                        "source_branch": head,
                        "target_branch": base,
                        "title": effective_title,
                        "description": body,
                    }),
                )?;
                Ok(str_of(&res["web_url"]))
            }
            Forge::GitHub => {
                let res = github_rest_post(
                    &host,
                    &format!("/repos/{}/pulls", local.repo_path),
                    &tok,
                    &json!({
                        "title": title,
                        "body": body,
                        "head": head,
                        "base": base,
                        "draft": draft,
                    }),
                )?;
                Ok(str_of(&res["html_url"]))
            }
        };
    }

    // CLI fallback
    let mut args: Vec<String> = match forge {
        Forge::GitHub => vec![
            "pr".into(),
            "create".into(),
            "--head".into(),
            head.into(),
            "--base".into(),
            base.into(),
            "--title".into(),
            title.into(),
            "--body".into(),
            body.into(),
        ],
        Forge::GitLab => vec![
            "mr".into(),
            "create".into(),
            "--source-branch".into(),
            head.into(),
            "--target-branch".into(),
            base.into(),
            "--title".into(),
            effective_title,
            "--description".into(),
            body.into(),
            "--yes".into(),
        ],
    };
    if draft && forge == Forge::GitHub {
        args.push("--draft".into());
    }
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = cli_raw(forge.cli(), repo_dir, &arg_refs, &merged_env)?;
    let url = out
        .lines()
        .rev()
        .find(|l| l.contains("://"))
        .unwrap_or(&out)
        .trim()
        .to_string();
    Ok(url)
}

/// Create an Issue on GitHub or GitLab and return the created `Issue` (with its `#number` and URL).
#[allow(clippy::too_many_arguments)]
pub fn create_issue(
    repo_dir: &Path,
    code_forges: &[String],
    conn: Option<&ForgeConnection>,
    profile_env: &[(String, String)],
    title: &str,
    body: &str,
    labels: &[String],
) -> Result<Issue> {
    let title = title.trim();
    if title.is_empty() {
        bail!("Issue title cannot be empty");
    }
    let merged_env = merge_forge_env(conn, profile_env);
    let local = inspect_local_git(repo_dir);
    let forge = match conn {
        Some(c) => match c.kind {
            ForgeKind::GitHub => Forge::GitHub,
            ForgeKind::GitLab => Forge::GitLab,
        },
        None => detect_forge_with_hints(repo_dir, code_forges, &merged_env),
    };
    let host = conn
        .map(|c| ForgeConnection::normalized_host(&c.host))
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| local.host.clone());
    let token = conn
        .filter(|c| c.auth == ForgeAuthMode::ApiToken)
        .map(|c| c.token.trim().to_string())
        .filter(|t| !t.is_empty());

    if let Some(tok) = token {
        if local.repo_path.is_empty() {
            bail!("Could not determine owner/repository from git remote 'origin'.");
        }
        return match forge {
            Forge::GitLab => {
                let enc = url_encode(&local.repo_path);
                let res = gitlab_rest_post(
                    &host,
                    &format!("/projects/{enc}/issues"),
                    &tok,
                    &json!({
                        "title": title,
                        "description": body,
                        "labels": labels.join(","),
                    }),
                )?;
                Ok(gitlab_issue(&res))
            }
            Forge::GitHub => {
                let res = github_rest_post(
                    &host,
                    &format!("/repos/{}/issues", local.repo_path),
                    &tok,
                    &json!({
                        "title": title,
                        "body": body,
                        "labels": labels,
                    }),
                )?;
                Ok(github_rest_issue(&res))
            }
        };
    }

    // CLI fallback
    match forge {
        Forge::GitLab => {
            let mut args = vec![
                "issue".to_string(),
                "create".to_string(),
                "--title".to_string(),
                title.to_string(),
                "--description".to_string(),
                body.to_string(),
                "--yes".to_string(),
            ];
            if !labels.is_empty() {
                args.push("--label".to_string());
                args.push(labels.join(","));
            }
            let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
            let out = cli_raw("glab", repo_dir, &arg_refs, &merged_env)?;
            let url = out
                .lines()
                .rev()
                .find(|l| l.contains("://"))
                .unwrap_or_default()
                .trim()
                .to_string();
            let number = extract_trailing_number(&url).unwrap_or(0);
            Ok(Issue {
                number,
                title: title.to_string(),
                body: body.to_string(),
                author: String::new(),
                labels: labels.to_vec(),
                url,
                updated_at: crate::db::now_iso(),
            })
        }
        Forge::GitHub => {
            let mut args = vec![
                "issue".to_string(),
                "create".to_string(),
                "--title".to_string(),
                title.to_string(),
                "--body".to_string(),
                body.to_string(),
            ];
            for lbl in labels {
                args.push("--label".to_string());
                args.push(lbl.clone());
            }
            let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
            let out = cli_raw("gh", repo_dir, &arg_refs, &merged_env)?;
            let url = out
                .lines()
                .rev()
                .find(|l| l.contains("://"))
                .unwrap_or_default()
                .trim()
                .to_string();
            let number = extract_trailing_number(&url).unwrap_or(0);
            Ok(Issue {
                number,
                title: title.to_string(),
                body: body.to_string(),
                author: String::new(),
                labels: labels.to_vec(),
                url,
                updated_at: crate::db::now_iso(),
            })
        }
    }
}

fn extract_trailing_number(url: &str) -> Option<i64> {
    url.trim_end_matches('/')
        .rsplit('/')
        .next()
        .and_then(|s| s.parse::<i64>().ok())
}

pub fn merge_forge_env(
    conn: Option<&ForgeConnection>,
    profile_env: &[(String, String)],
) -> Vec<(String, String)> {
    let mut env = profile_env.to_vec();
    if let Some(c) = conn {
        for (k, v) in c.to_env() {
            if let Some(slot) = env.iter_mut().find(|(ek, _)| ek == &k) {
                slot.1 = v;
            } else {
                env.push((k, v));
            }
        }
    }
    env
}

// ---------------------------------------------------------------------------
// Direct REST API implementations (GitLab v4 & GitHub) via curl (no token in argv)
// ---------------------------------------------------------------------------

fn curl_json(method: &str, url: &str, auth_header: &str, body: Option<&Value>) -> Result<Value> {
    let mut cfg = format!(
        "header = \"{}\"\nheader = \"Accept: application/json\"\nheader = \"User-Agent: Factoria\"\n",
        auth_header.replace('"', "\\\"")
    );
    let payload_str = match body {
        Some(v) => {
            cfg.push_str("header = \"Content-Type: application/json\"\n");
            Some(serde_json::to_string(v)?)
        }
        None => None,
    };

    let mut args = vec![
        "-sS".to_string(),
        "--connect-timeout".to_string(),
        "10".to_string(),
        "--max-time".to_string(),
        "25".to_string(),
        "-X".to_string(),
        method.to_string(),
        "-K".to_string(),
        "-".to_string(),
    ];
    if let Some(ref p) = payload_str {
        args.push("--data-raw".to_string());
        args.push(p.clone());
    }
    args.push("-w".to_string());
    args.push("\n%{http_code}".to_string());
    args.push(url.to_string());

    let mut child = Command::new("curl")
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to spawn curl")?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(cfg.as_bytes());
    }
    let out = child.wait_with_output().context("wait for curl")?;
    if !out.status.success() {
        bail!(
            "Network error ({url}): {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    let (body_part, code_str) = raw.rsplit_once('\n').unwrap_or((&raw, "0"));
    let code: u16 = code_str.trim().parse().unwrap_or(0);
    let parsed: Value = serde_json::from_str(body_part).unwrap_or(Value::Null);
    if !(200..300).contains(&code) {
        let msg = parsed["message"]
            .as_str()
            .or_else(|| parsed["error"].as_str())
            .or_else(|| parsed["error_description"].as_str())
            .unwrap_or_else(|| body_part.trim());
        bail!("HTTP {code}: {msg}");
    }
    Ok(parsed)
}

fn gitlab_rest_get(host: &str, path: &str, token: &str) -> Result<Value> {
    let url = format!("https://{host}/api/v4{path}");
    curl_json("GET", &url, &format!("PRIVATE-TOKEN: {token}"), None)
}

fn gitlab_rest_post(host: &str, path: &str, token: &str, payload: &Value) -> Result<Value> {
    let url = format!("https://{host}/api/v4{path}");
    curl_json(
        "POST",
        &url,
        &format!("PRIVATE-TOKEN: {token}"),
        Some(payload),
    )
}

fn github_api_base(host: &str) -> String {
    if host.eq_ignore_ascii_case("github.com") {
        "https://api.github.com".to_string()
    } else {
        format!("https://{host}/api/v3")
    }
}

fn github_rest_get(host: &str, path: &str, token: &str) -> Result<Value> {
    let url = format!("{}{path}", github_api_base(host));
    curl_json("GET", &url, &format!("Authorization: Bearer {token}"), None)
}

fn github_rest_post(host: &str, path: &str, token: &str, payload: &Value) -> Result<Value> {
    let url = format!("{}{path}", github_api_base(host));
    curl_json(
        "POST",
        &url,
        &format!("Authorization: Bearer {token}"),
        Some(payload),
    )
}

fn fetch_gitlab_rest(
    host: &str,
    repo_path: &str,
    token: &str,
    branches: &[String],
) -> Result<RemoteSnapshot> {
    let enc = url_encode(repo_path);
    let info = gitlab_rest_get(host, &format!("/projects/{enc}"), token)?;
    let repo = str_of(&info["path_with_namespace"]);
    let default_branch = [str_of(&info["default_branch"])];
    let username = gitlab_rest_get(host, "/user", token)
        .ok()
        .map(|u| str_of(&u["username"]))
        .unwrap_or_default();

    let watched = if branches.is_empty() {
        &default_branch[..]
    } else {
        branches
    };

    let prs = gitlab_rest_get(
        host,
        &format!("/projects/{enc}/merge_requests?state=opened&per_page=30"),
        token,
    )?
    .as_array()
    .map(|mrs| mrs.iter().map(gitlab_merge_request).collect())
    .unwrap_or_default();

    let issues = gitlab_rest_get(
        host,
        &format!("/projects/{enc}/issues?state=opened&per_page=30"),
        token,
    )
    .ok()
    .and_then(|v| v.as_array().cloned())
    .map(|arr| arr.iter().map(gitlab_issue).collect())
    .unwrap_or_default();

    let branch_states = watched
        .iter()
        .map(|name| {
            let enc_b = url_encode(name);
            let commit = gitlab_rest_get(
                host,
                &format!("/projects/{enc}/repository/branches/{enc_b}"),
                token,
            )
            .ok()
            .map(|b| Commit {
                sha: str_of(&b["commit"]["short_id"]),
                message: str_of(&b["commit"]["title"]),
                author: str_of(&b["commit"]["author_name"]),
                date: str_of(&b["commit"]["committed_date"]),
                url: str_of(&b["commit"]["web_url"]),
            });
            let ci = gitlab_rest_get(
                host,
                &format!("/projects/{enc}/pipelines?ref={enc_b}&per_page=1"),
                token,
            )
            .ok()
            .and_then(|p| p.as_array().and_then(|a| a.first().cloned()))
            .map(|p| gitlab_pipeline(&p));
            BranchState {
                name: name.clone(),
                commit,
                ci,
            }
        })
        .collect();

    Ok(RemoteSnapshot {
        forge: Forge::GitLab,
        host: host.to_string(),
        repo,
        web_url: str_of(&info["web_url"]),
        username,
        auth_method: AuthMethod::ApiToken,
        prs,
        issues,
        branches: branch_states,
    })
}

fn fetch_github_rest(
    host: &str,
    repo_path: &str,
    token: &str,
    branches: &[String],
) -> Result<RemoteSnapshot> {
    let info = github_rest_get(host, &format!("/repos/{repo_path}"), token)?;
    let repo = str_of(&info["full_name"]);
    let default_branch = [str_of(&info["default_branch"])];
    let username = github_rest_get(host, "/user", token)
        .ok()
        .map(|u| str_of(&u["login"]))
        .unwrap_or_default();

    let watched = if branches.is_empty() {
        &default_branch[..]
    } else {
        branches
    };

    let prs = github_rest_get(
        host,
        &format!("/repos/{repo_path}/pulls?state=open&per_page=30"),
        token,
    )?
    .as_array()
    .map(|arr| arr.iter().map(github_rest_pr).collect())
    .unwrap_or_default();

    let issues = github_rest_get(
        host,
        &format!("/repos/{repo_path}/issues?state=open&per_page=30"),
        token,
    )
    .ok()
    .and_then(|v| v.as_array().cloned())
    .map(|arr| {
        arr.iter()
            .filter(|i| i.get("pull_request").is_none())
            .map(github_rest_issue)
            .collect()
    })
    .unwrap_or_default();

    let branch_states = watched
        .iter()
        .map(|name| {
            let enc_b = url_encode(name);
            let commit =
                github_rest_get(host, &format!("/repos/{repo_path}/commits/{enc_b}"), token)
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
            let ci = github_rest_get(
                host,
                &format!("/repos/{repo_path}/actions/runs?branch={enc_b}&per_page=1"),
                token,
            )
            .ok()
            .and_then(|v| {
                v["workflow_runs"]
                    .as_array()
                    .and_then(|a| a.first().cloned())
            })
            .map(|r| WorkflowRun {
                workflow: str_of(&r["name"]),
                state: Some(str_of(&r["conclusion"]))
                    .filter(|c| !c.is_empty())
                    .unwrap_or_else(|| str_of(&r["status"])),
                url: str_of(&r["html_url"]),
            });
            BranchState {
                name: name.clone(),
                commit,
                ci,
            }
        })
        .collect();

    Ok(RemoteSnapshot {
        forge: Forge::GitHub,
        host: host.to_string(),
        repo,
        web_url: str_of(&info["html_url"]),
        username,
        auth_method: AuthMethod::ApiToken,
        prs,
        issues,
        branches: branch_states,
    })
}

// ---------------------------------------------------------------------------
// CLI fallback implementations (`gh` / `glab` with resolved PATH + --hostname)
// ---------------------------------------------------------------------------

fn fetch_github_cli(
    repo_dir: &Path,
    host: &str,
    branches: &[String],
    env: &[(String, String)],
) -> Result<RemoteSnapshot> {
    let info = cli_with_host(
        "gh",
        None,
        repo_dir,
        &[
            "repo",
            "view",
            "--json",
            "nameWithOwner,defaultBranchRef,url",
        ],
        env,
    )?;
    let repo = str_of(&info["nameWithOwner"]);
    let default_branch = [str_of(&info["defaultBranchRef"]["name"])];
    let username = cli_with_host("gh", None, repo_dir, &["api", "user"], env)
        .ok()
        .map(|u| str_of(&u["login"]))
        .unwrap_or_default();
    let watched = if branches.is_empty() {
        &default_branch[..]
    } else {
        branches
    };

    let prs = cli_with_host(
        "gh",
        None,
        repo_dir,
        &[
            "pr",
            "list",
            "--state",
            "open",
            "--limit",
            "30",
            "--json",
            "number,title,headRefName,baseRefName,body,author,isDraft,reviewDecision,statusCheckRollup,url,updatedAt",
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
        target: str_of(&p["baseRefName"]),
        body: str_of(&p["body"]),
        author: str_of(&p["author"]["login"]),
        draft: p["isDraft"].as_bool().unwrap_or(false),
        review: str_of(&p["reviewDecision"]),
        checks: rollup(
            p["statusCheckRollup"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[]),
        ),
        url: str_of(&p["url"]),
        updated_at: str_of(&p["updatedAt"]),
    })
    .collect();

    let issues = cli_with_host(
        "gh",
        None,
        repo_dir,
        &[
            "issue",
            "list",
            "--state",
            "open",
            "--limit",
            "30",
            "--json",
            "number,title,body,author,labels,url,updatedAt",
        ],
        env,
    )
    .ok()
    .and_then(|v| v.as_array().cloned())
    .map(|arr| {
        arr.iter()
            .map(|i| Issue {
                number: i["number"].as_i64().unwrap_or_default(),
                title: str_of(&i["title"]),
                body: str_of(&i["body"]),
                author: str_of(&i["author"]["login"]),
                labels: i["labels"]
                    .as_array()
                    .map(|ls| {
                        ls.iter()
                            .filter_map(|l| l["name"].as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
                url: str_of(&i["url"]),
                updated_at: str_of(&i["updatedAt"]),
            })
            .collect()
    })
    .unwrap_or_default();

    let branch_states = watched
        .iter()
        .map(|name| {
            let commit = cli_with_host(
                "gh",
                None,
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
            let ci = cli_with_host(
                "gh",
                None,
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

    Ok(RemoteSnapshot {
        forge: Forge::GitHub,
        host: host.to_string(),
        web_url: str_of(&info["url"]),
        repo,
        username,
        auth_method: AuthMethod::Cli,
        prs,
        issues,
        branches: branch_states,
    })
}

fn fetch_gitlab_cli(
    repo_dir: &Path,
    host: &str,
    repo_path: &str,
    branches: &[String],
    env: &[(String, String)],
) -> Result<RemoteSnapshot> {
    let proj_seg = if !repo_path.is_empty() {
        url_encode(repo_path)
    } else {
        ":id".to_string()
    };
    let host_opt = (!host.is_empty()).then_some(host);
    let glab = |path: &str| cli_with_host("glab", host_opt, repo_dir, &["api", path], env);

    let info = glab(&format!("projects/{proj_seg}"))?;
    let repo = str_of(&info["path_with_namespace"]);
    let default_branch = [str_of(&info["default_branch"])];
    let username = glab("user")
        .ok()
        .map(|u| str_of(&u["username"]))
        .unwrap_or_default();

    let watched = if branches.is_empty() {
        &default_branch[..]
    } else {
        branches
    };

    let prs = glab(&format!(
        "projects/{proj_seg}/merge_requests?state=opened&per_page=30"
    ))?
    .as_array()
    .map(|mrs| mrs.iter().map(gitlab_merge_request).collect())
    .unwrap_or_default();

    let issues = glab(&format!(
        "projects/{proj_seg}/issues?state=opened&per_page=30"
    ))
    .ok()
    .and_then(|v| v.as_array().cloned())
    .map(|arr| arr.iter().map(gitlab_issue).collect())
    .unwrap_or_default();

    let branch_states = watched
        .iter()
        .map(|name| {
            let encoded = url_encode(name);
            let commit = glab(&format!(
                "projects/{proj_seg}/repository/branches/{encoded}"
            ))
            .ok()
            .map(|b| Commit {
                sha: str_of(&b["commit"]["short_id"]),
                message: str_of(&b["commit"]["title"]),
                author: str_of(&b["commit"]["author_name"]),
                date: str_of(&b["commit"]["committed_date"]),
                url: str_of(&b["commit"]["web_url"]),
            });
            let ci = glab(&format!(
                "projects/{proj_seg}/pipelines?ref={encoded}&per_page=1"
            ))
            .ok()
            .and_then(|p| p.as_array().and_then(|a| a.first().cloned()))
            .map(|p| gitlab_pipeline(&p));
            BranchState {
                name: name.clone(),
                commit,
                ci,
            }
        })
        .collect();

    Ok(RemoteSnapshot {
        forge: Forge::GitLab,
        host: host.to_string(),
        web_url: str_of(&info["web_url"]),
        repo,
        username,
        auth_method: AuthMethod::Cli,
        prs,
        issues,
        branches: branch_states,
    })
}

fn gitlab_merge_request(mr: &Value) -> PullRequest {
    let status = mr["detailed_merge_status"].as_str().unwrap_or_default();
    let pipeline = mr["head_pipeline"]["status"].as_str().unwrap_or_default();
    let checks = match pipeline {
        "success" => "passing",
        "failed" => "failing",
        "running" | "pending" | "created" | "preparing" | "waiting_for_resource" | "scheduled" => {
            "pending"
        }
        _ => match status {
            "ci_still_running" => "pending",
            "ci_must_pass" => "failing",
            _ => "",
        },
    };
    PullRequest {
        number: mr["iid"].as_i64().unwrap_or_default(),
        title: str_of(&mr["title"]),
        head: str_of(&mr["source_branch"]),
        target: str_of(&mr["target_branch"]),
        body: str_of(&mr["description"]),
        author: str_of(&mr["author"]["username"]),
        draft: mr["draft"].as_bool().unwrap_or(false),
        review: match status {
            "not_approved" => "REVIEW_REQUIRED",
            "requested_changes" => "CHANGES_REQUESTED",
            _ => "",
        }
        .to_string(),
        checks,
        url: str_of(&mr["web_url"]),
        updated_at: str_of(&mr["updated_at"]),
    }
}

fn gitlab_issue(i: &Value) -> Issue {
    Issue {
        number: i["iid"].as_i64().unwrap_or_default(),
        title: str_of(&i["title"]),
        body: str_of(&i["description"]),
        author: str_of(&i["author"]["username"]),
        labels: i["labels"]
            .as_array()
            .map(|ls| {
                ls.iter()
                    .filter_map(|l| l.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
        url: str_of(&i["web_url"]),
        updated_at: str_of(&i["updated_at"]),
    }
}

fn github_rest_pr(p: &Value) -> PullRequest {
    PullRequest {
        number: p["number"].as_i64().unwrap_or_default(),
        title: str_of(&p["title"]),
        head: str_of(&p["head"]["ref"]),
        target: str_of(&p["base"]["ref"]),
        body: str_of(&p["body"]),
        author: str_of(&p["user"]["login"]),
        draft: p["draft"].as_bool().unwrap_or(false),
        review: String::new(),
        checks: "",
        url: str_of(&p["html_url"]),
        updated_at: str_of(&p["updated_at"]),
    }
}

fn github_rest_issue(i: &Value) -> Issue {
    Issue {
        number: i["number"].as_i64().unwrap_or_default(),
        title: str_of(&i["title"]),
        body: str_of(&i["body"]),
        author: str_of(&i["user"]["login"]),
        labels: i["labels"]
            .as_array()
            .map(|ls| {
                ls.iter()
                    .filter_map(|l| l["name"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
        url: str_of(&i["html_url"]),
        updated_at: str_of(&i["updated_at"]),
    }
}

/// GitLab pipeline statuses in the GitHub Actions vocabulary the view colours.
fn gitlab_pipeline(p: &Value) -> WorkflowRun {
    let state = match p["status"].as_str().unwrap_or_default() {
        "success" => "success",
        "failed" => "failure",
        "canceled" => "cancelled",
        "running" => "in_progress",
        "created" | "pending" | "waiting_for_resource" | "preparing" | "scheduled" => "queued",
        "manual" => "waiting",
        other => other,
    };
    WorkflowRun {
        workflow: p["name"]
            .as_str()
            .filter(|n| !n.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("pipeline #{}", p["id"].as_i64().unwrap_or_default())),
        state: state.to_string(),
        url: str_of(&p["web_url"]),
    }
}

fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn cli_with_host(
    program: &str,
    gitlab_hostname: Option<&str>,
    dir: &Path,
    args: &[&str],
    env: &[(String, String)],
) -> Result<Value> {
    let mut full_args: Vec<&str> = args.to_vec();
    if program == "glab" && args.first() == Some(&"api") {
        if let Some(h) = gitlab_hostname {
            full_args.push("--hostname");
            full_args.push(h);
        }
    }
    let text = cli_raw(program, dir, &full_args, env)?;
    Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
}

fn cli_raw(program: &str, dir: &Path, args: &[&str], env: &[(String, String)]) -> Result<String> {
    let bin = resolve_binary(program);
    let mut cmd = Command::new(&bin);
    cmd.args(args).current_dir(dir);
    for (k, v) in env {
        if v.is_empty() {
            cmd.env_remove(k);
        } else {
            cmd.env(k, v);
        }
    }
    let out = cmd.output().with_context(|| match program {
        "glab" => "glab CLI not found — switch to API Token mode or install glab".to_string(),
        _ => format!("{program} CLI not found — switch to API Token mode or install {program}"),
    })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let msg = if !stderr.is_empty() { stderr } else { stdout };
        return Err(anyhow!("{msg}"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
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
    fn gitlab_merge_requests_issues_and_pipelines_map_cleanly() {
        let pr = gitlab_merge_request(&json!({
            "iid": 7, "title": "Bump deps", "source_branch": "chore/deps",
            "target_branch": "main", "description": "Closes #12",
            "author": {"username": "q"}, "draft": true,
            "detailed_merge_status": "not_approved",
            "web_url": "https://projects.dunordausud.net/maeva/ai-assistant/-/merge_requests/7",
            "updated_at": "2026-12-13T10:00:00Z"
        }));
        assert_eq!(pr.number, 7);
        assert_eq!(pr.head, "chore/deps");
        assert_eq!(pr.target, "main");
        assert_eq!(pr.body, "Closes #12");
        assert_eq!(pr.author, "q");
        assert!(pr.draft);
        assert_eq!(pr.review, "REVIEW_REQUIRED");
        assert_eq!(pr.checks, "");

        let issue = gitlab_issue(&json!({
            "iid": 128,
            "title": "Timeout OpenSearch",
            "description": "Slow query on >40 units",
            "author": {"username": "quentin"},
            "labels": ["bug", "perf"],
            "web_url": "https://projects.dunordausud.net/maeva/ai-assistant/-/issues/128",
            "updated_at": "2026-12-14T10:00:00Z"
        }));
        assert_eq!(issue.number, 128);
        assert_eq!(issue.labels, vec!["bug", "perf"]);

        let run = gitlab_pipeline(&json!({"id": 42, "status": "failed", "web_url": "u"}));
        assert_eq!(run.state, "failure");
        assert_eq!(run.workflow, "pipeline #42");
        assert_eq!(url_encode("maeva/ai-assistant"), "maeva%2Fai-assistant");
    }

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

    #[test]
    fn parse_remote_handles_self_hosted_gitlab_subgroups() {
        assert_eq!(
            parse_remote_host_and_path("git@projects.dunordausud.net:maeva/ai-assistant.git"),
            Some((
                "projects.dunordausud.net".to_string(),
                "maeva/ai-assistant".to_string()
            ))
        );
        assert_eq!(
            parse_remote_host_and_path(
                "https://projects.dunordausud.net/maeva/team/ai-assistant.git"
            ),
            Some((
                "projects.dunordausud.net".to_string(),
                "maeva/team/ai-assistant".to_string()
            ))
        );
    }
}
