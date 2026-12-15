use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Deserializer, Serialize};

/// Type alias for preserved local-only `x-*` extensions.
pub type Extensions = BTreeMap<String, serde_yaml::Value>;

/// Extract only `x-*` keys from a flattened map of extra YAML fields.
pub fn extract_extensions(extra: BTreeMap<String, serde_yaml::Value>) -> Extensions {
    extra
        .into_iter()
        .filter(|(k, _)| k.starts_with("x-"))
        .collect()
}

/// Deserializer helper that distinguishes omitted fields (`None`) from explicit YAML `null` (`Some(None)`).
fn deserialize_explicit_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// Scorer rubric label (OFS v0.1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScorerLabel {
    pub value: String,
    pub score: f64,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub extensions: Extensions,
}

/// Benchmark starting repo ref (OFS v0.1): either `"<host>:<owner>/<repo>@<40-hex>"`
/// or `{ codeForge, owner, repo, ref }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StartingRepoRef {
    Shorthand(String),
    Object {
        #[serde(rename = "codeForge")]
        code_forge: String,
        owner: String,
        repo: String,
        #[serde(rename = "ref")]
        git_ref: String,
    },
}

/// MCP server definition (OFS v0.1 `common.schema.json#/$defs/mcpServerEntry`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerConfig {
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub url: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub extensions: Extensions,
}

/// Outbound network egress policy (OFS v0.1 `common.schema.json#/$defs/networkPolicy`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkPolicy {
    pub allowed_hosts: Vec<String>,
    pub denied_hosts: Vec<String>,
    pub extensions: Extensions,
}

/// Cloud provider identity federation (OFS v0.1 `factory.schema.json#/$defs/cloudProviders`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudProviders {
    pub gcp: Option<GcpProvider>,
    pub aws: Option<AwsProvider>,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GcpProvider {
    pub project_number: String,
    pub service_account_email: Option<String>,
    pub workload_identity_federation_pool_id: String,
    pub workload_identity_federation_provider_id: String,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AwsProvider {
    pub role_arn: String,
    pub extensions: Extensions,
}

/// External integration provider attached to a factory (`factory.schema.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrationConfig {
    pub integration_type: String,
    pub extensions: Extensions,
}

/// Harness credentials configuration (OFS v0.1 `common.schema.json#/$defs/harnessAuth`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessAuth {
    pub source: String,
    pub secret_name: Option<String>,
    pub extensions: Extensions,
}

/// Explicit harness configuration (OFS v0.1 `harnessDefault` / `harnessOverride`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessConfig {
    pub harness_type: Option<String>,
    pub model: Option<String>,
    /// `Some(None)` means explicitly cleared via `null` or `""`.
    pub reasoning_level: Option<Option<String>>,
    /// `Some(None)` means explicitly cleared via `null`.
    pub auth: Option<Option<HarnessAuth>>,
    pub extensions: Extensions,
}

/// Repository reference in `requiredRepos` (`common.schema.json#/$defs/requiredRepos`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequiredRepo {
    pub owner: String,
    pub name: String,
    pub code_forge: Option<String>,
    pub extensions: Extensions,
}

/// Optional overrides for the built-in benchmark correctness scorer (`benchmark-suite.schema.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorrectnessScorerConfig {
    pub runner: Option<String>,
    pub model: Option<String>,
    pub extensions: Extensions,
}

/// Per-worker override inside a benchmark suite configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BenchmarkWorkerOverride {
    pub worker: String,
    pub model: Option<String>,
    pub harness: Option<HarnessConfig>,
    pub extensions: Extensions,
}

/// Named model/harness comparison variant inside `benchmarks/<suite>/suite.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BenchmarkConfiguration {
    pub name: String,
    pub workers: Vec<BenchmarkWorkerOverride>,
    pub extensions: Extensions,
}

// ---------------------------------------------------------------------------
// Raw deserialization structs (capture extra keys via #[serde(flatten)] for strict OFS validation)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RawFactoryConfig {
    #[serde(rename = "schemaVersion", default)]
    pub schema_version: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(rename = "codeForges", default)]
    pub code_forges: Option<Vec<String>>,
    #[serde(default)]
    pub repositories: Option<Vec<RawRepositoryObject>>,
    #[serde(default)]
    pub secrets: Option<Vec<String>>,
    #[serde(rename = "mcpServers", default)]
    pub mcp_servers: Option<BTreeMap<String, RawMcpServerEntry>>,
    #[serde(rename = "networkPolicy", default)]
    pub network_policy: Option<RawNetworkPolicy>,
    #[serde(rename = "cloudProviders", default)]
    pub cloud_providers: Option<RawCloudProviders>,
    #[serde(default)]
    pub integrations: Option<Vec<RawIntegrationConfig>>,
    #[serde(rename = "workerDefaults", default)]
    pub worker_defaults: Option<RawWorkerDefaults>,
    #[serde(rename = "scorerDefaults", default)]
    pub scorer_defaults: Option<RawScorerDefaults>,
    #[serde(default)]
    pub blueprint: Option<RawBlueprintConfig>,
    #[serde(rename = "x-blueprints", default)]
    pub x_blueprints: BTreeMap<String, RawBlueprintConfig>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RawRepositoryObject {
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(rename = "codeForge", default)]
    pub code_forge: Option<String>,
    #[serde(default)]
    pub deferred: Option<bool>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawMcpServerEntry {
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Option<Vec<String>>,
    #[serde(default)]
    pub env: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub headers: Option<BTreeMap<String, String>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawNetworkPolicy {
    #[serde(rename = "allowedHosts", default)]
    pub allowed_hosts: Option<Vec<String>>,
    #[serde(rename = "deniedHosts", default)]
    pub denied_hosts: Option<Vec<String>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawCloudProviders {
    #[serde(default)]
    pub gcp: Option<RawGcpProvider>,
    #[serde(default)]
    pub aws: Option<RawAwsProvider>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawGcpProvider {
    #[serde(rename = "projectNumber", default)]
    pub project_number: Option<String>,
    #[serde(rename = "serviceAccountEmail", default)]
    pub service_account_email: Option<String>,
    #[serde(rename = "workloadIdentityFederationPoolId", default)]
    pub workload_identity_federation_pool_id: Option<String>,
    #[serde(rename = "workloadIdentityFederationProviderId", default)]
    pub workload_identity_federation_provider_id: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawAwsProvider {
    #[serde(rename = "roleArn", default)]
    pub role_arn: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawIntegrationConfig {
    #[serde(rename = "type", default)]
    pub integration_type: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawHarnessAuth {
    #[serde(default)]
    pub source: Option<String>,
    #[serde(rename = "secretName", default)]
    pub secret_name: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawHarnessConfig {
    #[serde(
        rename = "type",
        default,
        deserialize_with = "deserialize_explicit_option"
    )]
    pub harness_type: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_explicit_option")]
    pub model: Option<Option<String>>,
    #[serde(
        rename = "reasoningLevel",
        default,
        deserialize_with = "deserialize_explicit_option"
    )]
    pub reasoning_level: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_explicit_option")]
    pub auth: Option<Option<RawHarnessAuth>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawRequiredRepo {
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(rename = "codeForge", default)]
    pub code_forge: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawWorkerDefaults {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub harness: Option<RawHarnessConfig>,
    #[serde(default)]
    pub runner: Option<String>,
    #[serde(default)]
    pub secrets: Option<Vec<String>>,
    #[serde(rename = "mcpServers", default)]
    pub mcp_servers: Option<BTreeMap<String, RawMcpServerEntry>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawScorerDefaults {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub runner: Option<String>,
    #[serde(default)]
    pub secrets: Option<Vec<String>>,
    #[serde(rename = "mcpServers", default)]
    pub mcp_servers: Option<BTreeMap<String, RawMcpServerEntry>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawBlueprintConfig {
    #[serde(default)]
    pub worker: Option<String>,
    #[serde(default)]
    pub start: Option<RawStartConfig>,
    #[serde(default)]
    pub stages: BTreeMap<String, RawStageConfig>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawStartConfig {
    #[serde(default)]
    pub to: Option<RawTransitions>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum RawStagePrompt {
    Inline(String),
    File {
        file: String,
        #[serde(flatten)]
        extra: BTreeMap<String, serde_yaml::Value>,
    },
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawStageConfig {
    #[serde(rename = "displayName", default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub worker: Option<String>,
    #[serde(default)]
    pub inputs: Option<String>,
    #[serde(default)]
    pub outputs: Option<String>,
    #[serde(default)]
    pub prompt: Option<RawStagePrompt>,
    #[serde(default)]
    pub gates: Option<BTreeMap<String, RawGateConfig>>,
    #[serde(default)]
    pub to: Option<RawTransitions>,
    #[serde(default)]
    pub start: Option<RawStartConfig>,
    #[serde(default)]
    pub stages: Option<BTreeMap<String, RawStageConfig>>,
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
    pub outputs: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum RawTransitions {
    Single(String),
    List(Vec<RawTransitionEdge>),
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawTransitionEdge {
    #[serde(default)]
    pub stage: Option<String>,
    #[serde(default)]
    pub when: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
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
    pub description: Option<String>,
    #[serde(rename = "workerRole", default)]
    pub worker_role: Option<String>,
    #[serde(rename = "spawnableBy", default)]
    pub spawnable_by: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_explicit_option")]
    pub model: Option<Option<String>>,
    #[serde(default)]
    pub harness: Option<RawHarnessConfig>,
    #[serde(default)]
    pub runner: Option<String>,
    #[serde(default)]
    pub secrets: Option<Vec<String>>,
    #[serde(rename = "mcpServers", default)]
    pub mcp_servers: Option<BTreeMap<String, RawMcpServerEntry>>,
    #[serde(rename = "requiredRepos", default)]
    pub required_repos: Option<Vec<RawRequiredRepo>>,
    #[serde(rename = "networkPolicy", default)]
    pub network_policy: Option<RawNetworkPolicy>,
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
pub(crate) struct RawScorerLabel {
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub score: Option<f64>,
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
    pub workers: Option<Vec<String>>,
    #[serde(default)]
    pub stages: Option<Vec<String>>,
    #[serde(rename = "scopeMode", default)]
    pub scope_mode: Option<String>,
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default)]
    pub labels: Option<Vec<RawScorerLabel>>,
    #[serde(rename = "passingScore", default)]
    pub passing_score: Option<f64>,
    #[serde(rename = "samplingRate", default)]
    pub sampling_rate: Option<f64>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub runner: Option<String>,
    #[serde(default)]
    pub secrets: Option<Vec<String>>,
    #[serde(rename = "mcpServers", default)]
    pub mcp_servers: Option<BTreeMap<String, RawMcpServerEntry>>,
    #[serde(rename = "x-command", default)]
    pub x_command: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawCorrectnessScorer {
    #[serde(default)]
    pub runner: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawBenchmarkWorkerOverride {
    #[serde(default)]
    pub worker: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub harness: Option<RawHarnessConfig>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawBenchmarkConfiguration {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub workers: Option<Vec<RawBenchmarkWorkerOverride>>,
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
    #[serde(rename = "correctnessScorer", default)]
    pub correctness_scorer: Option<RawCorrectnessScorer>,
    #[serde(default)]
    pub configurations: Option<Vec<RawBenchmarkConfiguration>>,
    #[serde(default)]
    pub tasks: Option<Vec<String>>,
    #[serde(rename = "x-scorers", default)]
    pub x_scorers: Option<Vec<String>>,
    #[serde(rename = "x-gate-policy", default)]
    pub x_gate_policy: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum RawStartingRepoRef {
    Shorthand(String),
    Object {
        #[serde(rename = "codeForge", default)]
        code_forge: Option<String>,
        #[serde(default)]
        owner: Option<String>,
        #[serde(default)]
        repo: Option<String>,
        #[serde(rename = "ref", default)]
        git_ref: Option<String>,
        #[serde(flatten)]
        extra: BTreeMap<String, serde_yaml::Value>,
    },
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawBenchmarkTask {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(rename = "successCriteria", default)]
    pub success_criteria: Option<String>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(rename = "startingRepoRefs", default)]
    pub starting_repo_refs: Option<Vec<RawStartingRepoRef>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawInlineSchedule {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub cron: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawAutomationTrigger {
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub event: Option<String>,
    #[serde(default)]
    pub filter: Option<serde_yaml::Mapping>,
    #[serde(default)]
    pub schedule: Option<RawInlineSchedule>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawAutomationFrontmatter {
    #[serde(rename = "displayName", default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub worker: Option<String>,
    #[serde(default)]
    pub stage: Option<String>,
    #[serde(default, deserialize_with = "deserialize_explicit_option")]
    pub model: Option<Option<String>>,
    #[serde(default)]
    pub harness: Option<RawHarnessConfig>,
    #[serde(default)]
    pub runner: Option<String>,
    #[serde(default)]
    pub secrets: Option<Vec<String>>,
    #[serde(rename = "mcpServers", default)]
    pub mcp_servers: Option<BTreeMap<String, RawMcpServerEntry>>,
    #[serde(rename = "requiredRepos", default)]
    pub required_repos: Option<Vec<RawRequiredRepo>>,
    #[serde(default)]
    pub triggers: Option<Vec<RawAutomationTrigger>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawRunnerInstanceShape {
    #[serde(default)]
    pub vcpus: Option<i64>,
    #[serde(rename = "memoryGb", default)]
    pub memory_gb: Option<i64>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawRunnerCapabilities {
    #[serde(rename = "computerUse", default)]
    pub computer_use: Option<bool>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawRunnerLinuxPlatform {
    #[serde(rename = "dockerImage", default)]
    pub docker_image: Option<String>,
    #[serde(rename = "registryCredentialSecretName", default)]
    pub registry_credential_secret_name: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawRunnerMacPlatform {
    #[serde(default)]
    pub version: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawRunnerPlatform {
    #[serde(default)]
    pub os: Option<String>,
    #[serde(default)]
    pub arch: Option<String>,
    #[serde(default)]
    pub linux: Option<RawRunnerLinuxPlatform>,
    #[serde(default)]
    pub mac: Option<RawRunnerMacPlatform>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawRunnerConfig {
    #[serde(default)]
    pub description: Option<String>,
    #[serde(rename = "setupCommands", default)]
    pub setup_commands: Option<Vec<Option<String>>>,
    #[serde(rename = "instanceShape", default)]
    pub instance_shape: Option<RawRunnerInstanceShape>,
    #[serde(default)]
    pub capabilities: Option<RawRunnerCapabilities>,
    #[serde(default)]
    pub platform: Option<RawRunnerPlatform>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RawWebhookConfig {
    #[serde(rename = "authMode", default)]
    pub auth_mode: Option<String>,
    #[serde(rename = "signatureScheme", default)]
    pub signature_scheme: Option<String>,
    #[serde(rename = "secretName", default)]
    pub secret_name: Option<String>,
    #[serde(rename = "deliveryIdHeader", default)]
    pub delivery_id_header: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

// ---------------------------------------------------------------------------
// Public domain types (strict OFS v0.1 core + `x-*` extensions preserved)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct Factory {
    pub root: PathBuf,
    pub name: String,
    pub schema_version: String,
    pub description: Option<String>,
    pub code_forges: Vec<String>,
    pub repositories: Vec<RepositoryConfig>,
    pub targets: Option<TargetsLocal>,
    pub secrets: Vec<String>,
    pub mcp_servers: BTreeMap<String, McpServerConfig>,
    pub network_policy: Option<NetworkPolicy>,
    pub cloud_providers: Option<CloudProviders>,
    pub integrations: Vec<IntegrationConfig>,
    pub worker_defaults: Option<WorkerDefaults>,
    pub scorer_defaults: Option<ScorerDefaults>,
    pub blueprint: Option<BlueprintConfig>,
    /// Extra blueprints from `x-blueprints`, keyed by name. `blueprint` is the default one.
    pub blueprints: BTreeMap<String, BlueprintConfig>,
    pub workers: BTreeMap<String, WorkerDoc>,
    pub skills: BTreeMap<String, SkillDoc>,
    pub scorers: BTreeMap<String, ScorerDoc>,
    pub benchmarks: BTreeMap<String, BenchmarkSuite>,
    pub automations: BTreeMap<String, AutomationDoc>,
    pub runners: BTreeMap<String, RunnerDoc>,
    pub webhooks: BTreeMap<String, WebhookDoc>,
    pub extensions: Extensions,
}

pub const DEFAULT_BLUEPRINT: &str = "default";

/// A five-field cron expression (minute hour day-of-month month day-of-week),
/// with `*`, lists, ranges and steps, plus `@hourly`, `@daily`, `@weekly` and `@monthly`.
/// When both day fields are restricted a day matches either, as in Vixie cron.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronExpr {
    minutes: Vec<bool>,
    hours: Vec<bool>,
    days: Vec<bool>,
    months: Vec<bool>,
    weekdays: Vec<bool>,
    any_day: bool,
    any_weekday: bool,
}

impl CronExpr {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let expanded = match raw.trim() {
            "@hourly" => "0 * * * *",
            "@daily" | "@midnight" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            "@yearly" | "@annually" => "0 0 1 1 *",
            other => other,
        };
        let fields: Vec<&str> = expanded.split_whitespace().collect();
        if fields.len() != 5 {
            return Err(format!(
                "cron '{raw}' needs 5 fields: minute hour day-of-month month day-of-week"
            ));
        }
        let mut weekdays = parse_cron_field(fields[4], 0, 7)
            .map_err(|e| format!("cron '{raw}': day-of-week {e}"))?;
        if weekdays[7] {
            weekdays[0] = true;
        }
        weekdays.truncate(7);
        let expr = Self {
            minutes: parse_cron_field(fields[0], 0, 59)
                .map_err(|e| format!("cron '{raw}': minute {e}"))?,
            hours: parse_cron_field(fields[1], 0, 23)
                .map_err(|e| format!("cron '{raw}': hour {e}"))?,
            days: parse_cron_field(fields[2], 1, 31)
                .map_err(|e| format!("cron '{raw}': day-of-month {e}"))?,
            months: parse_cron_field(fields[3], 1, 12)
                .map_err(|e| format!("cron '{raw}': month {e}"))?,
            weekdays,
            any_day: fields[2] == "*",
            any_weekday: fields[4] == "*",
        };
        if !expr.any_day && expr.any_weekday {
            let possible = (1..=12usize).any(|m| {
                let max_day = match m {
                    2 => 29,
                    4 | 6 | 9 | 11 => 30,
                    _ => 31,
                };
                expr.months[m] && (1..=max_day).any(|d| expr.days[d])
            });
            if !possible {
                return Err(format!(
                    "cron '{raw}': no calendar date matches that day and month"
                ));
            }
        }
        Ok(expr)
    }

    fn day_matches(&self, date: chrono::NaiveDate) -> bool {
        use chrono::Datelike;
        let day = self.days[date.day() as usize];
        let weekday = self.weekdays[date.weekday().num_days_from_sunday() as usize];
        match (self.any_day, self.any_weekday) {
            (true, true) => true,
            (true, false) => weekday,
            (false, true) => day,
            (false, false) => day || weekday,
        }
    }

    pub fn matches(&self, t: &chrono::NaiveDateTime) -> bool {
        use chrono::{Datelike, Timelike};
        self.minutes[t.minute() as usize]
            && self.hours[t.hour() as usize]
            && self.months[t.month() as usize]
            && self.day_matches(t.date())
    }

    /// The first matching minute strictly after `after`, jumping by month/day/hour/minute.
    pub fn next_after(&self, after: &chrono::NaiveDateTime) -> Option<chrono::NaiveDateTime> {
        use chrono::{Datelike, NaiveDate, Timelike};
        let mut dt = after.with_second(0)?.with_nanosecond(0)? + chrono::Duration::minutes(1);
        let limit_year = dt.year() + 8;
        while dt.year() <= limit_year {
            if !self.months[dt.month() as usize] {
                let (year, month) = if dt.month() == 12 {
                    (dt.year() + 1, 1)
                } else {
                    (dt.year(), dt.month() + 1)
                };
                dt = NaiveDate::from_ymd_opt(year, month, 1)?.and_hms_opt(0, 0, 0)?;
                continue;
            }
            if !self.day_matches(dt.date()) {
                dt = (dt.date() + chrono::Duration::days(1)).and_hms_opt(0, 0, 0)?;
                continue;
            }
            if !self.hours[dt.hour() as usize] {
                if let Some(h) = ((dt.hour() as usize + 1)..24).find(|&h| self.hours[h]) {
                    dt = dt.date().and_hms_opt(h as u32, 0, 0)?;
                } else {
                    dt = (dt.date() + chrono::Duration::days(1)).and_hms_opt(0, 0, 0)?;
                }
                continue;
            }
            if !self.minutes[dt.minute() as usize] {
                if let Some(m) = ((dt.minute() as usize + 1)..60).find(|&m| self.minutes[m]) {
                    dt = dt.date().and_hms_opt(dt.hour(), m as u32, 0)?;
                } else {
                    dt = dt.with_minute(0)? + chrono::Duration::hours(1);
                }
                continue;
            }
            return Some(dt);
        }
        None
    }
}

/// One cron field as a table indexed by value (`max + 1` entries, the ones below `min` unused).
fn parse_cron_field(field: &str, min: u32, max: u32) -> Result<Vec<bool>, String> {
    let mut set = vec![false; max as usize + 1];
    for part in field.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, s)) => (
                r,
                s.parse::<u32>()
                    .ok()
                    .filter(|s| *s > 0)
                    .ok_or_else(|| format!("has a bad step in '{part}'"))?,
            ),
            None => (part, 1),
        };
        let num = |v: &str| {
            v.parse::<u32>()
                .ok()
                .filter(|n| (min..=max).contains(n))
                .ok_or_else(|| format!("'{v}' is not between {min} and {max}"))
        };
        let (lo, hi) = match range {
            "*" => (min, max),
            r => match r.split_once('-') {
                Some((a, b)) => (num(a)?, num(b)?),
                None if part.contains('/') => (num(r)?, max),
                None => (num(r)?, num(r)?),
            },
        };
        if lo > hi {
            return Err(format!("range '{range}' is reversed"));
        }
        for v in (lo..=hi).step_by(step as usize) {
            set[v as usize] = true;
        }
    }
    Ok(set)
}

/// A recurring headless run from OFS `automations/<name>/automation.md` (`schedule`/`cron_fired`),
/// from `x-schedules.<name>` in factory.yaml, or made in the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleSpec {
    pub name: String,
    pub cron: String,
    pub task: String,
    pub blueprint: Option<String>,
    pub profile: Option<String>,
    pub repository: Option<String>,
    pub enabled: bool,
    /// OFS `automations/` cron schedules are interpreted in UTC; local/`x-schedules` use local time.
    pub utc: bool,
}

impl ScheduleSpec {
    /// Every schedule of an `x-schedules` mapping, sorted by name.
    pub fn list_from_yaml(value: &serde_yaml::Value) -> Result<Vec<Self>, String> {
        let map = value
            .as_mapping()
            .ok_or_else(|| "x-schedules must be a mapping of schedule names".to_string())?;
        let mut out = Vec::new();
        for (key, val) in map {
            let name = key.as_str().unwrap_or_default().to_string();
            out.push(Self::from_yaml(&name, val)?);
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    pub fn from_yaml(name: &str, value: &serde_yaml::Value) -> Result<Self, String> {
        let map = value
            .as_mapping()
            .ok_or_else(|| format!("x-schedules.{name} must be a mapping"))?;
        let text = |key: &str| -> Result<Option<String>, String> {
            match map.get(key) {
                None => Ok(None),
                Some(v) => v
                    .as_str()
                    .map(|s| Some(s.trim().to_string()).filter(|s| !s.is_empty()))
                    .ok_or_else(|| format!("x-schedules.{name}.{key} must be text")),
            }
        };
        for key in map.keys().filter_map(|k| k.as_str()) {
            if !matches!(
                key,
                "cron" | "task" | "blueprint" | "profile" | "repository" | "enabled" | "mode"
            ) {
                return Err(format!("unknown key x-schedules.{name}.{key}"));
            }
        }
        if text("mode")?.is_some_and(|m| m != "headless") {
            return Err(format!(
                "x-schedules.{name}.mode can only be headless: nobody is there to drive a terminal"
            ));
        }
        let cron = text("cron")?.ok_or_else(|| format!("x-schedules.{name} needs a cron"))?;
        CronExpr::parse(&cron).map_err(|e| format!("x-schedules.{name}: {e}"))?;
        Ok(Self {
            name: name.to_string(),
            cron,
            task: text("task")?.ok_or_else(|| format!("x-schedules.{name} needs a task"))?,
            blueprint: text("blueprint")?,
            profile: text("profile")?,
            repository: text("repository")?,
            enabled: match map.get("enabled") {
                None => true,
                Some(v) => v
                    .as_bool()
                    .ok_or_else(|| format!("x-schedules.{name}.enabled must be true or false"))?,
            },
            utc: false,
        })
    }

    /// The YAML block written under `x-schedules.<name>` when a schedule is saved to factory.yaml.
    pub fn to_yaml(&self) -> serde_yaml::Value {
        let mut map = serde_yaml::Mapping::new();
        let mut put = |k: &str, v: serde_yaml::Value| {
            map.insert(serde_yaml::Value::String(k.to_string()), v);
        };
        put("cron", self.cron.clone().into());
        put("task", self.task.clone().into());
        for (k, v) in [
            ("blueprint", &self.blueprint),
            ("profile", &self.profile),
            ("repository", &self.repository),
        ] {
            if let Some(v) = v {
                put(k, v.clone().into());
            }
        }
        if !self.enabled {
            put("enabled", false.into());
        }
        serde_yaml::Value::Mapping(map)
    }
}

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

    /// Returns the canonical foreman worker name (the unique worker with `workerRole: foreman`).
    pub fn foreman_name(&self) -> Option<&str> {
        self.workers
            .iter()
            .find(|(_, w)| w.worker_role.as_deref() == Some("foreman"))
            .map(|(name, _)| name.as_str())
    }

    /// Effective model for a worker following OFS §4 (`worker` -> `workerDefaults`),
    /// reading either `model` shorthand or `harness.model`.
    pub fn effective_worker_model(&self, worker_name: Option<&str>) -> Option<&str> {
        let worker = match worker_name {
            Some(name) => self.workers.get(name),
            None => self.foreman_name().and_then(|n| self.workers.get(n)),
        };
        let worker_model = worker.and_then(|w| {
            w.model
                .as_deref()
                .or_else(|| w.harness.as_ref().and_then(|h| h.model.as_deref()))
        });
        worker_model
            .or_else(|| {
                self.worker_defaults.as_ref().and_then(|d| {
                    d.model
                        .as_deref()
                        .or_else(|| d.harness.as_ref().and_then(|h| h.model.as_deref()))
                })
            })
            .map(str::trim)
            .filter(|m| !m.is_empty())
    }

    /// Effective harness type for a worker following OFS §4 (`worker.harness.type` -> `workerDefaults.harness.type`).
    pub fn effective_worker_harness_type(&self, worker_name: Option<&str>) -> Option<&str> {
        let worker = match worker_name {
            Some(name) => self.workers.get(name),
            None => self.foreman_name().and_then(|n| self.workers.get(n)),
        };
        worker
            .and_then(|w| w.harness.as_ref().and_then(|h| h.harness_type.as_deref()))
            .or_else(|| {
                self.worker_defaults
                    .as_ref()
                    .and_then(|d| d.harness.as_ref().and_then(|h| h.harness_type.as_deref()))
            })
            .map(str::trim)
            .filter(|h| !h.is_empty())
    }

    /// Effective MCP servers for a worker following OFS §4 replacement semantics:
    /// `worker.mcpServers` replaces `workerDefaults.mcpServers`, which replaces `factory.mcpServers`.
    pub fn effective_mcp_servers(
        &self,
        worker_name: Option<&str>,
    ) -> BTreeMap<String, McpServerConfig> {
        let worker = match worker_name {
            Some(name) => self.workers.get(name),
            None => self.foreman_name().and_then(|n| self.workers.get(n)),
        };
        if let Some(map) = worker.and_then(|w| w.mcp_servers.as_ref()) {
            return map.clone();
        }
        if let Some(map) = self
            .worker_defaults
            .as_ref()
            .and_then(|d| d.mcp_servers.as_ref())
        {
            return map.clone();
        }
        self.mcp_servers.clone()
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

    /// Optional `x-governance` mapping (for `permission_mode` / `allowed_tools` local policy).
    pub fn x_governance(&self) -> Option<&serde_yaml::Mapping> {
        self.extensions
            .get("x-governance")
            .and_then(serde_yaml::Value::as_mapping)
    }

    /// What to do with a run's worktree and branch once it ends, from `x-run`.
    /// `Ok(None)` when the factory leaves it to the person launching the run.
    pub fn run_end_policy(&self) -> Result<Option<RunEndPolicy>, String> {
        self.extensions
            .get("x-run")
            .map(RunEndPolicy::from_yaml)
            .transpose()
    }

    /// Recurring headless runs from OFS `automations/<name>/automation.md` (`schedule`/`cron_fired`)
    /// plus `x-schedules`, sorted by name.
    pub fn schedules(&self) -> Result<Vec<ScheduleSpec>, String> {
        let mut out = Vec::new();
        for (auto_name, auto) in &self.automations {
            for trigger in &auto.triggers {
                if trigger.provider == "schedule" && trigger.event == "cron_fired" {
                    if let Some(sched) = &trigger.schedule {
                        if CronExpr::parse(&sched.cron).is_ok() {
                            let sched_name = match &sched.name {
                                Some(sub) if !sub.trim().is_empty() => {
                                    format!("{auto_name}/{sub}")
                                }
                                _ => auto_name.clone(),
                            };
                            let repo = auto.required_repos.first().map(|r| r.name.clone());
                            out.push(ScheduleSpec {
                                name: sched_name,
                                cron: sched.cron.clone(),
                                task: auto.prompt.trim().to_string(),
                                blueprint: None,
                                profile: None,
                                repository: repo,
                                enabled: auto.enabled,
                                utc: true,
                            });
                        }
                    }
                }
            }
        }
        if let Some(raw) = self.extensions.get("x-schedules") {
            let extra = ScheduleSpec::list_from_yaml(raw)?;
            for spec in extra {
                if !out.iter().any(|existing| existing.name == spec.name) {
                    out.push(spec);
                }
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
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

    /// Default git branch for `repo` (from `x-default-branch` on the repository entry).
    pub fn repo_default_branch(&self, repo: Option<&str>) -> Option<&str> {
        let target = match repo.map(str::trim).filter(|s| !s.is_empty()) {
            Some(name) => self.repositories.iter().find(|r| r.name == name),
            None => self.repositories.first(),
        };
        target.and_then(RepositoryConfig::default_branch)
    }

    /// Find a repository entry by name.
    pub fn repo_config(&self, name: &str) -> Option<&RepositoryConfig> {
        self.repositories.iter().find(|r| r.name == name)
    }

    /// Validate that every `x-depends-on` reference exists and that the repository dependency graph
    /// is acyclic (DAG). Returns `Ok(())` when valid, or a readable diagnostic error.
    pub fn validate_repo_dependencies(&self) -> Result<(), String> {
        let names: Vec<String> = self.repositories.iter().map(|r| r.name.clone()).collect();
        self.topological_repo_order(&names).map(|_| ())
    }

    /// Return all transitive dependencies of `target` (direct first, then indirect), excluding `target`
    /// itself and safe against cycles.
    pub fn transitive_dependencies(&self, target: &str) -> Vec<String> {
        let mut visited = std::collections::HashSet::new();
        let mut queue = std::collections::VecDeque::new();
        let mut out = Vec::new();
        visited.insert(target.to_string());
        if let Some(cfg) = self.repo_config(target) {
            for dep in cfg.depends_on() {
                if visited.insert(dep.clone()) {
                    queue.push_back(dep);
                }
            }
        }
        while let Some(cur) = queue.pop_front() {
            out.push(cur.clone());
            if let Some(cfg) = self.repo_config(&cur) {
                for dep in cfg.depends_on() {
                    if visited.insert(dep.clone()) {
                        queue.push_back(dep);
                    }
                }
            }
        }
        out
    }

    /// Order `subset` topologically so dependencies come FIRST and dependents come LAST
    /// (merge order: `shared-sdk -> maeva-mcp -> ai-assistant`).
    /// Returns an error if a dependency cycle is detected.
    pub fn topological_repo_order(&self, subset: &[String]) -> Result<Vec<String>, String> {
        let set: std::collections::HashSet<&str> = subset.iter().map(String::as_str).collect();
        let mut state: std::collections::HashMap<&str, u8> = std::collections::HashMap::new();
        let mut result = Vec::with_capacity(subset.len());

        fn dfs<'a>(
            factory: &'a Factory,
            node: &'a str,
            set: &std::collections::HashSet<&'a str>,
            state: &mut std::collections::HashMap<&'a str, u8>,
            stack: &mut Vec<&'a str>,
            out: &mut Vec<String>,
        ) -> Result<(), String> {
            match state.get(node).copied().unwrap_or(0) {
                2 => return Ok(()),
                1 => {
                    let pos = stack.iter().position(|&x| x == node).unwrap_or(0);
                    let mut cycle: Vec<&str> = stack[pos..].to_vec();
                    cycle.push(node);
                    return Err(format!("Dependency cycle detected: {}", cycle.join(" -> ")));
                }
                _ => {}
            }
            state.insert(node, 1);
            stack.push(node);
            if let Some(cfg) = factory.repo_config(node) {
                for dep in cfg.depends_on() {
                    if let Some(&dep_ref) = set.get(dep.as_str()) {
                        dfs(factory, dep_ref, set, state, stack, out)?;
                    }
                }
            }
            stack.pop();
            state.insert(node, 2);
            out.push(node.to_string());
            Ok(())
        }

        let mut stack = Vec::new();
        for name in subset {
            if let Some(&nref) = set.get(name.as_str()) {
                dfs(self, nref, &set, &mut state, &mut stack, &mut result)?;
            }
        }
        Ok(result)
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

/// Access mode for a repository inside a multi-repository run workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RepoAccessMode {
    #[default]
    Writable,
    ReadOnly,
    Excluded,
}

impl RepoAccessMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Writable => "writable",
            Self::ReadOnly => "read_only",
            Self::Excluded => "excluded",
        }
    }

    pub fn from_yaml_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "read_only" | "readonly" | "ro" => Self::ReadOnly,
            "excluded" | "exclude" => Self::Excluded,
            _ => Self::Writable,
        }
    }
}

/// Editable repository entry used when saving `factory.yaml` and `targets.local.yaml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoEntryInput {
    pub name: String,
    pub owner: String,
    pub code_forge: Option<String>,
    pub local_path: PathBuf,
    pub default_branch: Option<String>,
    pub depends_on: Vec<String>,
    pub default_access: RepoAccessMode,
    pub description: Option<String>,
}

/// Persist the full list of repositories to `factory.yaml` (`repositories:` + `x-depends-on` +
/// `x-access` + `x-default-branch` + `codeForges`) and `targets.local.yaml` (`repositories:`).
/// Rejects cycles before writing.
pub fn save_factory_repositories(
    factory_root: &std::path::Path,
    entries: &[RepoEntryInput],
) -> Result<(), String> {
    if entries.is_empty() {
        return Err("A project must contain at least one repository.".to_string());
    }
    // Check unique names and cycle-free dependencies.
    let mut seen = std::collections::HashSet::new();
    let mut dep_map: std::collections::HashMap<&str, Vec<&str>> = std::collections::HashMap::new();
    for e in entries {
        let name = e.name.trim();
        if name.is_empty() {
            return Err("Repository name cannot be empty.".to_string());
        }
        if !seen.insert(name) {
            return Err(format!("Duplicate repository name '{name}'."));
        }
        dep_map.insert(
            name,
            e.depends_on
                .iter()
                .map(String::as_str)
                .filter(|d| !d.trim().is_empty())
                .collect(),
        );
    }
    // Cycle check via DFS.
    let mut state: std::collections::HashMap<&str, u8> = std::collections::HashMap::new();
    fn check_cycle<'a>(
        node: &'a str,
        deps: &std::collections::HashMap<&'a str, Vec<&'a str>>,
        state: &mut std::collections::HashMap<&'a str, u8>,
        stack: &mut Vec<&'a str>,
    ) -> Result<(), String> {
        match state.get(node).copied().unwrap_or(0) {
            2 => return Ok(()),
            1 => {
                let pos = stack.iter().position(|&x| x == node).unwrap_or(0);
                let mut cycle: Vec<&str> = stack[pos..].to_vec();
                cycle.push(node);
                return Err(format!("Dependency cycle detected: {}", cycle.join(" -> ")));
            }
            _ => {}
        }
        state.insert(node, 1);
        stack.push(node);
        if let Some(list) = deps.get(node) {
            for &d in list {
                if deps.contains_key(d) {
                    check_cycle(d, deps, state, stack)?;
                }
            }
        }
        stack.pop();
        state.insert(node, 2);
        Ok(())
    }
    let mut stack = Vec::new();
    for e in entries {
        check_cycle(e.name.trim(), &dep_map, &mut state, &mut stack)?;
    }

    // Update factory.yaml preserving all other sections.
    let yaml_path = factory_root.join("factory.yaml");
    let raw = std::fs::read_to_string(&yaml_path)
        .map_err(|e| format!("failed to read {}: {e}", yaml_path.display()))?;
    let mut doc: serde_yaml::Mapping =
        serde_yaml::from_str(&raw).map_err(|e| format!("failed to parse factory.yaml: {e}"))?;

    let mut repo_seq = Vec::with_capacity(entries.len());
    let mut forges: Vec<String> = Vec::new();
    for e in entries {
        let mut m = serde_yaml::Mapping::new();
        let owner = if e.owner.trim().is_empty() {
            "local".to_string()
        } else {
            e.owner.trim().to_string()
        };
        m.insert(
            serde_yaml::Value::String("owner".into()),
            serde_yaml::Value::String(owner),
        );
        m.insert(
            serde_yaml::Value::String("name".into()),
            serde_yaml::Value::String(e.name.trim().to_string()),
        );
        if let Some(forge) = e
            .code_forge
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            m.insert(
                serde_yaml::Value::String("codeForge".into()),
                serde_yaml::Value::String(forge.to_string()),
            );
            if !forges.iter().any(|f| f.eq_ignore_ascii_case(forge)) {
                forges.push(forge.to_string());
            }
        }
        if let Some(br) = e
            .default_branch
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            m.insert(
                serde_yaml::Value::String("x-default-branch".into()),
                serde_yaml::Value::String(br.to_string()),
            );
        }
        let valid_deps: Vec<serde_yaml::Value> = e
            .depends_on
            .iter()
            .map(|d| d.trim())
            .filter(|d| !d.is_empty() && *d != e.name.trim() && seen.contains(*d))
            .map(|d| serde_yaml::Value::String(d.to_string()))
            .collect();
        if !valid_deps.is_empty() {
            m.insert(
                serde_yaml::Value::String("x-depends-on".into()),
                serde_yaml::Value::Sequence(valid_deps),
            );
        }
        if e.default_access == RepoAccessMode::ReadOnly {
            m.insert(
                serde_yaml::Value::String("x-access".into()),
                serde_yaml::Value::String("read_only".into()),
            );
        }
        if let Some(desc) = e
            .description
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            m.insert(
                serde_yaml::Value::String("x-description".into()),
                serde_yaml::Value::String(desc.to_string()),
            );
        }
        repo_seq.push(serde_yaml::Value::Mapping(m));
    }
    doc.insert(
        serde_yaml::Value::String("repositories".into()),
        serde_yaml::Value::Sequence(repo_seq),
    );
    if !forges.is_empty() {
        doc.insert(
            serde_yaml::Value::String("codeForges".into()),
            serde_yaml::Value::Sequence(
                forges.into_iter().map(serde_yaml::Value::String).collect(),
            ),
        );
    }
    let out_yaml = serde_yaml::to_string(&doc)
        .map_err(|e| format!("failed to serialize factory.yaml: {e}"))?;
    std::fs::write(&yaml_path, out_yaml)
        .map_err(|e| format!("failed to write {}: {e}", yaml_path.display()))?;

    // Update targets.local.yaml
    let targets_path = factory_root.join("targets.local.yaml");
    let mut targets_map = serde_yaml::Mapping::new();
    for e in entries {
        let p = e.local_path.to_string_lossy().trim().to_string();
        if !p.is_empty() {
            targets_map.insert(
                serde_yaml::Value::String(e.name.trim().to_string()),
                serde_yaml::Value::String(p),
            );
        }
    }
    let mut targets_root = serde_yaml::Mapping::new();
    targets_root.insert(
        serde_yaml::Value::String("repositories".into()),
        serde_yaml::Value::Mapping(targets_map),
    );
    let out_targets = serde_yaml::to_string(&targets_root)
        .map_err(|e| format!("failed to serialize targets.local.yaml: {e}"))?;
    std::fs::write(&targets_path, out_targets)
        .map_err(|e| format!("failed to write {}: {e}", targets_path.display()))?;
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct RepositoryConfig {
    pub owner: String,
    pub name: String,
    pub code_forge: Option<String>,
    pub deferred: bool,
    pub extensions: Extensions,
}

impl RepositoryConfig {
    /// Local extension `x-default-branch` specifying the base branch for runs on this repository.
    pub fn default_branch(&self) -> Option<&str> {
        self.extensions
            .get("x-default-branch")
            .and_then(serde_yaml::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// Local extension `x-depends-on` listing repository names this repository depends on.
    pub fn depends_on(&self) -> Vec<String> {
        self.extensions
            .get("x-depends-on")
            .and_then(serde_yaml::Value::as_sequence)
            .map(|seq| {
                seq.iter()
                    .filter_map(|v| v.as_str().map(str::trim))
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Local extension `x-access` specifying default run access (`writable` or `read_only`).
    pub fn default_access(&self) -> RepoAccessMode {
        self.extensions
            .get("x-access")
            .and_then(serde_yaml::Value::as_str)
            .map(RepoAccessMode::from_yaml_str)
            .unwrap_or(RepoAccessMode::Writable)
    }

    /// Local extension `x-description` giving a short human label for the repository.
    pub fn description(&self) -> Option<&str> {
        self.extensions
            .get("x-description")
            .and_then(serde_yaml::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TargetsLocal {
    pub repositories: BTreeMap<String, PathBuf>,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkerDefaults {
    pub model: Option<String>,
    pub harness: Option<HarnessConfig>,
    pub runner: Option<String>,
    pub secrets: Option<Vec<String>>,
    pub mcp_servers: Option<BTreeMap<String, McpServerConfig>>,
    pub extensions: Extensions,
}

impl WorkerDefaults {
    pub fn permission_mode(&self) -> Option<&str> {
        self.extensions
            .get("x-permission-mode")
            .and_then(serde_yaml::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    pub fn allowed_tools(&self) -> Option<Vec<String>> {
        string_list_ext(&self.extensions, "x-allowed-tools")
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ScorerDefaults {
    pub model: Option<String>,
    pub runner: Option<String>,
    pub secrets: Option<Vec<String>>,
    pub mcp_servers: Option<BTreeMap<String, McpServerConfig>>,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, Serialize)]
pub struct BlueprintConfig {
    pub worker: Option<String>,
    /// First entry stage target (convenience view over `start_transitions`).
    pub start: Option<String>,
    /// Full OFS `start.to` entry edges.
    pub start_transitions: Vec<Transition>,
    pub stages: BTreeMap<String, StageConfig>,
    pub extensions: Extensions,
}

impl BlueprintConfig {
    /// Collect all stage names in this blueprint, including nested scopes.
    pub fn all_stage_names(&self) -> Vec<String> {
        fn collect(stages: &BTreeMap<String, StageConfig>, out: &mut Vec<String>) {
            for (name, st) in stages {
                out.push(name.clone());
                collect(&st.stages, out);
            }
        }
        let mut out = Vec::new();
        collect(&self.stages, &mut out);
        out
    }

    /// Look up a stage anywhere in this blueprint (top-level or nested).
    pub fn find_stage(&self, name: &str) -> Option<&StageConfig> {
        fn find<'a>(
            stages: &'a BTreeMap<String, StageConfig>,
            name: &str,
        ) -> Option<&'a StageConfig> {
            if let Some(st) = stages.get(name) {
                return Some(st);
            }
            for st in stages.values() {
                if let Some(found) = find(&st.stages, name) {
                    return Some(found);
                }
            }
            None
        }
        find(&self.stages, name)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct StageConfig {
    pub name: String,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub source_file: PathBuf,
    pub worker: Option<String>,
    pub inputs: Option<String>,
    pub prompt: Option<String>,
    pub prompt_file: Option<PathBuf>,
    pub outputs: Option<String>,
    pub gates: BTreeMap<String, GateConfig>,
    pub transitions: Vec<Transition>,
    /// Nested scope entry stage (non-empty only for nested scopes, mutually exclusive with `prompt`).
    pub start: Option<String>,
    pub start_transitions: Vec<Transition>,
    /// Nested scope child stages (empty for leaf stages).
    pub stages: BTreeMap<String, StageConfig>,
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

    pub fn is_nested_scope(&self) -> bool {
        !self.stages.is_empty()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct GateConfig {
    pub name: String,
    pub when: Option<String>,
    pub prompt: Option<String>,
    pub outputs: Option<String>,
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
    /// Canonical identity derived from directory name `workers/<name>/worker.md`.
    pub name: String,
    pub worker_role: Option<String>,
    pub source_file: PathBuf,
    pub description: Option<String>,
    pub model: Option<String>,
    pub harness: Option<HarnessConfig>,
    pub runner: Option<String>,
    pub spawnable_by: Option<Vec<String>>,
    pub secrets: Option<Vec<String>>,
    pub mcp_servers: Option<BTreeMap<String, McpServerConfig>>,
    pub required_repos: Vec<RequiredRepo>,
    pub network_policy: Option<NetworkPolicy>,
    pub skills: BTreeMap<String, SkillDoc>,
    pub prompt: String,
    pub extensions: Extensions,
}

impl WorkerDoc {
    pub fn effective_role(&self) -> &str {
        self.worker_role.as_deref().unwrap_or("custom")
    }

    pub fn permission_mode(&self) -> Option<&str> {
        self.extensions
            .get("x-permission-mode")
            .and_then(serde_yaml::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    pub fn allowed_tools(&self) -> Option<Vec<String>> {
        string_list_ext(&self.extensions, "x-allowed-tools")
    }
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
    pub output: String,
    pub labels: Vec<ScorerLabel>,
    pub passing_score: f64,
    pub workers: Option<Vec<String>>,
    pub stages: Option<Vec<String>>,
    pub scope_mode: Option<String>,
    pub sampling_rate: f64,
    pub model: Option<String>,
    pub runner: Option<String>,
    pub secrets: Option<Vec<String>>,
    pub mcp_servers: Option<BTreeMap<String, McpServerConfig>>,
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
    pub correctness_scorer: Option<CorrectnessScorerConfig>,
    pub configurations: Vec<BenchmarkConfiguration>,
    pub task_order: Vec<String>,
    pub x_scorers: Option<Vec<String>>,
    pub x_gate_policy: Option<String>,
    pub tasks: BTreeMap<String, BenchmarkTask>,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, Serialize)]
pub struct BenchmarkTask {
    pub slug: String,
    pub title: String,
    pub source_file: PathBuf,
    pub prompt: String,
    pub success_criteria: String,
    pub tags: Vec<String>,
    pub starting_repo_refs: Vec<StartingRepoRef>,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, Serialize)]
pub struct InlineSchedule {
    pub name: Option<String>,
    pub cron: String,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, Serialize)]
pub struct AutomationTrigger {
    pub provider: String,
    pub event: String,
    pub filter: Option<serde_yaml::Mapping>,
    pub schedule: Option<InlineSchedule>,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, Serialize)]
pub struct AutomationDoc {
    pub name: String,
    pub display_name: Option<String>,
    pub source_file: PathBuf,
    pub enabled: bool,
    pub worker: Option<String>,
    pub stage: Option<String>,
    pub model: Option<String>,
    pub harness: Option<HarnessConfig>,
    pub runner: Option<String>,
    pub secrets: Option<Vec<String>>,
    pub mcp_servers: Option<BTreeMap<String, McpServerConfig>>,
    pub required_repos: Vec<RequiredRepo>,
    pub triggers: Vec<AutomationTrigger>,
    pub prompt: String,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstanceShape {
    pub vcpus: u32,
    pub memory_gb: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunnerDoc {
    pub name: String,
    pub source_file: PathBuf,
    pub description: Option<String>,
    pub setup_commands: Vec<String>,
    pub instance_shape: Option<InstanceShape>,
    pub computer_use: bool,
    pub platform_os: String,
    pub platform_arch: Option<String>,
    pub linux_docker_image: Option<String>,
    pub linux_registry_secret: Option<String>,
    pub mac_version: Option<String>,
    pub extensions: Extensions,
}

#[derive(Debug, Clone, Serialize)]
pub struct WebhookDoc {
    pub name: String,
    pub source_file: PathBuf,
    pub auth_mode: String,
    pub signature_scheme: Option<String>,
    pub secret_name: String,
    pub delivery_id_header: Option<String>,
    pub enabled: bool,
    pub extensions: Extensions,
}

fn string_list_ext(extensions: &Extensions, key: &str) -> Option<Vec<String>> {
    extensions
        .get(key)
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

    fn at(s: &str) -> chrono::NaiveDateTime {
        chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap()
    }

    #[test]
    fn cron_finds_the_next_matching_minute() {
        let weekly = CronExpr::parse("0 9 * * 1").unwrap();
        // 2026-12-13 is a Sunday.
        assert_eq!(
            weekly.next_after(&at("2026-12-13 10:00")),
            Some(at("2026-12-14 09:00"))
        );
        assert_eq!(
            weekly.next_after(&at("2026-12-14 09:00")),
            Some(at("2026-12-21 09:00"))
        );
        let every = CronExpr::parse("*/15 8-9 * * *").unwrap();
        assert_eq!(
            every.next_after(&at("2026-12-13 08:50")),
            Some(at("2026-12-13 09:00"))
        );
        assert_eq!(
            every.next_after(&at("2026-12-13 09:45")),
            Some(at("2026-12-14 08:00"))
        );
        // Both day fields restricted: the 1st of the month or any Sunday.
        let either = CronExpr::parse("0 0 1 * 7").unwrap();
        assert_eq!(
            either.next_after(&at("2026-12-01 00:00")),
            Some(at("2026-12-06 00:00"))
        );
        assert_eq!(
            CronExpr::parse("@monthly")
                .unwrap()
                .next_after(&at("2026-12-13 00:00")),
            Some(at("2027-01-01 00:00"))
        );
        assert_eq!(
            CronExpr::parse("@yearly")
                .unwrap()
                .next_after(&at("2026-01-01 00:00")),
            Some(at("2027-01-01 00:00"))
        );
        assert_eq!(
            CronExpr::parse("0 0 29 2 *")
                .unwrap()
                .next_after(&at("2026-12-13 00:00")),
            Some(at("2028-02-29 00:00"))
        );
        assert!(CronExpr::parse("0 0 31 2 *").is_err());
        assert!(CronExpr::parse("0 0 31 4 *").is_err());
        assert!(CronExpr::parse("61 * * * *").is_err());
        assert!(CronExpr::parse("* * *").is_err());
    }

    #[test]
    fn schedules_read_x_schedules_and_round_trip() {
        let yaml: serde_yaml::Value = serde_yaml::from_str(
            "cron: '0 9 * * 1'\ntask: Update deps\nprofile: claude\nenabled: false",
        )
        .unwrap();
        let spec = ScheduleSpec::from_yaml("deps", &yaml).unwrap();
        assert_eq!(spec.cron, "0 9 * * 1");
        assert_eq!(spec.profile.as_deref(), Some("claude"));
        assert!(!spec.enabled);
        assert!(!spec.utc);
        assert_eq!(
            ScheduleSpec::from_yaml("deps", &spec.to_yaml()).unwrap(),
            spec
        );

        let interactive: serde_yaml::Value =
            serde_yaml::from_str("cron: '@daily'\ntask: x\nmode: interactive").unwrap();
        assert!(ScheduleSpec::from_yaml("d", &interactive).is_err());
        let bad_cron: serde_yaml::Value =
            serde_yaml::from_str("cron: 'every monday'\ntask: x").unwrap();
        assert!(ScheduleSpec::from_yaml("d", &bad_cron).is_err());
    }

    #[test]
    fn repo_dependency_graph_computes_transitive_and_topological_order_and_rejects_cycles() {
        let mk_repo = |name: &str, deps: &[&str], access: &str| {
            let mut ext = Extensions::new();
            if !deps.is_empty() {
                ext.insert(
                    "x-depends-on".into(),
                    serde_yaml::Value::Sequence(
                        deps.iter()
                            .map(|d| serde_yaml::Value::String((*d).into()))
                            .collect(),
                    ),
                );
            }
            if !access.is_empty() {
                ext.insert("x-access".into(), serde_yaml::Value::String(access.into()));
            }
            RepositoryConfig {
                owner: "maeva".into(),
                name: name.into(),
                code_forge: Some("gitlab".into()),
                deferred: false,
                extensions: ext,
            }
        };
        let mut f = Factory {
            root: PathBuf::from("/tmp/maeva"),
            schema_version: "0.1".into(),
            name: "maeva".into(),
            description: None,
            code_forges: vec!["gitlab".into()],
            repositories: vec![
                mk_repo("ai-assistant", &["maeva-mcp"], "writable"),
                mk_repo("maeva-mcp", &["shared-sdk"], "read_only"),
                mk_repo("shared-sdk", &[], "read_only"),
            ],
            secrets: vec![],
            mcp_servers: BTreeMap::new(),
            network_policy: None,
            cloud_providers: None,
            integrations: vec![],
            worker_defaults: None,
            scorer_defaults: None,
            blueprint: Some(BlueprintConfig {
                worker: None,
                start: None,
                start_transitions: vec![],
                stages: BTreeMap::new(),
                extensions: Extensions::new(),
            }),
            blueprints: BTreeMap::new(),
            automations: BTreeMap::new(),
            runners: BTreeMap::new(),
            webhooks: BTreeMap::new(),
            workers: BTreeMap::new(),
            skills: BTreeMap::new(),
            scorers: BTreeMap::new(),
            benchmarks: BTreeMap::new(),
            targets: None,
            extensions: Extensions::new(),
        };

        assert!(f.validate_repo_dependencies().is_ok());
        assert_eq!(
            f.transitive_dependencies("ai-assistant"),
            vec!["maeva-mcp".to_string(), "shared-sdk".to_string()]
        );
        let order = f
            .topological_repo_order(&[
                "ai-assistant".into(),
                "maeva-mcp".into(),
                "shared-sdk".into(),
            ])
            .unwrap();
        assert_eq!(order, vec!["shared-sdk", "maeva-mcp", "ai-assistant"]);
        assert_eq!(
            f.repo_config("maeva-mcp").unwrap().default_access(),
            RepoAccessMode::ReadOnly
        );

        // Introduce a cycle: shared-sdk -> ai-assistant
        f.repositories[2].extensions.insert(
            "x-depends-on".into(),
            serde_yaml::Value::Sequence(vec![serde_yaml::Value::String("ai-assistant".into())]),
        );
        assert!(f.validate_repo_dependencies().is_err());
    }
}
