use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Type alias for preserved local-only `x-*` extensions.
pub type Extensions = BTreeMap<String, serde_yaml::Value>;

/// Extract only `x-*` keys from a flattened map of extra YAML fields,
/// silently ignoring all other unknown keys per OFS v0.1 rules.
pub fn extract_extensions(extra: BTreeMap<String, serde_yaml::Value>) -> Extensions {
    extra
        .into_iter()
        .filter(|(k, _)| k.starts_with("x-"))
        .collect()
}

/// Helper accepting either a single string or a sequence of strings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StringOrList {
    Single(String),
    List(Vec<String>),
}

impl StringOrList {
    pub fn as_vec(&self) -> Vec<&str> {
        match self {
            Self::Single(s) => vec![s.as_str()],
            Self::List(v) => v.iter().map(String::as_str).collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Self::Single(s) => s.trim().is_empty(),
            Self::List(v) => v.is_empty() || v.iter().all(|s| s.trim().is_empty()),
        }
    }
}

/// Stage prompt: either inline text or a file reference (`prompt: { file: "stages/foo.md" }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StagePrompt {
    Inline(String),
    File { file: String },
}

/// Scorer rubric label (OFS v0.1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScorerLabel {
    pub value: String,
    pub score: f64,
    #[serde(default)]
    pub description: Option<String>,
}

/// Benchmark starting repo ref (OFS v0.1): either `"host:owner/repo@sha"` or object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StartingRepoRef {
    Shorthand(String),
    Object {
        #[serde(rename = "codeForge", default)]
        code_forge: Option<String>,
        #[serde(default)]
        owner: Option<String>,
        repo: String,
        #[serde(rename = "ref")]
        git_ref: String,
    },
}

// ---------------------------------------------------------------------------
// Raw deserialization structs (capture unknown keys via #[serde(flatten)])
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RawFactoryConfig {
    #[serde(rename = "schemaVersion", alias = "version", default)]
    pub schema_version: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub repositories: Vec<RawRepositoryEntry>,
    #[serde(rename = "workerDefaults", alias = "defaults", default)]
    pub worker_defaults: Option<RawWorkerDefaults>,
    #[serde(rename = "scorerDefaults", default)]
    pub scorer_defaults: Option<RawScorerDefaults>,
    #[serde(default)]
    pub governance: Option<RawGovernanceConfig>,
    #[serde(default)]
    pub blueprint: Option<RawBlueprintConfig>,
    #[serde(rename = "x-blueprints", default)]
    pub x_blueprints: BTreeMap<String, RawBlueprintConfig>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum RawRepositoryEntry {
    Name(String),
    Object(RawRepositoryObject),
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RawRepositoryObject {
    pub name: String,
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(rename = "codeForge", default)]
    pub code_forge: Option<String>,
    #[serde(default)]
    pub deferred: Option<bool>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(rename = "defaultBranch", default)]
    pub default_branch: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RawWorkerDefaults {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub harness: Option<String>,
    #[serde(default)]
    pub permission_mode: Option<String>,
    #[serde(default)]
    pub allowed_tools: Option<Vec<String>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RawScorerDefaults {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(rename = "samplingRate", default)]
    pub sampling_rate: Option<f64>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RawGovernanceConfig {
    #[serde(default)]
    pub permission_mode: Option<String>,
    #[serde(default)]
    pub allowed_tools: Option<Vec<String>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RawBlueprintConfig {
    #[serde(default)]
    pub worker: Option<String>,
    #[serde(default)]
    pub start: Option<RawStartTransition>,
    #[serde(default)]
    pub stages: BTreeMap<String, RawStageConfig>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum RawStartTransition {
    Stage(String),
    Object { to: String },
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawStageConfig {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(rename = "displayName", default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub worker: Option<String>,
    #[serde(default)]
    pub inputs: Option<StringOrList>,
    #[serde(default)]
    pub prompt: Option<StagePrompt>,
    #[serde(default)]
    pub outputs: Option<StringOrList>,
    #[serde(default)]
    pub gates: BTreeMap<String, RawGateConfig>,
    #[serde(default)]
    pub to: Option<RawTransitions>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawGateConfig {
    #[serde(default)]
    pub when: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub outputs: Option<StringOrList>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum RawTransitions {
    Single(String),
    List(Vec<RawTransitionItem>),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum RawTransitionItem {
    Simple(String),
    Conditional {
        #[serde(alias = "to")]
        stage: String,
        #[serde(default)]
        when: Option<String>,
        #[serde(flatten)]
        extra: BTreeMap<String, serde_yaml::Value>,
    },
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawTargetsLocal {
    #[serde(default)]
    pub repositories: BTreeMap<String, String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawWorkerFrontmatter {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(rename = "workerRole", default)]
    pub worker_role: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub harness: Option<String>,
    #[serde(rename = "spawnableBy", default)]
    pub spawnable_by: Option<Vec<String>>,
    #[serde(rename = "requiredRepos", default)]
    pub required_repos: Option<Vec<String>>,
    #[serde(default)]
    pub permission_mode: Option<String>,
    #[serde(default)]
    pub allowed_tools: Option<Vec<String>>,
    #[serde(default)]
    pub tools: Option<Vec<String>>,
    #[serde(default)]
    pub skills: Option<Vec<String>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawSkillFrontmatter {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawScorerFrontmatter {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub labels: Option<Vec<ScorerLabel>>,
    #[serde(rename = "passingScore", default)]
    pub passing_score: Option<f64>,
    #[serde(default)]
    pub workers: Option<Vec<String>>,
    #[serde(default)]
    pub stages: Option<Vec<String>>,
    #[serde(rename = "scopeMode", default)]
    pub scope_mode: Option<String>,
    #[serde(rename = "samplingRate", default)]
    pub sampling_rate: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(rename = "x-command", default)]
    pub x_command: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawBenchmarkSuite {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub worker: Option<String>,
    #[serde(default)]
    pub stage: Option<String>,
    #[serde(rename = "scopeMode", default)]
    pub scope_mode: Option<String>,
    #[serde(default)]
    pub scorers: Option<Vec<String>>,
    #[serde(default)]
    pub tasks: Option<Vec<String>>,
    #[serde(rename = "x-gate-policy", default)]
    pub x_gate_policy: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawBenchmarkTask {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub repository: Option<String>,
    #[serde(default)]
    pub base_sha: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(rename = "successCriteria", default)]
    pub success_criteria: Option<StringOrList>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(rename = "startingRepoRefs", default)]
    pub starting_repo_refs: Option<Vec<StartingRepoRef>>,
    #[serde(default)]
    pub reference_ref: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

// ---------------------------------------------------------------------------
// Public domain types (unknown keys dropped, `x-*` preserved)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct Factory {
    pub root: PathBuf,
    pub name: String,
    pub schema_version: String,
    pub description: Option<String>,
    pub repositories: Vec<RepositoryConfig>,
    pub targets: Option<TargetsLocal>,
    pub worker_defaults: Option<WorkerDefaults>,
    pub scorer_defaults: Option<ScorerDefaults>,
    pub governance: Option<GovernanceConfig>,
    pub blueprint: Option<BlueprintConfig>,
    /// Extra blueprints from `x-blueprints`, keyed by name. `blueprint` is the default one.
    pub blueprints: BTreeMap<String, BlueprintConfig>,
    pub workers: BTreeMap<String, WorkerDoc>,
    pub skills: BTreeMap<String, SkillDoc>,
    pub scorers: BTreeMap<String, ScorerDoc>,
    pub benchmarks: BTreeMap<String, BenchmarkSuite>,
    pub extensions: Extensions,
}

pub const DEFAULT_BLUEPRINT: &str = "default";

/// What happens to the worktree once a run ends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WorktreeCleanup {
    #[default]
    Keep,
    Remove,
    RemoveIfClean,
}

impl WorktreeCleanup {
    pub const ALL: [Self; 3] = [Self::Keep, Self::Remove, Self::RemoveIfClean];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Keep => "keep",
            Self::Remove => "remove",
            Self::RemoveIfClean => "remove-if-clean",
        }
    }
}

/// End-of-run steps, from `x-run` in factory.yaml or chosen when launching a run.
/// The default keeps everything as the run left it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RunEndPolicy {
    /// Commit what the run left uncommitted on its branch.
    pub commit: bool,
    /// Push the branch to `origin`.
    pub push: bool,
    /// Open a pull request (GitHub) or merge request (GitLab); implies `push`.
    pub pr: bool,
    pub cleanup: WorktreeCleanup,
}

impl RunEndPolicy {
    pub fn from_yaml(value: &serde_yaml::Value) -> Result<Self, String> {
        let map = value
            .as_mapping()
            .ok_or_else(|| "x-run must be a mapping".to_string())?;
        let mut policy = Self::default();
        for (key, val) in map {
            let key = key.as_str().unwrap_or_default();
            let flag = || {
                val.as_bool()
                    .ok_or_else(|| format!("x-run.{key} must be true or false"))
            };
            match key {
                "commit" => policy.commit = flag()?,
                "push" => policy.push = flag()?,
                "pr" => policy.pr = flag()?,
                "cleanup" => {
                    let raw = val.as_str().unwrap_or_default();
                    policy.cleanup = WorktreeCleanup::ALL
                        .into_iter()
                        .find(|c| c.as_str() == raw)
                        .ok_or_else(|| {
                            format!(
                                "x-run.cleanup must be keep, remove or remove-if-clean, not '{raw}'"
                            )
                        })?;
                }
                other => return Err(format!("unknown key x-run.{other}")),
            }
        }
        Ok(policy)
    }

    pub fn is_noop(&self) -> bool {
        *self == Self::default()
    }
}

impl Factory {
    /// Selectable blueprint names, the default one first.
    pub fn blueprint_names(&self) -> Vec<String> {
        self.blueprint
            .as_ref()
            .map(|_| DEFAULT_BLUEPRINT.to_string())
            .into_iter()
            .chain(self.blueprints.keys().cloned())
            .collect()
    }

    pub fn blueprint_named(&self, name: Option<&str>) -> Option<&BlueprintConfig> {
        match name {
            None | Some(DEFAULT_BLUEPRINT) => self.blueprint.as_ref(),
            Some(n) => self.blueprints.get(n),
        }
    }

    /// Copy of the factory whose `blueprint` is the named one, so the runtime keeps reading `blueprint`.
    pub fn with_blueprint(&self, name: Option<&str>) -> Result<Factory, String> {
        let bp = self.blueprint_named(name).cloned().ok_or_else(|| {
            format!(
                "factory '{}' has no blueprint '{}'",
                self.name,
                name.unwrap_or(DEFAULT_BLUEPRINT)
            )
        })?;
        let mut f = self.clone();
        f.blueprint = Some(bp);
        Ok(f)
    }

    /// Optional client/tenant label declared via `x-client` in `factory.yaml`.
    pub fn client(&self) -> Option<&str> {
        self.extensions
            .get("x-client")
            .and_then(serde_yaml::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// Optional default launch profile declared via `x-profile` in `factory.yaml`.
    pub fn default_profile(&self) -> Option<&str> {
        self.extensions
            .get("x-profile")
            .and_then(serde_yaml::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// What to do with a run's worktree and branch once it ends, from `x-run`.
    /// `Ok(None)` when the factory leaves it to the person launching the run.
    pub fn run_end_policy(&self) -> Result<Option<RunEndPolicy>, String> {
        self.extensions
            .get("x-run")
            .map(RunEndPolicy::from_yaml)
            .transpose()
    }

    /// Optional per-run USD budget cap from `workerDefaults.x-budget-usd` or top-level `x-budget-usd`.
    pub fn budget_usd(&self) -> Option<f64> {
        self.worker_defaults
            .as_ref()
            .and_then(|d| d.extensions.get("x-budget-usd"))
            .or_else(|| self.extensions.get("x-budget-usd"))
            .and_then(serde_yaml::Value::as_f64)
            .filter(|v| *v > 0.0)
    }

    /// Configurable branch prefixes from `x-branch.kinds` (falls back to `["feat", "fix", "chore"]`).
    pub fn branch_kinds(&self) -> Vec<String> {
        let custom: Vec<String> = self
            .extensions
            .get("x-branch")
            .and_then(|v| v.get("kinds"))
            .and_then(serde_yaml::Value::as_sequence)
            .map(|seq| {
                seq.iter()
                    .filter_map(serde_yaml::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        if custom.is_empty() {
            vec!["feat".into(), "fix".into(), "chore".into()]
        } else {
            custom
        }
    }

    /// Selectable repository names declared in `factory.yaml` (or mapped in `targets.local.yaml`).
    pub fn repo_names(&self) -> Vec<&str> {
        if !self.repositories.is_empty() {
            return self.repositories.iter().map(|r| r.name.as_str()).collect();
        }
        self.targets
            .as_ref()
            .map(|t| t.repositories.keys().map(String::as_str).collect())
            .unwrap_or_default()
    }

    /// Default git branch for `repo` (or the first declared repository when `None`).
    pub fn repo_default_branch(&self, repo: Option<&str>) -> Option<&str> {
        let target = match repo.map(str::trim).filter(|s| !s.is_empty()) {
            Some(name) => self.repositories.iter().find(|r| r.name == name),
            None => self.repositories.first(),
        };
        target.and_then(|r| r.default_branch.as_deref())
    }

    /// Resolve a repository name (or the primary repository when `None`) to `(repo_name, local_path)`.
    pub fn resolve_repo_path(&self, repo: Option<&str>) -> Result<(String, PathBuf), String> {
        let targets = self.targets.as_ref().ok_or_else(|| {
            format!(
                "factory '{}' is missing targets.local.yaml to map repositories to local paths",
                self.name
            )
        })?;
        if let Some(requested) = repo.map(str::trim).filter(|s| !s.is_empty()) {
            let path = targets.repositories.get(requested).ok_or_else(|| {
                format!(
                    "repository '{}' is not mapped in targets.local.yaml for factory '{}'",
                    requested, self.name
                )
            })?;
            return Ok((requested.to_string(), path.clone()));
        }
        for r in &self.repositories {
            if let Some(path) = targets.repositories.get(&r.name) {
                return Ok((r.name.clone(), path.clone()));
            }
        }
        targets
            .repositories
            .iter()
            .next()
            .map(|(k, v)| (k.clone(), v.clone()))
            .ok_or_else(|| {
                format!(
                    "targets.local.yaml for factory '{}' has no repository mappings",
                    self.name
                )
            })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RepositoryConfig {
    pub name: String,
    pub owner: Option<String>,
    pub code_forge: Option<String>,
    pub deferred: Option<bool>,
    pub url: Option<String>,
    pub default_branch: Option<String>,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, Serialize)]
pub struct TargetsLocal {
    pub repositories: BTreeMap<String, PathBuf>,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkerDefaults {
    pub model: Option<String>,
    pub harness: Option<String>,
    pub permission_mode: Option<String>,
    pub allowed_tools: Option<Vec<String>>,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScorerDefaults {
    pub model: Option<String>,
    pub sampling_rate: Option<f64>,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, Serialize)]
pub struct GovernanceConfig {
    pub permission_mode: Option<String>,
    pub allowed_tools: Option<Vec<String>>,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, Serialize)]
pub struct BlueprintConfig {
    pub worker: Option<String>,
    pub start: Option<String>,
    pub stages: BTreeMap<String, StageConfig>,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, Serialize)]
pub struct StageConfig {
    pub name: String,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub source_file: PathBuf,
    pub worker: Option<String>,
    pub inputs: Option<StringOrList>,
    pub prompt: Option<String>,
    pub prompt_file: Option<PathBuf>,
    pub outputs: Option<StringOrList>,
    pub gates: BTreeMap<String, GateConfig>,
    pub transitions: Vec<Transition>,
    pub extensions: Extensions,
}

impl StageConfig {
    /// `x-model` on the stage: wins over the worker and factory models, not over the launch profile's.
    pub fn model(&self) -> Option<&str> {
        self.extensions
            .get("x-model")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|m| !m.is_empty())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct GateConfig {
    pub name: String,
    pub when: Option<String>,
    pub prompt: Option<String>,
    pub outputs: Option<StringOrList>,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Transition {
    pub stage: String,
    pub when: Option<String>,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkerDoc {
    pub name: String,
    pub worker_role: Option<String>,
    pub source_file: PathBuf,
    pub description: Option<String>,
    pub model: Option<String>,
    pub harness: Option<String>,
    pub spawnable_by: Option<Vec<String>>,
    pub required_repos: Vec<String>,
    pub permission_mode: Option<String>,
    pub allowed_tools: Option<Vec<String>>,
    pub tools: Option<Vec<String>>,
    pub declared_skills: Vec<String>,
    pub skills: BTreeMap<String, SkillDoc>,
    pub prompt: String,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, Serialize)]
pub struct SkillDoc {
    pub name: String,
    pub source_file: PathBuf,
    pub description: Option<String>,
    pub body: String,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScorerDoc {
    pub slug: String,
    pub name: String,
    pub source_file: PathBuf,
    pub description: Option<String>,
    pub labels: Option<Vec<ScorerLabel>>,
    pub passing_score: Option<f64>,
    pub workers: Option<Vec<String>>,
    pub stages: Option<Vec<String>>,
    pub scope_mode: Option<String>,
    pub sampling_rate: Option<f64>,
    pub max: Option<f64>,
    pub model: Option<String>,
    pub x_command: Option<String>,
    pub prompt: String,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, Serialize)]
pub struct BenchmarkSuite {
    pub slug: String,
    pub name: String,
    pub source_file: PathBuf,
    pub description: Option<String>,
    pub worker: Option<String>,
    pub stage: Option<String>,
    pub scope_mode: Option<String>,
    pub scorers: Option<Vec<String>>,
    pub x_gate_policy: Option<String>,
    pub tasks: BTreeMap<String, BenchmarkTask>,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, Serialize)]
pub struct BenchmarkTask {
    pub slug: String,
    pub name: String,
    pub title: Option<String>,
    pub source_file: PathBuf,
    pub repository: Option<String>,
    pub base_sha: Option<String>,
    pub prompt: String,
    pub success_criteria: Option<StringOrList>,
    pub tags: Vec<String>,
    pub starting_repo_refs: Vec<StartingRepoRef>,
    pub reference_ref: Option<String>,
    pub extensions: Extensions,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_end_policy_reads_x_run_and_rejects_unknown_values() {
        let yaml: serde_yaml::Value =
            serde_yaml::from_str("commit: true\npr: true\ncleanup: remove-if-clean").unwrap();
        assert_eq!(
            RunEndPolicy::from_yaml(&yaml).unwrap(),
            RunEndPolicy {
                commit: true,
                push: false,
                pr: true,
                cleanup: WorktreeCleanup::RemoveIfClean,
            }
        );
        let bad: serde_yaml::Value = serde_yaml::from_str("cleanup: later").unwrap();
        assert!(RunEndPolicy::from_yaml(&bad)
            .unwrap_err()
            .contains("x-run.cleanup"));
        let unknown: serde_yaml::Value = serde_yaml::from_str("merge: true").unwrap();
        assert!(RunEndPolicy::from_yaml(&unknown).is_err());
    }
}
