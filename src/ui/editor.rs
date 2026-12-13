use std::collections::{BTreeSet, HashSet};

use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId};

use crate::ofs::Factory;
use crate::ui::theme;

pub const FONT_SIZE: f32 = 13.0;

const OFS_KEYS: &[&str] = &[
    // factory.yaml (OFS v0.1)
    "schemaVersion",
    "name",
    "description",
    "codeForges",
    "repositories",
    "owner",
    "codeForge",
    "deferred",
    "secrets",
    "mcpServers",
    "command",
    "args",
    "env",
    "url",
    "headers",
    "networkPolicy",
    "allowedHosts",
    "deniedHosts",
    "cloudProviders",
    "integrations",
    "workerDefaults",
    "scorerDefaults",
    "model",
    "harness",
    "type",
    "reasoningLevel",
    "auth",
    "source",
    "secretName",
    "runner",
    // blueprint
    "blueprint",
    "worker",
    "start",
    "stages",
    "displayName",
    "inputs",
    "outputs",
    "prompt",
    "file",
    "gates",
    "when",
    "to",
    "stage",
    "end",
    // worker.md
    "workerRole",
    "spawnableBy",
    "requiredRepos",
    // scorer.md
    "workers",
    "scopeMode",
    "output",
    "labels",
    "value",
    "score",
    "passingScore",
    "samplingRate",
    // benchmarks
    "correctnessScorer",
    "configurations",
    "tasks",
    "title",
    "successCriteria",
    "tags",
    "startingRepoRefs",
    // automations / webhooks / runners
    "enabled",
    "triggers",
    "provider",
    "event",
    "filter",
    "schedule",
    "cron",
    "authMode",
    "signatureScheme",
    "deliveryIdHeader",
    "setupCommands",
    "instanceShape",
    "capabilities",
    "platform",
    // Factoria local x-* extensions
    "x-blueprints",
    "x-branch",
    "x-budget-usd",
    "x-client",
    "x-command",
    "x-default-branch",
    "x-extends",
    "x-gate-policy",
    "x-model",
    "x-permission-mode",
    "x-allowed-tools",
    "x-profile",
    "x-run",
    "x-schedules",
    "x-scorers",
];

fn font() -> FontId {
    FontId::monospace(FONT_SIZE)
}

fn push(job: &mut LayoutJob, s: &str, color: Color32, bg: Color32) {
    if s.is_empty() {
        return;
    }
    job.append(
        s,
        0.0,
        TextFormat {
            font_id: font(),
            color,
            background: bg,
            ..Default::default()
        },
    );
}

/// Colours YAML, or Markdown with an optional YAML frontmatter. Lines listed in
/// `error_lines` (1-based) get a red background.
pub fn highlight(text: &str, markdown: bool, error_lines: &HashSet<usize>) -> LayoutJob {
    let mut job = LayoutJob::default();
    let mut frontmatter = 0;
    for (i, line) in text.split_inclusive('\n').enumerate() {
        let bg = if error_lines.contains(&(i + 1)) {
            theme::alpha(theme::rose(), 46)
        } else {
            Color32::TRANSPARENT
        };
        if markdown {
            let fence = line.trim_end() == "---";
            if fence && ((i == 0 && frontmatter == 0) || frontmatter == 1) {
                frontmatter += 1;
                push(&mut job, line, theme::text_muted(), bg);
            } else if frontmatter == 1 {
                yaml_line(&mut job, line, bg);
            } else {
                markdown_line(&mut job, line, bg);
            }
        } else {
            yaml_line(&mut job, line, bg);
        }
    }
    job
}

fn yaml_line(job: &mut LayoutJob, line: &str, bg: Color32) {
    let indent = line.len() - line.trim_start().len();
    push(job, &line[..indent], theme::text_primary(), bg);
    let mut rest = &line[indent..];
    if rest.starts_with('#') {
        push(job, rest, theme::text_muted(), bg);
        return;
    }
    if let Some(after) = rest.strip_prefix("- ") {
        push(job, "- ", theme::text_muted(), bg);
        rest = after;
    }
    if let Some(colon) = key_end(rest) {
        let key = &rest[..colon];
        let color = if key.starts_with("x-") {
            theme::teal()
        } else {
            theme::sky()
        };
        push(job, key, color, bg);
        push(job, ":", theme::text_muted(), bg);
        rest = &rest[colon + 1..];
    }
    let (value, comment) = match rest.find(" #") {
        Some(p) => rest.split_at(p),
        None => (rest, ""),
    };
    let v = value.trim();
    let color = if v.starts_with('"') || v.starts_with('\'') {
        theme::emerald()
    } else if v.parse::<f64>().is_ok() || matches!(v, "true" | "false" | "null" | "~" | "end") {
        theme::amber()
    } else if matches!(v, "|" | ">" | "|-" | ">-") {
        theme::text_muted()
    } else {
        theme::text_primary()
    };
    push(job, value, color, bg);
    push(job, comment, theme::text_muted(), bg);
}

fn key_end(s: &str) -> Option<usize> {
    let colon = s.find(':')?;
    let key = &s[..colon];
    let valid = !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_alphanumeric() || "-_.".contains(c));
    let followed = s[colon + 1..]
        .chars()
        .next()
        .is_none_or(char::is_whitespace);
    (valid && followed).then_some(colon)
}

fn markdown_line(job: &mut LayoutJob, line: &str, bg: Color32) {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        push(job, line, theme::accent(), bg);
        return;
    }
    let indent = line.len() - trimmed.len();
    push(job, &line[..indent], theme::text_primary(), bg);
    let mut rest = trimmed;
    for marker in ["- ", "* "] {
        if let Some(after) = rest.strip_prefix(marker) {
            push(job, marker, theme::text_muted(), bg);
            rest = after;
        }
    }
    let mut in_code = false;
    for (i, part) in rest.split('`').enumerate() {
        if i > 0 {
            push(job, "`", theme::text_muted(), bg);
            in_code = !in_code;
        }
        push(
            job,
            part,
            if in_code {
                theme::amber()
            } else {
                theme::text_primary()
            },
            bg,
        );
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '-' || c == '_'
}

/// Char index where the word ending at `cursor` starts, and that word.
pub fn word_before(text: &str, cursor: usize) -> (usize, String) {
    let chars: Vec<char> = text.chars().take(cursor).collect();
    let start = chars
        .iter()
        .rposition(|c| !is_word(*c))
        .map_or(0, |p| p + 1);
    (start, chars[start..].iter().collect())
}

/// OFS keys and the factory's worker, skill, stage and scorer names that start with `prefix`.
pub fn completions(factory: Option<&Factory>, prefix: &str) -> Vec<String> {
    let mut names: BTreeSet<String> = OFS_KEYS.iter().map(|s| s.to_string()).collect();
    if let Some(f) = factory {
        names.extend(f.workers.keys().cloned());
        names.extend(f.skills.keys().cloned());
        names.extend(f.workers.values().flat_map(|w| w.skills.keys().cloned()));
        names.extend(f.scorers.keys().cloned());
        names.extend(
            f.blueprint
                .iter()
                .chain(f.blueprints.values())
                .flat_map(|b| b.stages.keys().cloned()),
        );
    }
    let lower = prefix.to_lowercase();
    names
        .into_iter()
        .filter(|n| n.to_lowercase().starts_with(&lower) && *n != prefix)
        .take(12)
        .collect()
}

/// Whether char index `cursor` is in YAML: a YAML file, or a Markdown frontmatter.
pub fn in_yaml(text: &str, cursor: usize, markdown: bool) -> bool {
    if !markdown {
        return true;
    }
    let Some(body) = text.strip_prefix("---\n") else {
        return false;
    };
    let close = body.find("\n---").map_or(text.len(), |p| p + 4);
    byte_at(text, cursor) <= close
}

/// Byte offset of char index `idx`.
pub fn byte_at(text: &str, idx: usize) -> usize {
    text.char_indices().nth(idx).map_or(text.len(), |(b, _)| b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rendered(job: &LayoutJob) -> String {
        job.text.clone()
    }

    #[test]
    fn highlight_keeps_text_intact() {
        let md = "---\nname: a # c\nlist:\n  - x-k: \"v\"\n---\n# Title\nUse `code` here.\n";
        assert_eq!(rendered(&highlight(md, true, &HashSet::new())), md);
        let yaml = "a: 1\nurl: http://x\n- b\n";
        assert_eq!(rendered(&highlight(yaml, false, &HashSet::from([2]))), yaml);
    }

    #[test]
    fn word_and_completions() {
        assert_eq!(word_before("worker: impl", 12), (8, "impl".to_string()));
        assert_eq!(word_before("ab", 0), (0, String::new()));
        assert!(completions(None, "displ").contains(&"displayName".to_string()));
        assert_eq!(byte_at("é-a", 1), 2);
        let md = "---\nname: a\n---\nbody";
        assert!(in_yaml(md, 6, true));
        assert!(!in_yaml(md, 17, true));
        assert!(!in_yaml("body", 2, true));
    }
}
