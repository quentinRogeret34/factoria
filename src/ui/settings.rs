use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::harness;

/// One way to launch `claude` and `gh` for a client/project: which account config it reads,
/// which model it talks to, and any client-scoped environment variables.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Profile {
    pub name: String,
    /// Logo of profiles saved before `harness` existed; the logo now follows the harness.
    #[serde(default)]
    pub icon: String,
    /// Agent CLI id from `harness::HARNESSES`; empty means Claude Code.
    #[serde(default)]
    pub harness: String,
    /// Model provider id from `harness::PROVIDERS` (Claude Code only); empty means the CLI's own account.
    #[serde(default)]
    pub provider: String,
    /// Key sent as `ANTHROPIC_AUTH_TOKEN` to OpenRouter or a custom gateway.
    #[serde(default)]
    pub api_key: String,
    /// Config folder of the harness (`HarnessInfo::config_env`); empty keeps the CLI's default.
    #[serde(default)]
    pub config_dir: String,
    /// `ANTHROPIC_BASE_URL`, for a gateway or local model server.
    #[serde(default)]
    pub base_url: String,
    /// Overrides the factory's `--model` when set.
    #[serde(default)]
    pub model: String,
    /// `GH_CONFIG_DIR` for multi-client GitHub CLI isolation.
    #[serde(default)]
    pub gh_config_dir: String,
    /// `GH_HOST` for GitHub Enterprise clients.
    #[serde(default)]
    pub gh_host: String,
    /// Additional client-specific environment variables (e.g. `GIT_AUTHOR_EMAIL`, `AWS_PROFILE`).
    #[serde(default)]
    pub extra_env: BTreeMap<String, String>,
}

fn expand_tilde(raw: &str) -> String {
    let trimmed = raw.trim();
    match (trimmed.strip_prefix("~/"), std::env::var("HOME")) {
        (Some(rest), Ok(home)) => format!("{home}/{rest}"),
        _ => trimmed.to_string(),
    }
}

impl Profile {
    /// Environment for the `claude` process. An empty value means "remove the variable".
    pub fn env(&self) -> Vec<(String, String)> {
        let provider = harness::provider(&self.provider);
        let base_url = match self.base_url.trim() {
            "" => provider.default_base_url.to_string(),
            url => url.to_string(),
        };
        let h = harness::info(&self.harness);
        let config_dir = expand_tilde(&self.config_dir);
        let claude_dir = if h.id == harness::CLAUDE {
            config_dir.clone()
        } else {
            String::new()
        };
        let mut vars = vec![
            ("CLAUDE_CONFIG_DIR".to_string(), claude_dir),
            ("ANTHROPIC_BASE_URL".to_string(), base_url),
            ("LFACTORY_HARNESS".to_string(), h.id.to_string()),
        ];
        if h.id != harness::CLAUDE && !h.config_env.is_empty() && !config_dir.is_empty() {
            vars.push((h.config_env.to_string(), config_dir));
        }
        match provider.id {
            "" => {}
            // Gateways authenticate with a bearer token; a stray API key from the shell would take precedence.
            id => {
                let token = match (id, self.api_key.trim()) {
                    ("ollama", "") => "ollama".to_string(),
                    (_, key) => key.to_string(),
                };
                vars.push(("ANTHROPIC_AUTH_TOKEN".to_string(), token));
                vars.push(("ANTHROPIC_API_KEY".to_string(), String::new()));
            }
        }
        if !self.gh_config_dir.trim().is_empty() {
            vars.push((
                "GH_CONFIG_DIR".to_string(),
                expand_tilde(&self.gh_config_dir),
            ));
        }
        if !self.gh_host.trim().is_empty() {
            vars.push(("GH_HOST".to_string(), self.gh_host.trim().to_string()));
        }
        for (k, v) in &self.extra_env {
            let key = k.trim();
            if !key.is_empty() {
                vars.push((key.to_string(), expand_tilde(v)));
            }
        }
        vars
    }

    /// Environment for `gh` CLI calls scoped to this profile.
    pub fn gh_env(&self) -> Vec<(String, String)> {
        let mut vars = Vec::new();
        if !self.gh_config_dir.trim().is_empty() {
            vars.push((
                "GH_CONFIG_DIR".to_string(),
                expand_tilde(&self.gh_config_dir),
            ));
        }
        if !self.gh_host.trim().is_empty() {
            vars.push(("GH_HOST".to_string(), self.gh_host.trim().to_string()));
        }
        for (k, v) in &self.extra_env {
            if ["GH_", "GITHUB_", "GITLAB_", "GLAB_"]
                .iter()
                .any(|p| k.starts_with(p))
            {
                vars.push((k.clone(), expand_tilde(v)));
            }
        }
        vars
    }

    pub fn logo(&self) -> &'static str {
        harness::logo(&self.harness, &self.provider)
    }

    pub fn model(&self) -> Option<String> {
        let m = self.model.trim();
        (!m.is_empty()).then(|| m.to_string())
    }
}

/// Code host type for a saved Forge connection (independent of agent CLI profiles).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForgeKind {
    GitHub,
    GitLab,
}

impl ForgeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::GitLab => "gitlab",
        }
    }
}

/// Authentication method for a Forge connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ForgeAuthMode {
    #[default]
    ApiToken,
    Cli,
}

/// A saved GitHub or GitLab host connection (decoupled from AI agent profiles).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForgeConnection {
    /// Lowercase hostname, e.g. `github.com`, `gitlab.com`, `projects.dunordausud.net`.
    pub host: String,
    pub kind: ForgeKind,
    #[serde(default)]
    pub auth: ForgeAuthMode,
    /// Personal Access Token (stored in `settings.json` with 0600 permissions).
    #[serde(default)]
    pub token: String,
    /// Optional CLI config directory (`GH_CONFIG_DIR` or `GLAB_CONFIG_DIR`).
    #[serde(default)]
    pub config_dir: String,
}

impl ForgeConnection {
    /// Normalize host into lowercase bare hostname (strip scheme, port, trailing path).
    pub fn normalized_host(raw: &str) -> String {
        let trimmed = raw.trim().to_ascii_lowercase();
        let after_scheme = trimmed.split("://").nth(1).unwrap_or(&trimmed);
        let authority = after_scheme.split('/').next().unwrap_or_default();
        let host_port = authority.rsplit('@').next().unwrap_or_default();
        host_port.split(':').next().unwrap_or_default().to_string()
    }

    /// Environment variables passed to git/forge commands and `finish_run`.
    pub fn to_env(&self) -> Vec<(String, String)> {
        let host = Self::normalized_host(&self.host);
        let mut vars = vec![(
            "LFACTORY_FORGE_KIND".to_string(),
            self.kind.as_str().to_string(),
        )];
        if !host.is_empty() {
            vars.push(("LFACTORY_FORGE_HOST".to_string(), host.clone()));
            match self.kind {
                ForgeKind::GitHub => vars.push(("GH_HOST".to_string(), host)),
                ForgeKind::GitLab => vars.push(("GITLAB_HOST".to_string(), host)),
            }
        }
        if self.auth == ForgeAuthMode::ApiToken && !self.token.trim().is_empty() {
            let tok = self.token.trim().to_string();
            vars.push(("LFACTORY_FORGE_TOKEN".to_string(), tok.clone()));
            match self.kind {
                ForgeKind::GitHub => vars.push(("GH_TOKEN".to_string(), tok)),
                ForgeKind::GitLab => vars.push(("GITLAB_TOKEN".to_string(), tok)),
            }
        }
        if !self.config_dir.trim().is_empty() {
            let dir = expand_tilde(&self.config_dir);
            match self.kind {
                ForgeKind::GitHub => vars.push(("GH_CONFIG_DIR".to_string(), dir)),
                ForgeKind::GitLab => vars.push(("GLAB_CONFIG_DIR".to_string(), dir)),
            }
        }
        vars
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub french: bool,
    #[serde(default)]
    pub light: bool,
    #[serde(default)]
    pub sidebar_collapsed: bool,
    /// Height of the sidebar's Projects section once the user has dragged it; `None` sizes it to the project count.
    #[serde(default)]
    pub sidebar_projects_height: Option<f32>,
    #[serde(default)]
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub default_profile: String,
    /// Root folders scanned for multi-client/multi-project factories (e.g. `~/Developer/factories`).
    #[serde(default)]
    pub workspaces: Vec<String>,
    /// Saved GitHub/GitLab host connections (decoupled from agent profiles).
    #[serde(default)]
    pub forge_connections: Vec<ForgeConnection>,
}

impl Default for Settings {
    fn default() -> Self {
        let french = std::env::var("LANG").is_ok_and(|l| l.starts_with("fr"));
        Self {
            french,
            light: false,
            sidebar_collapsed: false,
            sidebar_projects_height: None,
            profiles: vec![Profile {
                name: "Default".to_string(),
                icon: "claude".to_string(),
                ..Default::default()
            }],
            default_profile: "Default".to_string(),
            workspaces: Vec::new(),
            forge_connections: Vec::new(),
        }
    }
}

impl Settings {
    fn path(data_dir: &Path) -> PathBuf {
        data_dir.join("settings.json")
    }

    pub fn load(data_dir: &Path) -> Self {
        let mut settings: Self = std::fs::read_to_string(Self::path(data_dir))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        for p in &mut settings.profiles {
            if p.harness.is_empty() && p.icon == "antigravity" {
                p.harness = harness::ANTIGRAVITY.to_string();
            }
        }
        settings
    }

    pub fn save(&self, data_dir: &Path) -> Result<()> {
        std::fs::create_dir_all(data_dir)?;
        let path = Self::path(data_dir);
        std::fs::write(&path, serde_json::to_string_pretty(self)?)?;
        // Profiles can hold gateway API keys.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }

    pub fn profile(&self, name: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.name == name)
    }

    pub fn forge_connection_for_host(&self, raw_host: &str) -> Option<&ForgeConnection> {
        let needle = ForgeConnection::normalized_host(raw_host);
        if needle.is_empty() {
            return None;
        }
        self.forge_connections
            .iter()
            .find(|c| ForgeConnection::normalized_host(&c.host) == needle)
    }

    pub fn upsert_forge_connection(&mut self, mut conn: ForgeConnection) {
        conn.host = ForgeConnection::normalized_host(&conn.host);
        if conn.host.is_empty() {
            return;
        }
        if let Some(existing) = self
            .forge_connections
            .iter_mut()
            .find(|c| ForgeConnection::normalized_host(&c.host) == conn.host)
        {
            *existing = conn;
        } else {
            self.forge_connections.push(conn);
        }
    }

    pub fn remove_forge_connection(&mut self, raw_host: &str) {
        let needle = ForgeConnection::normalized_host(raw_host);
        self.forge_connections
            .retain(|c| ForgeConnection::normalized_host(&c.host) != needle);
    }

    pub fn workspace_paths(&self) -> Vec<PathBuf> {
        self.workspaces
            .iter()
            .map(|w| expand_tilde(w))
            .filter(|w| !w.is_empty())
            .map(PathBuf::from)
            .collect()
    }

    /// Resolve a profile by explicit name > factory `x-profile` > global `default_profile`.
    pub fn resolve_profile(
        &self,
        explicit: Option<&str>,
        factory_default: Option<&str>,
    ) -> Option<&Profile> {
        if let Some(name) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
            return self.profile(name);
        }
        if let Some(name) = factory_default.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(p) = self.profile(name) {
                return Some(p);
            }
        }
        if !self.default_profile.trim().is_empty() {
            return self.profile(&self.default_profile);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_env_expands_home_and_keeps_empty_for_unset() {
        let home = std::env::var("HOME").unwrap();
        let p = Profile {
            name: "m".into(),
            config_dir: "~/.claude-maeva".into(),
            ..Default::default()
        };
        assert_eq!(p.env()[0].1, format!("{home}/.claude-maeva"));
        assert_eq!(p.env()[1].1, "");
        assert_eq!(
            p.env()[2],
            ("LFACTORY_HARNESS".to_string(), "claude".to_string())
        );
        assert_eq!(p.model(), None);
    }

    #[test]
    fn config_folder_follows_the_harness() {
        let home = std::env::var("HOME").unwrap();
        let p = Profile {
            name: "c".into(),
            harness: "codex".into(),
            config_dir: "~/.codex-acme".into(),
            ..Default::default()
        };
        let env = p.env();
        assert!(env.contains(&("CODEX_HOME".into(), format!("{home}/.codex-acme"))));
        assert!(env.contains(&("CLAUDE_CONFIG_DIR".into(), String::new())));
        let agy = Profile {
            harness: "agy".into(),
            config_dir: "~/x".into(),
            ..Default::default()
        };
        assert_eq!(agy.env().len(), 3);
    }

    #[test]
    fn openrouter_profile_targets_the_gateway_with_a_bearer_token() {
        let p = Profile {
            name: "or".into(),
            provider: "openrouter".into(),
            api_key: "sk-or-1".into(),
            ..Default::default()
        };
        let env = p.env();
        assert!(env.contains(&(
            "ANTHROPIC_BASE_URL".into(),
            "https://openrouter.ai/api".into()
        )));
        assert!(env.contains(&("ANTHROPIC_AUTH_TOKEN".into(), "sk-or-1".into())));
        assert!(env.contains(&("ANTHROPIC_API_KEY".into(), String::new())));
    }

    #[test]
    fn settings_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let s = Settings {
            french: true,
            sidebar_collapsed: true,
            ..Default::default()
        };
        s.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()), s);
    }

    #[test]
    fn profile_gh_env_and_resolution_order() {
        let home = std::env::var("HOME").unwrap();
        let mut extra = BTreeMap::new();
        extra.insert("GIT_AUTHOR_EMAIL".into(), "bot@acme.io".into());
        extra.insert("GH_TOKEN".into(), "tok".into());
        let acme = Profile {
            name: "acme".into(),
            gh_config_dir: "~/.config/gh-acme".into(),
            gh_host: "git.acme.internal".into(),
            extra_env: extra,
            ..Default::default()
        };
        let gh = acme.gh_env();
        assert!(gh.contains(&("GH_CONFIG_DIR".into(), format!("{home}/.config/gh-acme"))));
        assert!(gh.contains(&("GH_HOST".into(), "git.acme.internal".into())));
        assert!(gh.contains(&("GH_TOKEN".into(), "tok".into())));
        assert!(!gh.iter().any(|(k, _)| k == "GIT_AUTHOR_EMAIL"));

        let mut settings = Settings::default();
        settings.profiles.push(acme);
        assert_eq!(
            settings
                .resolve_profile(None, Some("acme"))
                .map(|p| p.name.as_str()),
            Some("acme")
        );
        assert_eq!(
            settings
                .resolve_profile(Some("Default"), Some("acme"))
                .map(|p| p.name.as_str()),
            Some("Default")
        );
    }
}
