use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::ofs::types::*;
use crate::ofs::yaml_span::{split_frontmatter, YamlLineIndex};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ValidationError {
    pub file: PathBuf,
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: {}", self.file.display(), self.line, self.message)
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ValidationSummary {
    pub stages: usize,
    pub workers: usize,
    pub skills: usize,
    pub scorers: usize,
    pub benchmarks: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ValidationReport {
    pub valid: bool,
    pub factory_name: Option<String>,
    pub summary: ValidationSummary,
    pub errors: Vec<ValidationError>,
}

impl ValidationReport {
    pub fn is_ok(&self) -> bool {
        self.valid && self.errors.is_empty()
    }
}

/// Load and validate a factory directory, returning both the parsed `Factory` (if `factory.yaml`
/// could be parsed) and the full `ValidationReport`.
pub fn load_and_validate(root: &Path) -> (Option<Factory>, ValidationReport) {
    let mut visited = BTreeSet::new();
    load_and_validate_inner(root, &mut visited)
}

fn load_and_validate_inner(
    root: &Path,
    visited: &mut BTreeSet<PathBuf>,
) -> (Option<Factory>, ValidationReport) {
    let mut errors = Vec::new();
    let canonical_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    visited.insert(canonical_root.clone());

    if !root.exists() {
        errors.push(ValidationError {
            file: root.to_path_buf(),
            line: 1,
            message: "factory directory does not exist".to_string(),
        });
        return (
            None,
            ValidationReport {
                valid: false,
                factory_name: None,
                summary: ValidationSummary::default(),
                errors,
            },
        );
    }

    if !root.is_dir() {
        errors.push(ValidationError {
            file: root.to_path_buf(),
            line: 1,
            message: "factory path is not a directory".to_string(),
        });
        return (
            None,
            ValidationReport {
                valid: false,
                factory_name: None,
                summary: ValidationSummary::default(),
                errors,
            },
        );
    }

    // 1. Parse factory.yaml
    let factory_rel = PathBuf::from("factory.yaml");
    let factory_path = root.join(&factory_rel);
    if !factory_path.is_file() {
        errors.push(ValidationError {
            file: factory_rel,
            line: 1,
            message: "missing required factory.yaml".to_string(),
        });
        return (
            None,
            ValidationReport {
                valid: false,
                factory_name: None,
                summary: ValidationSummary::default(),
                errors,
            },
        );
    }

    let factory_text = match fs::read_to_string(&factory_path) {
        Ok(t) => t,
        Err(e) => {
            errors.push(ValidationError {
                file: factory_rel,
                line: 1,
                message: format!("failed to read factory.yaml: {e}"),
            });
            return (
                None,
                ValidationReport {
                    valid: false,
                    factory_name: None,
                    summary: ValidationSummary::default(),
                    errors,
                },
            );
        }
    };

    let factory_idx = match YamlLineIndex::parse(&factory_text, 0) {
        Ok(idx) => idx,
        Err((line, msg)) => {
            errors.push(ValidationError {
                file: factory_rel,
                line,
                message: format!("invalid YAML: {msg}"),
            });
            return (
                None,
                ValidationReport {
                    valid: false,
                    factory_name: None,
                    summary: ValidationSummary::default(),
                    errors,
                },
            );
        }
    };

    let mut raw_factory: RawFactoryConfig = match serde_yaml::from_str(&factory_text) {
        Ok(f) => f,
        Err(e) => {
            let line = e.location().map(|l| l.line()).unwrap_or(1);
            errors.push(ValidationError {
                file: factory_rel,
                line,
                message: format!("failed to parse factory.yaml: {e}"),
            });
            return (
                None,
                ValidationReport {
                    valid: false,
                    factory_name: None,
                    summary: ValidationSummary::default(),
                    errors,
                },
            );
        }
    };

    // Validate schemaVersion / version
    let schema_version = match raw_factory.schema_version.as_deref() {
        Some("0.1") => "0.1".to_string(),
        Some(other) => {
            let line = if factory_idx.key_line_of("schemaVersion") > 1
                || factory_text.contains("schemaVersion")
            {
                factory_idx.line_of("schemaVersion")
            } else {
                factory_idx.line_of("version")
            };
            errors.push(ValidationError {
                file: factory_rel.clone(),
                line,
                message: format!("unsupported OFS schemaVersion '{other}' (expected \"0.1\")"),
            });
            other.to_string()
        }
        None => {
            errors.push(ValidationError {
                file: factory_rel.clone(),
                line: 1,
                message: "missing required 'schemaVersion' (or 'version') field".to_string(),
            });
            String::new()
        }
    };

    let factory_name = raw_factory
        .name
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            root.file_name()
                .and_then(|n| n.to_str())
                .map(ToString::to_string)
        })
        .unwrap_or_else(|| "factory".to_string());

    // Build repositories list & check duplicates
    let mut repositories = Vec::new();
    let mut repo_lines: BTreeMap<String, usize> = BTreeMap::new();
    for (idx, entry) in raw_factory.repositories.into_iter().enumerate() {
        let repo = match entry {
            RawRepositoryEntry::Name(name) => RepositoryConfig {
                name,
                owner: None,
                code_forge: None,
                deferred: None,
                url: None,
                default_branch: None,
                extensions: BTreeMap::new(),
            },
            RawRepositoryEntry::Object(obj) => RepositoryConfig {
                name: obj.name,
                owner: obj.owner,
                code_forge: obj.code_forge,
                deferred: obj.deferred,
                url: obj.url,
                default_branch: obj.default_branch,
                extensions: extract_extensions(obj.extra),
            },
        };
        let line = factory_idx.line_of(&format!("repositories[{idx}].name"));
        if repo.name.trim().is_empty() {
            errors.push(ValidationError {
                file: factory_rel.clone(),
                line,
                message: "repository name must not be empty".to_string(),
            });
        } else if repo_lines.contains_key(&repo.name) {
            errors.push(ValidationError {
                file: factory_rel.clone(),
                line,
                message: format!("duplicate repository '{}'", repo.name),
            });
        } else {
            repo_lines.insert(repo.name.clone(), line);
        }
        repositories.push(repo);
    }
    let repo_names: BTreeSet<String> = repo_lines.keys().cloned().collect();

    // 2. Parse targets.local.yaml (optional)
    let targets = load_targets_local(root, &repo_lines, &factory_rel, &mut errors);

    // 2b. Resolve `x-extends` parent factories/templates (base -> child override).
    let mut inherited_skills: BTreeMap<String, SkillDoc> = BTreeMap::new();
    let mut inherited_workers: BTreeMap<String, WorkerDoc> = BTreeMap::new();
    let mut inherited_scorers: BTreeMap<String, ScorerDoc> = BTreeMap::new();
    let mut inherited_blueprint: Option<BlueprintConfig> = None;
    let mut inherited_blueprints: BTreeMap<String, BlueprintConfig> = BTreeMap::new();
    let mut inherited_worker_defaults: Option<WorkerDefaults> = None;
    let mut inherited_scorer_defaults: Option<ScorerDefaults> = None;
    let mut inherited_governance: Option<GovernanceConfig> = None;
    let mut inherited_extensions: Extensions = BTreeMap::new();

    for parent_spec in parse_extends_list(raw_factory.extra.get("x-extends")) {
        let parent_dir = if Path::new(&parent_spec).is_absolute() {
            PathBuf::from(&parent_spec)
        } else {
            root.join(&parent_spec)
        };
        let parent_canonical = fs::canonicalize(&parent_dir).unwrap_or_else(|_| parent_dir.clone());
        let line = factory_idx.line_of("x-extends");
        if visited.contains(&parent_canonical) {
            errors.push(ValidationError {
                file: factory_rel.clone(),
                line,
                message: format!("cyclic x-extends reference to '{}'", parent_spec),
            });
            continue;
        }
        if !parent_dir.is_dir() {
            errors.push(ValidationError {
                file: factory_rel.clone(),
                line,
                message: format!("x-extends path '{}' does not exist", parent_spec),
            });
            continue;
        }
        let (parent_opt, parent_report) = load_and_validate_inner(&parent_dir, visited);
        for err in parent_report.errors {
            errors.push(ValidationError {
                file: factory_rel.clone(),
                line,
                message: format!("in x-extends '{}': {}", parent_spec, err),
            });
        }
        if let Some(parent) = parent_opt {
            let p_root = parent.root.clone();
            for (k, mut sk) in parent.skills {
                sk.source_file = absolutize(&p_root, &sk.source_file);
                inherited_skills.insert(k, sk);
            }
            for (k, mut wk) in parent.workers {
                wk.source_file = absolutize(&p_root, &wk.source_file);
                for sk in wk.skills.values_mut() {
                    sk.source_file = absolutize(&p_root, &sk.source_file);
                }
                inherited_workers.insert(k, wk);
            }
            for (k, mut sc) in parent.scorers {
                sc.source_file = absolutize(&p_root, &sc.source_file);
                inherited_scorers.insert(k, sc);
            }
            if let Some(mut bp) = parent.blueprint {
                absolutize_blueprint(&p_root, &mut bp);
                inherited_blueprint = Some(bp);
            }
            for (k, mut bp) in parent.blueprints {
                absolutize_blueprint(&p_root, &mut bp);
                inherited_blueprints.insert(k, bp);
            }
            if let Some(wd) = parent.worker_defaults {
                inherited_worker_defaults =
                    Some(merge_worker_defaults(inherited_worker_defaults, wd));
            }
            if let Some(sd) = parent.scorer_defaults {
                inherited_scorer_defaults =
                    Some(merge_scorer_defaults(inherited_scorer_defaults, sd));
            }
            if let Some(gov) = parent.governance {
                inherited_governance = Some(merge_governance(inherited_governance, gov));
            }
            for (k, v) in parent.extensions {
                if k != "x-extends" {
                    inherited_extensions.insert(k, v);
                }
            }
        }
    }

    // 3. Parse factory-level skills (`skills/<skill>/SKILL.md`), merged with inherited skills
    let local_skills = load_skills_dir(root, Path::new("skills"), &mut errors);
    let mut skills = inherited_skills;
    skills.extend(local_skills);

    // 4. Parse workers (`workers/<name>/worker.md` + `workers/<name>/skills/<skill>/SKILL.md`)
    let has_blueprint = raw_factory.blueprint.is_some()
        || !raw_factory.x_blueprints.is_empty()
        || inherited_blueprint.is_some()
        || !inherited_blueprints.is_empty();
    let local_workers = load_workers(root, &repo_names, &skills, has_blueprint, &mut errors);
    let mut workers = inherited_workers;
    workers.extend(local_workers);

    // 5. Parse blueprints & standalone stages (`stages/<name>.md`). Extra blueprints go
    // first so the stage files they use are not picked up as orphans of the default one.
    let mut referenced_stage_files = BTreeSet::new();
    let mut blueprints = inherited_blueprints;
    for (name, raw_bp) in std::mem::take(&mut raw_factory.x_blueprints) {
        if name == crate::ofs::DEFAULT_BLUEPRINT {
            errors.push(ValidationError {
                file: factory_rel.clone(),
                line: factory_idx.key_line_of(&format!("x-blueprints.{name}")),
                message: format!("'{name}' is reserved for the main blueprint"),
            });
            continue;
        }
        if let Some(bp) = load_blueprint_and_stages(
            root,
            Some(raw_bp),
            &format!("x-blueprints.{name}"),
            false,
            &mut referenced_stage_files,
            &factory_rel,
            &factory_idx,
            &workers,
            &mut errors,
        ) {
            blueprints.insert(name, bp);
        }
    }
    let local_blueprint = load_blueprint_and_stages(
        root,
        raw_factory.blueprint,
        "blueprint",
        true,
        &mut referenced_stage_files,
        &factory_rel,
        &factory_idx,
        &workers,
        &mut errors,
    );
    let blueprint = local_blueprint.or(inherited_blueprint);

    let stage_names: BTreeSet<String> = blueprint
        .iter()
        .chain(blueprints.values())
        .flat_map(|bp| bp.stages.keys().cloned())
        .collect();

    // 6. Parse scorers (`scorers/<slug>/scorer.md`), merged with inherited scorers
    let local_scorers = load_scorers(root, &workers, &stage_names, &mut errors);
    let mut scorers = inherited_scorers;
    scorers.extend(local_scorers);

    // 7. Parse benchmarks (`benchmarks/<suite>/suite.yaml` + `tasks/<task>.yaml`)
    let benchmarks = load_benchmarks(
        root,
        &repo_names,
        &workers,
        &stage_names,
        &scorers,
        &mut errors,
    );

    let total_skills = skills.len() + workers.values().map(|w| w.skills.len()).sum::<usize>();
    let summary = ValidationSummary {
        stages: stage_names.len(),
        workers: workers.len(),
        skills: total_skills,
        scorers: scorers.len(),
        benchmarks: benchmarks.len(),
    };

    let local_worker_defaults = raw_factory.worker_defaults.map(|d| WorkerDefaults {
        model: d.model,
        harness: d.harness,
        permission_mode: d.permission_mode,
        allowed_tools: d.allowed_tools,
        extensions: extract_extensions(d.extra),
    });
    let worker_defaults = match local_worker_defaults {
        Some(local) => Some(merge_worker_defaults(inherited_worker_defaults, local)),
        None => inherited_worker_defaults,
    };

    let local_scorer_defaults = raw_factory.scorer_defaults.map(|d| ScorerDefaults {
        model: d.model,
        sampling_rate: d.sampling_rate,
        extensions: extract_extensions(d.extra),
    });
    let scorer_defaults = match local_scorer_defaults {
        Some(local) => Some(merge_scorer_defaults(inherited_scorer_defaults, local)),
        None => inherited_scorer_defaults,
    };

    let local_governance = raw_factory.governance.map(|g| GovernanceConfig {
        permission_mode: g.permission_mode,
        allowed_tools: g.allowed_tools,
        extensions: extract_extensions(g.extra),
    });
    let governance = match local_governance {
        Some(local) => Some(merge_governance(inherited_governance, local)),
        None => inherited_governance,
    };

    let mut extensions = inherited_extensions;
    extensions.extend(extract_extensions(raw_factory.extra));

    visited.remove(&canonical_root);

    if let Some(Err(message)) = extensions.get("x-run").map(RunEndPolicy::from_yaml) {
        errors.push(ValidationError {
            file: factory_rel.clone(),
            line: factory_idx.key_line_of("x-run"),
            message,
        });
    }

    if let Some(raw) = extensions.get("x-schedules") {
        let known = |b: &str| b == DEFAULT_BLUEPRINT || blueprints.contains_key(b);
        let problem = match ScheduleSpec::list_from_yaml(raw) {
            Err(message) => Some(message),
            Ok(specs) => specs.iter().find_map(|s| {
                s.blueprint
                    .as_deref()
                    .filter(|b| !known(b))
                    .map(|b| format!("x-schedules.{}: unknown blueprint '{b}'", s.name))
            }),
        };
        if let Some(message) = problem {
            errors.push(ValidationError {
                file: factory_rel.clone(),
                line: factory_idx.key_line_of("x-schedules"),
                message,
            });
        }
    }

    let factory = Factory {
        root: root.to_path_buf(),
        name: factory_name.clone(),
        schema_version,
        description: raw_factory.description,
        repositories,
        targets,
        worker_defaults,
        scorer_defaults,
        governance,
        blueprint,
        blueprints,
        workers,
        skills,
        scorers,
        benchmarks,
        extensions,
    };

    // Sort errors deterministically by (file, line, message)
    errors.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then(a.line.cmp(&b.line))
            .then(a.message.cmp(&b.message))
    });

    let report = ValidationReport {
        valid: errors.is_empty(),
        factory_name: Some(factory_name),
        summary,
        errors,
    };

    (Some(factory), report)
}

fn load_targets_local(
    root: &Path,
    factory_repo_lines: &BTreeMap<String, usize>,
    factory_rel: &Path,
    errors: &mut Vec<ValidationError>,
) -> Option<TargetsLocal> {
    let rel = PathBuf::from("targets.local.yaml");
    let path = root.join(&rel);
    if !path.is_file() {
        return None;
    }

    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            errors.push(ValidationError {
                file: rel,
                line: 1,
                message: format!("failed to read targets.local.yaml: {e}"),
            });
            return None;
        }
    };

    let idx = match YamlLineIndex::parse(&text, 0) {
        Ok(i) => i,
        Err((line, msg)) => {
            errors.push(ValidationError {
                file: rel,
                line,
                message: format!("invalid YAML: {msg}"),
            });
            return None;
        }
    };

    let raw: RawTargetsLocal = match serde_yaml::from_str(&text) {
        Ok(r) => r,
        Err(e) => {
            let line = e.location().map(|l| l.line()).unwrap_or(1);
            errors.push(ValidationError {
                file: rel,
                line,
                message: format!("failed to parse targets.local.yaml: {e}"),
            });
            return None;
        }
    };

    let mut mapped = BTreeMap::new();
    for (repo_name, local_path) in &raw.repositories {
        let line = idx.line_of(&format!("repositories.{repo_name}"));
        if !factory_repo_lines.contains_key(repo_name) {
            errors.push(ValidationError {
                file: rel.clone(),
                line,
                message: format!(
                    "repository '{repo_name}' in targets.local.yaml is not declared in factory.yaml"
                ),
            });
        }
        if local_path.trim().is_empty() {
            errors.push(ValidationError {
                file: rel.clone(),
                line,
                message: format!("local path for repository '{repo_name}' must not be empty"),
            });
        }
        mapped.insert(repo_name.clone(), PathBuf::from(local_path));
    }

    for (repo_name, &factory_line) in factory_repo_lines {
        if !raw.repositories.contains_key(repo_name) {
            errors.push(ValidationError {
                file: factory_rel.to_path_buf(),
                line: factory_line,
                message: format!(
                    "repository '{repo_name}' declared in factory.yaml is missing from targets.local.yaml"
                ),
            });
        }
    }

    Some(TargetsLocal {
        repositories: mapped,
        extensions: extract_extensions(raw.extra),
    })
}

fn load_skills_dir(
    root: &Path,
    rel_dir: &Path,
    errors: &mut Vec<ValidationError>,
) -> BTreeMap<String, SkillDoc> {
    let mut skills = BTreeMap::new();
    let dir = root.join(rel_dir);
    if !dir.is_dir() {
        return skills;
    }

    for entry in sorted_dir_entries(&dir) {
        if !entry.is_dir() {
            continue;
        }
        let slug = match entry.file_name().and_then(|n| n.to_str()) {
            Some(s) => s.to_string(),
            None => continue,
        };
        let rel_file = rel_dir.join(&slug).join("SKILL.md");
        let file_path = root.join(&rel_file);
        if !file_path.is_file() {
            errors.push(ValidationError {
                file: rel_file,
                line: 1,
                message: format!("skill directory '{slug}' is missing SKILL.md"),
            });
            continue;
        }
        if let Some(doc) = parse_skill_file(&file_path, &rel_file, &slug, errors) {
            skills.insert(slug, doc);
        }
    }

    skills
}

fn parse_skill_file(
    abs_path: &Path,
    rel_path: &Path,
    slug: &str,
    errors: &mut Vec<ValidationError>,
) -> Option<SkillDoc> {
    let text = match fs::read_to_string(abs_path) {
        Ok(t) => t,
        Err(e) => {
            errors.push(ValidationError {
                file: rel_path.to_path_buf(),
                line: 1,
                message: format!("failed to read skill file: {e}"),
            });
            return None;
        }
    };

    let parts = match split_frontmatter(&text) {
        Ok(p) => p,
        Err((line, msg)) => {
            errors.push(ValidationError {
                file: rel_path.to_path_buf(),
                line,
                message: msg,
            });
            return None;
        }
    };

    let raw_fm = if let Some(fm) = parts.frontmatter {
        if let Err((line, msg)) = YamlLineIndex::parse(fm, parts.fm_line_offset) {
            errors.push(ValidationError {
                file: rel_path.to_path_buf(),
                line,
                message: format!("invalid YAML frontmatter: {msg}"),
            });
            return None;
        }
        match serde_yaml::from_str::<RawSkillFrontmatter>(fm) {
            Ok(v) => v,
            Err(e) => {
                let line = e.location().map(|l| l.line()).unwrap_or(1) + parts.fm_line_offset;
                errors.push(ValidationError {
                    file: rel_path.to_path_buf(),
                    line,
                    message: format!("invalid skill frontmatter: {e}"),
                });
                return None;
            }
        }
    } else {
        RawSkillFrontmatter::default()
    };

    if parts.body.trim().is_empty() {
        errors.push(ValidationError {
            file: rel_path.to_path_buf(),
            line: parts.body_start_line,
            message: format!("skill '{slug}' has an empty markdown body"),
        });
    }

    Some(SkillDoc {
        name: raw_fm.name.unwrap_or_else(|| slug.to_string()),
        source_file: rel_path.to_path_buf(),
        description: raw_fm.description,
        body: parts.body.to_string(),
        extensions: extract_extensions(raw_fm.extra),
    })
}

fn load_workers(
    root: &Path,
    repo_names: &BTreeSet<String>,
    factory_skills: &BTreeMap<String, SkillDoc>,
    has_blueprint: bool,
    errors: &mut Vec<ValidationError>,
) -> BTreeMap<String, WorkerDoc> {
    let mut workers = BTreeMap::new();
    let workers_dir = root.join("workers");
    if !workers_dir.is_dir() {
        return workers;
    }

    for entry in sorted_dir_entries(&workers_dir) {
        if !entry.is_dir() {
            continue;
        }
        let slug = match entry.file_name().and_then(|n| n.to_str()) {
            Some(s) => s.to_string(),
            None => continue,
        };
        let rel_file = PathBuf::from("workers").join(&slug).join("worker.md");
        let abs_file = root.join(&rel_file);
        if !abs_file.is_file() {
            errors.push(ValidationError {
                file: rel_file,
                line: 1,
                message: format!("worker directory '{slug}' is missing worker.md"),
            });
            continue;
        }

        let text = match fs::read_to_string(&abs_file) {
            Ok(t) => t,
            Err(e) => {
                errors.push(ValidationError {
                    file: rel_file,
                    line: 1,
                    message: format!("failed to read worker.md: {e}"),
                });
                continue;
            }
        };

        let parts = match split_frontmatter(&text) {
            Ok(p) => p,
            Err((line, msg)) => {
                errors.push(ValidationError {
                    file: rel_file,
                    line,
                    message: msg,
                });
                continue;
            }
        };

        let (raw_fm, fm_idx) = if let Some(fm) = parts.frontmatter {
            let idx = match YamlLineIndex::parse(fm, parts.fm_line_offset) {
                Ok(i) => i,
                Err((line, msg)) => {
                    errors.push(ValidationError {
                        file: rel_file,
                        line,
                        message: format!("invalid YAML frontmatter: {msg}"),
                    });
                    continue;
                }
            };
            let parsed = match serde_yaml::from_str::<RawWorkerFrontmatter>(fm) {
                Ok(v) => v,
                Err(e) => {
                    let line = e.location().map(|l| l.line()).unwrap_or(1) + parts.fm_line_offset;
                    errors.push(ValidationError {
                        file: rel_file,
                        line,
                        message: format!("invalid worker frontmatter: {e}"),
                    });
                    continue;
                }
            };
            (parsed, idx)
        } else {
            (RawWorkerFrontmatter::default(), YamlLineIndex::default())
        };

        if let Some(role) = raw_fm.worker_role.as_deref() {
            const ROLES: [&str; 7] = [
                "foreman",
                "triage",
                "spec",
                "implement",
                "review",
                "verify",
                "custom",
            ];
            if !ROLES.contains(&role) {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: fm_idx.line_of("workerRole"),
                    message: format!(
                        "invalid workerRole '{role}' (expected one of: {})",
                        ROLES.join(", ")
                    ),
                });
            }
        }

        if has_blueprint {
            if let Some(ref spawnable) = raw_fm.spawnable_by {
                if !spawnable.is_empty() {
                    errors.push(ValidationError {
                        file: rel_file.clone(),
                        line: fm_idx.key_line_of("spawnableBy"),
                        message: "'spawnableBy' is forbidden when a blueprint is defined"
                            .to_string(),
                    });
                }
            }
        }

        let required_repos = raw_fm.required_repos.unwrap_or_default();
        for (i, repo) in required_repos.iter().enumerate() {
            if !repo_names.contains(repo) {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: fm_idx.line_of(&format!("requiredRepos[{i}]")),
                    message: format!("worker '{slug}' references unknown requiredRepo '{repo}'"),
                });
            }
        }

        if parts.body.trim().is_empty() {
            errors.push(ValidationError {
                file: rel_file.clone(),
                line: parts.body_start_line,
                message: format!("worker '{slug}' has an empty prompt body"),
            });
        }

        let worker_skills_rel = PathBuf::from("workers").join(&slug).join("skills");
        let worker_skills = load_skills_dir(root, &worker_skills_rel, errors);

        let declared_skills = raw_fm.skills.unwrap_or_default();
        for (i, skill_name) in declared_skills.iter().enumerate() {
            if !worker_skills.contains_key(skill_name) && !factory_skills.contains_key(skill_name) {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: fm_idx.line_of(&format!("skills[{i}]")),
                    message: format!("worker '{slug}' references unknown skill '{skill_name}'"),
                });
            }
        }

        workers.insert(
            slug.clone(),
            WorkerDoc {
                name: raw_fm.name.unwrap_or(slug),
                worker_role: raw_fm.worker_role,
                source_file: rel_file,
                description: raw_fm.description,
                model: raw_fm.model,
                harness: raw_fm.harness,
                spawnable_by: raw_fm.spawnable_by,
                required_repos,
                permission_mode: raw_fm.permission_mode,
                allowed_tools: raw_fm.allowed_tools,
                tools: raw_fm.tools,
                declared_skills,
                skills: worker_skills,
                prompt: parts.body.to_string(),
                extensions: extract_extensions(raw_fm.extra),
            },
        );
    }

    workers
}

struct StageValidationMeta {
    source_file: PathBuf,
    line_idx: YamlLineIndex,
    prefix: String,
    raw_to: Option<RawTransitions>,
    has_explicit_worker: bool,
}

#[allow(clippy::too_many_arguments)]
fn load_blueprint_and_stages(
    root: &Path,
    raw_bp: Option<RawBlueprintConfig>,
    key: &str,
    load_orphans: bool,
    referenced_stage_files: &mut BTreeSet<PathBuf>,
    factory_rel: &Path,
    factory_idx: &YamlLineIndex,
    workers: &BTreeMap<String, WorkerDoc>,
    errors: &mut Vec<ValidationError>,
) -> Option<BlueprintConfig> {
    let mut stages: BTreeMap<String, StageConfig> = BTreeMap::new();
    let mut stage_metas: BTreeMap<String, StageValidationMeta> = BTreeMap::new();

    let (bp_worker, bp_start, bp_extensions) = if let Some(bp) = raw_bp {
        // Validate blueprint.worker if set
        if let Some(ref w) = bp.worker {
            if !workers.contains_key(w) {
                errors.push(ValidationError {
                    file: factory_rel.to_path_buf(),
                    line: factory_idx.line_of(&format!("{key}.worker")),
                    message: format!("{key} references unknown worker '{w}'"),
                });
            }
        }

        let start_target = bp.start.map(|s| match s {
            RawStartTransition::Stage(t) => t,
            RawStartTransition::Object { to } => to,
        });

        for (stage_name, raw_stage) in bp.stages {
            let prefix = format!("{key}.stages.{stage_name}");
            validate_stage_name(
                &stage_name,
                factory_rel,
                factory_idx.key_line_of(&prefix),
                errors,
            );

            let (prompt_text, prompt_file) = resolve_stage_prompt(
                root,
                raw_stage.prompt,
                factory_rel,
                factory_idx,
                &prefix,
                referenced_stage_files,
                errors,
            );

            let transitions = parse_transitions(raw_stage.to.as_ref());
            let gates = convert_gates(raw_stage.gates);
            let has_explicit_worker = raw_stage.worker.is_some();

            stages.insert(
                stage_name.clone(),
                StageConfig {
                    name: stage_name.clone(),
                    display_name: raw_stage.display_name,
                    description: raw_stage.description,
                    source_file: factory_rel.to_path_buf(),
                    worker: raw_stage.worker,
                    inputs: raw_stage.inputs,
                    prompt: prompt_text,
                    prompt_file,
                    outputs: raw_stage.outputs,
                    gates,
                    transitions,
                    extensions: extract_extensions(raw_stage.extra),
                },
            );
            stage_metas.insert(
                stage_name,
                StageValidationMeta {
                    source_file: factory_rel.to_path_buf(),
                    line_idx: factory_idx.clone(),
                    prefix,
                    raw_to: raw_stage.to,
                    has_explicit_worker,
                },
            );
        }

        (bp.worker, start_target, extract_extensions(bp.extra))
    } else {
        // Still check if standalone stages/ exists even without blueprint section
        let stages_dir = root.join("stages");
        if !stages_dir.is_dir() {
            return None;
        }
        (None, None, BTreeMap::new())
    };

    // Load standalone `stages/<name>.md` files not already consumed as `prompt: { file: ... }`
    let stages_dir = root.join("stages");
    if stages_dir.is_dir() {
        for entry in sorted_dir_entries(&stages_dir) {
            if !entry.is_file() {
                continue;
            }
            if entry.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            let stem = match entry.file_stem().and_then(|s| s.to_str()) {
                Some(s) => s.to_string(),
                None => continue,
            };
            let rel_file = PathBuf::from("stages").join(format!("{stem}.md"));
            if referenced_stage_files.contains(&rel_file) && !stages.contains_key(&stem) {
                continue;
            }

            let text = match fs::read_to_string(&entry) {
                Ok(t) => t,
                Err(e) => {
                    errors.push(ValidationError {
                        file: rel_file,
                        line: 1,
                        message: format!("failed to read stage file: {e}"),
                    });
                    continue;
                }
            };

            let parts = match split_frontmatter(&text) {
                Ok(p) => p,
                Err((line, msg)) => {
                    errors.push(ValidationError {
                        file: rel_file,
                        line,
                        message: msg,
                    });
                    continue;
                }
            };

            let (raw_fm, fm_idx) = if let Some(fm) = parts.frontmatter {
                let idx = match YamlLineIndex::parse(fm, parts.fm_line_offset) {
                    Ok(i) => i,
                    Err((line, msg)) => {
                        errors.push(ValidationError {
                            file: rel_file,
                            line,
                            message: format!("invalid YAML frontmatter: {msg}"),
                        });
                        continue;
                    }
                };
                let parsed = match serde_yaml::from_str::<RawStageConfig>(fm) {
                    Ok(v) => v,
                    Err(e) => {
                        let line =
                            e.location().map(|l| l.line()).unwrap_or(1) + parts.fm_line_offset;
                        errors.push(ValidationError {
                            file: rel_file,
                            line,
                            message: format!("invalid stage frontmatter: {e}"),
                        });
                        continue;
                    }
                };
                (parsed, idx)
            } else {
                (RawStageConfig::default(), YamlLineIndex::default())
            };

            let stage_name = raw_fm.name.clone().unwrap_or(stem);
            if !load_orphans && !stages.contains_key(&stage_name) {
                continue;
            }
            if !load_orphans {
                referenced_stage_files.insert(rel_file.clone());
            }
            if let Some(existing) = stages.get_mut(&stage_name) {
                // Merge body into existing stage if prompt was not set inline
                if existing.prompt.is_none() && !parts.body.trim().is_empty() {
                    existing.prompt = Some(parts.body.to_string());
                    existing.prompt_file = Some(rel_file);
                }
            } else {
                validate_stage_name(&stage_name, &rel_file, 1, errors);
                let transitions = parse_transitions(raw_fm.to.as_ref());
                let gates = convert_gates(raw_fm.gates);
                let has_explicit_worker = raw_fm.worker.is_some();
                let body_prompt = if !parts.body.trim().is_empty() {
                    Some(parts.body.to_string())
                } else {
                    match raw_fm.prompt {
                        Some(StagePrompt::Inline(s)) => Some(s),
                        _ => None,
                    }
                };

                stages.insert(
                    stage_name.clone(),
                    StageConfig {
                        name: stage_name.clone(),
                        display_name: raw_fm.display_name,
                        description: raw_fm.description,
                        source_file: rel_file.clone(),
                        worker: raw_fm.worker,
                        inputs: raw_fm.inputs,
                        prompt: body_prompt,
                        prompt_file: Some(rel_file.clone()),
                        outputs: raw_fm.outputs,
                        gates,
                        transitions,
                        extensions: extract_extensions(raw_fm.extra),
                    },
                );
                stage_metas.insert(
                    stage_name,
                    StageValidationMeta {
                        source_file: rel_file,
                        line_idx: fm_idx,
                        prefix: String::new(),
                        raw_to: raw_fm.to,
                        has_explicit_worker,
                    },
                );
            }
        }
    }

    // Validate blueprint.start
    if let Some(ref start) = bp_start {
        if start != "end" && !stages.contains_key(start) {
            let line = if factory_idx.line_of(&format!("{key}.start.to")) > 1
                || factory_idx.key_line_of(&format!("{key}.start.to")) > 1
            {
                factory_idx.line_of(&format!("{key}.start.to"))
            } else {
                factory_idx.line_of(&format!("{key}.start"))
            };
            errors.push(ValidationError {
                file: factory_rel.to_path_buf(),
                line,
                message: format!("{key}.start.to references unknown stage '{start}'"),
            });
        }
    } else if !stages.is_empty() {
        errors.push(ValidationError {
            file: factory_rel.to_path_buf(),
            line: factory_idx.key_line_of(key),
            message: format!("{key} defines stages but is missing 'start.to'"),
        });
    }

    // Validate every stage's worker, transitions, and gates
    let stage_names: BTreeSet<String> = stages.keys().cloned().collect();
    for (stage_name, stage) in &stages {
        let meta = match stage_metas.get(stage_name) {
            Some(m) => m,
            None => continue,
        };
        let path_for = |field: &str| {
            if meta.prefix.is_empty() {
                field.to_string()
            } else {
                format!("{}.{field}", meta.prefix)
            }
        };

        // Worker validation
        let effective_worker = stage.worker.as_deref().or(bp_worker.as_deref());
        match effective_worker {
            Some(w) if !workers.contains_key(w) => {
                let line = if meta.has_explicit_worker {
                    meta.line_idx.line_of(&path_for("worker"))
                } else {
                    meta.line_idx.key_line_of(&meta.prefix)
                };
                errors.push(ValidationError {
                    file: meta.source_file.clone(),
                    line,
                    message: format!("stage '{stage_name}' references unknown worker '{w}'"),
                });
            }
            None => {
                errors.push(ValidationError {
                    file: meta.source_file.clone(),
                    line: meta.line_idx.key_line_of(&meta.prefix),
                    message: format!(
                        "stage '{stage_name}' has no worker and {key}.worker is not set"
                    ),
                });
            }
            _ => {}
        }

        // Transitions validation
        match &meta.raw_to {
            Some(RawTransitions::Single(target)) => {
                if target != "end" && !stage_names.contains(target) {
                    errors.push(ValidationError {
                        file: meta.source_file.clone(),
                        line: meta.line_idx.line_of(&path_for("to")),
                        message: format!(
                            "stage '{stage_name}' transition targets unknown stage '{target}'"
                        ),
                    });
                }
            }
            Some(RawTransitions::List(items)) => {
                if items.is_empty() {
                    errors.push(ValidationError {
                        file: meta.source_file.clone(),
                        line: meta.line_idx.key_line_of(&path_for("to")),
                        message: format!("stage '{stage_name}' has an empty transitions list"),
                    });
                }
                for (i, item) in items.iter().enumerate() {
                    match item {
                        RawTransitionItem::Simple(target) => {
                            if target != "end" && !stage_names.contains(target) {
                                errors.push(ValidationError {
                                    file: meta.source_file.clone(),
                                    line: meta.line_idx.line_of(&path_for(&format!("to[{i}]"))),
                                    message: format!(
                                        "stage '{stage_name}' transition targets unknown stage '{target}'"
                                    ),
                                });
                            }
                        }
                        RawTransitionItem::Conditional {
                            stage: target,
                            when,
                            ..
                        } => {
                            if target != "end" && !stage_names.contains(target) {
                                let line =
                                    meta.line_idx.line_of(&path_for(&format!("to[{i}].stage")));
                                errors.push(ValidationError {
                                    file: meta.source_file.clone(),
                                    line,
                                    message: format!(
                                        "stage '{stage_name}' transition targets unknown stage '{target}'"
                                    ),
                                });
                            }
                            if let Some(w) = when {
                                if w.trim().is_empty() {
                                    errors.push(ValidationError {
                                        file: meta.source_file.clone(),
                                        line: meta
                                            .line_idx
                                            .line_of(&path_for(&format!("to[{i}].when"))),
                                        message: format!(
                                            "stage '{stage_name}' transition condition 'when' must not be empty"
                                        ),
                                    });
                                }
                            }
                        }
                    }
                }
            }
            None => {}
        }

        // Gates validation
        for (gate_name, gate) in &stage.gates {
            let gate_path = path_for(&format!("gates.{gate_name}"));
            match gate.prompt.as_deref() {
                None => {
                    errors.push(ValidationError {
                        file: meta.source_file.clone(),
                        line: meta.line_idx.key_line_of(&gate_path),
                        message: format!(
                            "gate '{gate_name}' in stage '{stage_name}' is missing required 'prompt'"
                        ),
                    });
                }
                Some(p) if p.trim().is_empty() => {
                    errors.push(ValidationError {
                        file: meta.source_file.clone(),
                        line: meta.line_idx.line_of(&format!("{gate_path}.prompt")),
                        message: format!(
                            "gate '{gate_name}' in stage '{stage_name}' has an empty 'prompt'"
                        ),
                    });
                }
                _ => {}
            }
            if let Some(ref w) = gate.when {
                if w.trim().is_empty() {
                    errors.push(ValidationError {
                        file: meta.source_file.clone(),
                        line: meta.line_idx.line_of(&format!("{gate_path}.when")),
                        message: format!(
                            "gate '{gate_name}' in stage '{stage_name}' has an empty 'when'"
                        ),
                    });
                }
            }
        }
    }

    if bp_start.is_none() && stages.is_empty() {
        return None;
    }

    Some(BlueprintConfig {
        worker: bp_worker,
        start: bp_start,
        stages,
        extensions: bp_extensions,
    })
}

fn validate_stage_name(name: &str, file: &Path, line: usize, errors: &mut Vec<ValidationError>) {
    if matches!(name, "start" | "end" | "foreman") || name.contains('/') || name.trim().is_empty() {
        errors.push(ValidationError {
            file: file.to_path_buf(),
            line,
            message: format!(
                "invalid stage name '{name}' (cannot be 'start', 'end', 'foreman', empty, or contain '/')"
            ),
        });
    }
}

fn resolve_stage_prompt(
    root: &Path,
    prompt: Option<StagePrompt>,
    factory_rel: &Path,
    factory_idx: &YamlLineIndex,
    prefix: &str,
    referenced_stage_files: &mut BTreeSet<PathBuf>,
    errors: &mut Vec<ValidationError>,
) -> (Option<String>, Option<PathBuf>) {
    match prompt {
        None => (None, None),
        Some(StagePrompt::Inline(text)) => (Some(text), None),
        Some(StagePrompt::File { file }) => {
            let rel = PathBuf::from(&file);
            let abs = root.join(&rel);
            referenced_stage_files.insert(rel.clone());
            match fs::read_to_string(&abs) {
                Ok(content) => {
                    if content.trim().is_empty() {
                        errors.push(ValidationError {
                            file: rel.clone(),
                            line: 1,
                            message: format!("stage prompt file '{}' is empty", rel.display()),
                        });
                    }
                    (Some(content), Some(rel))
                }
                Err(_) => {
                    errors.push(ValidationError {
                        file: factory_rel.to_path_buf(),
                        line: factory_idx.line_of(&format!("{prefix}.prompt.file")),
                        message: format!("stage prompt file '{file}' does not exist"),
                    });
                    (None, Some(rel))
                }
            }
        }
    }
}

fn parse_transitions(raw: Option<&RawTransitions>) -> Vec<Transition> {
    match raw {
        None => Vec::new(),
        Some(RawTransitions::Single(target)) => vec![Transition {
            stage: target.clone(),
            when: None,
            extensions: BTreeMap::new(),
        }],
        Some(RawTransitions::List(items)) => items
            .iter()
            .map(|item| match item {
                RawTransitionItem::Simple(target) => Transition {
                    stage: target.clone(),
                    when: None,
                    extensions: BTreeMap::new(),
                },
                RawTransitionItem::Conditional { stage, when, extra } => Transition {
                    stage: stage.clone(),
                    when: when.clone(),
                    extensions: extract_extensions(extra.clone()),
                },
            })
            .collect(),
    }
}

fn convert_gates(raw: BTreeMap<String, RawGateConfig>) -> BTreeMap<String, GateConfig> {
    raw.into_iter()
        .map(|(name, g)| {
            (
                name.clone(),
                GateConfig {
                    name,
                    when: g.when,
                    prompt: g.prompt,
                    outputs: g.outputs,
                    extensions: extract_extensions(g.extra),
                },
            )
        })
        .collect()
}

fn load_scorers(
    root: &Path,
    workers: &BTreeMap<String, WorkerDoc>,
    stage_names: &BTreeSet<String>,
    errors: &mut Vec<ValidationError>,
) -> BTreeMap<String, ScorerDoc> {
    let mut scorers = BTreeMap::new();
    let scorers_dir = root.join("scorers");
    if !scorers_dir.is_dir() {
        return scorers;
    }

    for entry in sorted_dir_entries(&scorers_dir) {
        if !entry.is_dir() {
            continue;
        }
        let slug = match entry.file_name().and_then(|n| n.to_str()) {
            Some(s) => s.to_string(),
            None => continue,
        };
        let rel_file = PathBuf::from("scorers").join(&slug).join("scorer.md");
        let abs_file = root.join(&rel_file);
        if !abs_file.is_file() {
            errors.push(ValidationError {
                file: rel_file,
                line: 1,
                message: format!("scorer directory '{slug}' is missing scorer.md"),
            });
            continue;
        }

        let text = match fs::read_to_string(&abs_file) {
            Ok(t) => t,
            Err(e) => {
                errors.push(ValidationError {
                    file: rel_file,
                    line: 1,
                    message: format!("failed to read scorer.md: {e}"),
                });
                continue;
            }
        };

        let parts = match split_frontmatter(&text) {
            Ok(p) => p,
            Err((line, msg)) => {
                errors.push(ValidationError {
                    file: rel_file,
                    line,
                    message: msg,
                });
                continue;
            }
        };

        let (raw_fm, fm_idx) = if let Some(fm) = parts.frontmatter {
            let idx = match YamlLineIndex::parse(fm, parts.fm_line_offset) {
                Ok(i) => i,
                Err((line, msg)) => {
                    errors.push(ValidationError {
                        file: rel_file,
                        line,
                        message: format!("invalid YAML frontmatter: {msg}"),
                    });
                    continue;
                }
            };
            let parsed = match serde_yaml::from_str::<RawScorerFrontmatter>(fm) {
                Ok(v) => v,
                Err(e) => {
                    let line = e.location().map(|l| l.line()).unwrap_or(1) + parts.fm_line_offset;
                    errors.push(ValidationError {
                        file: rel_file,
                        line,
                        message: format!("invalid scorer frontmatter: {e}"),
                    });
                    continue;
                }
            };
            (parsed, idx)
        } else {
            (RawScorerFrontmatter::default(), YamlLineIndex::default())
        };

        if let Some(ref cmd) = raw_fm.x_command {
            if cmd.trim().is_empty() {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: fm_idx.line_of("x-command"),
                    message: format!("scorer '{slug}' has an empty 'x-command'"),
                });
            }
        } else if parts.body.trim().is_empty() {
            errors.push(ValidationError {
                file: rel_file.clone(),
                line: parts.body_start_line,
                message: format!(
                    "LLM scorer '{slug}' must have a non-empty markdown rubric body (or set 'x-command')"
                ),
            });
        }

        if let Some(ref labels) = raw_fm.labels {
            if labels.len() < 2 {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: fm_idx.key_line_of("labels"),
                    message: format!("scorer '{slug}' must define at least 2 labels"),
                });
            }
            for (i, label) in labels.iter().enumerate() {
                if !(0.0..=1.0).contains(&label.score) {
                    errors.push(ValidationError {
                        file: rel_file.clone(),
                        line: fm_idx.line_of(&format!("labels[{i}].score")),
                        message: format!(
                            "scorer '{slug}' label '{}' score {} must be in [0, 1]",
                            label.value, label.score
                        ),
                    });
                }
            }
        }

        if let Some(ps) = raw_fm.passing_score {
            if !(0.0..=1.0).contains(&ps) {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: fm_idx.line_of("passingScore"),
                    message: format!("scorer '{slug}' passingScore {ps} must be in [0, 1]"),
                });
            }
        }

        if let Some(ref ws) = raw_fm.workers {
            for (i, w) in ws.iter().enumerate() {
                if !workers.contains_key(w) {
                    errors.push(ValidationError {
                        file: rel_file.clone(),
                        line: fm_idx.line_of(&format!("workers[{i}]")),
                        message: format!("scorer '{slug}' references unknown worker '{w}'"),
                    });
                }
            }
        }

        if let Some(ref ss) = raw_fm.stages {
            for (i, s) in ss.iter().enumerate() {
                if !stage_names.contains(s) {
                    errors.push(ValidationError {
                        file: rel_file.clone(),
                        line: fm_idx.line_of(&format!("stages[{i}]")),
                        message: format!("scorer '{slug}' references unknown stage '{s}'"),
                    });
                }
            }
        }

        let mut extensions = extract_extensions(raw_fm.extra);
        if let Some(ref cmd) = raw_fm.x_command {
            extensions.insert(
                "x-command".to_string(),
                serde_yaml::Value::String(cmd.clone()),
            );
        }

        scorers.insert(
            slug.clone(),
            ScorerDoc {
                name: raw_fm.name.unwrap_or_else(|| slug.clone()),
                slug,
                source_file: rel_file,
                description: raw_fm.description,
                labels: raw_fm.labels,
                passing_score: raw_fm.passing_score,
                workers: raw_fm.workers,
                stages: raw_fm.stages,
                scope_mode: raw_fm.scope_mode,
                sampling_rate: raw_fm.sampling_rate,
                max: raw_fm.max,
                model: raw_fm.model,
                x_command: raw_fm.x_command,
                prompt: parts.body.to_string(),
                extensions,
            },
        );
    }

    scorers
}

fn load_benchmarks(
    root: &Path,
    repo_names: &BTreeSet<String>,
    workers: &BTreeMap<String, WorkerDoc>,
    stage_names: &BTreeSet<String>,
    scorers: &BTreeMap<String, ScorerDoc>,
    errors: &mut Vec<ValidationError>,
) -> BTreeMap<String, BenchmarkSuite> {
    let mut suites = BTreeMap::new();
    let bench_dir = root.join("benchmarks");
    if !bench_dir.is_dir() {
        return suites;
    }

    for entry in sorted_dir_entries(&bench_dir) {
        if !entry.is_dir() {
            continue;
        }
        let slug = match entry.file_name().and_then(|n| n.to_str()) {
            Some(s) => s.to_string(),
            None => continue,
        };
        let suite_rel = PathBuf::from("benchmarks").join(&slug).join("suite.yaml");
        let suite_abs = root.join(&suite_rel);
        if !suite_abs.is_file() {
            errors.push(ValidationError {
                file: suite_rel,
                line: 1,
                message: format!("benchmark suite '{slug}' is missing suite.yaml"),
            });
            continue;
        }

        let text = match fs::read_to_string(&suite_abs) {
            Ok(t) => t,
            Err(e) => {
                errors.push(ValidationError {
                    file: suite_rel,
                    line: 1,
                    message: format!("failed to read suite.yaml: {e}"),
                });
                continue;
            }
        };

        let suite_idx = match YamlLineIndex::parse(&text, 0) {
            Ok(i) => i,
            Err((line, msg)) => {
                errors.push(ValidationError {
                    file: suite_rel,
                    line,
                    message: format!("invalid YAML: {msg}"),
                });
                continue;
            }
        };

        let raw_suite: RawBenchmarkSuite = match serde_yaml::from_str(&text) {
            Ok(s) => s,
            Err(e) => {
                let line = e.location().map(|l| l.line()).unwrap_or(1);
                errors.push(ValidationError {
                    file: suite_rel,
                    line,
                    message: format!("failed to parse suite.yaml: {e}"),
                });
                continue;
            }
        };

        if let Some(ref policy) = raw_suite.x_gate_policy {
            if policy != "approve" && policy != "fail" {
                errors.push(ValidationError {
                    file: suite_rel.clone(),
                    line: suite_idx.line_of("x-gate-policy"),
                    message: format!(
                        "invalid x-gate-policy '{policy}' (expected \"approve\" or \"fail\")"
                    ),
                });
            }
        }

        if let Some(ref w) = raw_suite.worker {
            if !workers.contains_key(w) {
                errors.push(ValidationError {
                    file: suite_rel.clone(),
                    line: suite_idx.line_of("worker"),
                    message: format!("benchmark suite '{slug}' references unknown worker '{w}'"),
                });
            }
        }

        if let Some(ref s) = raw_suite.stage {
            if !stage_names.contains(s) {
                errors.push(ValidationError {
                    file: suite_rel.clone(),
                    line: suite_idx.line_of("stage"),
                    message: format!("benchmark suite '{slug}' references unknown stage '{s}'"),
                });
            }
        }

        if let Some(ref sc_list) = raw_suite.scorers {
            for (i, sc) in sc_list.iter().enumerate() {
                if !scorers.contains_key(sc) {
                    errors.push(ValidationError {
                        file: suite_rel.clone(),
                        line: suite_idx.line_of(&format!("scorers[{i}]")),
                        message: format!(
                            "benchmark suite '{slug}' references unknown scorer '{sc}'"
                        ),
                    });
                }
            }
        }

        // Load tasks under benchmarks/<slug>/tasks/*.yaml
        let mut tasks = BTreeMap::new();
        let tasks_dir = entry.join("tasks");
        if tasks_dir.is_dir() {
            for task_entry in sorted_dir_entries(&tasks_dir) {
                if !task_entry.is_file() {
                    continue;
                }
                let ext = task_entry.extension().and_then(|e| e.to_str());
                if !matches!(ext, Some("yaml" | "yml")) {
                    continue;
                }
                let task_slug = match task_entry.file_stem().and_then(|s| s.to_str()) {
                    Some(s) => s.to_string(),
                    None => continue,
                };
                let task_rel = PathBuf::from("benchmarks")
                    .join(&slug)
                    .join("tasks")
                    .join(task_entry.file_name().unwrap());

                if let Some(task) =
                    load_benchmark_task(&task_entry, &task_rel, &task_slug, repo_names, errors)
                {
                    tasks.insert(task_slug, task);
                }
            }
        }

        if let Some(ref declared_tasks) = raw_suite.tasks {
            for (i, t_slug) in declared_tasks.iter().enumerate() {
                if !tasks.contains_key(t_slug) {
                    errors.push(ValidationError {
                        file: suite_rel.clone(),
                        line: suite_idx.line_of(&format!("tasks[{i}]")),
                        message: format!(
                            "benchmark suite '{slug}' lists task '{t_slug}' but tasks/{t_slug}.yaml does not exist"
                        ),
                    });
                }
            }
        }

        let mut extensions = extract_extensions(raw_suite.extra);
        if let Some(ref policy) = raw_suite.x_gate_policy {
            extensions.insert(
                "x-gate-policy".to_string(),
                serde_yaml::Value::String(policy.clone()),
            );
        }

        suites.insert(
            slug.clone(),
            BenchmarkSuite {
                name: raw_suite.name.unwrap_or_else(|| slug.clone()),
                slug,
                source_file: suite_rel,
                description: raw_suite.description,
                worker: raw_suite.worker,
                stage: raw_suite.stage,
                scope_mode: raw_suite.scope_mode,
                scorers: raw_suite.scorers,
                x_gate_policy: raw_suite.x_gate_policy,
                tasks,
                extensions,
            },
        );
    }

    suites
}

fn load_benchmark_task(
    abs_path: &Path,
    rel_path: &Path,
    slug: &str,
    repo_names: &BTreeSet<String>,
    errors: &mut Vec<ValidationError>,
) -> Option<BenchmarkTask> {
    let text = match fs::read_to_string(abs_path) {
        Ok(t) => t,
        Err(e) => {
            errors.push(ValidationError {
                file: rel_path.to_path_buf(),
                line: 1,
                message: format!("failed to read benchmark task: {e}"),
            });
            return None;
        }
    };

    let idx = match YamlLineIndex::parse(&text, 0) {
        Ok(i) => i,
        Err((line, msg)) => {
            errors.push(ValidationError {
                file: rel_path.to_path_buf(),
                line,
                message: format!("invalid YAML: {msg}"),
            });
            return None;
        }
    };

    let raw: RawBenchmarkTask = match serde_yaml::from_str(&text) {
        Ok(t) => t,
        Err(e) => {
            let line = e.location().map(|l| l.line()).unwrap_or(1);
            errors.push(ValidationError {
                file: rel_path.to_path_buf(),
                line,
                message: format!("failed to parse benchmark task: {e}"),
            });
            return None;
        }
    };

    let prompt = match raw.prompt {
        Some(p) if !p.trim().is_empty() => p,
        Some(_) => {
            errors.push(ValidationError {
                file: rel_path.to_path_buf(),
                line: idx.line_of("prompt"),
                message: format!("benchmark task '{slug}' has an empty 'prompt'"),
            });
            String::new()
        }
        None => {
            errors.push(ValidationError {
                file: rel_path.to_path_buf(),
                line: 1,
                message: format!("benchmark task '{slug}' is missing required 'prompt'"),
            });
            String::new()
        }
    };

    if let Some(ref repo) = raw.repository {
        if !repo_names.contains(repo) {
            errors.push(ValidationError {
                file: rel_path.to_path_buf(),
                line: idx.line_of("repository"),
                message: format!("benchmark task '{slug}' references unknown repository '{repo}'"),
            });
        }
    }

    let starting_repo_refs = raw.starting_repo_refs.unwrap_or_default();
    for (i, rref) in starting_repo_refs.iter().enumerate() {
        let extracted_repo = match rref {
            StartingRepoRef::Object { repo, .. } => Some(repo.as_str()),
            StartingRepoRef::Shorthand(s) => s
                .split('@')
                .next()
                .and_then(|lhs| lhs.rsplit('/').next())
                .filter(|r| !r.is_empty()),
        };
        if let Some(repo) = extracted_repo {
            if !repo_names.is_empty() && !repo_names.contains(repo) {
                errors.push(ValidationError {
                    file: rel_path.to_path_buf(),
                    line: idx.line_of(&format!("startingRepoRefs[{i}]")),
                    message: format!(
                        "benchmark task '{slug}' startingRepoRef references unknown repository '{repo}'"
                    ),
                });
            }
        }
    }

    Some(BenchmarkTask {
        name: raw
            .name
            .or_else(|| raw.title.clone())
            .unwrap_or_else(|| slug.to_string()),
        slug: slug.to_string(),
        title: raw.title,
        source_file: rel_path.to_path_buf(),
        repository: raw.repository,
        base_sha: raw.base_sha,
        prompt,
        success_criteria: raw.success_criteria,
        tags: raw.tags.unwrap_or_default(),
        starting_repo_refs,
        reference_ref: raw.reference_ref,
        extensions: extract_extensions(raw.extra),
    })
}

fn sorted_dir_entries(dir: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<PathBuf> = match fs::read_dir(dir) {
        Ok(rd) => rd.filter_map(|e| e.ok().map(|e| e.path())).collect(),
        Err(_) => Vec::new(),
    };
    entries.sort();
    entries
}

/// Recursively discover factory directories containing `factory.yaml` under `root`,
/// skipping hidden directories, `_shared`/`_templates`, `target`, and `node_modules`.
pub fn discover_factories(root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        if depth > 6 || !dir.is_dir() {
            return;
        }
        if dir.join("factory.yaml").is_file() {
            out.push(fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()));
            return;
        }
        for entry in sorted_dir_entries(dir) {
            if !entry.is_dir() {
                continue;
            }
            let Some(name) = entry.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with('.')
                || name.starts_with('_')
                || matches!(name, "node_modules" | "target" | "vendor" | "worktrees")
            {
                continue;
            }
            walk(&entry, depth + 1, out);
        }
    }
    let mut found = Vec::new();
    walk(root, 0, &mut found);
    found
}

fn parse_extends_list(val: Option<&serde_yaml::Value>) -> Vec<String> {
    match val {
        Some(serde_yaml::Value::String(s)) if !s.trim().is_empty() => vec![s.trim().to_string()],
        Some(serde_yaml::Value::Sequence(seq)) => seq
            .iter()
            .filter_map(serde_yaml::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

fn absolutize(base_root: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base_root.join(path)
    }
}

fn absolutize_blueprint(base_root: &Path, bp: &mut BlueprintConfig) {
    for st in bp.stages.values_mut() {
        st.source_file = absolutize(base_root, &st.source_file);
        if let Some(pf) = &st.prompt_file {
            st.prompt_file = Some(absolutize(base_root, pf));
        }
    }
}

fn merge_worker_defaults(base: Option<WorkerDefaults>, child: WorkerDefaults) -> WorkerDefaults {
    let Some(mut b) = base else {
        return child;
    };
    if child.model.is_some() {
        b.model = child.model;
    }
    if child.harness.is_some() {
        b.harness = child.harness;
    }
    if child.permission_mode.is_some() {
        b.permission_mode = child.permission_mode;
    }
    if child.allowed_tools.is_some() {
        b.allowed_tools = child.allowed_tools;
    }
    b.extensions.extend(child.extensions);
    b
}

fn merge_scorer_defaults(base: Option<ScorerDefaults>, child: ScorerDefaults) -> ScorerDefaults {
    let Some(mut b) = base else {
        return child;
    };
    if child.model.is_some() {
        b.model = child.model;
    }
    if child.sampling_rate.is_some() {
        b.sampling_rate = child.sampling_rate;
    }
    b.extensions.extend(child.extensions);
    b
}

fn merge_governance(base: Option<GovernanceConfig>, child: GovernanceConfig) -> GovernanceConfig {
    let Some(mut b) = base else {
        return child;
    };
    if child.permission_mode.is_some() {
        b.permission_mode = child.permission_mode;
    }
    if child.allowed_tools.is_some() {
        b.allowed_tools = child.allowed_tools;
    }
    b.extensions.extend(child.extensions);
    b
}
