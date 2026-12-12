use std::path::PathBuf;
use std::process::Command;

use anyhow::{bail, Context, Result};
use serde_json::Value;

/// An agent CLI the factory can drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HarnessInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub program: &'static str,
    /// Name of the logo in `assets/icons`.
    pub logo: &'static str,
    /// Shell command that installs the CLI; empty when there is no single official one.
    pub install: &'static str,
    /// Environment variable naming the CLI's config folder; empty when it has none.
    pub config_env: &'static str,
    /// Folder the CLI uses when `config_env` is unset.
    pub config_hint: &'static str,
}

pub const CLAUDE: &str = "claude";
pub const ANTIGRAVITY: &str = "agy";
pub const CODEX: &str = "codex";
pub const GEMINI: &str = "gemini";
pub const OPENCODE: &str = "opencode";

pub const HARNESSES: [HarnessInfo; 5] = [
    HarnessInfo {
        id: CLAUDE,
        label: "Claude Code",
        program: "claude",
        logo: "claude",
        install: "npm install -g @anthropic-ai/claude-code",
        config_env: "CLAUDE_CONFIG_DIR",
        config_hint: "~/.claude",
    },
    HarnessInfo {
        id: ANTIGRAVITY,
        label: "Antigravity",
        program: "agy",
        logo: "antigravity",
        install: "",
        config_env: "",
        config_hint: "",
    },
    HarnessInfo {
        id: CODEX,
        label: "Codex",
        program: "codex",
        logo: "openai",
        install: "npm install -g @openai/codex",
        config_env: "CODEX_HOME",
        config_hint: "~/.codex",
    },
    // Gemini CLI reads `<GEMINI_CLI_HOME>/.gemini`, so the hint is the parent folder.
    HarnessInfo {
        id: GEMINI,
        label: "Gemini CLI",
        program: "gemini",
        logo: "gemini",
        install: "npm install -g @google/gemini-cli",
        config_env: "GEMINI_CLI_HOME",
        config_hint: "~",
    },
    HarnessInfo {
        id: OPENCODE,
        label: "OpenCode",
        program: "opencode",
        logo: "",
        install: "curl -fsSL https://opencode.ai/install | bash",
        config_env: "OPENCODE_CONFIG_DIR",
        config_hint: "~/.config/opencode",
    },
];

/// Empty and unknown ids fall back to Claude Code, the harness every factory was written for.
pub fn info(id: &str) -> &'static HarnessInfo {
    HARNESSES
        .iter()
        .find(|h| h.id == id.trim())
        .unwrap_or(&HARNESSES[0])
}

/// Where the models come from when the harness is Claude Code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub default_base_url: &'static str,
    pub needs_key: bool,
}

pub const PROVIDERS: [ProviderInfo; 4] = [
    ProviderInfo {
        id: "",
        label: "Harness account",
        default_base_url: "",
        needs_key: false,
    },
    ProviderInfo {
        id: "openrouter",
        label: "OpenRouter",
        default_base_url: "https://openrouter.ai/api",
        needs_key: true,
    },
    ProviderInfo {
        id: "ollama",
        label: "Ollama",
        default_base_url: "http://localhost:11434",
        needs_key: false,
    },
    ProviderInfo {
        id: "custom",
        label: "Custom gateway",
        default_base_url: "",
        needs_key: true,
    },
];

pub fn provider(id: &str) -> &'static ProviderInfo {
    PROVIDERS
        .iter()
        .find(|p| p.id == id.trim())
        .unwrap_or(&PROVIDERS[0])
}

pub const CLAUDE_MODELS: [(&str, &str); 6] = [
    ("opus", "Claude Opus (latest)"),
    ("sonnet", "Claude Sonnet (latest)"),
    ("haiku", "Claude Haiku (latest)"),
    ("claude-opus-5-5", "claude-opus-5-5"),
    ("claude-sonnet-5-5", "claude-sonnet-5-5"),
    ("claude-haiku-5-5", "claude-haiku-5-5"),
];

/// Aliases Gemini CLI resolves to its current models.
pub const GEMINI_MODELS: [(&str, &str); 4] = [
    ("auto", "Gemini (auto)"),
    ("pro", "Gemini Pro (latest)"),
    ("flash", "Gemini Flash (latest)"),
    ("flash-lite", "Gemini Flash-Lite (latest)"),
];

/// Apps started from the macOS Finder get a minimal PATH, so the usual install folders are searched too.
fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for rel in [
            ".local/bin",
            ".npm-global/bin",
            ".bun/bin",
            ".cargo/bin",
            ".claude/local",
            ".opencode/bin",
        ] {
            dirs.push(home.join(rel));
        }
    }
    for abs in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
        dirs.push(PathBuf::from(abs));
    }
    dirs
}

pub fn find_program(program: &str) -> Option<PathBuf> {
    if program.contains('/') {
        let p = PathBuf::from(program);
        return p.is_file().then_some(p);
    }
    search_dirs()
        .into_iter()
        .map(|d| d.join(program))
        .find(|p| p.is_file())
}

/// Absolute path of the harness program when it is found, the bare name otherwise.
pub fn program_path(program: &str) -> String {
    find_program(program)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| program.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detected {
    pub id: &'static str,
    pub path: PathBuf,
    pub version: Option<String>,
}

/// Harnesses installed on this machine. Runs `--version` on each, so call it off the UI thread.
pub fn detect() -> Vec<Detected> {
    HARNESSES
        .iter()
        .filter_map(|h| {
            let path = find_program(h.program)?;
            let version = Command::new(&path)
                .arg("--version")
                .output()
                .ok()
                .filter(|o| o.status.success())
                .and_then(|o| {
                    String::from_utf8_lossy(&o.stdout)
                        .lines()
                        .next()
                        .map(|l| l.trim().to_string())
                })
                .filter(|v| !v.is_empty());
            Some(Detected {
                id: h.id,
                path,
                version,
            })
        })
        .collect()
}

/// `(id, label)` pairs offered for a profile. Network and CLI calls: call it off the UI thread.
pub fn list_models(
    harness: &str,
    provider_id: &str,
    base_url: &str,
    api_key: &str,
) -> Result<Vec<(String, String)>> {
    let harness = info(harness);
    if harness.id == ANTIGRAVITY {
        let path = find_program(harness.program).context("agy is not installed")?;
        let out = Command::new(path)
            .arg("models")
            .output()
            .context("failed to run agy models")?;
        if !out.status.success() {
            bail!(
                "agy models: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        return Ok(parse_agy_models(&String::from_utf8_lossy(&out.stdout)));
    }
    if harness.id == OPENCODE {
        let path = find_program(harness.program).context("opencode is not installed")?;
        let out = Command::new(path)
            .arg("models")
            .output()
            .context("failed to run opencode models")?;
        if !out.status.success() {
            bail!(
                "opencode models: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        return Ok(parse_opencode_models(&String::from_utf8_lossy(&out.stdout)));
    }
    if harness.id == GEMINI {
        return Ok(GEMINI_MODELS
            .iter()
            .map(|(id, l)| (id.to_string(), l.to_string()))
            .collect());
    }
    if harness.id != CLAUDE {
        return Ok(Vec::new());
    }
    let prov = provider(provider_id);
    let base = if base_url.trim().is_empty() {
        prov.default_base_url
    } else {
        base_url.trim()
    };
    let base = base.trim_end_matches('/');
    match prov.id {
        "" => Ok(CLAUDE_MODELS
            .iter()
            .map(|(id, l)| (id.to_string(), l.to_string()))
            .collect()),
        "openrouter" => {
            let json = curl_json(&format!("{base}/v1/models"), "")?;
            Ok(models_from_data(&json))
        }
        "ollama" => {
            let json = curl_json(&format!("{base}/api/tags"), "")?;
            Ok(json["models"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| m["name"].as_str())
                .map(|n| (n.to_string(), n.to_string()))
                .collect())
        }
        _ => {
            if base.is_empty() {
                bail!("set the gateway URL first");
            }
            let json = curl_json(&format!("{base}/v1/models"), api_key)?;
            Ok(models_from_data(&json))
        }
    }
}

fn curl_json(url: &str, bearer: &str) -> Result<Value> {
    let mut cmd = Command::new("curl");
    cmd.args(["-sS", "-f", "--max-time", "15", url]);
    if !bearer.trim().is_empty() {
        cmd.arg("-H")
            .arg(format!("Authorization: Bearer {}", bearer.trim()));
    }
    let out = cmd.output().context("failed to run curl")?;
    if !out.status.success() {
        bail!("{url}: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    serde_json::from_slice(&out.stdout).with_context(|| format!("{url} did not return JSON"))
}

fn models_from_data(json: &Value) -> Vec<(String, String)> {
    let mut models: Vec<(String, String)> = json["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m["id"].as_str()?;
            Some((id.to_string(), m["name"].as_str().unwrap_or(id).to_string()))
        })
        .collect();
    models.sort();
    models
}

/// `agy models` prints a header line, then one `id<TAB>label` line per model.
fn parse_agy_models(stdout: &str) -> Vec<(String, String)> {
    stdout
        .lines()
        .filter_map(|l| {
            let (id, label) = l.split_once('\t')?;
            let id = id.trim();
            (!id.is_empty()).then(|| (id.to_string(), label.trim().to_string()))
        })
        .collect()
}

/// `opencode models` prints one `provider/model` id per line.
fn parse_opencode_models(stdout: &str) -> Vec<(String, String)> {
    stdout
        .lines()
        .map(str::trim)
        .filter(|l| l.contains('/') && !l.contains(char::is_whitespace))
        .map(|l| (l.to_string(), l.to_string()))
        .collect()
}

/// Logo file for a harness/provider pair, when one ships with the app.
pub fn logo(harness: &str, provider_id: &str) -> &'static str {
    match provider(provider_id).id {
        "ollama" => "ollama",
        _ => info(harness).logo,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_harness_falls_back_to_claude() {
        assert_eq!(info("").id, CLAUDE);
        assert_eq!(info("nope").id, CLAUDE);
        assert_eq!(info("agy").program, "agy");
        assert_eq!(info("opencode").config_env, "OPENCODE_CONFIG_DIR");
    }

    #[test]
    fn parses_opencode_model_list() {
        let out = "opencode-go/glm-5.4\nanthropic/claude-opus-5-5\n\nWarning: something\n";
        assert_eq!(
            parse_opencode_models(out),
            vec![
                (
                    "opencode-go/glm-5.4".to_string(),
                    "opencode-go/glm-5.4".to_string()
                ),
                (
                    "anthropic/claude-opus-5-5".to_string(),
                    "anthropic/claude-opus-5-5".to_string()
                ),
            ]
        );
    }

    #[test]
    fn parses_agy_model_list() {
        let out = "Fetching available models...\ngemini-4-neon-high\tGemini 4 Neon (High)\nclaude-opus-5-5-low\tClaude Opus 5.5 (Low)\n";
        assert_eq!(
            parse_agy_models(out),
            vec![
                (
                    "gemini-4-neon-high".to_string(),
                    "Gemini 4 Neon (High)".to_string()
                ),
                (
                    "claude-opus-5-5-low".to_string(),
                    "Claude Opus 5.5 (Low)".to_string()
                ),
            ]
        );
    }

    #[test]
    fn reads_openai_style_model_lists() {
        let json: Value =
            serde_json::from_str(r#"{"data":[{"id":"b/x","name":"X"},{"id":"a/y"}]}"#).unwrap();
        assert_eq!(
            models_from_data(&json),
            vec![
                ("a/y".to_string(), "a/y".to_string()),
                ("b/x".to_string(), "X".to_string())
            ]
        );
    }
}
