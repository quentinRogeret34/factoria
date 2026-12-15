use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::harness;
use crate::ofs::{
    Factory, McpServerConfig, RepoAccessMode, RunEndPolicy, SkillDoc, StageConfig, WorkerDoc,
    WorktreeCleanup,
};

// ---------------------------------------------------------------------------
// Public data types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeInfo {
    pub path: PathBuf,
    pub branch: String,
    pub base_sha: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneratedConfig {
    pub cache_dir: PathBuf,
    pub plugin_dir: PathBuf,
    pub mcp_config: PathBuf,
    pub settings_file: PathBuf,
    pub system_prompt_file: PathBuf,
    /// Extra environment for `claude` (launch profile). An empty value unsets the variable.
    #[serde(default)]
    pub env: Vec<(String, String)>,
    /// Launch-profile model, overriding the factory's `--model`.
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InteractiveCommand {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub display_command: String,
    /// Variables the harness needs on top of the profile environment.
    pub env: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GatePolicy {
    Approve,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeadlessStageEvent {
    pub stage: String,
    pub outputs: String,
    pub next_stage: String,
    pub reason: String,
    pub cost_usd: f64,
    pub tokens_in: u64,
    pub tokens_out: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeadlessRunResult {
    pub status: String,
    pub session_id: String,
    pub transcript_path: Option<PathBuf>,
    pub stage_events: Vec<HeadlessStageEvent>,
    pub cost_usd: f64,
    pub tokens_in: u64,
    pub tokens_out: u64,
}

// ---------------------------------------------------------------------------
// 1. Worktree management
// ---------------------------------------------------------------------------

fn fold_accent(c: char) -> Vec<char> {
    let base = match c.to_lowercase().next().unwrap_or(c) {
        'à' | 'â' | 'ä' | 'á' | 'ã' => "a",
        'é' | 'è' | 'ê' | 'ë' => "e",
        'î' | 'ï' | 'í' => "i",
        'ô' | 'ö' | 'ó' | 'õ' => "o",
        'ù' | 'û' | 'ü' | 'ú' => "u",
        'ç' => "c",
        'ñ' => "n",
        'œ' => "oe",
        'æ' => "ae",
        'ÿ' => "y",
        _ => return vec![c],
    };
    base.chars().collect()
}

/// Text to build the branch slug from: the slug of a Trello card URL when the task has
/// one (`trello.com/c/<id>/<number>-<title>`), else the task without its URLs.
pub fn branch_source(task: &str) -> String {
    let trello = task.split_whitespace().find_map(|w| {
        let rest = w.split("trello.com/c/").nth(1)?;
        let title = rest.split('/').nth(1)?.split(['?', '#']).next()?;
        (!title.is_empty()).then(|| {
            title
                .replace("%20", "-")
                .split('%')
                .next()
                .unwrap_or(title)
                .to_string()
        })
    });
    trello.unwrap_or_else(|| {
        task.split_whitespace()
            .filter(|w| !w.starts_with("http://") && !w.starts_with("https://"))
            .collect::<Vec<_>>()
            .join(" ")
    })
}

/// Turn a free-form task description into a safe git branch slug.
pub fn slugify_branch(task: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;

    for ch in task.chars().flat_map(fold_accent) {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !slug.is_empty() && !last_dash {
            slug.push('-');
            last_dash = true;
        }
        if slug.len() >= 48 {
            break;
        }
    }

    let trimmed = slug.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "task".to_string()
    } else {
        trimmed
    }
}

fn git_ref_exists(repo: &Path, rev: &str) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", "--verify", "--quiet", rev])
        .output()
        .is_ok_and(|o| o.status.success())
}

pub const BRANCH_KINDS: [&str; 3] = ["feat", "fix", "chore"];

/// Branch name and base ref for a run. Branch: `<kind>/<slug>`, the slug coming from
/// `name` when given, else from the task (see [`branch_source`]); suffixed with the run id
/// only when that branch already exists. Base: `base` if given, else the selected
/// repository's `defaultBranch`, else HEAD; a name missing locally falls back to
/// `origin/<name>`.
#[allow(clippy::too_many_arguments)]
pub fn run_branch_for_repo(
    factory: &Factory,
    repo: &Path,
    repo_name: Option<&str>,
    task: &str,
    run_id: &str,
    base: Option<&str>,
    kind: &str,
    name: Option<&str>,
) -> (String, Option<String>) {
    let kind = slugify_branch(kind);
    let slug = match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => slugify_branch(n.strip_prefix(&format!("{kind}/")).unwrap_or(n)),
        None => slugify_branch(&branch_source(task)),
    };
    let mut branch = format!("{kind}/{slug}");
    if git_ref_exists(repo, &format!("refs/heads/{branch}")) {
        branch = format!("{branch}-{}", &run_id[..8]);
    }
    let base = base
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .map(str::to_string)
        .or_else(|| factory.repo_default_branch(repo_name).map(str::to_string))
        .map(|b| {
            let remote = format!("origin/{b}");
            if !git_ref_exists(repo, &format!("{b}^{{commit}}"))
                && git_ref_exists(repo, &format!("{remote}^{{commit}}"))
            {
                remote
            } else {
                b
            }
        });
    (branch, base)
}

/// Convenience wrapper for [`run_branch_for_repo`] targeting the factory's primary repository.
pub fn run_branch(
    factory: &Factory,
    repo: &Path,
    task: &str,
    run_id: &str,
    base: Option<&str>,
    kind: &str,
    name: Option<&str>,
) -> (String, Option<String>) {
    run_branch_for_repo(factory, repo, None, task, run_id, base, kind, name)
}

/// Create a git worktree for `repo_path` at `worktree_dir` on a new `branch`
/// starting from `base_ref` (or `HEAD`). Never writes any file into `repo_path`.
pub fn create_worktree(
    repo_path: &Path,
    worktree_dir: &Path,
    branch: &str,
    base_ref: Option<&str>,
) -> Result<WorktreeInfo> {
    let target_ref = base_ref.unwrap_or("HEAD");

    let rev_spec = format!("{target_ref}^{{commit}}");
    let rev_out = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["rev-parse", "--verify", &rev_spec])
        .output()
        .with_context(|| format!("failed to run git rev-parse in {}", repo_path.display()))?;

    if !rev_out.status.success() {
        bail!(
            "git rev-parse failed for '{}' in {}: {}",
            target_ref,
            repo_path.display(),
            String::from_utf8_lossy(&rev_out.stderr).trim()
        );
    }

    let base_sha = String::from_utf8_lossy(&rev_out.stdout).trim().to_string();

    if let Some(parent) = worktree_dir.parent() {
        fs::create_dir_all(parent).with_context(|| {
            format!(
                "failed to create parent directory for worktree {}",
                worktree_dir.display()
            )
        })?;
    }

    let add_out = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["worktree", "add", "-b", branch])
        .arg(worktree_dir)
        .arg(target_ref)
        .output()
        .with_context(|| format!("failed to run git worktree add in {}", repo_path.display()))?;

    if !add_out.status.success() {
        bail!(
            "git worktree add failed for branch '{}' at {}: {}",
            branch,
            worktree_dir.display(),
            String::from_utf8_lossy(&add_out.stderr).trim()
        );
    }

    Ok(WorktreeInfo {
        path: worktree_dir.to_path_buf(),
        branch: branch.to_string(),
        base_sha,
    })
}

/// Remove a git worktree and prune stale worktree metadata.
pub fn remove_worktree(repo_path: &Path, worktree_dir: &Path) -> Result<()> {
    let rm_out = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["worktree", "remove", "--force"])
        .arg(worktree_dir)
        .output()
        .with_context(|| {
            format!(
                "failed to run git worktree remove in {}",
                repo_path.display()
            )
        })?;

    if !rm_out.status.success() && worktree_dir.exists() {
        bail!(
            "git worktree remove failed for {}: {}",
            worktree_dir.display(),
            String::from_utf8_lossy(&rm_out.stderr).trim()
        );
    }

    let _ = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["worktree", "prune"])
        .output();

    Ok(())
}

/// Removes a worktree without knowing its repository: git names the main repository through
/// the worktree's common git dir (works for both normal and bare repositories).
/// Also cleanly tears down multi-repository workspaces containing `.factoria-workspace.json`.
pub fn remove_worktree_dir(worktree_dir: &Path) -> Result<()> {
    if !worktree_dir.exists() {
        return Ok(());
    }
    if let Some(manifest) = load_workspace_manifest(worktree_dir) {
        return remove_multi_repo_workspace(&manifest);
    }
    let out = Command::new("git")
        .arg("-C")
        .arg(worktree_dir)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()
        .with_context(|| format!("failed to run git rev-parse in {}", worktree_dir.display()))?;
    if !out.status.success() {
        bail!(
            "{} is not a git worktree: {}",
            worktree_dir.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let common = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let rm_out = Command::new("git")
        .arg("--git-dir")
        .arg(&common)
        .args(["worktree", "remove", "--force"])
        .arg(worktree_dir)
        .output()
        .with_context(|| {
            format!(
                "failed to run git worktree remove for {}",
                worktree_dir.display()
            )
        })?;
    if !rm_out.status.success() && worktree_dir.exists() {
        bail!(
            "git worktree remove failed for {}: {}",
            worktree_dir.display(),
            String::from_utf8_lossy(&rm_out.stderr).trim()
        );
    }
    let _ = Command::new("git")
        .arg("--git-dir")
        .arg(&common)
        .args(["worktree", "prune"])
        .output();
    Ok(())
}

/// Code host behind a repository's `origin`, which picks the CLI for pull/merge requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Forge {
    GitHub,
    GitLab,
}

impl Forge {
    pub fn cli(self) -> &'static str {
        match self {
            Self::GitHub => "gh",
            Self::GitLab => "glab",
        }
    }
}

/// Extract `(owner, code_forge)` from `git remote get-url origin` for `repo_dir`, when available.
pub fn detect_git_repo_meta(repo_dir: &Path) -> (Option<String>, Option<String>) {
    let url = Command::new("git")
        .arg("-C")
        .arg(repo_dir)
        .args(["remote", "get-url", "origin"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let (owner, mut forge) = parse_git_remote_meta(&url);
    if forge.is_none() {
        let host = host_of_url(&url);
        if !host.contains("github")
            && (is_glab_configured_host(&host, &[]) || repo_dir.join(".gitlab-ci.yml").is_file())
        {
            forge = Some("gitlab".to_string());
        }
    }
    (owner, forge)
}

pub fn parse_git_remote_meta(url: &str) -> (Option<String>, Option<String>) {
    let trimmed = url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return (None, None);
    }
    let (host, path) = if let Some((_, rest)) = trimmed.split_once("://") {
        let Some((authority, p)) = rest.split_once('/') else {
            return (None, None);
        };
        let host_port = authority.rsplit('@').next().unwrap_or(authority);
        let host = host_port.split(':').next().unwrap_or(host_port);
        (host.to_lowercase(), p)
    } else if let Some((left, p)) = trimmed.split_once(':') {
        let host = left.rsplit('@').next().unwrap_or(left);
        (host.to_lowercase(), p)
    } else {
        return (None, None);
    };

    let clean_path = path.trim_start_matches('/').trim_end_matches(".git");
    let owner = clean_path
        .rsplit_once('/')
        .map(|(own, _)| own.to_string())
        .filter(|s| !s.is_empty());

    let forge = if host.contains("github") {
        Some("github".to_string())
    } else if host.contains("gitlab") {
        Some("gitlab".to_string())
    } else if host.contains("bitbucket") {
        Some("bitbucket".to_string())
    } else if host.contains("dev.azure.com") || host.contains("visualstudio.com") {
        Some("azure-devops".to_string())
    } else {
        None
    };
    (owner, forge)
}

/// Extract `(host, owner/repo_path)` from a git remote URL (HTTPS, SSH `ssh://`, or SCP `git@host:path`).
/// Supports nested GitLab subgroups (e.g. `group/sub/project`).
pub fn parse_remote_host_and_path(url: &str) -> Option<(String, String)> {
    let trimmed = url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let (host, path) = if let Some((_, rest)) = trimmed.split_once("://") {
        let (authority, p) = rest.split_once('/')?;
        let host_port = authority.rsplit('@').next().unwrap_or(authority);
        let host = host_port.split(':').next().unwrap_or(host_port);
        (host.to_ascii_lowercase(), p)
    } else if let Some((left, p)) = trimmed.split_once(':') {
        let host = left.rsplit('@').next().unwrap_or(left);
        (host.to_ascii_lowercase(), p)
    } else {
        return None;
    };
    let clean_path = path
        .trim_start_matches('/')
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .to_string();
    if host.is_empty() || clean_path.is_empty() {
        return None;
    }
    Some((host, clean_path))
}

/// Read `git remote get-url origin` for `repo_dir`, if configured.
pub fn origin_remote_url(repo_dir: &Path) -> Option<String> {
    Command::new("git")
        .arg("-C")
        .arg(repo_dir)
        .args(["remote", "get-url", "origin"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Resolve a CLI binary across `$PATH` and standard macOS/Linux user bin folders
/// (so `.app` bundles with a minimal `PATH` still find Homebrew `glab`/`gh`).
pub fn resolve_binary(program: &str) -> PathBuf {
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join(program);
        if cand.is_file() {
            return cand;
        }
    }
    let mut extras = vec![
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/bin"),
    ];
    if let Ok(home) = std::env::var("HOME") {
        extras.insert(0, PathBuf::from(&home).join(".local/bin"));
        extras.push(PathBuf::from(&home).join(".cargo/bin"));
    }
    for dir in extras {
        let cand = dir.join(program);
        if cand.is_file() {
            return cand;
        }
    }
    PathBuf::from(program)
}

/// Extract hostnames configured under `hosts:` in a `glab-cli/config.yml` document.
/// Includes host keys as well as any explicit `api_host` / `ssh_host` aliases.
fn glab_hosts_from_yaml(raw: &str) -> Vec<String> {
    let Ok(doc) = serde_yaml::from_str::<serde_yaml::Value>(raw) else {
        return Vec::new();
    };
    let Some(hosts) = doc.get("hosts").and_then(|v| v.as_mapping()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (k, v) in hosts {
        if let Some(h) = k.as_str().map(host_of_url).filter(|s| !s.is_empty()) {
            if !out.contains(&h) {
                out.push(h);
            }
        }
        if let Some(map) = v.as_mapping() {
            for alias_key in ["api_host", "ssh_host"] {
                if let Some(h) = map
                    .get(serde_yaml::Value::String(alias_key.into()))
                    .and_then(|x| x.as_str())
                    .map(host_of_url)
                    .filter(|s| !s.is_empty())
                {
                    if !out.contains(&h) {
                        out.push(h);
                    }
                }
            }
        }
    }
    out
}

/// Candidate paths for `glab`'s `config.yml` across `GLAB_CONFIG_DIR`, `XDG_CONFIG_HOME`, macOS
/// Application Support, and `~/.config/glab-cli`.
fn glab_config_candidates(env: &[(String, String)]) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let custom_dir = env
        .iter()
        .find(|(k, _)| k == "GLAB_CONFIG_DIR")
        .map(|(_, v)| v.clone())
        .filter(|v| !v.trim().is_empty())
        .or_else(|| {
            std::env::var("GLAB_CONFIG_DIR")
                .ok()
                .filter(|v| !v.trim().is_empty())
        });
    if let Some(dir) = custom_dir {
        paths.push(PathBuf::from(dir).join("config.yml"));
        // When an explicit GLAB_CONFIG_DIR is set, honor only that directory.
        return paths;
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            paths.push(PathBuf::from(xdg).join("glab-cli").join("config.yml"));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            let h = PathBuf::from(home);
            paths.push(
                h.join("Library")
                    .join("Application Support")
                    .join("glab-cli")
                    .join("config.yml"),
            );
            paths.push(h.join(".config").join("glab-cli").join("config.yml"));
        }
    }
    paths
}

/// Return all hostnames configured in the local `glab` CLI configuration (without reading secrets).
pub fn glab_configured_hosts(env: &[(String, String)]) -> Vec<String> {
    let mut all = Vec::new();
    for path in glab_config_candidates(env) {
        if let Ok(raw) = fs::read_to_string(&path) {
            for h in glab_hosts_from_yaml(&raw) {
                if !all.contains(&h) {
                    all.push(h);
                }
            }
        }
    }
    all
}

/// True when `host` is configured in the user's `glab` CLI (`hosts:` in `glab-cli/config.yml`).
pub fn is_glab_configured_host(host: &str, env: &[(String, String)]) -> bool {
    let needle = host_of_url(host);
    if needle.is_empty() {
        return false;
    }
    glab_configured_hosts(env)
        .iter()
        .any(|h| h.eq_ignore_ascii_case(&needle))
}

/// GitLab when explicitly selected via `LFACTORY_FORGE_KIND`, when `origin`'s host names it,
/// matches `GITLAB_HOST`, or is configured in `glab`, GitHub otherwise.
pub fn detect_forge(repo_dir: &Path, env: &[(String, String)]) -> Forge {
    detect_forge_with_hints(repo_dir, &[], env)
}

/// Same as [`detect_forge`], also consulting `factory.yaml -> codeForges` hints and `.gitlab-ci.yml`.
pub fn detect_forge_with_hints(
    repo_dir: &Path,
    code_forges: &[String],
    env: &[(String, String)],
) -> Forge {
    if let Some((_, kind)) = env.iter().find(|(k, _)| k == "LFACTORY_FORGE_KIND") {
        if kind.eq_ignore_ascii_case("gitlab") {
            return Forge::GitLab;
        }
        if kind.eq_ignore_ascii_case("github") {
            return Forge::GitHub;
        }
    }
    let url = origin_remote_url(repo_dir)
        .map(|s| s.to_lowercase())
        .unwrap_or_default();
    let detected = forge_from_remote(&url, env);
    if detected == Forge::GitLab {
        return Forge::GitLab;
    }
    let host = host_of_url(&url);
    if !host.contains("github")
        && (code_forges.iter().any(|f| f.eq_ignore_ascii_case("gitlab"))
            || repo_dir.join(".gitlab-ci.yml").is_file())
    {
        return Forge::GitLab;
    }
    detected
}

fn host_of_url(raw: &str) -> String {
    let trimmed = raw.trim().to_lowercase();
    let after_scheme = trimmed.split("://").nth(1).unwrap_or(&trimmed);
    let authority = after_scheme.split('/').next().unwrap_or_default();
    let host_port = authority.rsplit('@').next().unwrap_or_default();
    host_port.split(':').next().unwrap_or_default().to_string()
}

fn forge_from_remote(url: &str, env: &[(String, String)]) -> Forge {
    let gitlab_host = env
        .iter()
        .find(|(k, _)| k == "GITLAB_HOST")
        .map(|(_, v)| v.clone())
        .or_else(|| std::env::var("GITLAB_HOST").ok())
        .map(|h| host_of_url(&h))
        .filter(|h| !h.is_empty());
    let host = host_of_url(url);
    if host.contains("gitlab")
        || gitlab_host.is_some_and(|h| h == host)
        || (!host.is_empty() && !host.contains("github") && is_glab_configured_host(&host, env))
    {
        Forge::GitLab
    } else {
        Forge::GitHub
    }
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

fn git_in(dir: &Path, args: &[&str], env: &[(String, String)]) -> Result<std::process::Output> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args);
    apply_env_pairs(&mut cmd, env);
    cmd.output()
        .with_context(|| format!("failed to run git {} in {}", args.join(" "), dir.display()))
}

fn git_ok(dir: &Path, args: &[&str], env: &[(String, String)]) -> Result<String> {
    let out = git_in(dir, args, env)?;
    if !out.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Applies `policy` to a finished run's worktree: commit, push, open a pull/merge request and
/// remove the worktree, in that order. Returns one line per step done; a failing step stops
/// the ones after it.
pub fn finish_run(
    worktree: &Path,
    branch: &str,
    task: &str,
    policy: &RunEndPolicy,
    env: &[(String, String)],
) -> Result<Vec<String>> {
    let mut done = Vec::new();
    if policy.is_noop() || !worktree.is_dir() {
        return Ok(done);
    }
    if policy.commit {
        git_ok(worktree, &["add", "-A"], env)?;
        let staged = git_in(worktree, &["diff", "--cached", "--quiet"], env)?;
        if !staged.status.success() {
            let title: String = task
                .lines()
                .next()
                .unwrap_or("run")
                .chars()
                .take(72)
                .collect();
            git_ok(
                worktree,
                &["commit", "-m", &format!("factoria: {title}")],
                env,
            )?;
            done.push(format!("committed on {branch}"));
        }
    }
    if policy.push || policy.pr {
        git_ok(worktree, &["push", "-u", "origin", branch], env)?;
        done.push(format!("pushed {branch}"));
    }
    if policy.pr {
        let forge = detect_forge(worktree, env);
        let title: String = task
            .lines()
            .next()
            .unwrap_or(branch)
            .trim()
            .chars()
            .take(100)
            .collect();
        let closes_line = extract_closes_issue_line(task);
        let body = match closes_line {
            Some(ref c) => format!("Automated run from Factoria.\n\n{c}"),
            None => "Automated run from Factoria.".to_string(),
        };
        let url = create_pr_for_finish_run(worktree, forge, branch, &title, &body, env)?;
        done.push(match forge {
            Forge::GitHub => format!("opened pull request {url}"),
            Forge::GitLab => format!("opened merge request {url}"),
        });
    }
    let remove = match policy.cleanup {
        WorktreeCleanup::Keep => false,
        WorktreeCleanup::Remove => true,
        WorktreeCleanup::RemoveIfClean => {
            git_ok(worktree, &["status", "--porcelain"], env)?.is_empty()
        }
    };
    if remove {
        remove_worktree_dir(worktree)?;
        done.push("removed the worktree".to_string());
    }
    Ok(done)
}

/// Detect an explicit `Closes #<N>` reference in a task prompt (e.g. runs launched from an Issue).
fn extract_closes_issue_line(task: &str) -> Option<String> {
    for line in task.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("closes #") {
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() {
                return Some(format!("Closes #{digits}"));
            }
        }
    }
    None
}

fn create_pr_for_finish_run(
    worktree: &Path,
    forge: Forge,
    branch: &str,
    title: &str,
    body: &str,
    env: &[(String, String)],
) -> Result<String> {
    let token = env
        .iter()
        .find(|(k, _)| k == "LFACTORY_FORGE_TOKEN")
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty());

    if let Some(tok) = token {
        if let Some(url) = origin_remote_url(worktree) {
            if let Some((detected_host, repo_path)) = parse_remote_host_and_path(&url) {
                let host = env
                    .iter()
                    .find(|(k, _)| k == "LFACTORY_FORGE_HOST")
                    .map(|(_, v)| v.trim().to_string())
                    .filter(|v| !v.is_empty())
                    .unwrap_or(detected_host);
                let target = default_remote_branch(worktree, env).unwrap_or_else(|| "main".into());
                return create_pr_via_rest(
                    forge, &host, &repo_path, &tok, branch, &target, title, body,
                );
            }
        }
    }

    let args: Vec<String> = match forge {
        Forge::GitHub => vec![
            "pr".into(),
            "create".into(),
            "--title".into(),
            title.into(),
            "--body".into(),
            body.into(),
            "--head".into(),
            branch.into(),
        ],
        Forge::GitLab => vec![
            "mr".into(),
            "create".into(),
            "--title".into(),
            title.into(),
            "--description".into(),
            body.into(),
            "--yes".into(),
            "--source-branch".into(),
            branch.into(),
        ],
    };
    let bin = resolve_binary(forge.cli());
    let mut cmd = Command::new(&bin);
    cmd.args(&args)
        .current_dir(worktree)
        .stdin(std::process::Stdio::null());
    if forge == Forge::GitLab {
        cmd.env("GLAB_CHECK_UPDATE", "false")
            .env("NO_PROMPT", "1")
            .env("GLAB_NO_PROMPT", "1")
            .env("NO_COLOR", "1");
        if !env.iter().any(|(k, v)| k == "GITLAB_HOST" && !v.is_empty()) {
            if let Some(url) = origin_remote_url(worktree) {
                if let Some((host, _)) = parse_remote_host_and_path(&url) {
                    cmd.env("GITLAB_HOST", host);
                }
            }
        }
    }
    apply_env_pairs(&mut cmd, env);
    let out = cmd
        .output()
        .with_context(|| format!("failed to run {} (is it installed?)", forge.cli()))?;
    if !out.status.success() {
        bail!(
            "{} {} failed: {}",
            forge.cli(),
            args[..2].join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let url = String::from_utf8_lossy(&out.stdout)
        .lines()
        .rev()
        .find(|l| l.contains("://"))
        .unwrap_or_default()
        .trim()
        .to_string();
    Ok(url)
}

fn default_remote_branch(repo_dir: &Path, env: &[(String, String)]) -> Option<String> {
    let out = git_in(repo_dir, &["symbolic-ref", "refs/remotes/origin/HEAD"], env).ok()?;
    if !out.status.success() {
        return None;
    }
    let full = String::from_utf8_lossy(&out.stdout).trim().to_string();
    full.strip_prefix("refs/remotes/origin/")
        .map(str::to_string)
}

#[allow(clippy::too_many_arguments)]
fn create_pr_via_rest(
    forge: Forge,
    host: &str,
    repo_path: &str,
    token: &str,
    head: &str,
    base: &str,
    title: &str,
    body: &str,
) -> Result<String> {
    let (api_url, auth_header, payload, url_key) = match forge {
        Forge::GitLab => {
            let enc: String = repo_path
                .bytes()
                .map(|b| match b {
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                        (b as char).to_string()
                    }
                    _ => format!("%{b:02X}"),
                })
                .collect();
            (
                format!("https://{host}/api/v4/projects/{enc}/merge_requests"),
                format!("PRIVATE-TOKEN: {token}"),
                serde_json::json!({
                    "source_branch": head,
                    "target_branch": base,
                    "title": title,
                    "description": body,
                }),
                "web_url",
            )
        }
        Forge::GitHub => {
            let api_base = if host.eq_ignore_ascii_case("github.com") {
                "https://api.github.com".to_string()
            } else {
                format!("https://{host}/api/v3")
            };
            (
                format!("{api_base}/repos/{repo_path}/pulls"),
                format!("Authorization: Bearer {token}"),
                serde_json::json!({
                    "title": title,
                    "body": body,
                    "head": head,
                    "base": base,
                }),
                "html_url",
            )
        }
    };

    let payload_str = serde_json::to_string(&payload)?;
    let cfg = format!(
        "header = \"{}\"\nheader = \"Content-Type: application/json\"\nheader = \"Accept: application/json\"\n",
        auth_header.replace('"', "\\\"")
    );
    let mut child = Command::new("curl")
        .args([
            "-sS",
            "--connect-timeout",
            "10",
            "--max-time",
            "30",
            "-X",
            "POST",
            "-K",
            "-",
            "--data-raw",
            &payload_str,
            "-w",
            "\n%{http_code}",
            &api_url,
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .context("failed to spawn curl")?;
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        let _ = stdin.write_all(cfg.as_bytes());
    }
    let out = child.wait_with_output().context("wait for curl")?;
    if !out.status.success() {
        bail!(
            "curl failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    let (body_part, code_str) = raw.rsplit_once('\n').unwrap_or((&raw, "0"));
    let code: u16 = code_str.trim().parse().unwrap_or(0);
    let json: serde_json::Value =
        serde_json::from_str(body_part).unwrap_or(serde_json::Value::Null);
    if !(200..300).contains(&code) {
        let msg = json["message"]
            .as_str()
            .or_else(|| json["error"].as_str())
            .unwrap_or(body_part.trim());
        bail!("HTTP {code} from {host}: {msg}");
    }
    Ok(json[url_key].as_str().unwrap_or_default().to_string())
}

// ---------------------------------------------------------------------------
// 2. Claude Code config / plugin generation
// ---------------------------------------------------------------------------

/// Generate the per-run Claude Code plugin directory, MCP config, hooks
/// settings, and foreman system prompt under `cache_root/<factory.name>/<run_id>/`.
pub fn generate_run_config(
    factory: &Factory,
    run_id: &str,
    session_id: &str,
    lfactory_bin: &Path,
    cache_root: &Path,
) -> Result<GeneratedConfig> {
    let cache_dir = cache_root.join(&factory.name).join(run_id);
    if cache_dir.exists() {
        fs::remove_dir_all(&cache_dir).with_context(|| {
            format!("failed to clean previous cache dir {}", cache_dir.display())
        })?;
    }

    let plugin_dir = cache_dir.join("plugin");
    let manifest_dir = plugin_dir.join(".claude-plugin");
    let skills_dir = plugin_dir.join("skills");
    let agents_dir = plugin_dir.join("agents");

    fs::create_dir_all(&manifest_dir)?;
    fs::create_dir_all(&skills_dir)?;
    fs::create_dir_all(&agents_dir)?;

    // 1. plugin/.claude-plugin/plugin.json
    let plugin_name = format!("lfactory-{}", sanitize_slug(&factory.name));
    let mut manifest = json!({
        "name": plugin_name,
        "version": "0.1.0",
    });
    if let Some(desc) = &factory.description {
        manifest["description"] = json!(desc);
    }
    fs::write(
        manifest_dir.join("plugin.json"),
        serde_json::to_string_pretty(&manifest)?,
    )?;

    // 2. plugin/skills/<skill>/SKILL.md (OFS §4: worker-specific skills take precedence over factory-wide)
    let mut all_skills: BTreeMap<String, &SkillDoc> = BTreeMap::new();
    for (name, skill) in &factory.skills {
        all_skills.insert(name.clone(), skill);
    }
    for worker in factory.workers.values() {
        for (name, skill) in &worker.skills {
            all_skills.insert(name.clone(), skill);
        }
    }
    for (skill_name, skill) in all_skills {
        let dest_dir = skills_dir.join(&skill_name);
        fs::create_dir_all(&dest_dir)?;
        let content = render_skill_markdown(factory, &skill_name, skill)?;
        fs::write(dest_dir.join("SKILL.md"), content)?;
    }

    // 3. plugin/agents/<worker>.md (all non-foreman workers)
    for (worker_name, worker) in &factory.workers {
        if is_foreman(worker_name, worker) {
            continue;
        }
        let content = render_agent_markdown(factory, worker_name, worker)?;
        fs::write(agents_dir.join(format!("{worker_name}.md")), content)?;
    }

    // 4. mcp.json (lfactory runtime server + OFS mcpServers)
    let bin_str = lfactory_bin.to_string_lossy().to_string();
    let mcp_config_path = cache_dir.join("mcp.json");
    let extra_mcp = factory.effective_mcp_servers(None);
    let mut claude_servers = serde_json::Map::new();
    let mut gemini_servers = serde_json::Map::new();
    for (name, cfg) in &extra_mcp {
        if name == "lfactory" {
            continue;
        }
        claude_servers.insert(name.clone(), mcp_server_to_claude_json(cfg));
        gemini_servers.insert(name.clone(), mcp_server_to_gemini_json(cfg));
    }
    claude_servers.insert(
        "lfactory".to_string(),
        json!({
            "type": "stdio",
            "command": bin_str,
            "args": ["mcp", "--run", run_id],
            "timeout": 3600000
        }),
    );
    gemini_servers.insert(
        "lfactory".to_string(),
        json!({
            "command": bin_str,
            "args": ["mcp", "--run", run_id],
            "timeout": 3600000,
            "trust": true
        }),
    );
    let mcp_json = json!({ "mcpServers": claude_servers });
    fs::write(&mcp_config_path, serde_json::to_string_pretty(&mcp_json)?)?;
    let gemini_settings = json!({ "mcpServers": gemini_servers });
    fs::write(
        cache_dir.join(GEMINI_SETTINGS_FILE),
        serde_json::to_string_pretty(&gemini_settings)?,
    )?;

    // 5. settings.json (env timeouts + hooks)
    let settings_path = cache_dir.join("settings.json");
    let hook_cmd = |event: &str| {
        if bin_str.contains(char::is_whitespace) {
            format!(
                "{} hook {event} --run {}",
                shell_quote(&bin_str),
                shell_quote(run_id)
            )
        } else {
            format!("{bin_str} hook {event} --run {run_id}")
        }
    };
    let settings_json = json!({
        "env": {
            "MCP_TOOL_TIMEOUT": "3600000",
            "MCP_TIMEOUT": "30000"
        },
        "hooks": {
            "PostToolUse": [
                {
                    "matcher": ".*",
                    "hooks": [
                        {
                            "type": "command",
                            "command": hook_cmd("PostToolUse")
                        }
                    ]
                }
            ],
            "Stop": [
                {
                    "hooks": [
                        {
                            "type": "command",
                            "command": hook_cmd("Stop")
                        }
                    ]
                }
            ],
            "SubagentStop": [
                {
                    "hooks": [
                        {
                            "type": "command",
                            "command": hook_cmd("SubagentStop")
                        }
                    ]
                }
            ],
            "Notification": [
                {
                    "hooks": [
                        {
                            "type": "command",
                            "command": hook_cmd("Notification")
                        }
                    ]
                }
            ]
        }
    });
    fs::write(
        &settings_path,
        serde_json::to_string_pretty(&settings_json)?,
    )?;

    // 6. system-prompt.md (foreman body + blueprint summary + MCP instructions)
    let system_prompt_path = cache_dir.join("system-prompt.md");
    let system_prompt = build_system_prompt(factory, run_id, session_id)?;
    fs::write(&system_prompt_path, system_prompt)?;

    Ok(GeneratedConfig {
        cache_dir,
        plugin_dir,
        mcp_config: mcp_config_path,
        settings_file: settings_path,
        system_prompt_file: system_prompt_path,
        env: Vec::new(),
        model: None,
    })
}

/// Build the `claude` CLI arguments (excluding the `"claude"` executable name)
/// for a run session and optional worker override.
pub fn build_claude_args(
    factory: &Factory,
    session_id: &str,
    config: &GeneratedConfig,
    worker_name: Option<&str>,
) -> Vec<String> {
    let mut args = vec![
        "--session-id".to_string(),
        session_id.to_string(),
        "--plugin-dir".to_string(),
        config.plugin_dir.to_string_lossy().to_string(),
        "--mcp-config".to_string(),
        config.mcp_config.to_string_lossy().to_string(),
        "--settings".to_string(),
        config.settings_file.to_string_lossy().to_string(),
        "--append-system-prompt-file".to_string(),
        config.system_prompt_file.to_string_lossy().to_string(),
    ];

    append_worker_policy_args(&mut args, factory, worker_name);
    apply_model_override(&mut args, config);
    args
}

fn apply_model_override(args: &mut Vec<String>, config: &GeneratedConfig) {
    let Some(model) = &config.model else {
        return;
    };
    if let Some(i) = args.iter().position(|a| a == "--model") {
        args.drain(i..(i + 2).min(args.len()));
    }
    args.push("--model".to_string());
    args.push(model.clone());
}

/// Applies the launch-profile environment to a `claude` command.
pub fn apply_env(cmd: &mut Command, config: &GeneratedConfig) {
    for (k, v) in &config.env {
        if v.is_empty() {
            cmd.env_remove(k);
        } else {
            cmd.env(k, v);
        }
    }
}

fn append_worker_policy_args(args: &mut Vec<String>, factory: &Factory, worker_name: Option<&str>) {
    if let Some(m) = factory.effective_worker_model(worker_name) {
        args.push("--model".to_string());
        args.push(m.to_string());
    }

    if let Some(pm) = permission_mode(factory, worker_name) {
        args.push("--permission-mode".to_string());
        args.push(pm.to_string());
    }

    if let Some(tools) = allowed_tools(factory, worker_name) {
        if !tools.is_empty() {
            args.push("--allowed-tools".to_string());
            args.push(tools.join(","));
        }
    }
}

fn mcp_server_to_claude_json(cfg: &McpServerConfig) -> Value {
    if let Some(cmd) = &cfg.command {
        let mut obj = serde_json::Map::new();
        obj.insert("type".to_string(), json!("stdio"));
        obj.insert("command".to_string(), json!(cmd));
        if !cfg.args.is_empty() {
            obj.insert("args".to_string(), json!(cfg.args));
        }
        if !cfg.env.is_empty() {
            obj.insert("env".to_string(), json!(cfg.env));
        }
        Value::Object(obj)
    } else {
        let mut obj = serde_json::Map::new();
        obj.insert("type".to_string(), json!("http"));
        if let Some(url) = &cfg.url {
            obj.insert("url".to_string(), json!(url));
        }
        if !cfg.headers.is_empty() {
            obj.insert("headers".to_string(), json!(cfg.headers));
        }
        Value::Object(obj)
    }
}

fn mcp_server_to_gemini_json(cfg: &McpServerConfig) -> Value {
    if let Some(cmd) = &cfg.command {
        let mut obj = serde_json::Map::new();
        obj.insert("command".to_string(), json!(cmd));
        if !cfg.args.is_empty() {
            obj.insert("args".to_string(), json!(cfg.args));
        }
        if !cfg.env.is_empty() {
            obj.insert("env".to_string(), json!(cfg.env));
        }
        Value::Object(obj)
    } else {
        let mut obj = serde_json::Map::new();
        if let Some(url) = &cfg.url {
            obj.insert("httpUrl".to_string(), json!(url));
        }
        if !cfg.headers.is_empty() {
            obj.insert("headers".to_string(), json!(cfg.headers));
        }
        Value::Object(obj)
    }
}

// ---------------------------------------------------------------------------
// 3. Interactive command preparation (standalone, no external terminal wrapper)
// ---------------------------------------------------------------------------

/// Agent harness CLI: the launch profile's choice (`LFACTORY_HARNESS` in its environment) when it is
/// not Claude Code, otherwise worker frontmatter or `workerDefaults.harness`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentHarness {
    ClaudeCode,
    Antigravity,
    Codex,
    Gemini,
    OpenCode,
    Custom(String),
}

impl AgentHarness {
    /// `profile` is the launch profile's harness, as `profile_harness` reads it from a run config.
    pub fn resolve(factory: &Factory, worker_name: Option<&str>, profile: Option<&str>) -> Self {
        let profile = profile
            .map(str::trim)
            .filter(|v| !v.is_empty() && *v != harness::CLAUDE);
        let raw = profile
            .or_else(|| factory.effective_worker_harness_type(worker_name))
            .map(str::trim)
            .filter(|s| !s.is_empty());
        Self::from_id(raw)
    }

    /// Resolve a harness from an explicit identifier (OFS `harness.type` or profile harness).
    pub fn from_id(raw: Option<&str>) -> Self {
        match raw.map(str::trim).filter(|s| !s.is_empty()) {
            None | Some("claude") | Some("claude-code") | Some("claude_code") => Self::ClaudeCode,
            Some("agy") | Some("antigravity") => Self::Antigravity,
            Some("codex") => Self::Codex,
            Some("gemini") | Some("gemini-cli") => Self::Gemini,
            Some("opencode") => Self::OpenCode,
            Some(other) => Self::Custom(other.to_string()),
        }
    }

    /// Absolute path when the CLI is found, so runs work from an app started outside a shell.
    pub fn program(&self) -> String {
        match self {
            Self::ClaudeCode => harness::program_path("claude"),
            Self::Antigravity => harness::program_path("agy"),
            Self::Codex => harness::program_path("codex"),
            Self::Gemini => harness::program_path("gemini"),
            Self::OpenCode => harness::program_path("opencode"),
            Self::Custom(bin) => harness::program_path(bin),
        }
    }
}

pub fn profile_harness(config: &GeneratedConfig) -> Option<&str> {
    config
        .env
        .iter()
        .find(|(k, _)| k == "LFACTORY_HARNESS")
        .map(|(_, v)| v.as_str())
}

/// Prepare an interactive Claude Code command for a factory run.
///
/// The returned `InteractiveCommand` can be spawned directly in a PTY (desktop app),
/// inherited-stdio terminal (`lfactory run --mode interactive`), or printed via
/// `display_command` if `claude` is unavailable.
pub fn prepare_interactive_command(
    factory: &Factory,
    _run_id: &str,
    session_id: &str,
    task: &str,
    worktree: &Path,
    config: &GeneratedConfig,
) -> InteractiveCommand {
    let harness = AgentHarness::resolve(factory, None, profile_harness(config));
    let args = match harness {
        AgentHarness::Antigravity => {
            let mut args = vec!["-i".to_string(), with_system_prompt(config, task)];
            append_agy_policy_args(&mut args, factory, None, config);
            args
        }
        AgentHarness::Codex => {
            let mut args = codex_common_args(factory, None, config, false);
            if !task.trim().is_empty() {
                args.push(task.to_string());
            }
            args
        }
        AgentHarness::Gemini => {
            let mut args = vec!["-i".to_string(), with_system_prompt(config, task)];
            append_gemini_policy_args(&mut args, factory, None, config);
            args
        }
        AgentHarness::OpenCode => {
            let mut args = vec![
                "--standalone".to_string(),
                "--prompt".to_string(),
                with_system_prompt(config, task),
            ];
            append_opencode_policy_args(&mut args, factory, None);
            args
        }
        _ => {
            let mut args = build_claude_args(factory, session_id, config, None);
            if !task.trim().is_empty() {
                args.push(task.to_string());
            }
            args
        }
    };
    let program = harness.program();
    let display_command = build_display_command(worktree, &program, &args);

    InteractiveCommand {
        program,
        args,
        cwd: worktree.to_path_buf(),
        display_command,
        env: harness_env(&harness, config),
    }
}

/// Reopens an ended interactive Claude Code session in its worktree. Other CLIs have no
/// resumable session id here, so they get `None`.
pub fn prepare_resume_command(
    factory: &Factory,
    session_id: &str,
    worktree: &Path,
    config: &GeneratedConfig,
) -> Option<InteractiveCommand> {
    let harness = AgentHarness::resolve(factory, None, profile_harness(config));
    if harness != AgentHarness::ClaudeCode {
        return None;
    }
    let mut args = build_claude_args(factory, session_id, config, None);
    args[0] = "--resume".to_string();
    let program = harness.program();
    Some(InteractiveCommand {
        display_command: build_display_command(worktree, &program, &args),
        program,
        args,
        cwd: worktree.to_path_buf(),
        env: harness_env(&harness, config),
    })
}

/// Harnesses without a system-prompt flag get the factory system prompt at the top of the first message.
fn with_system_prompt(config: &GeneratedConfig, message: &str) -> String {
    let system = fs::read_to_string(&config.system_prompt_file).unwrap_or_default();
    format!("{}\n\n{}", system.trim(), message.trim())
}

const GEMINI_SETTINGS_FILE: &str = "gemini-settings.json";

/// Wires the lfactory MCP server into CLIs that only read MCP servers from their own config.
pub fn harness_env(harness: &AgentHarness, config: &GeneratedConfig) -> Vec<(String, String)> {
    match harness {
        // Gemini CLI has no per-run MCP flag; system settings take precedence over user settings.
        AgentHarness::Gemini => vec![(
            "GEMINI_CLI_SYSTEM_SETTINGS_PATH".to_string(),
            config
                .cache_dir
                .join(GEMINI_SETTINGS_FILE)
                .to_string_lossy()
                .to_string(),
        )],
        AgentHarness::OpenCode => {
            let mut content = json!({});
            let mut mcp_map = serde_json::Map::new();
            if let Some(raw) = fs::read_to_string(&config.mcp_config)
                .ok()
                .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            {
                if let Some(servers) = raw.get("mcpServers").and_then(Value::as_object) {
                    for (name, srv) in servers {
                        if let Some(command) = srv.get("command").and_then(Value::as_str) {
                            let mut cmd = vec![command.to_string()];
                            if let Some(arr) = srv.get("args").and_then(Value::as_array) {
                                cmd.extend(
                                    arr.iter().filter_map(|a| a.as_str().map(str::to_string)),
                                );
                            }
                            let mut entry = json!({
                                "type": "local",
                                "command": cmd,
                                "enabled": true
                            });
                            if let Some(env) = srv.get("env").filter(|v| v.is_object()) {
                                entry["environment"] = env.clone();
                            }
                            mcp_map.insert(name.clone(), entry);
                        } else if let Some(url) = srv.get("url").and_then(Value::as_str) {
                            let mut entry = json!({
                                "type": "remote",
                                "url": url,
                                "enabled": true
                            });
                            if let Some(headers) = srv.get("headers").filter(|v| v.is_object()) {
                                entry["headers"] = headers.clone();
                            }
                            mcp_map.insert(name.clone(), entry);
                        }
                    }
                }
            }
            if !mcp_map.is_empty() {
                content["mcp"] = Value::Object(mcp_map);
            }
            if let Some(model) = &config.model {
                content["model"] = json!(model);
            }
            vec![("OPENCODE_CONFIG_CONTENT".to_string(), content.to_string())]
        }
        _ => Vec::new(),
    }
}

/// Command and arguments of the lfactory MCP server written to the run's `mcp.json`.
fn lfactory_mcp_server(config: &GeneratedConfig) -> Option<(String, Vec<String>)> {
    let raw = fs::read_to_string(&config.mcp_config).ok()?;
    let json: Value = serde_json::from_str(&raw).ok()?;
    let server = &json["mcpServers"]["lfactory"];
    let command = server["command"].as_str()?.to_string();
    let args = server["args"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a.as_str().map(str::to_string))
        .collect();
    Some((command, args))
}

fn build_display_command(worktree: &Path, program: &str, args: &[String]) -> String {
    let mut cmd_parts = Vec::with_capacity(args.len() + 1);
    cmd_parts.push(shell_quote(program));
    cmd_parts.extend(args.iter().map(|a| shell_quote(a)));
    format!(
        "cd {} && {}",
        shell_quote(&worktree.to_string_lossy()),
        cmd_parts.join(" ")
    )
}

// ---------------------------------------------------------------------------
// 4. Headless blueprint runner
// ---------------------------------------------------------------------------

/// Execute a factory blueprint headlessly by walking stages from `start.to`
/// until `"end"`, invoking `claude -p --output-format stream-json` per stage.
pub fn run_headless(
    factory: &Factory,
    run_id: &str,
    session_id: &str,
    task: &str,
    worktree: &Path,
    config: &GeneratedConfig,
    gate_policy: GatePolicy,
) -> Result<HeadlessRunResult> {
    run_headless_with_progress(
        factory,
        run_id,
        session_id,
        task,
        worktree,
        config,
        gate_policy,
        &mut |_, _, _| {},
    )
}

/// [`run_headless`], calling `on_progress(cost_usd, tokens_in, tokens_out)` with the running
/// totals after each stage, so callers can show spend while the run is still going.
#[allow(clippy::too_many_arguments)]
pub fn run_headless_with_progress(
    factory: &Factory,
    run_id: &str,
    session_id: &str,
    task: &str,
    worktree: &Path,
    config: &GeneratedConfig,
    gate_policy: GatePolicy,
    on_progress: &mut dyn FnMut(f64, u64, u64),
) -> Result<HeadlessRunResult> {
    let blueprint = factory
        .blueprint
        .as_ref()
        .ok_or_else(|| anyhow!("factory '{}' has no blueprint defined", factory.name))?;

    let mut current_stage = blueprint
        .start
        .clone()
        .ok_or_else(|| anyhow!("factory '{}' blueprint has no start stage", factory.name))?;

    let max_iterations = (blueprint.stages.len() * 4).max(16);

    let mut active_worker: Option<String> = None;
    let mut active_session_id = session_id.to_string();
    let mut has_started_session = false;
    let mut previous_outputs: Vec<(String, String)> = Vec::new();
    let mut stage_events: Vec<HeadlessStageEvent> = Vec::new();
    let mut total_cost_usd = 0.0_f64;
    let mut total_tokens_in = 0_u64;
    let mut total_tokens_out = 0_u64;
    let mut transcript_path: Option<PathBuf> = None;

    for iteration in 0..max_iterations {
        if current_stage == "end" {
            break;
        }

        let stage_cfg = blueprint.stages.get(&current_stage).ok_or_else(|| {
            anyhow!(
                "blueprint stage '{}' not found in factory '{}'",
                current_stage,
                factory.name
            )
        })?;

        let stage_worker = stage_cfg
            .worker
            .as_deref()
            .or(blueprint.worker.as_deref())
            .unwrap_or("foreman");

        let is_resume = has_started_session && active_worker.as_deref() == Some(stage_worker);
        if has_started_session && !is_resume {
            // Worker changed: start a fresh Claude session for this worker.
            active_session_id = uuid::Uuid::new_v4().to_string();
        }

        let prompt = build_headless_stage_prompt(
            factory,
            run_id,
            task,
            stage_cfg,
            stage_worker,
            &previous_outputs,
        )?;

        let harness = AgentHarness::resolve(factory, Some(stage_worker), profile_harness(config));
        let resume = is_resume.then_some(active_session_id.as_str());
        let args = match harness {
            AgentHarness::Antigravity => {
                agy_headless_args(factory, stage_worker, config, prompt, resume)
            }
            AgentHarness::Codex => {
                codex_headless_args(factory, stage_worker, config, prompt, resume)
            }
            AgentHarness::Gemini => {
                gemini_headless_args(factory, stage_worker, config, prompt, resume)
            }
            AgentHarness::OpenCode => {
                opencode_headless_args(factory, stage_worker, config, prompt, resume)
            }
            _ => claude_headless_args(
                factory,
                stage_cfg,
                stage_worker,
                config,
                prompt,
                &active_session_id,
                is_resume,
            ),
        };

        let mut cmd = Command::new(harness.program());
        apply_env(&mut cmd, config);
        cmd.envs(harness_env(&harness, config));
        let output = cmd
            .current_dir(worktree)
            .args(&args)
            .output()
            .with_context(|| {
                format!(
                    "failed to invoke {} for stage '{}' (iteration {})",
                    harness.program(),
                    current_stage,
                    iteration
                )
            })?;

        if !output.status.success() {
            bail!(
                "{} exited with {} on stage '{}': {}",
                harness.program(),
                output.status,
                current_stage,
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let parsed = match harness {
            AgentHarness::Antigravity => parse_agy_stream_json(&stdout),
            AgentHarness::Codex => parse_codex_json(&stdout),
            AgentHarness::Gemini => parse_gemini_stream_json(&stdout),
            AgentHarness::OpenCode => parse_opencode_json(&stdout),
            _ => parse_stream_json(&stdout),
        };
        let parsed_stream = parsed.with_context(|| {
            format!(
                "failed to parse stream-json output on stage '{}'",
                current_stage
            )
        })?;
        if let Some(sid) = parsed_stream.session_id {
            active_session_id = sid;
        }
        if let Some(tp) = parsed_stream.transcript_path {
            transcript_path = Some(tp);
        }

        let decision = parse_stage_decision(&parsed_stream.result_text).with_context(|| {
            format!(
                "failed to parse stage decision JSON on stage '{}' from output: {}",
                current_stage,
                truncate_for_error(&parsed_stream.result_text, 300)
            )
        })?;

        // Validate `next` against allowed transitions
        let allowed_next: Vec<&str> = stage_cfg
            .transitions
            .iter()
            .map(|t| t.stage.as_str())
            .collect();
        if !allowed_next.contains(&decision.next.as_str()) {
            bail!(
                "invalid transition from stage '{}' to '{}'; allowed transitions: [{}]",
                current_stage,
                decision.next,
                allowed_next.join(", ")
            );
        }

        total_cost_usd += parsed_stream.cost_usd;
        total_tokens_in += parsed_stream.tokens_in;
        total_tokens_out += parsed_stream.tokens_out;
        on_progress(total_cost_usd, total_tokens_in, total_tokens_out);

        stage_events.push(HeadlessStageEvent {
            stage: current_stage.clone(),
            outputs: decision.outputs.clone(),
            next_stage: decision.next.clone(),
            reason: decision.reason.clone(),
            cost_usd: parsed_stream.cost_usd,
            tokens_in: parsed_stream.tokens_in,
            tokens_out: parsed_stream.tokens_out,
        });

        previous_outputs.push((current_stage.clone(), decision.outputs));
        active_worker = Some(stage_worker.to_string());
        has_started_session = true;

        // Handle stage gates via gate_policy
        if !stage_cfg.gates.is_empty() {
            match gate_policy {
                GatePolicy::Approve => {}
                GatePolicy::Fail => {
                    return Ok(HeadlessRunResult {
                        status: "failed".to_string(),
                        session_id: active_session_id,
                        transcript_path: transcript_path
                            .or_else(|| detect_transcript_path(worktree, session_id, &config.env)),
                        stage_events,
                        cost_usd: total_cost_usd,
                        tokens_in: total_tokens_in,
                        tokens_out: total_tokens_out,
                    });
                }
            }
        }

        current_stage = decision.next;

        if let Some(budget) = factory.budget_usd() {
            if total_cost_usd > budget && current_stage != "end" {
                return Ok(HeadlessRunResult {
                    status: "budget_exceeded".to_string(),
                    session_id: active_session_id,
                    transcript_path: transcript_path
                        .or_else(|| detect_transcript_path(worktree, session_id, &config.env)),
                    stage_events,
                    cost_usd: total_cost_usd,
                    tokens_in: total_tokens_in,
                    tokens_out: total_tokens_out,
                });
            }
        }

        if iteration + 1 == max_iterations && current_stage != "end" {
            return Ok(HeadlessRunResult {
                status: "failed".to_string(),
                session_id: active_session_id,
                transcript_path: transcript_path
                    .or_else(|| detect_transcript_path(worktree, session_id, &config.env)),
                stage_events,
                cost_usd: total_cost_usd,
                tokens_in: total_tokens_in,
                tokens_out: total_tokens_out,
            });
        }
    }

    Ok(HeadlessRunResult {
        status: "done".to_string(),
        session_id: active_session_id,
        transcript_path: transcript_path
            .or_else(|| detect_transcript_path(worktree, session_id, &config.env)),
        stage_events,
        cost_usd: total_cost_usd,
        tokens_in: total_tokens_in,
        tokens_out: total_tokens_out,
    })
}

/// Extract the launch profile harness from `env` (`LFACTORY_HARNESS`), falling back to Claude Code.
pub fn harness_from_env(env: &[(String, String)]) -> AgentHarness {
    let raw = env
        .iter()
        .find(|(k, _)| k == "LFACTORY_HARNESS")
        .map(|(_, v)| v.as_str());
    AgentHarness::from_id(raw)
}

/// Execute a single non-interactive prompt on `harness` in `cwd`, returning the model's output text
/// (or raw JSON envelope for Claude Code). Uses `harness::program_path` so Finder launches find the CLI.
pub fn run_harness_prompt(
    harness: &AgentHarness,
    prompt: &str,
    cwd: &Path,
    model: Option<&str>,
    env: &[(String, String)],
    allow_edits: bool,
) -> Result<String> {
    let model = model.map(str::trim).filter(|m| !m.is_empty());
    let mut cmd = Command::new(harness.program());
    apply_env_pairs(&mut cmd, env);
    cmd.current_dir(cwd);

    match harness {
        AgentHarness::Antigravity => {
            cmd.args(["-p", prompt, "--output-format", "stream-json"]);
            if let Some(m) = model {
                cmd.args(["--model", m]);
            }
            if allow_edits {
                cmd.args(["--mode", "accept-edits"]);
            }
        }
        AgentHarness::Codex => {
            cmd.args(["exec", "--json", "--skip-git-repo-check"]);
            cmd.args([
                "--sandbox",
                if allow_edits {
                    "workspace-write"
                } else {
                    "read-only"
                },
            ]);
            if let Some(m) = model {
                cmd.args(["-m", m]);
            }
            cmd.arg(prompt);
        }
        AgentHarness::Gemini => {
            cmd.args([
                "-p",
                prompt,
                "--output-format",
                "stream-json",
                "--skip-trust",
            ]);
            if let Some(m) = model {
                cmd.args(["-m", m]);
            }
            if allow_edits {
                cmd.args(["--approval-mode", "auto_edit"]);
            }
        }
        AgentHarness::OpenCode => {
            cmd.args(["run", "--format", "json", "--standalone"]);
            if allow_edits {
                cmd.arg("--auto");
            }
            if let Some(m) = model {
                cmd.env("OPENCODE_CONFIG_CONTENT", json!({ "model": m }).to_string());
            }
            cmd.arg(prompt);
        }
        AgentHarness::ClaudeCode | AgentHarness::Custom(_) => {
            cmd.args(["-p", prompt, "--output-format", "json"]);
            if let Some(m) = model {
                cmd.args(["--model", m]);
            }
        }
    }

    let output = cmd
        .output()
        .with_context(|| format!("failed to spawn `{}`", harness.program()))?;

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if !output.status.success() {
        bail!(
            "`{}` exited with {}: stderr={}, stdout={}",
            harness.program(),
            output.status,
            stderr.trim(),
            stdout.trim()
        );
    }

    match harness {
        AgentHarness::Antigravity => Ok(parse_agy_stream_json(&stdout)?.result_text),
        AgentHarness::Codex => Ok(parse_codex_json(&stdout)?.result_text),
        AgentHarness::Gemini => Ok(parse_gemini_stream_json(&stdout)?.result_text),
        AgentHarness::OpenCode => Ok(parse_opencode_json(&stdout)?.result_text),
        AgentHarness::ClaudeCode | AgentHarness::Custom(_) => Ok(stdout),
    }
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

fn claude_headless_args(
    factory: &Factory,
    stage: &StageConfig,
    stage_worker: &str,
    config: &GeneratedConfig,
    prompt: String,
    session_id: &str,
    is_resume: bool,
) -> Vec<String> {
    let mut args = vec![
        "-p".to_string(),
        prompt,
        "--output-format".to_string(),
        "stream-json".to_string(),
        "--verbose".to_string(),
        "--plugin-dir".to_string(),
        config.plugin_dir.to_string_lossy().to_string(),
        "--mcp-config".to_string(),
        config.mcp_config.to_string_lossy().to_string(),
        "--settings".to_string(),
        config.settings_file.to_string_lossy().to_string(),
        "--append-system-prompt-file".to_string(),
        config.system_prompt_file.to_string_lossy().to_string(),
    ];
    args.push(
        if is_resume {
            "--resume"
        } else {
            "--session-id"
        }
        .to_string(),
    );
    args.push(session_id.to_string());
    append_worker_policy_args(&mut args, factory, Some(stage_worker));
    if let Some(model) = stage.model() {
        if let Some(i) = args.iter().position(|a| a == "--model") {
            args.drain(i..(i + 2).min(args.len()));
        }
        args.push("--model".to_string());
        args.push(model.to_string());
    }
    apply_model_override(&mut args, config);
    args
}

/// Antigravity has no flag for a system prompt or a per-run MCP config: the system prompt opens the
/// first message of each conversation, and a resumed conversation is named by the id `agy` returned.
fn agy_headless_args(
    factory: &Factory,
    stage_worker: &str,
    config: &GeneratedConfig,
    prompt: String,
    resume: Option<&str>,
) -> Vec<String> {
    let prompt = match resume {
        Some(_) => prompt,
        None => with_system_prompt(config, &prompt),
    };
    let mut args = vec![
        "-p".to_string(),
        prompt,
        "--output-format".to_string(),
        "stream-json".to_string(),
    ];
    if let Some(id) = resume {
        args.push("--conversation".to_string());
        args.push(id.to_string());
    }
    append_agy_policy_args(&mut args, factory, Some(stage_worker), config);
    args
}

/// `codex exec` options go before `resume`; `-c` values are parsed as TOML, which accepts JSON strings and arrays.
fn codex_headless_args(
    factory: &Factory,
    stage_worker: &str,
    config: &GeneratedConfig,
    prompt: String,
    resume: Option<&str>,
) -> Vec<String> {
    let mut args = vec![
        "exec".to_string(),
        "--json".to_string(),
        "--skip-git-repo-check".to_string(),
    ];
    args.extend(codex_common_args(factory, Some(stage_worker), config, true));
    if let Some(id) = resume {
        args.push("resume".to_string());
        args.push(id.to_string());
    }
    args.push(prompt);
    args
}

fn codex_common_args(
    factory: &Factory,
    worker_name: Option<&str>,
    config: &GeneratedConfig,
    headless: bool,
) -> Vec<String> {
    let mut args = Vec::new();
    let system = fs::read_to_string(&config.system_prompt_file).unwrap_or_default();
    if !system.trim().is_empty() {
        args.push("-c".to_string());
        args.push(format!("developer_instructions={}", json!(system.trim())));
    }
    if let Some((command, server_args)) = lfactory_mcp_server(config) {
        args.push("-c".to_string());
        args.push(format!("mcp_servers.lfactory.command={}", json!(command)));
        args.push("-c".to_string());
        args.push(format!("mcp_servers.lfactory.args={}", json!(server_args)));
        args.push("-c".to_string());
        args.push("mcp_servers.lfactory.tool_timeout_sec=3600".to_string());
    }
    for (name, srv) in factory.effective_mcp_servers(worker_name) {
        if name == "lfactory"
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            continue;
        }
        if let Some(command) = &srv.command {
            args.push("-c".to_string());
            args.push(format!("mcp_servers.{name}.command={}", json!(command)));
            if !srv.args.is_empty() {
                args.push("-c".to_string());
                args.push(format!("mcp_servers.{name}.args={}", json!(srv.args)));
            }
        } else if let Some(url) = &srv.url {
            args.push("-c".to_string());
            args.push(format!("mcp_servers.{name}.url={}", json!(url)));
        }
    }
    if let Some(model) = &config.model {
        args.push("-m".to_string());
        args.push(model.clone());
    }
    // `codex exec` defaults to a read-only sandbox, which cannot implement anything.
    match permission_mode(factory, worker_name) {
        Some("plan") => args.extend(["--sandbox".to_string(), "read-only".to_string()]),
        Some("bypassPermissions") => {
            args.push("--dangerously-bypass-approvals-and-sandbox".to_string())
        }
        Some("acceptEdits") | Some("auto") => {
            args.extend(["--sandbox".to_string(), "workspace-write".to_string()])
        }
        _ if headless => args.extend(["--sandbox".to_string(), "workspace-write".to_string()]),
        _ => {}
    }
    args
}

fn gemini_headless_args(
    factory: &Factory,
    stage_worker: &str,
    config: &GeneratedConfig,
    prompt: String,
    resume: Option<&str>,
) -> Vec<String> {
    let prompt = match resume {
        Some(_) => prompt,
        None => with_system_prompt(config, &prompt),
    };
    let mut args = vec![
        "-p".to_string(),
        prompt,
        "--output-format".to_string(),
        "stream-json".to_string(),
    ];
    if let Some(id) = resume {
        args.push("--resume".to_string());
        args.push(id.to_string());
    }
    append_gemini_policy_args(&mut args, factory, Some(stage_worker), config);
    args
}

/// A run worktree is a fresh folder, so Gemini CLI's folder-trust prompt is skipped.
fn append_gemini_policy_args(
    args: &mut Vec<String>,
    factory: &Factory,
    worker_name: Option<&str>,
    config: &GeneratedConfig,
) {
    args.push("--skip-trust".to_string());
    if let Some(model) = &config.model {
        args.push("-m".to_string());
        args.push(model.clone());
    }
    let mode = match permission_mode(factory, worker_name) {
        Some("acceptEdits") | Some("auto") => Some("auto_edit"),
        Some("plan") => Some("plan"),
        Some("bypassPermissions") => Some("yolo"),
        _ => None,
    };
    if let Some(mode) = mode {
        args.push("--approval-mode".to_string());
        args.push(mode.to_string());
    }
}

/// `--standalone` makes OpenCode read `OPENCODE_CONFIG_CONTENT` instead of reusing its background service.
fn opencode_headless_args(
    factory: &Factory,
    stage_worker: &str,
    config: &GeneratedConfig,
    prompt: String,
    resume: Option<&str>,
) -> Vec<String> {
    let prompt = match resume {
        Some(_) => prompt,
        None => with_system_prompt(config, &prompt),
    };
    let mut args = vec![
        "run".to_string(),
        "--format".to_string(),
        "json".to_string(),
        "--standalone".to_string(),
    ];
    if let Some(id) = resume {
        args.push("--session".to_string());
        args.push(id.to_string());
    }
    append_opencode_policy_args(&mut args, factory, Some(stage_worker));
    args.push(prompt);
    args
}

fn append_opencode_policy_args(
    args: &mut Vec<String>,
    factory: &Factory,
    worker_name: Option<&str>,
) {
    if matches!(
        permission_mode(factory, worker_name),
        Some("acceptEdits") | Some("auto") | Some("bypassPermissions")
    ) {
        args.push("--auto".to_string());
    }
}

/// Factory models name Claude models, so only the profile's model reaches `agy`.
fn append_agy_policy_args(
    args: &mut Vec<String>,
    factory: &Factory,
    worker_name: Option<&str>,
    config: &GeneratedConfig,
) {
    if let Some(model) = &config.model {
        args.push("--model".to_string());
        args.push(model.clone());
    }
    match permission_mode(factory, worker_name) {
        Some("acceptEdits") => args.extend(["--mode".to_string(), "accept-edits".to_string()]),
        Some("plan") => args.extend(["--mode".to_string(), "plan".to_string()]),
        Some("auto") => args.extend(["--mode".to_string(), "auto".to_string()]),
        Some("bypassPermissions") => args.push("--dangerously-skip-permissions".to_string()),
        _ => {}
    }
}

fn permission_mode<'a>(factory: &'a Factory, worker_name: Option<&str>) -> Option<&'a str> {
    resolve_worker(factory, worker_name)
        .and_then(WorkerDoc::permission_mode)
        .or_else(|| {
            factory
                .x_governance()
                .and_then(|g| g.get("permission_mode").or_else(|| g.get("permissionMode")))
                .and_then(serde_yaml::Value::as_str)
        })
        .or_else(|| {
            factory
                .worker_defaults
                .as_ref()
                .and_then(crate::ofs::WorkerDefaults::permission_mode)
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn allowed_tools(factory: &Factory, worker_name: Option<&str>) -> Option<Vec<String>> {
    resolve_worker(factory, worker_name)
        .and_then(WorkerDoc::allowed_tools)
        .or_else(|| {
            factory
                .x_governance()
                .and_then(|g| g.get("allowed_tools").or_else(|| g.get("allowedTools")))
                .and_then(serde_yaml::Value::as_sequence)
                .map(|seq| {
                    seq.iter()
                        .filter_map(serde_yaml::Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
                .filter(|v| !v.is_empty())
        })
        .or_else(|| {
            factory
                .worker_defaults
                .as_ref()
                .and_then(crate::ofs::WorkerDefaults::allowed_tools)
        })
}

fn is_foreman(name: &str, worker: &WorkerDoc) -> bool {
    worker.worker_role.as_deref() == Some("foreman") || name == "foreman"
}

fn find_foreman(factory: &Factory) -> Option<&WorkerDoc> {
    factory
        .workers
        .iter()
        .find(|(name, w)| is_foreman(name, w))
        .map(|(_, w)| w)
}

fn resolve_worker<'a>(factory: &'a Factory, worker_name: Option<&str>) -> Option<&'a WorkerDoc> {
    match worker_name {
        Some(name) => factory.workers.get(name),
        None => find_foreman(factory),
    }
}

fn sanitize_slug(input: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !out.is_empty() && !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "factory".to_string()
    } else {
        trimmed.to_string()
    }
}

fn resolve_factory_path(factory: &Factory, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        factory.root.join(path)
    }
}

fn render_skill_markdown(factory: &Factory, skill_name: &str, skill: &SkillDoc) -> Result<String> {
    let full_path = resolve_factory_path(factory, &skill.source_file);
    if full_path.is_file() {
        let raw = fs::read_to_string(&full_path)
            .with_context(|| format!("failed to read skill file {}", full_path.display()))?;
        return Ok(ensure_frontmatter_fields(
            &raw,
            skill_name,
            skill.description.as_deref(),
        ));
    }

    let desc = skill.description.as_deref().unwrap_or("Factory skill");
    Ok(format!(
        "---\nname: {}\ndescription: {}\n---\n{}\n",
        yaml_scalar(skill_name),
        yaml_scalar(desc),
        skill.body.trim_end()
    ))
}

fn render_agent_markdown(
    factory: &Factory,
    worker_name: &str,
    worker: &WorkerDoc,
) -> Result<String> {
    let full_path = resolve_factory_path(factory, &worker.source_file);
    if full_path.is_file() {
        let raw = fs::read_to_string(&full_path)
            .with_context(|| format!("failed to read worker file {}", full_path.display()))?;
        return Ok(ensure_frontmatter_fields(
            &raw,
            worker_name,
            worker.description.as_deref(),
        ));
    }

    let desc = worker
        .description
        .as_deref()
        .unwrap_or("Factory specialist worker");
    Ok(format!(
        "---\nname: {}\ndescription: {}\n---\n{}\n",
        yaml_scalar(worker_name),
        yaml_scalar(desc),
        worker.prompt.trim_end()
    ))
}

/// Preserve original YAML frontmatter + Markdown body while ensuring `name`
/// and `description` are present for `claude plugin validate`.
fn ensure_frontmatter_fields(raw: &str, default_name: &str, default_desc: Option<&str>) -> String {
    let normalized = raw.replace("\r\n", "\n");
    if let Some(rest) = normalized.strip_prefix("---\n") {
        if let Some(end_idx) = rest.find("\n---") {
            let fm = &rest[..end_idx];
            let after = &rest[end_idx + 4..];

            let has_name = fm.lines().any(|l| l.trim_start().starts_with("name:"));
            let has_desc = fm
                .lines()
                .any(|l| l.trim_start().starts_with("description:"));

            let mut new_fm = String::new();
            if !has_name {
                new_fm.push_str(&format!("name: {}\n", yaml_scalar(default_name)));
            }
            if !has_desc {
                let desc = default_desc.unwrap_or("Factory component");
                new_fm.push_str(&format!("description: {}\n", yaml_scalar(desc)));
            }
            new_fm.push_str(fm);

            return format!("---\n{new_fm}\n---{after}");
        }
    }

    let desc = default_desc.unwrap_or("Factory component");
    format!(
        "---\nname: {}\ndescription: {}\n---\n{}",
        yaml_scalar(default_name),
        yaml_scalar(desc),
        normalized
    )
}

fn yaml_scalar(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| format!("\"{}\"", s.replace('"', "\\\"")))
}

fn build_system_prompt(factory: &Factory, run_id: &str, session_id: &str) -> Result<String> {
    let mut out = String::new();

    if let Some(foreman) = find_foreman(factory) {
        let body = foreman.prompt.trim();
        if !body.is_empty() {
            out.push_str(body);
            out.push_str("\n\n");
        }
    }

    out.push_str(&format!(
        "# Local Factory Runtime Context\n\n- Factory: `{}`\n",
        factory.name
    ));
    if let Some(client) = factory.client() {
        out.push_str(&format!("- Client: `{client}`\n"));
    }
    if let Some(budget) = factory.budget_usd() {
        out.push_str(&format!("- Budget cap: `${budget:.2}`\n"));
    }
    out.push_str(&format!(
        "- Run ID: `{run_id}`\n- Session ID: `{session_id}`\n\n"
    ));
    if let Some(targets) = &factory.targets {
        if targets.repositories.len() > 1 {
            out.push_str("## Workspace Repositories\n\n");
            for (rname, rpath) in &targets.repositories {
                out.push_str(&format!("- `{rname}`: `{}`\n", rpath.display()));
            }
            out.push('\n');
        }
    }

    if let Some(bp) = &factory.blueprint {
        out.push_str("## Blueprint Summary\n\n");
        if let Some(start) = &bp.start {
            out.push_str(&format!("- Start stage: `{start}`\n"));
        }
        if let Some(worker) = &bp.worker {
            out.push_str(&format!("- Default worker: `{worker}`\n"));
        }
        out.push('\n');

        for (stage_name, stage) in &bp.stages {
            out.push_str(&format!("### Stage `{stage_name}`\n"));
            if let Some(w) = &stage.worker {
                out.push_str(&format!("- Worker: `{w}`\n"));
            }
            if let Some(inputs) = &stage.inputs {
                out.push_str(&format!("- Inputs: {inputs}\n"));
            }
            if let Some(prompt) = resolve_stage_prompt(factory, stage)? {
                out.push_str(&format!("- Instructions: {}\n", prompt.trim()));
            }
            if let Some(outputs) = &stage.outputs {
                out.push_str(&format!("- Outputs: {outputs}\n"));
            }
            if !stage.gates.is_empty() {
                out.push_str("- Gates:\n");
                for (gate_name, gate) in &stage.gates {
                    let when = gate
                        .when
                        .as_deref()
                        .map(|w| format!(" (when: {w})"))
                        .unwrap_or_default();
                    let gprompt = gate
                        .prompt
                        .as_deref()
                        .map(|p| format!(" — {p}"))
                        .unwrap_or_default();
                    out.push_str(&format!("  - `{gate_name}`{when}{gprompt}\n"));
                }
            }
            if !stage.transitions.is_empty() {
                out.push_str("- Transitions:\n");
                for tr in &stage.transitions {
                    match &tr.when {
                        Some(w) => out.push_str(&format!("  - -> `{}` (when: {})\n", tr.stage, w)),
                        None => out.push_str(&format!("  - -> `{}`\n", tr.stage)),
                    }
                }
            }
            out.push('\n');
        }
    }

    out.push_str(
        "## Factory MCP Tools\n\n\
You have access to the `lfactory` MCP server tools. Use them throughout the run:\n\
- `factory_get_blueprint`: inspect stages, allowed transitions, gates, and current stage.\n\
- `factory_enter_stage`: call before starting each blueprint stage (validates transitions).\n\
- `factory_report_output`: record stage outputs and artifacts when a stage completes.\n\
- `factory_request_gate`: request human approval whenever a stage gate condition applies. \
If it returns `{\"status\": \"pending\"}`, poll `factory_gate_status` until resolved.\n\
- `factory_complete`: call once the final stage reaches `end` to finalize the run and trigger scorers.\n",
    );

    Ok(out)
}

fn resolve_stage_prompt(factory: &Factory, stage: &StageConfig) -> Result<Option<String>> {
    if let Some(inline) = &stage.prompt {
        if !inline.trim().is_empty() {
            return Ok(Some(inline.clone()));
        }
    }
    if let Some(path) = &stage.prompt_file {
        let full = if path.is_absolute() {
            path.clone()
        } else {
            factory.root.join(path)
        };
        let content = fs::read_to_string(&full)
            .with_context(|| format!("failed to read stage prompt file {}", full.display()))?;
        return Ok(Some(content));
    }
    Ok(None)
}

fn build_headless_stage_prompt(
    factory: &Factory,
    run_id: &str,
    task: &str,
    stage: &StageConfig,
    worker_name: &str,
    previous_outputs: &[(String, String)],
) -> Result<String> {
    let mut prompt = String::new();
    prompt.push_str(&format!(
        "Factory: {} | Run: {} | Stage: {} | Worker: {}\n\n",
        factory.name, run_id, stage.name, worker_name
    ));
    prompt.push_str(&format!("## Task\n{}\n\n", task));

    if let Some(worker) = factory.workers.get(worker_name) {
        let wp = worker.prompt.trim();
        if !wp.is_empty() {
            prompt.push_str(&format!("## Worker Role ({worker_name})\n{wp}\n\n"));
        }
    }

    prompt.push_str(&format!("## Current Stage: `{}`\n", stage.name));
    if let Some(desc) = &stage.description {
        prompt.push_str(&format!("{desc}\n\n"));
    }
    if let Some(inputs) = &stage.inputs {
        prompt.push_str(&format!("Inputs: {inputs}\n"));
    }
    if let Some(body) = resolve_stage_prompt(factory, stage)? {
        prompt.push_str(&format!("\n{}\n", body.trim()));
    }
    if let Some(outputs) = &stage.outputs {
        prompt.push_str(&format!("\nExpected outputs: {outputs}\n"));
    }

    if !previous_outputs.is_empty() {
        prompt.push_str("\n## Previous Stage Outputs\n");
        for (st, out) in previous_outputs {
            prompt.push_str(&format!("- `{st}`: {out}\n"));
        }
    }

    prompt.push_str("\n## Allowed Next Stages\n");
    for tr in &stage.transitions {
        match &tr.when {
            Some(when) => prompt.push_str(&format!("- `{}`: when {when}\n", tr.stage)),
            None => prompt.push_str(&format!("- `{}`\n", tr.stage)),
        }
    }

    prompt.push_str(
        "\n## Required Final Response Format\n\
End your response with a single valid JSON object matching:\n\
```json\n\
{\"outputs\": \"<summary of stage outputs>\", \"next\": \"<one of the allowed next stages>\", \"reason\": \"<why this next stage was chosen>\"}\n\
```\n",
    );

    Ok(prompt)
}

#[derive(Debug, Default)]
struct ParsedStreamJson {
    result_text: String,
    cost_usd: f64,
    tokens_in: u64,
    tokens_out: u64,
    session_id: Option<String>,
    transcript_path: Option<PathBuf>,
}

fn parse_stream_json(stdout: &str) -> Result<ParsedStreamJson> {
    let mut parsed = ParsedStreamJson::default();
    let mut assistant_texts: Vec<String> = Vec::new();
    let mut assistant_tokens_in = 0_u64;
    let mut assistant_tokens_out = 0_u64;
    let mut saw_result_usage = false;
    let mut saw_any_json = false;

    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        saw_any_json = true;

        if let Some(sid) = val.get("session_id").and_then(Value::as_str) {
            if !sid.is_empty() {
                parsed.session_id = Some(sid.to_string());
            }
        }
        if let Some(tp) = val.get("transcript_path").and_then(Value::as_str) {
            if !tp.is_empty() {
                parsed.transcript_path = Some(PathBuf::from(tp));
            }
        }

        match val.get("type").and_then(Value::as_str) {
            Some("assistant") => {
                if let Some(msg) = val.get("message") {
                    if let Some(content) = msg.get("content").and_then(Value::as_array) {
                        for block in content {
                            if block.get("type").and_then(Value::as_str) == Some("text") {
                                if let Some(text) = block.get("text").and_then(Value::as_str) {
                                    assistant_texts.push(text.to_string());
                                }
                            }
                        }
                    }
                    if let Some(usage) = msg.get("usage") {
                        let (in_tok, out_tok) = extract_usage_tokens(usage);
                        assistant_tokens_in += in_tok;
                        assistant_tokens_out += out_tok;
                    }
                }
            }
            Some("result") => {
                if val.get("is_error").and_then(Value::as_bool) == Some(true) {
                    let err_msg = val
                        .get("result")
                        .and_then(Value::as_str)
                        .unwrap_or("claude returned is_error=true");
                    bail!("claude stream-json error: {err_msg}");
                }
                if let Some(res) = val.get("result").and_then(Value::as_str) {
                    parsed.result_text = res.to_string();
                }
                if let Some(cost) = val
                    .get("total_cost_usd")
                    .or_else(|| val.get("cost_usd"))
                    .and_then(Value::as_f64)
                {
                    parsed.cost_usd = cost;
                }
                if let Some(usage) = val.get("usage") {
                    let (in_tok, out_tok) = extract_usage_tokens(usage);
                    parsed.tokens_in = in_tok;
                    parsed.tokens_out = out_tok;
                    saw_result_usage = true;
                }
            }
            _ => {}
        }
    }

    if !saw_any_json {
        bail!("no valid JSON events found in claude stream-json output");
    }

    if !saw_result_usage {
        parsed.tokens_in = assistant_tokens_in;
        parsed.tokens_out = assistant_tokens_out;
    }

    if parsed.result_text.trim().is_empty() && !assistant_texts.is_empty() {
        parsed.result_text = assistant_texts.join("\n");
    }

    Ok(parsed)
}

/// `agy -p --output-format stream-json`: an `init` event with the conversation id, `step_update`
/// events streaming the answer, and a `result` event with the full response and token usage.
fn parse_agy_stream_json(stdout: &str) -> Result<ParsedStreamJson> {
    let mut parsed = ParsedStreamJson::default();
    let mut streamed = String::new();
    let mut saw_any_json = false;
    for line in stdout.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        saw_any_json = true;
        match val.get("event").and_then(Value::as_str) {
            Some("init") => {
                if let Some(id) = val.get("conversation_id").and_then(Value::as_str) {
                    parsed.session_id = Some(id.to_string());
                }
            }
            Some("step_update") => {
                let step = &val["step_update"];
                if step["step_type"].as_str() == Some("agent_response") {
                    if let Some(delta) = step["text_delta"].as_str() {
                        streamed.push_str(delta);
                    }
                }
            }
            Some("result") => {
                let res = &val["result"];
                let status = res["status"].as_str().unwrap_or_default();
                if status != "SUCCESS" {
                    let detail = res["error"]
                        .as_str()
                        .or(res["response"].as_str())
                        .unwrap_or(status);
                    bail!("agy stream-json error: {detail}");
                }
                if let Some(text) = res["response"].as_str() {
                    parsed.result_text = text.to_string();
                }
                let usage = &res["usage"];
                parsed.tokens_in = usage["input_tokens"].as_u64().unwrap_or(0);
                parsed.tokens_out = usage["output_tokens"].as_u64().unwrap_or(0)
                    + usage["thinking_tokens"].as_u64().unwrap_or(0);
            }
            _ => {}
        }
    }
    if !saw_any_json {
        bail!("no valid JSON events found in agy stream-json output");
    }
    if parsed.result_text.trim().is_empty() {
        parsed.result_text = streamed;
    }
    Ok(parsed)
}

/// `codex exec --json`: `thread.started` with the thread id, `item.completed` items (the answer is in
/// `agent_message` items), `turn.completed` with token usage and `turn.failed` on failure. `error` events also
/// report retried stream errors, so only `turn.failed` ends the stage.
fn parse_codex_json(stdout: &str) -> Result<ParsedStreamJson> {
    let mut parsed = ParsedStreamJson::default();
    let mut messages: Vec<String> = Vec::new();
    let mut saw_any_json = false;
    for line in stdout.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        saw_any_json = true;
        match val["type"].as_str() {
            Some("thread.started") => {
                if let Some(id) = val["thread_id"].as_str() {
                    parsed.session_id = Some(id.to_string());
                }
            }
            Some("item.completed") if val["item"]["type"].as_str() == Some("agent_message") => {
                if let Some(text) = val["item"]["text"].as_str() {
                    messages.push(text.to_string());
                }
            }
            Some("turn.completed") => {
                let usage = &val["usage"];
                parsed.tokens_in += usage["input_tokens"].as_u64().unwrap_or(0);
                parsed.tokens_out += usage["output_tokens"].as_u64().unwrap_or(0);
            }
            Some("turn.failed") => {
                let detail = val["error"]["message"].as_str().unwrap_or("turn failed");
                bail!("codex json error: {detail}");
            }
            _ => {}
        }
    }
    if !saw_any_json {
        bail!("no valid JSON events found in codex json output");
    }
    parsed.result_text = messages.join("\n");
    Ok(parsed)
}

/// `gemini -p --output-format stream-json`: `init` with the session id, assistant `message` deltas and a
/// `result` event with the status and token stats.
fn parse_gemini_stream_json(stdout: &str) -> Result<ParsedStreamJson> {
    let mut parsed = ParsedStreamJson::default();
    let mut saw_any_json = false;
    for line in stdout.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        saw_any_json = true;
        match val["type"].as_str() {
            Some("init") => {
                if let Some(id) = val["session_id"].as_str() {
                    parsed.session_id = Some(id.to_string());
                }
            }
            Some("message") if val["role"].as_str() == Some("assistant") => {
                if let Some(text) = val["content"].as_str() {
                    parsed.result_text.push_str(text);
                }
            }
            Some("result") => {
                if val["status"].as_str() != Some("success") {
                    let detail = val["error"]["message"].as_str().unwrap_or("run failed");
                    bail!("gemini stream-json error: {detail}");
                }
                parsed.tokens_in = val["stats"]["input_tokens"].as_u64().unwrap_or(0);
                parsed.tokens_out = val["stats"]["output_tokens"].as_u64().unwrap_or(0);
            }
            _ => {}
        }
    }
    if !saw_any_json {
        bail!("no valid JSON events found in gemini stream-json output");
    }
    Ok(parsed)
}

/// `opencode run --format json`: `text` parts, one `step_finish` per model step with its tokens and
/// cost, and `error` events. Every event carries the `sessionID`.
fn parse_opencode_json(stdout: &str) -> Result<ParsedStreamJson> {
    let mut parsed = ParsedStreamJson::default();
    let mut texts: Vec<String> = Vec::new();
    let mut saw_any_json = false;
    for line in stdout.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        saw_any_json = true;
        if let Some(id) = val["sessionID"].as_str() {
            parsed.session_id = Some(id.to_string());
        }
        match val["type"].as_str() {
            Some("text") => {
                if let Some(text) = val["part"]["text"].as_str() {
                    texts.push(text.to_string());
                }
            }
            Some("step_finish") => {
                let part = &val["part"];
                let tokens = &part["tokens"];
                parsed.tokens_in += tokens["input"].as_u64().unwrap_or(0)
                    + tokens["cache"]["read"].as_u64().unwrap_or(0);
                parsed.tokens_out += tokens["output"].as_u64().unwrap_or(0)
                    + tokens["reasoning"].as_u64().unwrap_or(0);
                parsed.cost_usd += part["cost"].as_f64().unwrap_or(0.0);
            }
            Some("error") => {
                let detail = val["error"]["message"].as_str().unwrap_or("run failed");
                bail!("opencode json error: {detail}");
            }
            _ => {}
        }
    }
    if !saw_any_json {
        bail!("no valid JSON events found in opencode json output");
    }
    parsed.result_text = texts.join("\n");
    Ok(parsed)
}

/// Token totals and estimated cost read from a Claude Code transcript (JSONL).
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct TranscriptUsage {
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cost_usd: f64,
}

/// USD per million tokens: input, output, cache read. Cache writes cost 1.25x input.
/// First-party API list prices; an interactive run on a subscription is not billed this way,
/// so the result is only an estimate.
fn model_price(model: &str) -> (f64, f64, f64) {
    const PRICES: &[(&str, (f64, f64, f64))] = &[
        ("fable-5-2", (8.0, 40.0, 0.20)),
        ("mythos-5-2", (8.0, 40.0, 0.20)),
        ("fable-5", (10.0, 50.0, 1.0)),
        ("mythos-5", (10.0, 50.0, 1.0)),
        ("opus-5-5", (4.0, 20.0, 0.20)),
        ("opus-5", (5.0, 25.0, 0.50)),
        ("opus-4-8", (5.0, 25.0, 0.50)),
        ("opus-4-7", (5.0, 25.0, 0.50)),
        ("opus-4-6", (5.0, 25.0, 0.50)),
        ("opus-4-5", (5.0, 25.0, 0.50)),
        ("opus", (15.0, 75.0, 1.50)),
        ("sonnet-5-5", (2.0, 10.0, 0.10)),
        ("sonnet-5", (2.0, 10.0, 0.20)),
        ("sonnet", (3.0, 15.0, 0.30)),
        ("haiku-5-5", (0.10, 0.50, 0.01)),
        ("haiku-4-5", (1.0, 5.0, 0.10)),
        ("haiku", (0.80, 4.0, 0.08)),
    ];
    PRICES
        .iter()
        .find(|(key, _)| model.contains(key))
        .map(|(_, p)| *p)
        .unwrap_or((3.0, 15.0, 0.30))
}

/// Sums the usage of every assistant message in a Claude Code transcript. A message split into
/// several content blocks is written once per block with the same id and usage, so only the
/// last line of each id counts.
pub fn transcript_usage(path: &Path) -> Result<TranscriptUsage> {
    use std::io::{BufRead, BufReader};
    let file = fs::File::open(path)
        .with_context(|| format!("failed to read transcript {}", path.display()))?;
    let mut by_id: BTreeMap<String, (String, Value)> = BTreeMap::new();
    for (idx, line) in BufReader::new(file).lines().enumerate() {
        let Ok(line) = line else {
            continue;
        };
        if !line.contains("\"assistant\"") || !line.contains("\"usage\"") {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if val.get("type").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let msg = &val["message"];
        let Some(usage) = msg.get("usage") else {
            continue;
        };
        let id = msg["id"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| format!("line-{idx}"));
        let model = msg["model"].as_str().unwrap_or_default().to_string();
        by_id.insert(id, (model, usage.clone()));
    }
    let mut total = TranscriptUsage::default();
    for (model, usage) in by_id.values() {
        let n = |k: &str| usage.get(k).and_then(Value::as_u64).unwrap_or(0);
        let (input, cache_read, cache_write, output) = (
            n("input_tokens"),
            n("cache_read_input_tokens"),
            n("cache_creation_input_tokens"),
            n("output_tokens"),
        );
        let (p_in, p_out, p_read) = model_price(model);
        total.tokens_in += input + cache_read + cache_write;
        total.tokens_out += output;
        total.cost_usd += (input as f64 * p_in
            + cache_write as f64 * p_in * 1.25
            + cache_read as f64 * p_read
            + output as f64 * p_out)
            / 1_000_000.0;
    }
    Ok(total)
}

fn extract_usage_tokens(usage: &Value) -> (u64, u64) {
    let base_in = usage
        .get("input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_read = usage
        .get("cache_read_input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_create = usage
        .get("cache_creation_input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let out = usage
        .get("output_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    (base_in + cache_read + cache_create, out)
}

#[derive(Debug, Deserialize)]
struct StageDecision {
    #[serde(default)]
    outputs: String,
    next: String,
    #[serde(default)]
    reason: String,
}

fn parse_stage_decision(text: &str) -> Result<StageDecision> {
    let trimmed = text.trim();

    // 1. Direct JSON object
    if let Ok(d) = serde_json::from_str::<StageDecision>(trimmed) {
        return Ok(d);
    }

    // 2. Last fenced markdown JSON block
    if let Some(block) = extract_last_fenced_block(trimmed) {
        if let Ok(d) = serde_json::from_str::<StageDecision>(block.trim()) {
            return Ok(d);
        }
    }

    // 3. Scan for balanced JSON objects from the end
    let bytes = trimmed.as_bytes();
    for end in (0..bytes.len()).rev() {
        if bytes[end] != b'}' {
            continue;
        }
        // Scan forward from each candidate '{' before `end`
        for start in (0..=end).rev() {
            if bytes[start] != b'{' {
                continue;
            }
            let slice = &trimmed[start..=end];
            // Quick balance check
            let mut depth = 0usize;
            let mut in_string = false;
            let mut escaped = false;
            let mut valid = true;
            for ch in slice.chars() {
                if in_string {
                    if escaped {
                        escaped = false;
                    } else if ch == '\\' {
                        escaped = true;
                    } else if ch == '"' {
                        in_string = false;
                    }
                } else {
                    match ch {
                        '"' => in_string = true,
                        '{' => depth += 1,
                        '}' => {
                            if depth == 0 {
                                valid = false;
                                break;
                            }
                            depth -= 1;
                        }
                        _ => {}
                    }
                }
            }
            if valid && depth == 0 {
                if let Ok(d) = serde_json::from_str::<StageDecision>(slice) {
                    return Ok(d);
                }
            }
        }
    }

    bail!("no valid stage decision JSON object with 'next' field found")
}

fn extract_last_fenced_block(text: &str) -> Option<&str> {
    let mut last_block = None;
    let mut rest = text;
    while let Some(open_idx) = rest.find("```") {
        let after_open = &rest[open_idx + 3..];
        let content_start = match after_open.find('\n') {
            Some(nl) => nl + 1,
            None => break,
        };
        let body = &after_open[content_start..];
        if let Some(close_idx) = body.find("```") {
            last_block = Some(&body[..close_idx]);
            rest = &body[close_idx + 3..];
        } else {
            break;
        }
    }
    last_block
}

fn detect_transcript_path(
    worktree: &Path,
    session_id: &str,
    config_env: &[(String, String)],
) -> Option<PathBuf> {
    let claude_root = config_env
        .iter()
        .find(|(k, _)| k == "CLAUDE_CONFIG_DIR")
        .map(|(_, v)| v.as_str())
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("CLAUDE_CONFIG_DIR")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".claude")))?;
    let cwd_str = worktree.to_string_lossy();
    let project_slug: String = cwd_str
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let candidate = claude_root
        .join("projects")
        .join(project_slug)
        .join(format!("{session_id}.jsonl"));
    if candidate.is_file() {
        Some(candidate)
    } else {
        None
    }
}

fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | ':' | '=' | ',')
        })
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

fn truncate_for_error(s: &str, max_len: usize) -> String {
    if s.len() <= max_len {
        s.to_string()
    } else {
        format!("{}...", &s[..max_len])
    }
}

// ---------------------------------------------------------------------------
// Multi-repository discovery & dependency inference
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoveredRepoKind {
    Root,
    Nested,
    Submodule,
}

#[derive(Debug, Clone)]
pub struct DiscoveredRepo {
    pub name: String,
    pub path: PathBuf,
    pub rel_path: String,
    pub kind: DiscoveredRepoKind,
    pub owner: String,
    pub forge: Option<String>,
    pub default_branch: String,
    pub origin_url: String,
    /// `(dependency_repo_name, source)` e.g. `("maeva-mcp", "composer.json")`.
    pub inferred_deps: Vec<(String, String)>,
}

const DISCOVER_SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "vendor",
    "target",
    ".venv",
    "venv",
    "dist",
    "build",
    ".idea",
    ".vscode",
    ".worktrees",
    "__pycache__",
    ".cache",
    ".next",
    ".nuxt",
];

/// Recursively discover all git repositories (standard repos, nested repos, and submodules)
/// under `root` up to `max_depth`, and auto-infer inter-repository dependencies from
/// `.gitmodules`, `composer.json`, `package.json`, `Cargo.toml`, and `go.mod`.
pub fn discover_git_repos(root: &Path, max_depth: usize) -> Vec<DiscoveredRepo> {
    if !root.is_dir() {
        return Vec::new();
    }
    let canonical_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut found: Vec<(PathBuf, usize, bool)> = Vec::new(); // (path, depth, is_submodule_file)

    fn walk(dir: &Path, depth: usize, max_depth: usize, out: &mut Vec<(PathBuf, usize, bool)>) {
        let dot_git = dir.join(".git");
        let is_repo = dot_git.exists();
        if is_repo {
            let is_sub = dot_git.is_file()
                && fs::read_to_string(&dot_git)
                    .map(|s| s.contains("/modules/") || s.contains("\\modules\\"))
                    .unwrap_or(false);
            out.push((dir.to_path_buf(), depth, is_sub));
        }
        if depth >= max_depth {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut subdirs: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .filter_map(|e| {
                let ft = e.file_type().ok()?;
                if !ft.is_dir() {
                    return None;
                }
                let fname = e.file_name();
                let s = fname.to_string_lossy();
                if DISCOVER_SKIP_DIRS.contains(&s.as_ref()) || s.starts_with('.') {
                    return None;
                }
                Some(e.path())
            })
            .collect();
        subdirs.sort();
        for sub in subdirs {
            walk(&sub, depth + 1, max_depth, out);
        }
    }

    walk(&canonical_root, 0, max_depth, &mut found);

    // Ensure unique friendly names for every discovered repo.
    let mut name_counts: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    for (p, _, _) in &found {
        let base = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "repo".to_string());
        *name_counts.entry(base).or_insert(0) += 1;
    }

    let mut repos: Vec<DiscoveredRepo> = found
        .into_iter()
        .map(|(path, depth, is_sub)| {
            let base = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "repo".to_string());
            let name = if name_counts.get(&base).copied().unwrap_or(0) > 1 {
                let parent = path
                    .parent()
                    .and_then(|pp| pp.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if parent.is_empty() {
                    base
                } else {
                    format!("{parent}-{base}")
                }
            } else {
                base
            };
            let rel_path = path
                .strip_prefix(&canonical_root)
                .ok()
                .map(|r| {
                    let s = r.to_string_lossy();
                    if s.is_empty() {
                        ".".to_string()
                    } else {
                        format!("./{s}")
                    }
                })
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            let kind = if is_sub {
                DiscoveredRepoKind::Submodule
            } else if depth <= 1 {
                DiscoveredRepoKind::Root
            } else {
                DiscoveredRepoKind::Nested
            };
            let origin_url = origin_remote_url(&path).unwrap_or_default();
            let (owner_opt, forge) = detect_git_repo_meta(&path);
            let default_branch = detect_repo_default_branch(&path);
            DiscoveredRepo {
                name,
                path,
                rel_path,
                kind,
                owner: owner_opt.unwrap_or_else(|| "local".to_string()),
                forge,
                default_branch,
                origin_url,
                inferred_deps: Vec::new(),
            }
        })
        .collect();

    infer_discovered_repo_dependencies(&mut repos);
    repos
}

fn detect_repo_default_branch(repo_dir: &Path) -> String {
    let git_out = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(repo_dir)
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    };
    if let Some(sym) = git_out(&["symbolic-ref", "refs/remotes/origin/HEAD"]) {
        if let Some(b) = sym.strip_prefix("refs/remotes/origin/") {
            return b.to_string();
        }
    }
    for cand in ["main", "master"] {
        if git_out(&[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{cand}"),
        ])
        .is_some()
        {
            return cand.to_string();
        }
    }
    git_out(&["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_else(|| "main".to_string())
}

/// Auto-infer inter-repo dependencies from `.gitmodules`, `composer.json`, `package.json`,
/// `Cargo.toml`, and `go.mod`.
fn infer_discovered_repo_dependencies(repos: &mut [DiscoveredRepo]) {
    // Build package identifier -> repo index maps.
    let mut composer_names: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    let mut npm_names: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut cargo_names: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    let mut go_modules: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut path_to_idx: std::collections::HashMap<PathBuf, usize> =
        std::collections::HashMap::new();

    for (i, r) in repos.iter().enumerate() {
        let canon = fs::canonicalize(&r.path).unwrap_or_else(|_| r.path.clone());
        path_to_idx.insert(canon, i);

        if let Ok(raw) = fs::read_to_string(r.path.join("composer.json")) {
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                if let Some(n) = v["name"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    composer_names.insert(n.to_ascii_lowercase(), i);
                }
            }
        }
        if let Ok(raw) = fs::read_to_string(r.path.join("package.json")) {
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                if let Some(n) = v["name"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    npm_names.insert(n.to_ascii_lowercase(), i);
                }
            }
        }
        if let Ok(raw) = fs::read_to_string(r.path.join("Cargo.toml")) {
            if let Some(pkg_name) = parse_toml_package_name(&raw) {
                cargo_names.insert(pkg_name.to_ascii_lowercase(), i);
            }
        }
        if let Ok(raw) = fs::read_to_string(r.path.join("go.mod")) {
            for line in raw.lines() {
                if let Some(rest) = line.trim().strip_prefix("module ") {
                    let m = rest.trim();
                    if !m.is_empty() {
                        go_modules.insert(m.to_string(), i);
                    }
                    break;
                }
            }
        }
    }

    let names: Vec<String> = repos.iter().map(|r| r.name.clone()).collect();
    let paths: Vec<PathBuf> = repos.iter().map(|r| r.path.clone()).collect();

    for i in 0..repos.len() {
        let mut deps: Vec<(String, String)> = Vec::new();
        let mut push_dep = |target_idx: usize, source: &str| {
            if target_idx == i {
                return;
            }
            let dep_name = &names[target_idx];
            if !deps.iter().any(|(d, _)| d == dep_name) {
                deps.push((dep_name.clone(), source.to_string()));
            }
        };

        let dir = &paths[i];

        // 1. .gitmodules (submodules inside this repo)
        if let Ok(raw) = fs::read_to_string(dir.join(".gitmodules")) {
            for line in raw.lines() {
                let t = line.trim();
                if let Some(rest) = t.strip_prefix("path") {
                    if let Some((_, val)) = rest.split_once('=') {
                        let sub_path = dir.join(val.trim());
                        let canon = fs::canonicalize(&sub_path).unwrap_or(sub_path);
                        if let Some(&idx) = path_to_idx.get(&canon) {
                            push_dep(idx, ".gitmodules");
                        }
                    }
                }
            }
        }

        // 2. composer.json (require / require-dev / repositories path)
        if let Ok(raw) = fs::read_to_string(dir.join("composer.json")) {
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                for sec in ["require", "require-dev"] {
                    if let Some(obj) = v[sec].as_object() {
                        for k in obj.keys() {
                            if let Some(&idx) = composer_names.get(&k.to_ascii_lowercase()) {
                                push_dep(idx, "composer.json");
                            }
                        }
                    }
                }
                if let Some(arr) = v["repositories"].as_array() {
                    for entry in arr {
                        if let Some(url) = entry["url"].as_str() {
                            let cand = dir.join(url);
                            if let Ok(canon) = fs::canonicalize(&cand) {
                                if let Some(&idx) = path_to_idx.get(&canon) {
                                    push_dep(idx, "composer.json");
                                }
                            }
                        }
                    }
                }
            }
        }

        // 3. package.json (dependencies / devDependencies / peerDependencies)
        if let Ok(raw) = fs::read_to_string(dir.join("package.json")) {
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                for sec in ["dependencies", "devDependencies", "peerDependencies"] {
                    if let Some(obj) = v[sec].as_object() {
                        for (k, val) in obj {
                            if let Some(&idx) = npm_names.get(&k.to_ascii_lowercase()) {
                                push_dep(idx, "package.json");
                            } else if let Some(spec) = val.as_str() {
                                if let Some(rel) = spec.strip_prefix("file:") {
                                    let cand = dir.join(rel);
                                    if let Ok(canon) = fs::canonicalize(&cand) {
                                        if let Some(&idx) = path_to_idx.get(&canon) {
                                            push_dep(idx, "package.json");
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // 4. Cargo.toml
        if let Ok(raw) = fs::read_to_string(dir.join("Cargo.toml")) {
            for (cname, idx) in &cargo_names {
                if *idx != i
                    && raw.lines().any(|l| {
                        let t = l.trim();
                        t.starts_with(cname.as_str())
                            && t[cname.len()..].trim_start().starts_with('=')
                    })
                {
                    push_dep(*idx, "Cargo.toml");
                }
            }
        }

        // 5. go.mod
        if let Ok(raw) = fs::read_to_string(dir.join("go.mod")) {
            for (mod_name, idx) in &go_modules {
                if *idx != i && raw.contains(mod_name.as_str()) {
                    push_dep(*idx, "go.mod");
                }
            }
        }

        repos[i].inferred_deps = deps;
    }
}

fn parse_toml_package_name(raw: &str) -> Option<String> {
    let mut in_pkg = false;
    for line in raw.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_pkg = t == "[package]";
            continue;
        }
        if in_pkg {
            if let Some(rest) = t.strip_prefix("name") {
                if let Some((_, val)) = rest.trim_start().split_once('=') {
                    let clean = val.trim().trim_matches('"').trim_matches('\'');
                    if !clean.is_empty() {
                        return Some(clean.to_string());
                    }
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Multi-repository run workspace & coordinated chained finish_run
// ---------------------------------------------------------------------------

pub const WORKSPACE_MANIFEST_FILE: &str = ".factoria-workspace.json";

#[derive(Debug, Clone)]
pub struct RunRepoRequest {
    pub name: String,
    pub repo_path: PathBuf,
    pub access: RepoAccessMode,
    pub base_ref: Option<String>,
    pub depends_on: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceRepoEntry {
    pub name: String,
    pub repo_path: PathBuf,
    pub worktree_path: PathBuf,
    pub branch: String,
    pub base_ref: String,
    pub access: RepoAccessMode,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub pr_url: Option<String>,
    #[serde(default)]
    pub pr_number: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunWorkspaceManifest {
    pub run_id: String,
    pub branch: String,
    pub workspace_dir: PathBuf,
    /// Ordered topologically (dependencies first, dependents last — merge order).
    pub repos: Vec<WorkspaceRepoEntry>,
}

#[derive(Debug, Clone, Default)]
pub struct WorkspaceFileStat {
    pub path: String,
    pub added: usize,
    pub deleted: usize,
}

#[derive(Debug, Clone, Default)]
pub struct WorkspaceRepoDiff {
    pub files: Vec<WorkspaceFileStat>,
    pub total_added: usize,
    pub total_deleted: usize,
    pub commits_ahead: usize,
    pub has_uncommitted: bool,
    pub unified_diff: String,
}

impl WorkspaceRepoDiff {
    pub fn has_changes(&self) -> bool {
        !self.files.is_empty() || self.commits_ahead > 0 || self.has_uncommitted
    }
}

/// Create a detached read-only git worktree at `worktree_dir` from `base_ref` (or `HEAD`).
fn create_detached_worktree(
    repo_path: &Path,
    worktree_dir: &Path,
    base_ref: Option<&str>,
) -> Result<String> {
    let target_ref = base_ref.unwrap_or("HEAD");
    let rev_spec = format!("{target_ref}^{{commit}}");
    let rev_out = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["rev-parse", "--verify", &rev_spec])
        .output()
        .with_context(|| format!("failed to run git rev-parse in {}", repo_path.display()))?;
    if !rev_out.status.success() {
        bail!(
            "base ref '{}' not found in {}",
            target_ref,
            repo_path.display()
        );
    }
    let base_sha = String::from_utf8_lossy(&rev_out.stdout).trim().to_string();
    if let Some(parent) = worktree_dir.parent() {
        fs::create_dir_all(parent)?;
    }
    let add_out = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["worktree", "add", "--detach"])
        .arg(worktree_dir)
        .arg(target_ref)
        .output()
        .with_context(|| format!("failed to run git worktree add in {}", repo_path.display()))?;
    if !add_out.status.success() {
        bail!(
            "git worktree add --detach failed for {}: {}",
            worktree_dir.display(),
            String::from_utf8_lossy(&add_out.stderr).trim()
        );
    }
    Ok(base_sha)
}

/// Create a multi-repository run workspace directory containing one isolated worktree per
/// included repository: writable repos on `branch`, read-only repos as clean detached worktrees.
pub fn create_multi_repo_workspace(
    workspace_dir: &Path,
    run_id: &str,
    branch: &str,
    specs: &[RunRepoRequest],
) -> Result<RunWorkspaceManifest> {
    fs::create_dir_all(workspace_dir).with_context(|| {
        format!(
            "failed to create multi-repo workspace {}",
            workspace_dir.display()
        )
    })?;

    let mut entries: Vec<WorkspaceRepoEntry> = Vec::new();
    for spec in specs {
        if spec.access == RepoAccessMode::Excluded {
            continue;
        }
        let sub_dir = workspace_dir.join(&spec.name);
        let effective_base = spec
            .base_ref
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| detect_repo_default_branch(&spec.repo_path));

        let create_res: Result<()> = match spec.access {
            RepoAccessMode::Writable => {
                create_worktree(&spec.repo_path, &sub_dir, branch, spec.base_ref.as_deref())
                    .map(|_| ())
            }
            RepoAccessMode::ReadOnly => {
                create_detached_worktree(&spec.repo_path, &sub_dir, spec.base_ref.as_deref())
                    .map(|_| ())
            }
            RepoAccessMode::Excluded => Ok(()),
        };
        if let Err(err) = create_res {
            // Roll back already created worktrees cleanly.
            for prev in &entries {
                let _ = remove_worktree(&prev.repo_path, &prev.worktree_path);
            }
            let _ = fs::remove_dir_all(workspace_dir);
            return Err(err);
        }

        entries.push(WorkspaceRepoEntry {
            name: spec.name.clone(),
            repo_path: spec.repo_path.clone(),
            worktree_path: sub_dir,
            branch: if spec.access == RepoAccessMode::Writable {
                branch.to_string()
            } else {
                String::new()
            },
            base_ref: effective_base,
            access: spec.access,
            depends_on: spec.depends_on.clone(),
            pr_url: None,
            pr_number: None,
        });
    }

    let manifest = RunWorkspaceManifest {
        run_id: run_id.to_string(),
        branch: branch.to_string(),
        workspace_dir: workspace_dir.to_path_buf(),
        repos: entries,
    };
    save_workspace_manifest(&manifest)?;
    Ok(manifest)
}

pub fn save_workspace_manifest(manifest: &RunWorkspaceManifest) -> Result<()> {
    let path = manifest.workspace_dir.join(WORKSPACE_MANIFEST_FILE);
    let raw = serde_json::to_string_pretty(manifest)?;
    fs::write(&path, raw)
        .with_context(|| format!("failed to write workspace manifest {}", path.display()))
}

pub fn load_workspace_manifest(dir: &Path) -> Option<RunWorkspaceManifest> {
    let path = dir.join(WORKSPACE_MANIFEST_FILE);
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

/// Remove every worktree registered in a multi-repository workspace and delete the parent folder.
pub fn remove_multi_repo_workspace(manifest: &RunWorkspaceManifest) -> Result<()> {
    for entry in &manifest.repos {
        if entry.worktree_path.exists() {
            let _ = remove_worktree(&entry.repo_path, &entry.worktree_path);
        }
    }
    let _ = fs::remove_file(manifest.workspace_dir.join(WORKSPACE_MANIFEST_FILE));
    if manifest.workspace_dir.exists() {
        let _ = fs::remove_dir_all(&manifest.workspace_dir);
    }
    Ok(())
}

/// Build the multi-repository workspace context injected into an agent's task prompt so any
/// harness (Claude, Codex, Gemini, Agy, OpenCode) knows the exact paths, dependencies, and rules.
pub fn workspace_context_prompt(manifest: &RunWorkspaceManifest) -> String {
    let mut lines = Vec::new();
    lines.push("## Multi-repository workspace".to_string());
    lines.push(format!(
        "Workspace root: `{}` (shared branch for writable repos: `{}`)",
        manifest.workspace_dir.display(),
        manifest.branch
    ));
    lines.push(String::new());
    lines.push("Mounted repositories (in dependency merge order):".to_string());
    for (idx, r) in manifest.repos.iter().enumerate() {
        let mode = match r.access {
            RepoAccessMode::Writable => "WRITABLE",
            RepoAccessMode::ReadOnly => "READ-ONLY (DO NOT MODIFY)",
            RepoAccessMode::Excluded => "EXCLUDED",
        };
        let deps = if r.depends_on.is_empty() {
            "none (root)".to_string()
        } else {
            format!("depends on {}", r.depends_on.join(", "))
        };
        lines.push(format!(
            "{}. `./{}` [{}] — base `{}` ({})",
            idx + 1,
            r.name,
            mode,
            r.base_ref,
            deps
        ));
    }
    lines.push(String::new());
    lines.push(
        "Rules: Only edit repositories marked WRITABLE. Repositories marked READ-ONLY are mounted for context and reference only."
            .to_string(),
    );
    lines.join("\n")
}

/// Inspect changed files, line counts, and unified diff for a single repo inside a run workspace.
pub fn inspect_workspace_repo_diff(
    entry: &WorkspaceRepoEntry,
    selected_file: Option<&str>,
) -> WorkspaceRepoDiff {
    let mut diff = WorkspaceRepoDiff::default();
    if !entry.worktree_path.is_dir() {
        return diff;
    }
    let wt = &entry.worktree_path;
    let git_out = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(wt)
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    };

    let status = git_out(&["status", "--porcelain"]);
    diff.has_uncommitted = !status.trim().is_empty();

    let base_range = format!("{}...HEAD", entry.base_ref);
    let ahead_str = git_out(&["rev-list", "--count", &format!("{}..HEAD", entry.base_ref)]);
    diff.commits_ahead = ahead_str.trim().parse().unwrap_or(0);

    // Collect numstat from base_ref against working tree (covers both committed + uncommitted edits).
    let mut stats_map: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let numstat = git_out(&["diff", "--numstat", &entry.base_ref]);
    let numstat = if numstat.trim().is_empty() && diff.commits_ahead > 0 {
        git_out(&["diff", "--numstat", &base_range])
    } else {
        numstat
    };
    for line in numstat.lines() {
        let mut parts = line.split('\t');
        let added = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let deleted = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        if let Some(p) = parts.next().map(str::trim).filter(|s| !s.is_empty()) {
            let e = stats_map.entry(p.to_string()).or_insert((0, 0));
            e.0 += added;
            e.1 += deleted;
        }
    }
    // Include untracked files from status.
    for line in status.lines() {
        if let Some(untracked) = line.strip_prefix("?? ") {
            let p = untracked.trim();
            if !p.is_empty() {
                stats_map.entry(p.to_string()).or_insert((0, 0));
            }
        }
    }

    for (path, (added, deleted)) in stats_map {
        diff.total_added += added;
        diff.total_deleted += deleted;
        diff.files.push(WorkspaceFileStat {
            path,
            added,
            deleted,
        });
    }

    let mut diff_args = vec!["diff", &entry.base_ref];
    if let Some(f) = selected_file.filter(|s| !s.is_empty()) {
        diff_args.push("--");
        diff_args.push(f);
    }
    diff.unified_diff = git_out(&diff_args);
    diff
}

/// Build the auto-generated MR/PR body for a repo inside a multi-repo workspace, including
/// cross-links (`Depends on <repo>!<num>`) to upstream dependencies that have an open MR/PR.
pub fn chained_pr_body(
    manifest: &RunWorkspaceManifest,
    entry: &WorkspaceRepoEntry,
    task: &str,
) -> String {
    let mut lines = vec![format!(
        "Automated run `{}` from Factoria.",
        &manifest.run_id.chars().take(8).collect::<String>()
    )];
    if let Some(closes) = extract_closes_issue_line(task) {
        lines.push(String::new());
        lines.push(closes);
    }
    let mut dep_links = Vec::new();
    for dep_name in &entry.depends_on {
        if let Some(dep) = manifest.repos.iter().find(|r| r.name == *dep_name) {
            if let Some(url) = &dep.pr_url {
                if !url.is_empty() {
                    let short = match dep.pr_number {
                        Some(n) if url.contains("merge_requests") => {
                            format!("{}!{n} ({url})", dep.name)
                        }
                        Some(n) => format!("{}#{n} ({url})", dep.name),
                        None => format!("{} ({url})", dep.name),
                    };
                    dep_links.push(format!("Depends on {short}"));
                }
            }
        }
    }
    if !dep_links.is_empty() {
        lines.push(String::new());
        lines.extend(dep_links);
    }
    lines.join("\n")
}

/// Execute end-of-run steps (commit, push, chained MR/PR creation) across all modified WRITABLE
/// repositories in topological dependency order (`C -> B -> A`), injecting cross-links in MR bodies.
pub fn finish_run_workspace<F>(
    manifest: &mut RunWorkspaceManifest,
    task: &str,
    policy: &RunEndPolicy,
    env_for_repo: F,
) -> Result<Vec<String>>
where
    F: Fn(&Path) -> Vec<(String, String)>,
{
    let mut done = Vec::new();
    if policy.is_noop() {
        return Ok(done);
    }

    let title: String = task
        .lines()
        .next()
        .unwrap_or(&manifest.branch)
        .trim()
        .chars()
        .take(100)
        .collect();

    for idx in 0..manifest.repos.len() {
        if manifest.repos[idx].access != RepoAccessMode::Writable {
            continue;
        }
        let diff = inspect_workspace_repo_diff(&manifest.repos[idx], None);
        if !diff.has_changes() {
            continue;
        }
        let wt = manifest.repos[idx].worktree_path.clone();
        let branch = manifest.repos[idx].branch.clone();
        let repo_name = manifest.repos[idx].name.clone();
        let env = env_for_repo(&wt);

        if policy.commit {
            let status = git_ok(&wt, &["status", "--porcelain"], &env)?;
            if !status.trim().is_empty() {
                git_ok(&wt, &["add", "-A"], &env)?;
                let msg_title: String = title.chars().take(72).collect();
                git_ok(
                    &wt,
                    &["commit", "-m", &format!("factoria: {msg_title}")],
                    &env,
                )?;
                done.push(format!("[{repo_name}] committed on {branch}"));
            }
        }
        if policy.push || policy.pr {
            git_ok(&wt, &["push", "-u", "origin", &branch], &env)?;
            done.push(format!("[{repo_name}] pushed {branch}"));
        }
        if policy.pr && manifest.repos[idx].pr_url.is_none() {
            let forge = detect_forge(&wt, &env);
            let body = chained_pr_body(manifest, &manifest.repos[idx], task);
            let url = create_pr_for_finish_run(&wt, forge, &branch, &title, &body, &env)?;
            let number = url
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .and_then(|s| s.parse::<i64>().ok());
            manifest.repos[idx].pr_url = Some(url.clone());
            manifest.repos[idx].pr_number = number;
            done.push(format!("[{repo_name}] opened {url}"));
        }
    }

    let _ = save_workspace_manifest(manifest);

    if matches!(policy.cleanup, WorktreeCleanup::Remove) {
        remove_multi_repo_workspace(manifest)?;
        done.push("removed multi-repo workspace".to_string());
    }
    Ok(done)
}

#[cfg(test)]
mod finish_run_tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn repo_with_worktree() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.email", "t@example.com"]);
        git(&repo, &["config", "user.name", "t"]);
        git(&repo, &["config", "commit.gpgsign", "false"]);
        fs::write(repo.join("a.txt"), "a").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "init"]);
        let wt = tmp.path().join("wt");
        create_worktree(&repo, &wt, "feat/x", None).unwrap();
        (tmp, wt)
    }

    #[test]
    fn commits_leftovers_then_removes_a_clean_worktree() {
        let (tmp, wt) = repo_with_worktree();
        fs::write(wt.join("b.txt"), "b").unwrap();
        let policy = RunEndPolicy {
            commit: true,
            cleanup: WorktreeCleanup::RemoveIfClean,
            ..Default::default()
        };
        let done = finish_run(&wt, "feat/x", "Add b\nmore", &policy, &[]).unwrap();
        assert_eq!(done, vec!["committed on feat/x", "removed the worktree"]);
        assert!(!wt.exists());
        let log = git_ok(
            &tmp.path().join("repo"),
            &["log", "-1", "--format=%s", "feat/x"],
            &[],
        )
        .unwrap();
        assert_eq!(log, "factoria: Add b");
    }

    #[test]
    fn keeps_a_dirty_worktree_when_only_clean_ones_go() {
        let (_tmp, wt) = repo_with_worktree();
        fs::write(wt.join("b.txt"), "b").unwrap();
        let policy = RunEndPolicy {
            cleanup: WorktreeCleanup::RemoveIfClean,
            ..Default::default()
        };
        assert!(finish_run(&wt, "feat/x", "t", &policy, &[])
            .unwrap()
            .is_empty());
        assert!(wt.exists());
    }

    #[test]
    fn forge_follows_the_origin_host() {
        assert_eq!(
            forge_from_remote("git@github.com:a/b.git", &[]),
            Forge::GitHub
        );
        assert_eq!(
            forge_from_remote("https://gitlab.com/a/b.git", &[]),
            Forge::GitLab
        );
        let env = [(
            "GITLAB_HOST".to_string(),
            "https://git.acme.io:8443/".to_string(),
        )];
        assert_eq!(
            forge_from_remote("ssh://git@git.acme.io:2222/a/b.git", &env),
            Forge::GitLab
        );
        assert_eq!(
            forge_from_remote("git@git.acme.io:a/b.git", &env),
            Forge::GitLab
        );
        assert_eq!(
            forge_from_remote("https://oauth2:TOKEN@gitlab.com/a/b.git", &[]),
            Forge::GitLab
        );
        assert_eq!(
            forge_from_remote("https://user:pass@git.acme.io:8443/a/b.git", &env),
            Forge::GitLab
        );
    }

    #[test]
    fn glab_config_detects_self_hosted_gitlab_hosts() {
        let yaml = r#"
hosts:
  gitlab.com:
    api_host: gitlab.com
  projects.dunordausud.net:
    api_host: projects.dunordausud.net
    ssh_host: git.dunordausud.net
"#;
        let hosts = glab_hosts_from_yaml(yaml);
        assert!(hosts.contains(&"gitlab.com".to_string()));
        assert!(hosts.contains(&"projects.dunordausud.net".to_string()));
        assert!(hosts.contains(&"git.dunordausud.net".to_string()));

        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("config.yml"), yaml).unwrap();
        let env = [(
            "GLAB_CONFIG_DIR".to_string(),
            tmp.path().display().to_string(),
        )];
        assert_eq!(
            forge_from_remote("git@projects.dunordausud.net:maeva/ai-assistant.git", &env),
            Forge::GitLab
        );
        assert_eq!(
            forge_from_remote("git@github.com:org/repo.git", &env),
            Forge::GitHub
        );
    }

    #[test]
    fn discovers_nested_git_repos_and_infers_dependencies() {
        let tmp = tempfile::tempdir().unwrap();
        let app_dir = tmp.path().join("ai-assistant");
        let mcp_dir = tmp.path().join("services/maeva-mcp");
        let sdk_dir = tmp.path().join("libs/shared-sdk");
        for d in [&app_dir, &mcp_dir, &sdk_dir] {
            fs::create_dir_all(d).unwrap();
            git(d, &["init", "-q", "-b", "main"]);
            git(d, &["config", "user.email", "t@example.com"]);
            git(d, &["config", "user.name", "t"]);
            git(d, &["config", "commit.gpgsign", "false"]);
            fs::write(d.join("README.md"), "hi\n").unwrap();
            git(d, &["add", "."]);
            git(d, &["commit", "-q", "-m", "init"]);
        }
        fs::write(
            sdk_dir.join("composer.json"),
            r#"{"name":"maeva/shared-sdk"}"#,
        )
        .unwrap();
        fs::write(
            mcp_dir.join("composer.json"),
            r#"{"name":"maeva/maeva-mcp","require":{"maeva/shared-sdk":"^1.0"}}"#,
        )
        .unwrap();
        fs::write(
            app_dir.join("composer.json"),
            r#"{"name":"maeva/ai-assistant","require":{"maeva/maeva-mcp":"^1.0"}}"#,
        )
        .unwrap();

        let found = discover_git_repos(tmp.path(), 4);
        assert_eq!(found.len(), 3);
        let app = found.iter().find(|r| r.name == "ai-assistant").unwrap();
        let mcp = found.iter().find(|r| r.name == "maeva-mcp").unwrap();
        assert_eq!(
            app.inferred_deps,
            vec![("maeva-mcp".to_string(), "composer.json".to_string())]
        );
        assert_eq!(
            mcp.inferred_deps,
            vec![("shared-sdk".to_string(), "composer.json".to_string())]
        );
    }

    #[test]
    fn multi_repo_workspace_creates_writable_and_readonly_worktrees_and_cleans_up() {
        let tmp = tempfile::tempdir().unwrap();
        let r1 = tmp.path().join("sdk");
        let r2 = tmp.path().join("app");
        for d in [&r1, &r2] {
            fs::create_dir_all(d).unwrap();
            git(d, &["init", "-q", "-b", "main"]);
            git(d, &["config", "user.email", "t@example.com"]);
            git(d, &["config", "user.name", "t"]);
            git(d, &["config", "commit.gpgsign", "false"]);
            fs::write(d.join("f.txt"), "v1\n").unwrap();
            git(d, &["add", "."]);
            git(d, &["commit", "-q", "-m", "init"]);
        }
        let ws = tmp.path().join("ws-run-1");
        let _manifest = create_multi_repo_workspace(
            &ws,
            "run-1",
            "feat/multi",
            &[
                RunRepoRequest {
                    name: "sdk".into(),
                    repo_path: r1.clone(),
                    access: RepoAccessMode::ReadOnly,
                    base_ref: Some("main".into()),
                    depends_on: vec![],
                },
                RunRepoRequest {
                    name: "app".into(),
                    repo_path: r2.clone(),
                    access: RepoAccessMode::Writable,
                    base_ref: Some("main".into()),
                    depends_on: vec!["sdk".into()],
                },
            ],
        )
        .unwrap();

        assert!(ws.join("sdk").is_dir());
        assert!(ws.join("app").is_dir());
        let loaded = load_workspace_manifest(&ws).unwrap();
        assert_eq!(loaded.repos.len(), 2);
        assert!(workspace_context_prompt(&loaded).contains("READ-ONLY"));

        // Edit only writable repo `app` and inspect diff
        fs::write(ws.join("app/f.txt"), "v1\nv2\n").unwrap();
        let diff_app = inspect_workspace_repo_diff(&loaded.repos[1], None);
        assert!(diff_app.has_changes());
        assert_eq!(diff_app.total_added, 1);

        let diff_sdk = inspect_workspace_repo_diff(&loaded.repos[0], None);
        assert!(!diff_sdk.has_changes());

        remove_worktree_dir(&ws).unwrap();
        assert!(!ws.exists());
    }
}

#[cfg(test)]
mod transcript_usage_tests {
    use super::*;

    #[test]
    fn sums_each_message_once_and_prices_by_model() {
        let dir = std::env::temp_dir().join(format!("lf-transcript-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.jsonl");
        let lines = [
            r#"{"type":"user","message":{"content":"hi"}}"#,
            r#"{"type":"assistant","message":{"id":"m1","model":"claude-opus-5-5","usage":{"input_tokens":1000000,"output_tokens":100000}}}"#,
            r#"{"type":"assistant","message":{"id":"m1","model":"claude-opus-5-5","usage":{"input_tokens":1000000,"output_tokens":100000}}}"#,
            r#"{"type":"assistant","message":{"id":"m2","model":"claude-haiku-5-5","usage":{"input_tokens":0,"cache_read_input_tokens":1000000,"cache_creation_input_tokens":1000000,"output_tokens":0}}}"#,
            "not json",
        ];
        fs::write(&path, lines.join("\n")).unwrap();
        let u = transcript_usage(&path).unwrap();
        assert_eq!(u.tokens_in, 3_000_000);
        assert_eq!(u.tokens_out, 100_000);
        // opus 5.5: 4.0 + 0.1 * 20 = 6.0 ; haiku 5.5: 0.01 + 0.125 = 0.135
        assert!((u.cost_usd - 6.135).abs() < 1e-9, "{}", u.cost_usd);
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_agy_stream_json() {
        let out = r#"{"event":"init","conversation_id":"c-1","init":{"model":"m"}}
{"event":"step_update","step_update":{"step_type":"agent_response","text_delta":"o"}}
{"event":"result","result":{"conversation_id":"c-1","status":"SUCCESS","response":"ok\n","usage":{"input_tokens":10,"output_tokens":3,"thinking_tokens":2}}}"#;
        let parsed = parse_agy_stream_json(out).unwrap();
        assert_eq!(parsed.session_id.as_deref(), Some("c-1"));
        assert_eq!(parsed.result_text, "ok\n");
        assert_eq!((parsed.tokens_in, parsed.tokens_out), (10, 5));
        assert!(parse_agy_stream_json(
            r#"{"event":"result","result":{"status":"ERROR","error":"quota"}}"#
        )
        .is_err());
    }

    #[test]
    fn headless_args_resume_each_harness_session() {
        let factory = crate::ofs::load_factory(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lamy"),
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let config = generate_run_config(
            &factory,
            "run-1",
            "s",
            Path::new("/bin/lfactory"),
            dir.path(),
        )
        .unwrap();

        let first = codex_headless_args(&factory, "implementer", &config, "go".into(), None);
        assert_eq!(&first[..3], &["exec", "--json", "--skip-git-repo-check"]);
        assert!(first
            .windows(2)
            .any(|w| w[0] == "--sandbox" && w[1] == "workspace-write"));
        assert_eq!(first.last().map(String::as_str), Some("go"));
        let resumed =
            codex_headless_args(&factory, "implementer", &config, "next".into(), Some("t-1"));
        assert_eq!(&resumed[resumed.len() - 3..], &["resume", "t-1", "next"]);

        let gemini = gemini_headless_args(&factory, "implementer", &config, "go".into(), None);
        assert!(gemini[1].contains("Lamy") && gemini[1].ends_with("go"));
        let gemini =
            gemini_headless_args(&factory, "implementer", &config, "next".into(), Some("s-1"));
        assert_eq!(gemini[1], "next");
        assert!(gemini
            .windows(2)
            .any(|w| w[0] == "--resume" && w[1] == "s-1"));

        let opencode = opencode_headless_args(
            &factory,
            "implementer",
            &config,
            "next".into(),
            Some("ses_1"),
        );
        assert_eq!(&opencode[..4], &["run", "--format", "json", "--standalone"]);
        assert!(opencode
            .windows(2)
            .any(|w| w[0] == "--session" && w[1] == "ses_1"));
        assert_eq!(opencode.last().map(String::as_str), Some("next"));
    }

    #[test]
    fn parses_codex_json() {
        let out = r#"{"type":"thread.started","thread_id":"t-1"}
{"type":"turn.started"}
{"type":"item.completed","item":{"id":"item_1","type":"command_execution","command":"ls"}}
{"type":"item.completed","item":{"id":"item_2","type":"agent_message","text":"{\"outputs\":\"ok\",\"next\":\"end\"}"}}
{"type":"turn.completed","usage":{"input_tokens":100,"cached_input_tokens":80,"output_tokens":7}}"#;
        let parsed = parse_codex_json(out).unwrap();
        assert_eq!(parsed.session_id.as_deref(), Some("t-1"));
        assert_eq!((parsed.tokens_in, parsed.tokens_out), (100, 7));
        assert_eq!(
            parse_stage_decision(&parsed.result_text).unwrap().next,
            "end"
        );
        assert!(parse_codex_json(r#"{"type":"turn.failed","error":{"message":"quota"}}"#).is_err());
    }

    #[test]
    fn parses_gemini_stream_json() {
        let out = r#"{"type":"init","timestamp":"t","session_id":"s-1","model":"m"}
{"type":"message","role":"user","content":"hi"}
{"type":"message","role":"assistant","content":"o","delta":true}
{"type":"message","role":"assistant","content":"k","delta":true}
{"type":"result","status":"success","stats":{"total_tokens":15,"input_tokens":10,"output_tokens":5}}"#;
        let parsed = parse_gemini_stream_json(out).unwrap();
        assert_eq!(parsed.session_id.as_deref(), Some("s-1"));
        assert_eq!(parsed.result_text, "ok");
        assert_eq!((parsed.tokens_in, parsed.tokens_out), (10, 5));
        assert!(parse_gemini_stream_json(
            r#"{"type":"result","status":"error","error":{"type":"x","message":"auth"}}"#
        )
        .is_err());
    }

    #[test]
    fn parses_opencode_json() {
        let out = r#"{"type":"step_start","timestamp":1,"sessionID":"ses_1","part":{}}
{"type":"text","timestamp":2,"sessionID":"ses_1","part":{"type":"text","text":"done"}}
{"type":"step_finish","timestamp":3,"sessionID":"ses_1","part":{"type":"step-finish","cost":0.01,"tokens":{"input":20,"output":4,"reasoning":1,"cache":{"read":5,"write":0}}}}
{"type":"step_finish","timestamp":4,"sessionID":"ses_1","part":{"type":"step-finish","cost":0.02,"tokens":{"input":30,"output":6}}}"#;
        let parsed = parse_opencode_json(out).unwrap();
        assert_eq!(parsed.session_id.as_deref(), Some("ses_1"));
        assert_eq!(parsed.result_text, "done");
        assert_eq!((parsed.tokens_in, parsed.tokens_out), (55, 11));
        assert!((parsed.cost_usd - 0.03).abs() < 1e-9);
        let err = r#"{"type":"error","sessionID":"ses_1","error":{"type":"provider.auth","message":"This API key has expired."}}"#;
        assert!(parse_opencode_json(err)
            .unwrap_err()
            .to_string()
            .contains("expired"));
    }

    #[test]
    fn slugify_branch_handles_punctuation_and_length() {
        assert_eq!(
            slugify_branch("Migrate Billing SQL -> Doctrine ORM!"),
            "migrate-billing-sql-doctrine-orm"
        );
        assert_eq!(slugify_branch("   ---   "), "task");
        assert_eq!(
            slugify_branch("Résoudre l'export à SAP"),
            "resoudre-l-export-a-sap"
        );
        assert_eq!(
            branch_source("Résous ce ticket https://trello.com/c/BIdGFVc6/429-redirections-changer-lexport-par-un-export-xlsx"),
            "429-redirections-changer-lexport-par-un-export-xlsx"
        );
        assert_eq!(
            branch_source("Fix https://trello.com/c/bidgfvc6 le tri"),
            "Fix le tri"
        );
        let long = slugify_branch(&"a".repeat(80));
        assert!(long.len() <= 48);
    }

    #[test]
    fn parse_stage_decision_supports_raw_fenced_and_prose() {
        let raw = r#"{"outputs":"done","next":"verify","reason":"tests green"}"#;
        let d = parse_stage_decision(raw).unwrap();
        assert_eq!(d.next, "verify");

        let fenced = "Here is the summary.\n```json\n{\"outputs\":\"ok\",\"next\":\"handoff\",\"reason\":\"clean\"}\n```\n";
        let d2 = parse_stage_decision(fenced).unwrap();
        assert_eq!(d2.next, "handoff");

        let prose = "All done! Final payload: {\"outputs\":\"ok\",\"next\":\"end\",\"reason\":\"complete\"} thanks.";
        let d3 = parse_stage_decision(prose).unwrap();
        assert_eq!(d3.next, "end");
    }

    #[test]
    fn parse_stream_json_extracts_cost_tokens_and_result() {
        let stream = r#"
{"type":"system","subtype":"init","session_id":"sess-1"}
{"type":"assistant","message":{"content":[{"type":"text","text":"Working..."}],"usage":{"input_tokens":50,"output_tokens":20}}}
{"type":"result","subtype":"success","is_error":false,"session_id":"sess-1","result":"{\"outputs\":\"ok\",\"next\":\"migrate\",\"reason\":\"done\"}","total_cost_usd":0.042,"usage":{"input_tokens":120,"cache_read_input_tokens":30,"output_tokens":45}}
"#;
        let parsed = parse_stream_json(stream).unwrap();
        assert_eq!(parsed.session_id.as_deref(), Some("sess-1"));
        assert!((parsed.cost_usd - 0.042).abs() < 1e-9);
        assert_eq!(parsed.tokens_in, 150);
        assert_eq!(parsed.tokens_out, 45);
        let d = parse_stage_decision(&parsed.result_text).unwrap();
        assert_eq!(d.next, "migrate");
    }

    #[test]
    fn detect_transcript_respects_claude_config_dir() {
        let dir = tempfile::tempdir().unwrap();
        let wt = Path::new("/tmp/acme/worktree-1");
        let slug = "-tmp-acme-worktree-1";
        let proj = dir.path().join("projects").join(slug);
        fs::create_dir_all(&proj).unwrap();
        let expected = proj.join("sess-42.jsonl");
        fs::write(&expected, "{}\n").unwrap();

        let env = vec![(
            "CLAUDE_CONFIG_DIR".to_string(),
            dir.path().to_string_lossy().to_string(),
        )];
        assert_eq!(detect_transcript_path(wt, "sess-42", &env), Some(expected));
    }

    #[test]
    fn parse_git_remote_meta_handles_ssh_https_and_nested_groups() {
        assert_eq!(
            parse_git_remote_meta("git@github.com:quentinRogeret34/factoria.git"),
            (Some("quentinRogeret34".into()), Some("github".into()))
        );
        assert_eq!(
            parse_git_remote_meta("https://gitlab.example.com/group/sub/repo.git"),
            (Some("group/sub".into()), Some("gitlab".into()))
        );
        assert_eq!(
            parse_git_remote_meta("git@projects.dunordausud.net:maeva/ai-assistant.git"),
            (Some("maeva".into()), None)
        );
    }

    #[test]
    fn generate_run_config_injects_ofs_mcp_servers() {
        let mut factory = crate::ofs::load_factory(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lamy"),
        )
        .unwrap();
        factory.mcp_servers.insert(
            "linear".to_string(),
            McpServerConfig {
                command: None,
                args: vec![],
                env: BTreeMap::new(),
                url: Some("https://mcp.linear.app/sse".to_string()),
                headers: BTreeMap::new(),
                extensions: BTreeMap::new(),
            },
        );
        let dir = tempfile::tempdir().unwrap();
        let cfg = generate_run_config(
            &factory,
            "run-mcp",
            "sess-1",
            Path::new("/bin/lfactory"),
            dir.path(),
        )
        .unwrap();
        let mcp: Value =
            serde_json::from_str(&fs::read_to_string(&cfg.mcp_config).unwrap()).unwrap();
        assert_eq!(
            mcp["mcpServers"]["linear"]["url"],
            "https://mcp.linear.app/sse"
        );
        assert!(mcp["mcpServers"]["lfactory"]["command"].is_string());
    }
}
