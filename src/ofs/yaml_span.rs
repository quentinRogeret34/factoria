use std::collections::HashMap;

use marked_yaml::{LoadError, Node};

/// Maps dotted/indexed YAML paths (e.g. `blueprint.stages.migrate.to[0].stage`)
/// to 1-based line numbers in the source file.
#[derive(Debug, Default, Clone)]
pub struct YamlLineIndex {
    /// Path -> 1-based line of the value (or key if container).
    lines: HashMap<String, usize>,
    /// Path -> 1-based line of the mapping key itself.
    key_lines: HashMap<String, usize>,
    /// Line offset added to all parsed lines (e.g. for markdown frontmatter).
    line_offset: usize,
}

impl YamlLineIndex {
    /// Parse YAML text and index all paths with their 1-based line numbers.
    /// `line_offset` is 0 for standalone `.yaml` files, or `frontmatter_start_line`
    /// (0-based count of lines before the YAML content) for markdown frontmatter.
    pub fn parse(yaml: &str, line_offset: usize) -> Result<Self, (usize, String)> {
        if yaml.trim().is_empty() {
            return Ok(Self {
                lines: HashMap::new(),
                key_lines: HashMap::new(),
                line_offset,
            });
        }
        let node = marked_yaml::parse_yaml(0, yaml).map_err(|err| {
            let line = load_error_line(&err).unwrap_or(1) + line_offset;
            (line, err.to_string())
        })?;
        let mut index = Self {
            lines: HashMap::new(),
            key_lines: HashMap::new(),
            line_offset,
        };
        index.walk("", &node);
        Ok(index)
    }

    /// Look up the 1-based line number for a YAML path, falling back to ancestors, then `1 + line_offset`.
    pub fn line_of(&self, path: &str) -> usize {
        if let Some(&line) = self.lines.get(path) {
            return line;
        }
        if let Some(&line) = self.key_lines.get(path) {
            return line;
        }
        // Walk up ancestors so we still point to the closest enclosing block.
        let mut current = path;
        while let Some(pos) = current.rfind(['.', '[']) {
            current = &current[..pos];
            if let Some(&line) = self
                .key_lines
                .get(current)
                .or_else(|| self.lines.get(current))
            {
                return line;
            }
        }
        1 + self.line_offset
    }

    /// 1-based line of the mapping key at exactly `path`, without falling back to ancestors.
    pub fn exact_key_line(&self, path: &str) -> Option<usize> {
        self.key_lines.get(path).copied()
    }

    /// Look up the 1-based line number of a mapping key specifically.
    pub fn key_line_of(&self, path: &str) -> usize {
        if let Some(&line) = self.key_lines.get(path) {
            return line;
        }
        self.line_of(path)
    }

    fn walk(&mut self, prefix: &str, node: &Node) {
        if let Some(start) = node.span().start() {
            let line = start.line() + self.line_offset;
            if !prefix.is_empty() {
                self.lines.insert(prefix.to_string(), line);
            }
        }

        match node {
            Node::Mapping(map) => {
                for (k, v) in map.iter() {
                    let key_str = k.as_str();
                    let child_path = if prefix.is_empty() {
                        key_str.to_string()
                    } else {
                        format!("{prefix}.{key_str}")
                    };
                    if let Some(start) = k.span().start() {
                        let kline = start.line() + self.line_offset;
                        self.key_lines.insert(child_path.clone(), kline);
                        // Default value line to key line in case the value has no span (empty scalar).
                        self.lines.entry(child_path.clone()).or_insert(kline);
                    }
                    self.walk(&child_path, v);
                }
            }
            Node::Sequence(seq) => {
                for (idx, item) in seq.iter().enumerate() {
                    let child_path = format!("{prefix}[{idx}]");
                    self.walk(&child_path, item);
                }
            }
            Node::Scalar(_) => {}
        }
    }
}

fn load_error_line(err: &LoadError) -> Option<usize> {
    match err {
        LoadError::ScanError(marker, _) => Some(marker.line()),
        LoadError::DuplicateKey(inner) => inner.key.span().start().map(|m| m.line()),
        LoadError::UnexpectedAnchor(marker) => Some(marker.line()),
        LoadError::MappingKeyMustBeScalar(marker) => Some(marker.line()),
        LoadError::UnexpectedTag(marker) => Some(marker.line()),
        LoadError::TopLevelMustBeMapping(marker) => Some(marker.line()),
        _ => None,
    }
}

/// Result of splitting a Markdown file with optional YAML frontmatter (`---` ... `---`).
#[derive(Debug, Clone)]
pub struct MarkdownParts<'a> {
    /// Raw YAML frontmatter (without the `---` fences), if present.
    pub frontmatter: Option<&'a str>,
    /// 0-based line offset for the frontmatter YAML (so YAML line 1 maps to `1 + fm_line_offset`).
    pub fm_line_offset: usize,
    /// Markdown body content after frontmatter.
    pub body: &'a str,
    /// 1-based line number where the markdown body begins.
    pub body_start_line: usize,
}

/// Splits a markdown document into optional YAML frontmatter and body.
/// Returns `Err((line, message))` if an opening `---` fence is never closed.
pub fn split_frontmatter(input: &str) -> Result<MarkdownParts<'_>, (usize, String)> {
    // Strip UTF-8 BOM if present.
    let content = input.strip_prefix('\u{feff}').unwrap_or(input);

    // Check if the first line is `---` (allowing trailing whitespace or \r).
    let first_newline = content.find('\n');
    let first_line = match first_newline {
        Some(idx) => &content[..idx],
        None => content,
    };

    if first_line.trim_end_matches('\r').trim_end() != "---" {
        return Ok(MarkdownParts {
            frontmatter: None,
            fm_line_offset: 0,
            body: content,
            body_start_line: 1,
        });
    }

    let after_first = match first_newline {
        Some(idx) => &content[idx + 1..],
        None => {
            return Err((
                1,
                "unterminated YAML frontmatter: missing closing '---'".to_string(),
            ));
        }
    };

    // Scan line by line for closing `---` or `...`.
    let mut offset = 0usize;
    // 1-based line number of current line in `after_first`
    for (line_num, segment) in (2usize..).zip(after_first.split_inclusive('\n')) {
        let trimmed = segment.trim_end_matches(['\r', '\n']).trim_end();
        if trimmed == "---" || trimmed == "..." {
            let fm = &after_first[..offset];
            let body = &after_first[offset + segment.len()..];
            return Ok(MarkdownParts {
                frontmatter: Some(fm),
                fm_line_offset: 1, // Opening `---` is line 1, so YAML line 1 is file line 2.
                body,
                body_start_line: line_num + 1,
            });
        }
        offset += segment.len();
    }

    Err((
        1,
        "unterminated YAML frontmatter: missing closing '---'".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_nested_yaml_lines() {
        let yaml = "\
version: \"0.1\"
blueprint:
  worker: foreman
  stages:
    migrate:
      worker: implementer
      to:
        - stage: verify
          when: green
        - stage: migrate
          when: revise
";
        let idx = YamlLineIndex::parse(yaml, 0).unwrap();
        assert_eq!(idx.line_of("version"), 1);
        assert_eq!(idx.line_of("blueprint.worker"), 3);
        assert_eq!(idx.line_of("blueprint.stages.migrate.worker"), 6);
        assert_eq!(idx.line_of("blueprint.stages.migrate.to[0].stage"), 8);
        assert_eq!(idx.line_of("blueprint.stages.migrate.to[1].stage"), 10);
    }

    #[test]
    fn splits_frontmatter_with_line_offset() {
        let md = "---\nname: implementer\nmodel: claude-sonnet\n---\n# Prompt\nHello\n";
        let parts = split_frontmatter(md).unwrap();
        assert_eq!(parts.fm_line_offset, 1);
        assert_eq!(parts.body_start_line, 5);
        let idx = YamlLineIndex::parse(parts.frontmatter.unwrap(), parts.fm_line_offset).unwrap();
        assert_eq!(idx.line_of("name"), 2);
        assert_eq!(idx.line_of("model"), 3);
        assert_eq!(parts.body, "# Prompt\nHello\n");
    }

    #[test]
    fn handles_markdown_without_frontmatter() {
        let md = "# Just markdown\nNo frontmatter here.\n";
        let parts = split_frontmatter(md).unwrap();
        assert!(parts.frontmatter.is_none());
        assert_eq!(parts.body_start_line, 1);
        assert_eq!(parts.body, md);
    }

    #[test]
    fn errors_on_unterminated_frontmatter() {
        let md = "---\nname: broken\nno closing fence\n";
        let err = split_frontmatter(md).unwrap_err();
        assert_eq!(err.0, 1);
    }
}
