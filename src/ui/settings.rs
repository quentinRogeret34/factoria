use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

/// Logos offered for a profile; each maps to `assets/icons/<name>.svg`.
pub const ICONS: [&str; 5] = ["claude", "antigravity", "gemini", "openai", "ollama"];

/// Suggested Claude model identifiers for the Settings model selector.
pub const MODEL_PRESETS: [(&str, &str); 7] = [
    ("", "Factory default"),
    ("opus", "Claude Opus (latest)"),
    ("sonnet", "Claude Sonnet (latest)"),
    ("haiku", "Claude Haiku (latest)"),
    ("claude-opus-4-6", "claude-opus-4-6"),
    ("claude-sonnet-4-6", "claude-sonnet-4-6"),
    ("claude-haiku-4-5", "claude-haiku-4-5"),
];

/// One way to launch `claude` and `gh` for a client/project: which account config it reads,
/// which model it talks to, and any client-scoped environment variables.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Profile {
    pub name: String,
    #[serde(default)]
    pub icon: String,
    /// `CLAUDE_CONFIG_DIR`; empty unsets it so `claude` falls back to `~/.claude`.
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
        let mut vars = vec![
            ("CLAUDE_CONFIG_DIR".to_string(), expand_tilde(&self.config_dir)),
            (
                "ANTHROPIC_BASE_URL".to_string(),
                self.base_url.trim().to_string(),
            ),
        ];
        if !self.gh_config_dir.trim().is_empty() {
            vars.push(("GH_CONFIG_DIR".to_string(), expand_tilde(&self.gh_config_dir)));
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
            vars.push(("GH_CONFIG_DIR".to_string(), expand_tilde(&self.gh_config_dir)));
        }
        if !self.gh_host.trim().is_empty() {
            vars.push(("GH_HOST".to_string(), self.gh_host.trim().to_string()));
        }
        for (k, v) in &self.extra_env {
            if k.starts_with("GH_") || k.starts_with("GITHUB_") {
                vars.push((k.clone(), expand_tilde(v)));
            }
        }
        vars
    }

    pub fn model(&self) -> Option<String> {
        let m = self.model.trim();
        (!m.is_empty()).then(|| m.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub french: bool,
    #[serde(default)]
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub default_profile: String,
    /// Root folders scanned for multi-client/multi-project factories (e.g. `~/Developer/factories`).
    #[serde(default)]
    pub workspaces: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        let french = std::env::var("LANG").is_ok_and(|l| l.starts_with("fr"));
        Self {
            french,
            profiles: vec![Profile {
                name: "Default".to_string(),
                icon: "claude".to_string(),
                ..Default::default()
            }],
            default_profile: "Default".to_string(),
            workspaces: Vec::new(),
        }
    }
}

impl Settings {
    fn path(data_dir: &Path) -> PathBuf {
        data_dir.join("settings.json")
    }

    pub fn load(data_dir: &Path) -> Self {
        std::fs::read_to_string(Self::path(data_dir))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, data_dir: &Path) -> Result<()> {
        std::fs::create_dir_all(data_dir)?;
        std::fs::write(Self::path(data_dir), serde_json::to_string_pretty(self)?)?;
        Ok(())
    }

    pub fn profile(&self, name: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.name == name)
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
        assert_eq!(p.model(), None);
    }

    #[test]
    fn settings_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let s = Settings {
            french: true,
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
            settings.resolve_profile(None, Some("acme")).map(|p| p.name.as_str()),
            Some("acme")
        );
        assert_eq!(
            settings.resolve_profile(Some("Default"), Some("acme")).map(|p| p.name.as_str()),
            Some("Default")
        );
    }
}
