use std::collections::{BTreeMap, BTreeSet, VecDeque};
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
    pub automations: usize,
    pub runners: usize,
    pub webhooks: usize,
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

/// Load and validate a factory directory against Open Factory Spec (OFS) v0.1,
/// returning both the parsed `Factory` (if `factory.yaml` could be parsed) and the full `ValidationReport`.
pub fn load_and_validate(root: &Path) -> (Option<Factory>, ValidationReport) {
    let mut visited = BTreeSet::new();
    load_and_validate_inner(root, &mut visited)
}

fn normalize_newlines(s: &str) -> String {
    if !s.contains('\r') {
        return s.to_string();
    }
    s.replace("\r\n", "\n").replace('\r', "\n")
}

fn read_text(path: &Path) -> Result<String, std::io::Error> {
    fs::read_to_string(path).map(|s| normalize_newlines(&s))
}

fn is_non_empty(s: Option<&str>) -> bool {
    s.is_some_and(|v| !v.trim().is_empty())
}

fn check_unknown_keys(
    extra: &BTreeMap<String, serde_yaml::Value>,
    file: &Path,
    idx: &YamlLineIndex,
    prefix: &str,
    errors: &mut Vec<ValidationError>,
) {
    for key in extra.keys() {
        if !key.starts_with("x-") {
            let path = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line: idx.key_line_of(&path),
                message: format!(
                    "unknown key '{key}' (OFS v0.1 rejects unknown keys unless prefixed with 'x-')"
                ),
            });
        }
    }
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

    let factory_text = match read_text(&factory_path) {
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

    check_unknown_keys(
        &raw_factory.extra,
        &factory_rel,
        &factory_idx,
        "",
        &mut errors,
    );

    // Validate schemaVersion (strict OFS v0.1)
    let schema_version = match raw_factory.schema_version.as_deref() {
        Some("0.1") => "0.1".to_string(),
        Some(other) => {
            errors.push(ValidationError {
                file: factory_rel.clone(),
                line: factory_idx.line_of("schemaVersion"),
                message: format!("unsupported OFS schemaVersion '{other}' (expected \"0.1\")"),
            });
            other.to_string()
        }
        None => {
            errors.push(ValidationError {
                file: factory_rel.clone(),
                line: 1,
                message: "missing required 'schemaVersion' field (expected \"0.1\")".to_string(),
            });
            String::new()
        }
    };

    // Validate required `name`
    let factory_name = match raw_factory.name.as_deref() {
        Some(n) if !n.trim().is_empty() => n.to_string(),
        Some(_) => {
            errors.push(ValidationError {
                file: factory_rel.clone(),
                line: factory_idx.line_of("name"),
                message: "'name' must not be empty".to_string(),
            });
            fallback_factory_name(root)
        }
        None => {
            errors.push(ValidationError {
                file: factory_rel.clone(),
                line: 1,
                message: "missing required 'name' field".to_string(),
            });
            fallback_factory_name(root)
        }
    };

    // Validate codeForges
    let mut code_forges = Vec::new();
    let mut code_forge_set = BTreeSet::new();
    if let Some(raw_forges) = raw_factory.code_forges.take() {
        for (i, forge) in raw_forges.into_iter().enumerate() {
            let line = factory_idx.line_of(&format!("codeForges[{i}]"));
            if forge.trim().is_empty() {
                errors.push(ValidationError {
                    file: factory_rel.clone(),
                    line,
                    message: "codeForges entry must not be empty".to_string(),
                });
            } else if !code_forge_set.insert(forge.clone()) {
                errors.push(ValidationError {
                    file: factory_rel.clone(),
                    line,
                    message: format!("duplicate codeForge '{forge}'"),
                });
            } else {
                code_forges.push(forge);
            }
        }
    }

    // 2b. Resolve `x-extends` parent factories/templates (base -> child override).
    let mut inherited_skills: BTreeMap<String, SkillDoc> = BTreeMap::new();
    let mut inherited_workers: BTreeMap<String, WorkerDoc> = BTreeMap::new();
    let mut inherited_scorers: BTreeMap<String, ScorerDoc> = BTreeMap::new();
    let mut inherited_runners: BTreeMap<String, RunnerDoc> = BTreeMap::new();
    let mut inherited_webhooks: BTreeMap<String, WebhookDoc> = BTreeMap::new();
    let mut inherited_automations: BTreeMap<String, AutomationDoc> = BTreeMap::new();
    let mut inherited_blueprint: Option<BlueprintConfig> = None;
    let mut inherited_blueprints: BTreeMap<String, BlueprintConfig> = BTreeMap::new();
    let mut inherited_worker_defaults: Option<WorkerDefaults> = None;
    let mut inherited_scorer_defaults: Option<ScorerDefaults> = None;
    let mut inherited_secrets: Vec<String> = Vec::new();
    let mut inherited_mcp_servers: BTreeMap<String, McpServerConfig> = BTreeMap::new();
    let mut inherited_network_policy: Option<NetworkPolicy> = None;
    let mut inherited_cloud_providers: Option<CloudProviders> = None;
    let mut inherited_integrations: Vec<IntegrationConfig> = Vec::new();
    let mut inherited_extensions: Extensions = BTreeMap::new();
    let mut has_extends = false;

    for parent_spec in parse_extends_list(raw_factory.extra.get("x-extends")) {
        has_extends = true;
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
                message: format!("cyclic x-extends reference to '{parent_spec}'"),
            });
            continue;
        }
        if !parent_dir.is_dir() {
            errors.push(ValidationError {
                file: factory_rel.clone(),
                line,
                message: format!("x-extends path '{parent_spec}' does not exist"),
            });
            continue;
        }
        let (parent_opt, parent_report) = load_and_validate_inner(&parent_dir, visited);
        for err in parent_report.errors {
            errors.push(ValidationError {
                file: factory_rel.clone(),
                line,
                message: format!("in x-extends '{parent_spec}': {err}"),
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
            for (k, mut rn) in parent.runners {
                rn.source_file = absolutize(&p_root, &rn.source_file);
                inherited_runners.insert(k, rn);
            }
            for (k, mut wh) in parent.webhooks {
                wh.source_file = absolutize(&p_root, &wh.source_file);
                inherited_webhooks.insert(k, wh);
            }
            for (k, mut au) in parent.automations {
                au.source_file = absolutize(&p_root, &au.source_file);
                inherited_automations.insert(k, au);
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
            if !parent.secrets.is_empty() {
                inherited_secrets = parent.secrets;
            }
            if !parent.mcp_servers.is_empty() {
                inherited_mcp_servers.extend(parent.mcp_servers);
            }
            if parent.network_policy.is_some() {
                inherited_network_policy = parent.network_policy;
            }
            if parent.cloud_providers.is_some() {
                inherited_cloud_providers = parent.cloud_providers;
            }
            if !parent.integrations.is_empty() {
                inherited_integrations = parent.integrations;
            }
            for (k, v) in parent.extensions {
                if k != "x-extends" {
                    inherited_extensions.insert(k, v);
                }
            }
        }
    }

    // Validate required `repositories`
    let mut repositories = Vec::new();
    let mut repo_lines: BTreeMap<String, usize> = BTreeMap::new();
    let mut repo_triples: BTreeSet<(Option<String>, String, String)> = BTreeSet::new();
    match raw_factory.repositories.take() {
        Some(raw_repos) => {
            for (idx, obj) in raw_repos.into_iter().enumerate() {
                let prefix = format!("repositories[{idx}]");
                check_unknown_keys(&obj.extra, &factory_rel, &factory_idx, &prefix, &mut errors);

                let owner = match obj.owner.as_deref() {
                    Some(o) if !o.trim().is_empty() => o.to_string(),
                    Some(_) => {
                        errors.push(ValidationError {
                            file: factory_rel.clone(),
                            line: factory_idx.line_of(&format!("{prefix}.owner")),
                            message: "repository 'owner' must not be empty".to_string(),
                        });
                        String::new()
                    }
                    None => {
                        errors.push(ValidationError {
                            file: factory_rel.clone(),
                            line: factory_idx.line_of(&prefix),
                            message: "repository entry is missing required 'owner' field"
                                .to_string(),
                        });
                        String::new()
                    }
                };

                let name = match obj.name.as_deref() {
                    Some(n) if !n.trim().is_empty() => n.to_string(),
                    Some(_) => {
                        errors.push(ValidationError {
                            file: factory_rel.clone(),
                            line: factory_idx.line_of(&format!("{prefix}.name")),
                            message: "repository 'name' must not be empty".to_string(),
                        });
                        String::new()
                    }
                    None => {
                        errors.push(ValidationError {
                            file: factory_rel.clone(),
                            line: factory_idx.line_of(&prefix),
                            message: "repository entry is missing required 'name' field"
                                .to_string(),
                        });
                        String::new()
                    }
                };

                let mut code_forge = obj.code_forge;
                if let Some(ref cf) = code_forge {
                    if cf.trim().is_empty() {
                        errors.push(ValidationError {
                            file: factory_rel.clone(),
                            line: factory_idx.line_of(&format!("{prefix}.codeForge")),
                            message: "repository 'codeForge' must not be empty".to_string(),
                        });
                    } else if !code_forge_set.is_empty() && !code_forge_set.contains(cf) {
                        errors.push(ValidationError {
                            file: factory_rel.clone(),
                            line: factory_idx.line_of(&format!("{prefix}.codeForge")),
                            message: format!(
                                "repository '{owner}/{name}' codeForge '{cf}' is not listed in codeForges"
                            ),
                        });
                    }
                } else if code_forges.len() > 1 {
                    errors.push(ValidationError {
                        file: factory_rel.clone(),
                        line: factory_idx.line_of(&prefix),
                        message: format!(
                            "repository '{owner}/{name}' must declare 'codeForge' when codeForges lists multiple forges"
                        ),
                    });
                } else if code_forges.len() == 1 {
                    code_forge = Some(code_forges[0].clone());
                }

                let line = factory_idx.line_of(&format!("{prefix}.name"));
                if !name.is_empty() {
                    let triple = (code_forge.clone(), owner.clone(), name.clone());
                    if !repo_triples.insert(triple) {
                        errors.push(ValidationError {
                            file: factory_rel.clone(),
                            line,
                            message: format!("duplicate repository '{owner}/{name}'"),
                        });
                    }
                    repo_lines.entry(name.clone()).or_insert(line);
                }

                repositories.push(RepositoryConfig {
                    owner,
                    name,
                    code_forge,
                    deferred: obj.deferred.unwrap_or(false),
                    extensions: extract_extensions(obj.extra),
                });
            }
        }
        None => {
            if !has_extends {
                errors.push(ValidationError {
                    file: factory_rel.clone(),
                    line: 1,
                    message: "missing required 'repositories' field".to_string(),
                });
            }
        }
    }

    // Validate factory-level secrets, mcpServers, networkPolicy, cloudProviders, integrations
    let secrets = if let Some(raw_secrets) = raw_factory.secrets.take() {
        validate_secret_list(
            raw_secrets,
            true,
            &factory_rel,
            &factory_idx,
            "secrets",
            &mut errors,
        )
    } else {
        inherited_secrets
    };

    let mcp_servers = if let Some(raw_mcp) = raw_factory.mcp_servers.take() {
        validate_mcp_servers(
            raw_mcp,
            &factory_rel,
            &factory_idx,
            "mcpServers",
            &mut errors,
        )
    } else {
        inherited_mcp_servers
    };

    let network_policy = if let Some(raw_np) = raw_factory.network_policy.take() {
        Some(validate_network_policy(
            raw_np,
            &factory_rel,
            &factory_idx,
            "networkPolicy",
            &mut errors,
        ))
    } else {
        inherited_network_policy
    };

    let cloud_providers = if let Some(raw_cp) = raw_factory.cloud_providers.take() {
        Some(validate_cloud_providers(
            raw_cp,
            &factory_rel,
            &factory_idx,
            &mut errors,
        ))
    } else {
        inherited_cloud_providers
    };

    let integrations = if let Some(raw_int) = raw_factory.integrations.take() {
        validate_integrations(raw_int, &factory_rel, &factory_idx, &mut errors)
    } else {
        inherited_integrations
    };

    // 2. Parse targets.local.yaml (optional, Factoria local checkout mapping)
    let targets = load_targets_local(root, &repo_lines, &factory_rel, &mut errors);

    // 3. Parse runners (`runners/<name>.yaml`) before workers/scorers/automations so runner refs resolve
    let local_runners = load_runners(root, &mut errors);
    let mut runners = inherited_runners;
    runners.extend(local_runners);

    // Validate workerDefaults & scorerDefaults (including runner refs)
    let local_worker_defaults = raw_factory
        .worker_defaults
        .take()
        .map(|d| validate_worker_defaults(d, &runners, &factory_rel, &factory_idx, &mut errors));
    let worker_defaults = match local_worker_defaults {
        Some(local) => Some(merge_worker_defaults(inherited_worker_defaults, local)),
        None => inherited_worker_defaults,
    };
    match &worker_defaults {
        None => {
            errors.push(ValidationError {
                file: factory_rel.clone(),
                line: 1,
                message: "missing required 'workerDefaults' field".to_string(),
            });
        }
        Some(wd) => {
            let has_model = wd.model.is_some();
            let has_harness = wd.harness.is_some();
            if has_model == has_harness {
                errors.push(ValidationError {
                    file: factory_rel.clone(),
                    line: factory_idx.key_line_of("workerDefaults"),
                    message: "workerDefaults must declare exactly one of 'model' or 'harness'"
                        .to_string(),
                });
            }
        }
    }

    let local_scorer_defaults = raw_factory
        .scorer_defaults
        .take()
        .map(|d| validate_scorer_defaults(d, &runners, &factory_rel, &factory_idx, &mut errors));
    let scorer_defaults = match local_scorer_defaults {
        Some(local) => Some(merge_scorer_defaults(inherited_scorer_defaults, local)),
        None => inherited_scorer_defaults,
    };

    // 4. Parse factory-level skills (`skills/**/SKILL.md`), merged with inherited skills
    let local_skills = load_skills_dir(root, Path::new("skills"), &mut errors);
    let mut skills = inherited_skills;
    skills.extend(local_skills);

    // 5. Parse workers (`workers/<name>/worker.md` + `workers/<name>/skills/**/SKILL.md`)
    let has_blueprint = raw_factory.blueprint.is_some()
        || !raw_factory.x_blueprints.is_empty()
        || inherited_blueprint.is_some()
        || !inherited_blueprints.is_empty();
    let local_workers = load_workers(root, &repositories, &runners, has_blueprint, &mut errors);
    let mut workers = inherited_workers;
    workers.extend(local_workers);

    // Cross-worker invariants (OFS §5.2): >=1 worker, exactly 1 foreman, valid spawnableBy targets
    let foreman_workers: Vec<&String> = workers
        .iter()
        .filter(|(_, w)| w.worker_role.as_deref() == Some("foreman"))
        .map(|(slug, _)| slug)
        .collect();
    if workers.is_empty() {
        errors.push(ValidationError {
            file: factory_rel.clone(),
            line: 1,
            message: "factory must declare at least one worker under workers/<name>/worker.md"
                .to_string(),
        });
    } else if foreman_workers.is_empty() {
        errors.push(ValidationError {
            file: factory_rel.clone(),
            line: 1,
            message: "factory must declare exactly one worker with 'workerRole: foreman'"
                .to_string(),
        });
    } else if foreman_workers.len() > 1 {
        let names: Vec<&str> = foreman_workers.iter().map(|s| s.as_str()).collect();
        errors.push(ValidationError {
            file: factory_rel.clone(),
            line: 1,
            message: format!(
                "factory declares multiple foreman workers ({}); OFS v0.1 requires exactly one",
                names.join(", ")
            ),
        });
    }
    let foreman_name = (foreman_workers.len() == 1).then(|| foreman_workers[0].clone());

    for (slug, worker) in &workers {
        if let Some(ref spawnable) = worker.spawnable_by {
            for target in spawnable {
                if !workers.contains_key(target) {
                    errors.push(ValidationError {
                        file: worker.source_file.clone(),
                        line: 1,
                        message: format!(
                            "worker '{slug}' spawnableBy references unknown worker '{target}'"
                        ),
                    });
                }
            }
        }
    }

    // 6. Parse blueprints (`blueprint` and `x-blueprints`)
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
        let bp = load_blueprint(
            root,
            raw_bp,
            &format!("x-blueprints.{name}"),
            &factory_rel,
            &factory_idx,
            &workers,
            foreman_name.as_deref(),
            &mut errors,
        );
        blueprints.insert(name, bp);
    }
    let local_blueprint = raw_factory.blueprint.take().map(|raw_bp| {
        load_blueprint(
            root,
            raw_bp,
            "blueprint",
            &factory_rel,
            &factory_idx,
            &workers,
            foreman_name.as_deref(),
            &mut errors,
        )
    });
    let blueprint = local_blueprint.or(inherited_blueprint);

    let stage_names: BTreeSet<String> = blueprint
        .iter()
        .chain(blueprints.values())
        .flat_map(BlueprintConfig::all_stage_names)
        .collect();
    let has_any_blueprint = blueprint.is_some() || !blueprints.is_empty();

    // 7. Parse scorers (`scorers/<slug>/scorer.md`), merged with inherited scorers
    let local_scorers = load_scorers(
        root,
        &workers,
        &stage_names,
        &runners,
        has_any_blueprint,
        &mut errors,
    );
    let mut scorers = inherited_scorers;
    scorers.extend(local_scorers);

    // Validate unique scorer names across the entire factory (OFS §5.7)
    let mut seen_scorer_names: BTreeMap<String, PathBuf> = BTreeMap::new();
    for scorer in scorers.values() {
        if let Some(prev) =
            seen_scorer_names.insert(scorer.name.clone(), scorer.source_file.clone())
        {
            errors.push(ValidationError {
                file: scorer.source_file.clone(),
                line: 2,
                message: format!(
                    "duplicate scorer name '{}' (already declared in {})",
                    scorer.name,
                    prev.display()
                ),
            });
        }
    }

    // 8. Parse benchmarks (`benchmarks/<suite>/suite.yaml` + `tasks/<task>.yaml`)
    let benchmarks = load_benchmarks(
        root,
        &repositories,
        &workers,
        &stage_names,
        &scorers,
        &runners,
        has_any_blueprint,
        &mut errors,
    );

    // 9. Parse automations (`automations/<name>/automation.md`) & webhooks (`webhooks/<name>.yaml`)
    let local_webhooks = load_webhooks(root, &mut errors);
    let mut webhooks = inherited_webhooks;
    webhooks.extend(local_webhooks);

    let local_automations = load_automations(
        root,
        &repositories,
        &workers,
        &stage_names,
        &runners,
        has_any_blueprint,
        &mut errors,
    );
    let mut automations = inherited_automations;
    automations.extend(local_automations);

    let total_skills = skills.len() + workers.values().map(|w| w.skills.len()).sum::<usize>();
    let summary = ValidationSummary {
        stages: stage_names.len(),
        workers: workers.len(),
        skills: total_skills,
        scorers: scorers.len(),
        benchmarks: benchmarks.len(),
        automations: automations.len(),
        runners: runners.len(),
        webhooks: webhooks.len(),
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
        code_forges,
        repositories,
        targets,
        secrets,
        mcp_servers,
        network_policy,
        cloud_providers,
        integrations,
        worker_defaults,
        scorer_defaults,
        blueprint,
        blueprints,
        workers,
        skills,
        scorers,
        benchmarks,
        automations,
        runners,
        webhooks,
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

fn fallback_factory_name(root: &Path) -> String {
    root.file_name()
        .and_then(|n| n.to_str())
        .map(ToString::to_string)
        .unwrap_or_else(|| "factory".to_string())
}

// ---------------------------------------------------------------------------
// Shared OFS sub-object validators
// ---------------------------------------------------------------------------

fn validate_secret_list(
    raw: Vec<String>,
    require_unique: bool,
    file: &Path,
    idx: &YamlLineIndex,
    prefix: &str,
    errors: &mut Vec<ValidationError>,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for (i, s) in raw.into_iter().enumerate() {
        let line = idx.line_of(&format!("{prefix}[{i}]"));
        if s.trim().is_empty() {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line,
                message: format!("{prefix}[{i}] secret name must not be empty"),
            });
        } else if require_unique && !seen.insert(s.clone()) {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line,
                message: format!("duplicate secret name '{s}' in {prefix}"),
            });
        } else {
            out.push(s);
        }
    }
    out
}

fn validate_mcp_servers(
    raw: BTreeMap<String, RawMcpServerEntry>,
    file: &Path,
    idx: &YamlLineIndex,
    prefix: &str,
    errors: &mut Vec<ValidationError>,
) -> BTreeMap<String, McpServerConfig> {
    let mut out = BTreeMap::new();
    for (name, entry) in raw {
        let path = format!("{prefix}.{name}");
        if name.trim().is_empty() {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line: idx.key_line_of(&path),
                message: "mcpServers entry name must not be empty".to_string(),
            });
        }
        check_unknown_keys(&entry.extra, file, idx, &path, errors);

        let has_cmd = entry.command.is_some();
        let has_url = entry.url.is_some();
        if has_cmd == has_url {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line: idx.key_line_of(&path),
                message: format!(
                    "mcpServers.{name} must declare exactly one of 'command' (stdio) or 'url' (HTTP/SSE)"
                ),
            });
        }
        if let Some(ref cmd) = entry.command {
            if cmd.trim().is_empty() {
                errors.push(ValidationError {
                    file: file.to_path_buf(),
                    line: idx.line_of(&format!("{path}.command")),
                    message: format!("mcpServers.{name}.command must not be empty"),
                });
            }
        }
        if let Some(ref url) = entry.url {
            let trimmed = url.trim();
            let lower = trimmed.to_ascii_lowercase();
            let valid_url = (lower.starts_with("http://") && trimmed.len() > 7)
                || (lower.starts_with("https://") && trimmed.len() > 8);
            if !valid_url || trimmed.contains(char::is_whitespace) {
                errors.push(ValidationError {
                    file: file.to_path_buf(),
                    line: idx.line_of(&format!("{path}.url")),
                    message: format!(
                        "mcpServers.{name}.url must be an absolute http:// or https:// URL"
                    ),
                });
            }
        }
        if !has_cmd && (entry.args.is_some() || entry.env.is_some()) {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line: idx.key_line_of(&path),
                message: format!(
                    "mcpServers.{name}: 'args' and 'env' are only valid with 'command'"
                ),
            });
        }
        if !has_url && entry.headers.is_some() {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line: idx.key_line_of(&format!("{path}.headers")),
                message: format!("mcpServers.{name}: 'headers' is only valid with 'url'"),
            });
        }

        out.insert(
            name,
            McpServerConfig {
                command: entry.command,
                args: entry.args.unwrap_or_default(),
                env: entry.env.unwrap_or_default(),
                url: entry.url,
                headers: entry.headers.unwrap_or_default(),
                extensions: extract_extensions(entry.extra),
            },
        );
    }
    out
}

fn validate_network_policy(
    raw: RawNetworkPolicy,
    file: &Path,
    idx: &YamlLineIndex,
    prefix: &str,
    errors: &mut Vec<ValidationError>,
) -> NetworkPolicy {
    check_unknown_keys(&raw.extra, file, idx, prefix, errors);
    let allowed_hosts = raw.allowed_hosts.unwrap_or_default();
    for (i, h) in allowed_hosts.iter().enumerate() {
        if h.trim().is_empty() {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line: idx.line_of(&format!("{prefix}.allowedHosts[{i}]")),
                message: "networkPolicy.allowedHosts entry must not be empty".to_string(),
            });
        }
    }
    let denied_hosts = raw.denied_hosts.unwrap_or_default();
    for (i, h) in denied_hosts.iter().enumerate() {
        if h.trim().is_empty() {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line: idx.line_of(&format!("{prefix}.deniedHosts[{i}]")),
                message: "networkPolicy.deniedHosts entry must not be empty".to_string(),
            });
        }
    }
    NetworkPolicy {
        allowed_hosts,
        denied_hosts,
        extensions: extract_extensions(raw.extra),
    }
}

fn validate_cloud_providers(
    raw: RawCloudProviders,
    file: &Path,
    idx: &YamlLineIndex,
    errors: &mut Vec<ValidationError>,
) -> CloudProviders {
    check_unknown_keys(&raw.extra, file, idx, "cloudProviders", errors);
    let gcp = raw.gcp.map(|g| {
        check_unknown_keys(&g.extra, file, idx, "cloudProviders.gcp", errors);
        let project_number = g.project_number.unwrap_or_default();
        if project_number.trim().is_empty() {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line: idx.line_of("cloudProviders.gcp.projectNumber"),
                message: "cloudProviders.gcp requires non-empty 'projectNumber'".to_string(),
            });
        }
        let pool_id = g.workload_identity_federation_pool_id.unwrap_or_default();
        if pool_id.trim().is_empty() {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line: idx.line_of("cloudProviders.gcp.workloadIdentityFederationPoolId"),
                message: "cloudProviders.gcp requires non-empty 'workloadIdentityFederationPoolId'"
                    .to_string(),
            });
        }
        let provider_id = g
            .workload_identity_federation_provider_id
            .unwrap_or_default();
        if provider_id.trim().is_empty() {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line: idx.line_of("cloudProviders.gcp.workloadIdentityFederationProviderId"),
                message:
                    "cloudProviders.gcp requires non-empty 'workloadIdentityFederationProviderId'"
                        .to_string(),
            });
        }
        if let Some(ref sa) = g.service_account_email {
            if sa.trim().is_empty() {
                errors.push(ValidationError {
                    file: file.to_path_buf(),
                    line: idx.line_of("cloudProviders.gcp.serviceAccountEmail"),
                    message: "cloudProviders.gcp.serviceAccountEmail must not be empty".to_string(),
                });
            }
        }
        GcpProvider {
            project_number,
            service_account_email: g.service_account_email,
            workload_identity_federation_pool_id: pool_id,
            workload_identity_federation_provider_id: provider_id,
            extensions: extract_extensions(g.extra),
        }
    });

    let aws = raw.aws.map(|a| {
        check_unknown_keys(&a.extra, file, idx, "cloudProviders.aws", errors);
        let role_arn = a.role_arn.unwrap_or_default();
        if role_arn.trim().is_empty() {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line: idx.line_of("cloudProviders.aws.roleArn"),
                message: "cloudProviders.aws requires non-empty 'roleArn'".to_string(),
            });
        }
        AwsProvider {
            role_arn,
            extensions: extract_extensions(a.extra),
        }
    });

    CloudProviders {
        gcp,
        aws,
        extensions: extract_extensions(raw.extra),
    }
}

fn validate_integrations(
    raw: Vec<RawIntegrationConfig>,
    file: &Path,
    idx: &YamlLineIndex,
    errors: &mut Vec<ValidationError>,
) -> Vec<IntegrationConfig> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for (i, item) in raw.into_iter().enumerate() {
        let prefix = format!("integrations[{i}]");
        check_unknown_keys(&item.extra, file, idx, &prefix, errors);
        let ty = item.integration_type.unwrap_or_default();
        if ty.trim().is_empty() {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line: idx.line_of(&format!("{prefix}.type")),
                message: "integration entry requires non-empty 'type'".to_string(),
            });
        } else if !seen.insert(ty.clone()) {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line: idx.line_of(&format!("{prefix}.type")),
                message: format!("duplicate integration type '{ty}'"),
            });
        }
        out.push(IntegrationConfig {
            integration_type: ty,
            extensions: extract_extensions(item.extra),
        });
    }
    out
}

fn validate_harness_auth(
    raw: RawHarnessAuth,
    file: &Path,
    idx: &YamlLineIndex,
    prefix: &str,
    errors: &mut Vec<ValidationError>,
) -> HarnessAuth {
    check_unknown_keys(&raw.extra, file, idx, prefix, errors);
    let source = raw.source.unwrap_or_default();
    match source.as_str() {
        "secret" => {
            if !is_non_empty(raw.secret_name.as_deref()) {
                errors.push(ValidationError {
                    file: file.to_path_buf(),
                    line: idx.key_line_of(prefix),
                    message: format!("{prefix}.secretName is required when source is 'secret'"),
                });
            }
        }
        "environment" => {
            if raw.secret_name.is_some() {
                errors.push(ValidationError {
                    file: file.to_path_buf(),
                    line: idx.key_line_of(&format!("{prefix}.secretName")),
                    message: format!(
                        "{prefix}.secretName is forbidden when source is 'environment'"
                    ),
                });
            }
        }
        "" => {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line: idx.key_line_of(prefix),
                message: format!(
                    "{prefix} is missing required 'source' ('secret' or 'environment')"
                ),
            });
        }
        other => {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line: idx.line_of(&format!("{prefix}.source")),
                message: format!(
                    "invalid {prefix}.source '{other}' (expected 'secret' or 'environment')"
                ),
            });
        }
    }
    HarnessAuth {
        source,
        secret_name: raw.secret_name,
        extensions: extract_extensions(raw.extra),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HarnessMode {
    /// Factory `workerDefaults`: both `type` (non-empty) and `model` (string) required.
    Default,
    /// Worker / automation sparse override: at least one of `type`, `model`, `reasoningLevel`, `auth`.
    Override,
    /// Benchmark `configurations[].workers[].harness`: `type` (non-empty) and `model` (non-empty) required, no `reasoningLevel`.
    BenchmarkWorker,
}

fn validate_harness(
    raw: RawHarnessConfig,
    mode: HarnessMode,
    file: &Path,
    idx: &YamlLineIndex,
    prefix: &str,
    errors: &mut Vec<ValidationError>,
) -> HarnessConfig {
    check_unknown_keys(&raw.extra, file, idx, prefix, errors);

    let harness_type = raw.harness_type.clone().flatten();
    let model = raw.model.clone().flatten();
    let reasoning_level = raw
        .reasoning_level
        .as_ref()
        .map(|opt| opt.as_ref().filter(|s| !s.trim().is_empty()).cloned());
    let auth = raw.auth.map(|opt| {
        opt.map(|a| validate_harness_auth(a, file, idx, &format!("{prefix}.auth"), errors))
    });

    if let Some(ref ht) = harness_type {
        if ht.trim().is_empty() {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line: idx.line_of(&format!("{prefix}.type")),
                message: format!("{prefix}.type must not be empty"),
            });
        }
    }

    match mode {
        HarnessMode::Default => {
            if !is_non_empty(harness_type.as_deref()) {
                errors.push(ValidationError {
                    file: file.to_path_buf(),
                    line: idx.key_line_of(prefix),
                    message: format!("{prefix} requires non-empty 'type'"),
                });
            }
            if model.is_none() {
                errors.push(ValidationError {
                    file: file.to_path_buf(),
                    line: idx.key_line_of(prefix),
                    message: format!("{prefix} requires 'model'"),
                });
            }
            if let Some(Some(ref rl)) = raw.reasoning_level {
                if rl.trim().is_empty() {
                    errors.push(ValidationError {
                        file: file.to_path_buf(),
                        line: idx.line_of(&format!("{prefix}.reasoningLevel")),
                        message: format!("{prefix}.reasoningLevel must not be empty"),
                    });
                }
            }
        }
        HarnessMode::Override => {
            let declares_any = harness_type.is_some()
                || model.is_some()
                || raw.reasoning_level.is_some()
                || auth.is_some();
            if !declares_any {
                errors.push(ValidationError {
                    file: file.to_path_buf(),
                    line: idx.key_line_of(prefix),
                    message: format!(
                        "{prefix} override must declare at least one of 'type', 'model', 'reasoningLevel', or 'auth'"
                    ),
                });
            }
        }
        HarnessMode::BenchmarkWorker => {
            if !is_non_empty(harness_type.as_deref()) {
                errors.push(ValidationError {
                    file: file.to_path_buf(),
                    line: idx.key_line_of(prefix),
                    message: format!("{prefix} requires non-empty 'type'"),
                });
            }
            if !is_non_empty(model.as_deref()) {
                errors.push(ValidationError {
                    file: file.to_path_buf(),
                    line: idx.key_line_of(prefix),
                    message: format!("{prefix} requires non-empty 'model'"),
                });
            }
            if raw.reasoning_level.is_some() {
                errors.push(ValidationError {
                    file: file.to_path_buf(),
                    line: idx.key_line_of(&format!("{prefix}.reasoningLevel")),
                    message: "unknown key 'reasoningLevel' in benchmark configuration harness"
                        .to_string(),
                });
            }
        }
    }

    HarnessConfig {
        harness_type,
        model,
        reasoning_level,
        auth,
        extensions: extract_extensions(raw.extra),
    }
}

fn validate_required_repos(
    raw: Vec<RawRequiredRepo>,
    factory_repos: &[RepositoryConfig],
    file: &Path,
    idx: &YamlLineIndex,
    prefix: &str,
    owner_label: &str,
    errors: &mut Vec<ValidationError>,
) -> Vec<RequiredRepo> {
    let mut out = Vec::new();
    for (i, rr) in raw.into_iter().enumerate() {
        let item_path = format!("{prefix}[{i}]");
        check_unknown_keys(&rr.extra, file, idx, &item_path, errors);
        let owner = rr.owner.unwrap_or_default();
        let name = rr.name.unwrap_or_default();
        let line = idx.line_of(&item_path);
        if owner.trim().is_empty() {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line: idx.line_of(&format!("{item_path}.owner")),
                message: format!("{owner_label} requiredRepos[{i}] is missing required 'owner'"),
            });
        }
        if name.trim().is_empty() {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line: idx.line_of(&format!("{item_path}.name")),
                message: format!("{owner_label} requiredRepos[{i}] is missing required 'name'"),
            });
        }
        if !owner.trim().is_empty() && !name.trim().is_empty() {
            let matching: Vec<&RepositoryConfig> = factory_repos
                .iter()
                .filter(|r| r.owner == owner && r.name == name)
                .collect();
            if matching.is_empty() {
                errors.push(ValidationError {
                    file: file.to_path_buf(),
                    line,
                    message: format!(
                        "{owner_label} references unknown requiredRepo '{owner}/{name}'"
                    ),
                });
            } else if matching.len() > 1 {
                match rr.code_forge.as_deref() {
                    None => {
                        errors.push(ValidationError {
                            file: file.to_path_buf(),
                            line,
                            message: format!(
                                "{owner_label} requiredRepo '{owner}/{name}' must specify 'codeForge' because it exists on multiple forges"
                            ),
                        });
                    }
                    Some(cf) if !matching.iter().any(|r| r.code_forge.as_deref() == Some(cf)) => {
                        errors.push(ValidationError {
                            file: file.to_path_buf(),
                            line: idx.line_of(&format!("{item_path}.codeForge")),
                            message: format!(
                                "{owner_label} requiredRepo '{owner}/{name}' has unknown codeForge '{cf}'"
                            ),
                        });
                    }
                    _ => {}
                }
            } else if let Some(ref cf) = rr.code_forge {
                if matching[0]
                    .code_forge
                    .as_deref()
                    .is_some_and(|rcf| rcf != cf)
                {
                    errors.push(ValidationError {
                        file: file.to_path_buf(),
                        line: idx.line_of(&format!("{item_path}.codeForge")),
                        message: format!(
                            "{owner_label} requiredRepo '{owner}/{name}' codeForge '{cf}' does not match factory.yaml"
                        ),
                    });
                }
            }
        }
        out.push(RequiredRepo {
            owner,
            name,
            code_forge: rr.code_forge,
            extensions: extract_extensions(rr.extra),
        });
    }
    out
}

fn validate_runner_ref(
    runner: Option<&str>,
    runners: &BTreeMap<String, RunnerDoc>,
    file: &Path,
    idx: &YamlLineIndex,
    path: &str,
    errors: &mut Vec<ValidationError>,
) {
    if let Some(r) = runner {
        if r.trim().is_empty() {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line: idx.line_of(path),
                message: format!("{path} must not be empty"),
            });
        } else if !runners.contains_key(r) {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line: idx.line_of(path),
                message: format!("unknown runner '{r}' (expected runners/{r}.yaml)"),
            });
        }
    }
}

fn validate_worker_defaults(
    raw: RawWorkerDefaults,
    runners: &BTreeMap<String, RunnerDoc>,
    file: &Path,
    idx: &YamlLineIndex,
    errors: &mut Vec<ValidationError>,
) -> WorkerDefaults {
    check_unknown_keys(&raw.extra, file, idx, "workerDefaults", errors);
    if let Some(ref m) = raw.model {
        if m.trim().is_empty() {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line: idx.line_of("workerDefaults.model"),
                message: "workerDefaults.model must not be empty".to_string(),
            });
        }
    }
    let harness = raw.harness.map(|h| {
        validate_harness(
            h,
            HarnessMode::Default,
            file,
            idx,
            "workerDefaults.harness",
            errors,
        )
    });
    validate_runner_ref(
        raw.runner.as_deref(),
        runners,
        file,
        idx,
        "workerDefaults.runner",
        errors,
    );
    let secrets = raw
        .secrets
        .map(|s| validate_secret_list(s, false, file, idx, "workerDefaults.secrets", errors));
    let mcp_servers = raw
        .mcp_servers
        .map(|m| validate_mcp_servers(m, file, idx, "workerDefaults.mcpServers", errors));
    WorkerDefaults {
        model: raw.model,
        harness,
        runner: raw.runner,
        secrets,
        mcp_servers,
        extensions: extract_extensions(raw.extra),
    }
}

fn validate_scorer_defaults(
    raw: RawScorerDefaults,
    runners: &BTreeMap<String, RunnerDoc>,
    file: &Path,
    idx: &YamlLineIndex,
    errors: &mut Vec<ValidationError>,
) -> ScorerDefaults {
    check_unknown_keys(&raw.extra, file, idx, "scorerDefaults", errors);
    if let Some(ref m) = raw.model {
        if m.trim().is_empty() {
            errors.push(ValidationError {
                file: file.to_path_buf(),
                line: idx.line_of("scorerDefaults.model"),
                message: "scorerDefaults.model must not be empty".to_string(),
            });
        }
    }
    validate_runner_ref(
        raw.runner.as_deref(),
        runners,
        file,
        idx,
        "scorerDefaults.runner",
        errors,
    );
    let secrets = raw
        .secrets
        .map(|s| validate_secret_list(s, false, file, idx, "scorerDefaults.secrets", errors));
    let mcp_servers = raw
        .mcp_servers
        .map(|m| validate_mcp_servers(m, file, idx, "scorerDefaults.mcpServers", errors));
    ScorerDefaults {
        model: raw.model,
        runner: raw.runner,
        secrets,
        mcp_servers,
        extensions: extract_extensions(raw.extra),
    }
}

// ---------------------------------------------------------------------------
// targets.local.yaml
// ---------------------------------------------------------------------------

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

    let text = match read_text(&path) {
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

// ---------------------------------------------------------------------------
// Skills (`skills/**/SKILL.md` and `workers/<name>/skills/**/SKILL.md`)
// ---------------------------------------------------------------------------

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
    let text = match read_text(abs_path) {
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

// ---------------------------------------------------------------------------
// Workers (`workers/<name>/worker.md`, OFS §5.2)
// ---------------------------------------------------------------------------

fn load_workers(
    root: &Path,
    factory_repos: &[RepositoryConfig],
    runners: &BTreeMap<String, RunnerDoc>,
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

        let text = match read_text(&abs_file) {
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

        let (raw_fm, fm_idx) = match parts.frontmatter {
            Some(fm) => {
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
                        let line =
                            e.location().map(|l| l.line()).unwrap_or(1) + parts.fm_line_offset;
                        errors.push(ValidationError {
                            file: rel_file,
                            line,
                            message: format!("invalid worker frontmatter: {e}"),
                        });
                        continue;
                    }
                };
                (parsed, idx)
            }
            None => {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: 1,
                    message: format!(
                        "worker '{slug}' must begin with YAML frontmatter fenced by '---'"
                    ),
                });
                (RawWorkerFrontmatter::default(), YamlLineIndex::default())
            }
        };

        check_unknown_keys(&raw_fm.extra, &rel_file, &fm_idx, "", errors);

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

        if raw_fm.model.is_some() && raw_fm.harness.is_some() {
            errors.push(ValidationError {
                file: rel_file.clone(),
                line: fm_idx.key_line_of("harness"),
                message: format!("worker '{slug}': 'model' and 'harness' are mutually exclusive"),
            });
        }

        let model = raw_fm.model.flatten();
        if let Some(ref m) = model {
            if m.trim().is_empty() {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: fm_idx.line_of("model"),
                    message: format!("worker '{slug}' model must not be empty"),
                });
            }
        }

        let harness = raw_fm.harness.map(|h| {
            validate_harness(
                h,
                HarnessMode::Override,
                &rel_file,
                &fm_idx,
                "harness",
                errors,
            )
        });

        validate_runner_ref(
            raw_fm.runner.as_deref(),
            runners,
            &rel_file,
            &fm_idx,
            "runner",
            errors,
        );

        if let Some(ref spawnable) = raw_fm.spawnable_by {
            if has_blueprint {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: fm_idx.key_line_of("spawnableBy"),
                    message: "'spawnableBy' is forbidden when a blueprint is defined".to_string(),
                });
            }
            let mut seen = BTreeSet::new();
            for (i, w) in spawnable.iter().enumerate() {
                let line = fm_idx.line_of(&format!("spawnableBy[{i}]"));
                if w.trim().is_empty() {
                    errors.push(ValidationError {
                        file: rel_file.clone(),
                        line,
                        message: "spawnableBy entry must not be empty".to_string(),
                    });
                } else if !seen.insert(w.clone()) {
                    errors.push(ValidationError {
                        file: rel_file.clone(),
                        line,
                        message: format!("duplicate worker '{w}' in spawnableBy"),
                    });
                }
            }
        }

        let secrets = raw_fm
            .secrets
            .map(|s| validate_secret_list(s, false, &rel_file, &fm_idx, "secrets", errors));
        let mcp_servers = raw_fm
            .mcp_servers
            .map(|m| validate_mcp_servers(m, &rel_file, &fm_idx, "mcpServers", errors));
        let required_repos = raw_fm
            .required_repos
            .map(|rr| {
                validate_required_repos(
                    rr,
                    factory_repos,
                    &rel_file,
                    &fm_idx,
                    "requiredRepos",
                    &format!("worker '{slug}'"),
                    errors,
                )
            })
            .unwrap_or_default();
        let network_policy = raw_fm
            .network_policy
            .map(|np| validate_network_policy(np, &rel_file, &fm_idx, "networkPolicy", errors));

        if parts.body.trim().is_empty() {
            errors.push(ValidationError {
                file: rel_file.clone(),
                line: parts.body_start_line,
                message: format!("worker '{slug}' has an empty prompt body"),
            });
        }

        let worker_skills_rel = PathBuf::from("workers").join(&slug).join("skills");
        let worker_skills = load_skills_dir(root, &worker_skills_rel, errors);

        workers.insert(
            slug.clone(),
            WorkerDoc {
                name: slug,
                worker_role: raw_fm.worker_role,
                source_file: rel_file,
                description: raw_fm.description,
                model,
                harness,
                runner: raw_fm.runner,
                spawnable_by: raw_fm.spawnable_by,
                secrets,
                mcp_servers,
                required_repos,
                network_policy,
                skills: worker_skills,
                prompt: parts.body.to_string(),
                extensions: extract_extensions(raw_fm.extra),
            },
        );
    }

    workers
}

// ---------------------------------------------------------------------------
// Blueprint & nested scopes (OFS §5.3)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn load_blueprint(
    root: &Path,
    raw_bp: RawBlueprintConfig,
    key: &str,
    factory_rel: &Path,
    factory_idx: &YamlLineIndex,
    workers: &BTreeMap<String, WorkerDoc>,
    foreman_name: Option<&str>,
    errors: &mut Vec<ValidationError>,
) -> BlueprintConfig {
    check_unknown_keys(&raw_bp.extra, factory_rel, factory_idx, key, errors);

    match raw_bp.worker.as_deref() {
        Some(w) if !w.trim().is_empty() => {
            if !workers.contains_key(w) {
                errors.push(ValidationError {
                    file: factory_rel.to_path_buf(),
                    line: factory_idx.line_of(&format!("{key}.worker")),
                    message: format!("{key} references unknown worker '{w}'"),
                });
            } else if let Some(foreman) = foreman_name {
                if w != foreman {
                    errors.push(ValidationError {
                        file: factory_rel.to_path_buf(),
                        line: factory_idx.line_of(&format!("{key}.worker")),
                        message: format!(
                            "{key}.worker must name the foreman worker ('{foreman}'), got '{w}'"
                        ),
                    });
                }
            }
        }
        _ => {
            errors.push(ValidationError {
                file: factory_rel.to_path_buf(),
                line: factory_idx.key_line_of(key),
                message: format!("{key} is missing required 'worker' field"),
            });
        }
    }

    let mut global_stage_names = BTreeSet::new();
    let mut ancestor_workers = Vec::new();
    if let Some(ref w) = raw_bp.worker {
        ancestor_workers.push(w.clone());
    }

    let (start_transitions, stages) = validate_scope(
        root,
        raw_bp.start,
        raw_bp.stages,
        key,
        factory_rel,
        factory_idx,
        workers,
        foreman_name,
        &mut global_stage_names,
        &mut ancestor_workers,
        false,
        errors,
    );

    let start = start_transitions.first().map(|t| t.stage.clone());
    BlueprintConfig {
        worker: raw_bp.worker,
        start,
        start_transitions,
        stages,
        extensions: extract_extensions(raw_bp.extra),
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_scope(
    root: &Path,
    raw_start: Option<RawStartConfig>,
    raw_stages: BTreeMap<String, RawStageConfig>,
    scope_prefix: &str,
    factory_rel: &Path,
    factory_idx: &YamlLineIndex,
    workers: &BTreeMap<String, WorkerDoc>,
    foreman_name: Option<&str>,
    global_stage_names: &mut BTreeSet<String>,
    ancestor_workers: &mut Vec<String>,
    is_nested: bool,
    errors: &mut Vec<ValidationError>,
) -> (Vec<Transition>, BTreeMap<String, StageConfig>) {
    if raw_stages.is_empty() {
        errors.push(ValidationError {
            file: factory_rel.to_path_buf(),
            line: factory_idx.key_line_of(scope_prefix),
            message: format!("{scope_prefix}.stages must declare at least one stage"),
        });
    }

    let sibling_names: BTreeSet<String> = raw_stages.keys().cloned().collect();

    // Validate `start`
    let start_transitions = match raw_start {
        Some(st) => {
            let start_path = format!("{scope_prefix}.start");
            check_unknown_keys(&st.extra, factory_rel, factory_idx, &start_path, errors);
            match st.to {
                Some(raw_to) => validate_edges(
                    &raw_to,
                    &sibling_names,
                    false,
                    &format!("{start_path}.to"),
                    scope_prefix,
                    factory_rel,
                    factory_idx,
                    errors,
                ),
                None => {
                    errors.push(ValidationError {
                        file: factory_rel.to_path_buf(),
                        line: factory_idx.key_line_of(&start_path),
                        message: format!("{start_path} is missing required 'to' field"),
                    });
                    Vec::new()
                }
            }
        }
        None => {
            errors.push(ValidationError {
                file: factory_rel.to_path_buf(),
                line: factory_idx.key_line_of(scope_prefix),
                message: format!("{scope_prefix} is missing required 'start' field"),
            });
            Vec::new()
        }
    };

    let mut stages = BTreeMap::new();
    for (stage_name, raw_stage) in raw_stages {
        let prefix = format!("{scope_prefix}.stages.{stage_name}");
        validate_stage_name(
            &stage_name,
            factory_rel,
            factory_idx.key_line_of(&prefix),
            errors,
        );
        if !global_stage_names.insert(stage_name.clone()) {
            errors.push(ValidationError {
                file: factory_rel.to_path_buf(),
                line: factory_idx.key_line_of(&prefix),
                message: format!(
                    "duplicate stage name '{stage_name}' (stage names must be globally unique across the blueprint)"
                ),
            });
        }
        check_unknown_keys(&raw_stage.extra, factory_rel, factory_idx, &prefix, errors);

        if let Some(ref dn) = raw_stage.display_name {
            if dn.trim().is_empty() {
                errors.push(ValidationError {
                    file: factory_rel.to_path_buf(),
                    line: factory_idx.line_of(&format!("{prefix}.displayName")),
                    message: format!("stage '{stage_name}' displayName must not be empty"),
                });
            }
        }

        // Required worker
        match raw_stage.worker.as_deref() {
            Some(w) if !w.trim().is_empty() => {
                if !workers.contains_key(w) {
                    errors.push(ValidationError {
                        file: factory_rel.to_path_buf(),
                        line: factory_idx.line_of(&format!("{prefix}.worker")),
                        message: format!("stage '{stage_name}' references unknown worker '{w}'"),
                    });
                } else if is_nested && foreman_name == Some(w) {
                    errors.push(ValidationError {
                        file: factory_rel.to_path_buf(),
                        line: factory_idx.line_of(&format!("{prefix}.worker")),
                        message: format!(
                            "nested stage '{stage_name}' must not be staffed by the foreman worker '{w}'"
                        ),
                    });
                }
            }
            _ => {
                errors.push(ValidationError {
                    file: factory_rel.to_path_buf(),
                    line: factory_idx.key_line_of(&prefix),
                    message: format!("stage '{stage_name}' is missing required 'worker' field"),
                });
            }
        }

        // Required `to`
        let transitions = match raw_stage.to {
            Some(ref raw_to) => validate_edges(
                raw_to,
                &sibling_names,
                true,
                &format!("{prefix}.to"),
                &format!("stage '{stage_name}'"),
                factory_rel,
                factory_idx,
                errors,
            ),
            None => {
                errors.push(ValidationError {
                    file: factory_rel.to_path_buf(),
                    line: factory_idx.key_line_of(&prefix),
                    message: format!("stage '{stage_name}' is missing required 'to' field"),
                });
                Vec::new()
            }
        };

        // Leaf (`prompt`) XOR Nested scope (`start` + `stages`)
        let has_prompt = raw_stage.prompt.is_some();
        let has_start = raw_stage.start.is_some();
        let has_stages = raw_stage.stages.is_some();

        let mut prompt_text = None;
        let mut prompt_file = None;
        let mut nested_start_transitions = Vec::new();
        let mut nested_stages = BTreeMap::new();

        if has_prompt && (has_start || has_stages) {
            errors.push(ValidationError {
                file: factory_rel.to_path_buf(),
                line: factory_idx.key_line_of(&prefix),
                message: format!(
                    "stage '{stage_name}' cannot declare both 'prompt' and nested 'start'/'stages'"
                ),
            });
        } else if has_prompt {
            let (pt, pf) = resolve_stage_prompt(
                root,
                raw_stage.prompt,
                factory_rel,
                factory_idx,
                &prefix,
                errors,
            );
            prompt_text = pt;
            prompt_file = pf;
        } else if has_start || has_stages {
            if let Some(ref w) = raw_stage.worker {
                if ancestor_workers.contains(w) {
                    errors.push(ValidationError {
                        file: factory_rel.to_path_buf(),
                        line: factory_idx.line_of(&format!("{prefix}.worker")),
                        message: format!(
                            "nested scope '{stage_name}' creates cyclic worker containment for '{w}'"
                        ),
                    });
                }
                if foreman_name == Some(w.as_str()) {
                    errors.push(ValidationError {
                        file: factory_rel.to_path_buf(),
                        line: factory_idx.line_of(&format!("{prefix}.worker")),
                        message: format!(
                            "nested scope '{stage_name}' must not be staffed by the foreman worker '{w}'"
                        ),
                    });
                }
                ancestor_workers.push(w.clone());
            }
            let (ns, nst) = validate_scope(
                root,
                raw_stage.start,
                raw_stage.stages.unwrap_or_default(),
                &prefix,
                factory_rel,
                factory_idx,
                workers,
                foreman_name,
                global_stage_names,
                ancestor_workers,
                true,
                errors,
            );
            if raw_stage.worker.is_some() {
                ancestor_workers.pop();
            }
            nested_start_transitions = ns;
            nested_stages = nst;
        } else {
            errors.push(ValidationError {
                file: factory_rel.to_path_buf(),
                line: factory_idx.key_line_of(&prefix),
                message: format!(
                    "stage '{stage_name}' must declare either 'prompt' or nested 'start' and 'stages'"
                ),
            });
        }

        // Validate gates
        let mut gates = BTreeMap::new();
        if let Some(raw_gates) = raw_stage.gates {
            if raw_gates.is_empty() {
                errors.push(ValidationError {
                    file: factory_rel.to_path_buf(),
                    line: factory_idx.key_line_of(&format!("{prefix}.gates")),
                    message: format!("stage '{stage_name}' gates mapping must not be empty"),
                });
            }
            for (gate_name, g) in raw_gates {
                let gate_path = format!("{prefix}.gates.{gate_name}");
                if gate_name.trim().is_empty() {
                    errors.push(ValidationError {
                        file: factory_rel.to_path_buf(),
                        line: factory_idx.key_line_of(&gate_path),
                        message: format!("stage '{stage_name}' has an empty gate name"),
                    });
                }
                check_unknown_keys(&g.extra, factory_rel, factory_idx, &gate_path, errors);
                match g.prompt.as_deref() {
                    None => errors.push(ValidationError {
                        file: factory_rel.to_path_buf(),
                        line: factory_idx.key_line_of(&gate_path),
                        message: format!(
                            "gate '{gate_name}' in stage '{stage_name}' is missing required 'prompt'"
                        ),
                    }),
                    Some(p) if p.trim().is_empty() => errors.push(ValidationError {
                        file: factory_rel.to_path_buf(),
                        line: factory_idx.line_of(&format!("{gate_path}.prompt")),
                        message: format!(
                            "gate '{gate_name}' in stage '{stage_name}' has an empty 'prompt'"
                        ),
                    }),
                    _ => {}
                }
                match g.outputs.as_deref() {
                    None => errors.push(ValidationError {
                        file: factory_rel.to_path_buf(),
                        line: factory_idx.key_line_of(&gate_path),
                        message: format!(
                            "gate '{gate_name}' in stage '{stage_name}' is missing required 'outputs'"
                        ),
                    }),
                    Some(o) if o.trim().is_empty() => errors.push(ValidationError {
                        file: factory_rel.to_path_buf(),
                        line: factory_idx.line_of(&format!("{gate_path}.outputs")),
                        message: format!(
                            "gate '{gate_name}' in stage '{stage_name}' has an empty 'outputs'"
                        ),
                    }),
                    _ => {}
                }
                if let Some(ref w) = g.when {
                    if w.trim().is_empty() {
                        errors.push(ValidationError {
                            file: factory_rel.to_path_buf(),
                            line: factory_idx.line_of(&format!("{gate_path}.when")),
                            message: format!(
                                "gate '{gate_name}' in stage '{stage_name}' has an empty 'when'"
                            ),
                        });
                    }
                }
                gates.insert(
                    gate_name.clone(),
                    GateConfig {
                        name: gate_name,
                        when: g.when,
                        prompt: g.prompt,
                        outputs: g.outputs,
                        extensions: extract_extensions(g.extra),
                    },
                );
            }
        }

        let nested_start = nested_start_transitions.first().map(|t| t.stage.clone());
        stages.insert(
            stage_name.clone(),
            StageConfig {
                name: stage_name,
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
                start: nested_start,
                start_transitions: nested_start_transitions,
                stages: nested_stages,
                extensions: extract_extensions(raw_stage.extra),
            },
        );
    }

    // Reachability check (OFS §5.3): `end` MUST be reachable from `start` in every scope
    if !start_transitions.is_empty() && !stages.is_empty() {
        let mut queue: VecDeque<&str> = start_transitions
            .iter()
            .map(|t| t.stage.as_str())
            .filter(|s| stages.contains_key(*s))
            .collect();
        let mut seen = BTreeSet::new();
        let mut reaches_end = false;
        while let Some(cur) = queue.pop_front() {
            if !seen.insert(cur) {
                continue;
            }
            if let Some(st) = stages.get(cur) {
                for tr in &st.transitions {
                    if tr.stage == "end" {
                        reaches_end = true;
                        break;
                    }
                    if stages.contains_key(&tr.stage) {
                        queue.push_back(tr.stage.as_str());
                    }
                }
            }
            if reaches_end {
                break;
            }
        }
        if !reaches_end {
            errors.push(ValidationError {
                file: factory_rel.to_path_buf(),
                line: factory_idx.key_line_of(scope_prefix),
                message: format!("{scope_prefix}: 'end' is not reachable from 'start'"),
            });
        }
    }

    (start_transitions, stages)
}

#[allow(clippy::too_many_arguments)]
fn validate_edges(
    raw: &RawTransitions,
    sibling_stages: &BTreeSet<String>,
    allow_end: bool,
    path: &str,
    owner_label: &str,
    file: &Path,
    idx: &YamlLineIndex,
    errors: &mut Vec<ValidationError>,
) -> Vec<Transition> {
    let mut out = Vec::new();
    match raw {
        RawTransitions::Single(target) => {
            let line = idx.line_of(path);
            if target.trim().is_empty() {
                errors.push(ValidationError {
                    file: file.to_path_buf(),
                    line,
                    message: format!("{owner_label} transition target must not be empty"),
                });
            } else if target == "end" && !allow_end {
                errors.push(ValidationError {
                    file: file.to_path_buf(),
                    line,
                    message: format!("{owner_label}.start.to must not target 'end'"),
                });
            } else if target != "end" && !sibling_stages.contains(target) {
                errors.push(ValidationError {
                    file: file.to_path_buf(),
                    line,
                    message: format!("{owner_label} transition targets unknown stage '{target}'"),
                });
            }
            out.push(Transition {
                stage: target.clone(),
                when: None,
                extensions: BTreeMap::new(),
            });
        }
        RawTransitions::List(items) => {
            if items.is_empty() {
                errors.push(ValidationError {
                    file: file.to_path_buf(),
                    line: idx.key_line_of(path),
                    message: format!("{owner_label} has an empty transitions list"),
                });
            }
            for (i, item) in items.iter().enumerate() {
                let item_path = format!("{path}[{i}]");
                check_unknown_keys(&item.extra, file, idx, &item_path, errors);
                let target = item.stage.as_deref().unwrap_or("");
                if target.trim().is_empty() {
                    errors.push(ValidationError {
                        file: file.to_path_buf(),
                        line: idx.line_of(&format!("{item_path}.stage")),
                        message: format!(
                            "{owner_label} transition[{i}] is missing required non-empty 'stage'"
                        ),
                    });
                } else if target == "end" && !allow_end {
                    errors.push(ValidationError {
                        file: file.to_path_buf(),
                        line: idx.line_of(&format!("{item_path}.stage")),
                        message: format!("{owner_label}.start.to must not target 'end'"),
                    });
                } else if target != "end" && !sibling_stages.contains(target) {
                    errors.push(ValidationError {
                        file: file.to_path_buf(),
                        line: idx.line_of(&format!("{item_path}.stage")),
                        message: format!(
                            "{owner_label} transition targets unknown stage '{target}'"
                        ),
                    });
                }
                match item.when.as_deref() {
                    None => errors.push(ValidationError {
                        file: file.to_path_buf(),
                        line: idx.key_line_of(&item_path),
                        message: format!(
                            "{owner_label} conditional transition[{i}] is missing required 'when'"
                        ),
                    }),
                    Some(w) if w.trim().is_empty() => errors.push(ValidationError {
                        file: file.to_path_buf(),
                        line: idx.line_of(&format!("{item_path}.when")),
                        message: format!(
                            "{owner_label} transition condition 'when' must not be empty"
                        ),
                    }),
                    _ => {}
                }
                out.push(Transition {
                    stage: target.to_string(),
                    when: item.when.clone(),
                    extensions: extract_extensions(item.extra.clone()),
                });
            }
        }
    }
    out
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
    prompt: Option<RawStagePrompt>,
    factory_rel: &Path,
    factory_idx: &YamlLineIndex,
    prefix: &str,
    errors: &mut Vec<ValidationError>,
) -> (Option<String>, Option<PathBuf>) {
    match prompt {
        None => (None, None),
        Some(RawStagePrompt::Inline(text)) => {
            if text.trim().is_empty() {
                errors.push(ValidationError {
                    file: factory_rel.to_path_buf(),
                    line: factory_idx.line_of(&format!("{prefix}.prompt")),
                    message: format!("{prefix}.prompt must not be empty"),
                });
                (None, None)
            } else {
                (Some(text), None)
            }
        }
        Some(RawStagePrompt::File { file, extra }) => {
            check_unknown_keys(
                &extra,
                factory_rel,
                factory_idx,
                &format!("{prefix}.prompt"),
                errors,
            );
            if file.trim().is_empty() {
                errors.push(ValidationError {
                    file: factory_rel.to_path_buf(),
                    line: factory_idx.line_of(&format!("{prefix}.prompt.file")),
                    message: format!("{prefix}.prompt.file must not be empty"),
                });
                return (None, None);
            }
            let rel = PathBuf::from(&file);
            if rel.is_absolute()
                || rel
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                errors.push(ValidationError {
                    file: factory_rel.to_path_buf(),
                    line: factory_idx.line_of(&format!("{prefix}.prompt.file")),
                    message: format!(
                        "stage prompt file '{file}' must be a relative path inside the factory root"
                    ),
                });
                return (None, Some(rel));
            }
            let abs = root.join(&rel);
            match read_text(&abs) {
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

// ---------------------------------------------------------------------------
// Scorers (`scorers/<slug>/scorer.md`, OFS §5.7)
// ---------------------------------------------------------------------------

fn load_scorers(
    root: &Path,
    workers: &BTreeMap<String, WorkerDoc>,
    stage_names: &BTreeSet<String>,
    runners: &BTreeMap<String, RunnerDoc>,
    has_blueprint: bool,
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

        let text = match read_text(&abs_file) {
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

        let (raw_fm, fm_idx) = match parts.frontmatter {
            Some(fm) => {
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
                        let line =
                            e.location().map(|l| l.line()).unwrap_or(1) + parts.fm_line_offset;
                        errors.push(ValidationError {
                            file: rel_file,
                            line,
                            message: format!("invalid scorer frontmatter: {e}"),
                        });
                        continue;
                    }
                };
                (parsed, idx)
            }
            None => {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: 1,
                    message: format!(
                        "scorer '{slug}' must begin with YAML frontmatter fenced by '---'"
                    ),
                });
                (RawScorerFrontmatter::default(), YamlLineIndex::default())
            }
        };

        check_unknown_keys(&raw_fm.extra, &rel_file, &fm_idx, "", errors);

        // Required `name`
        let name = match raw_fm.name.as_deref() {
            Some(n) if !n.trim().is_empty() => n.to_string(),
            Some(_) => {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: fm_idx.line_of("name"),
                    message: format!("scorer '{slug}' 'name' must not be empty"),
                });
                slug.clone()
            }
            None => {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: 1,
                    message: format!("scorer '{slug}' is missing required 'name' field"),
                });
                slug.clone()
            }
        };

        // Required Markdown rubric body (OFS §3 & §5.7)
        if parts.body.trim().is_empty() {
            errors.push(ValidationError {
                file: rel_file.clone(),
                line: parts.body_start_line,
                message: format!("scorer '{slug}' must have a non-empty markdown rubric body"),
            });
        }
        if let Some(ref cmd) = raw_fm.x_command {
            if cmd.trim().is_empty() {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: fm_idx.line_of("x-command"),
                    message: format!("scorer '{slug}' has an empty 'x-command'"),
                });
            }
        }

        // Scope XOR: exactly one of `workers`, `stages`, `scopeMode: task`
        let target_count = usize::from(raw_fm.workers.is_some())
            + usize::from(raw_fm.stages.is_some())
            + usize::from(raw_fm.scope_mode.is_some());
        if target_count != 1 {
            errors.push(ValidationError {
                file: rel_file.clone(),
                line: 1,
                message: format!(
                    "scorer '{slug}' must declare exactly one of 'workers', 'stages', or 'scopeMode: task'"
                ),
            });
        }

        if let Some(ref sm) = raw_fm.scope_mode {
            if sm != "task" {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: fm_idx.line_of("scopeMode"),
                    message: format!("scorer '{slug}' invalid scopeMode '{sm}' (expected 'task')"),
                });
            }
        }

        if let Some(ref ws) = raw_fm.workers {
            if ws.is_empty() {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: fm_idx.key_line_of("workers"),
                    message: format!("scorer '{slug}' 'workers' list must not be empty"),
                });
            }
            let mut seen = BTreeSet::new();
            for (i, w) in ws.iter().enumerate() {
                let line = fm_idx.line_of(&format!("workers[{i}]"));
                if !seen.insert(w.clone()) {
                    errors.push(ValidationError {
                        file: rel_file.clone(),
                        line,
                        message: format!("scorer '{slug}' lists duplicate worker '{w}'"),
                    });
                }
                if !workers.contains_key(w) {
                    errors.push(ValidationError {
                        file: rel_file.clone(),
                        line,
                        message: format!("scorer '{slug}' references unknown worker '{w}'"),
                    });
                }
            }
        }

        if let Some(ref ss) = raw_fm.stages {
            if !has_blueprint {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: fm_idx.key_line_of("stages"),
                    message: format!(
                        "scorer '{slug}' targets blueprint 'stages' but factory.yaml has no blueprint"
                    ),
                });
            }
            if ss.is_empty() {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: fm_idx.key_line_of("stages"),
                    message: format!("scorer '{slug}' 'stages' list must not be empty"),
                });
            }
            let mut seen = BTreeSet::new();
            for (i, s) in ss.iter().enumerate() {
                let line = fm_idx.line_of(&format!("stages[{i}]"));
                if !seen.insert(s.clone()) {
                    errors.push(ValidationError {
                        file: rel_file.clone(),
                        line,
                        message: format!("scorer '{slug}' lists duplicate stage '{s}'"),
                    });
                }
                if !stage_names.contains(s) {
                    errors.push(ValidationError {
                        file: rel_file.clone(),
                        line,
                        message: format!("scorer '{slug}' references unknown stage '{s}'"),
                    });
                }
            }
        }

        // `output`
        let output = raw_fm
            .output
            .unwrap_or_else(|| "classification".to_string());
        if output != "classification" {
            errors.push(ValidationError {
                file: rel_file.clone(),
                line: fm_idx.line_of("output"),
                message: format!(
                    "scorer '{slug}' invalid output '{output}' (expected 'classification')"
                ),
            });
        }

        // Required `passingScore` in [0, 1]
        let passing_score = match raw_fm.passing_score {
            Some(ps) => {
                if !(0.0..=1.0).contains(&ps) {
                    errors.push(ValidationError {
                        file: rel_file.clone(),
                        line: fm_idx.line_of("passingScore"),
                        message: format!("scorer '{slug}' passingScore {ps} must be in [0, 1]"),
                    });
                }
                ps
            }
            None => {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: 1,
                    message: format!("scorer '{slug}' is missing required 'passingScore' field"),
                });
                0.8
            }
        };

        // Required `labels`: >=2, unique values, scores in [0, 1], >=1 pass & >=1 fail
        let mut labels = Vec::new();
        match raw_fm.labels {
            Some(raw_labels) => {
                if raw_labels.len() < 2 {
                    errors.push(ValidationError {
                        file: rel_file.clone(),
                        line: fm_idx.key_line_of("labels"),
                        message: format!("scorer '{slug}' must define at least 2 labels"),
                    });
                }
                let mut seen_vals = BTreeSet::new();
                for (i, rl) in raw_labels.into_iter().enumerate() {
                    let lpath = format!("labels[{i}]");
                    check_unknown_keys(&rl.extra, &rel_file, &fm_idx, &lpath, errors);
                    let value = rl.value.unwrap_or_default();
                    if value.trim().is_empty() {
                        errors.push(ValidationError {
                            file: rel_file.clone(),
                            line: fm_idx.line_of(&format!("{lpath}.value")),
                            message: format!(
                                "scorer '{slug}' label[{i}] requires non-empty 'value'"
                            ),
                        });
                    } else if !seen_vals.insert(value.clone()) {
                        errors.push(ValidationError {
                            file: rel_file.clone(),
                            line: fm_idx.line_of(&format!("{lpath}.value")),
                            message: format!("scorer '{slug}' has duplicate label value '{value}'"),
                        });
                    }
                    let score = match rl.score {
                        Some(s) => {
                            if !(0.0..=1.0).contains(&s) {
                                errors.push(ValidationError {
                                    file: rel_file.clone(),
                                    line: fm_idx.line_of(&format!("{lpath}.score")),
                                    message: format!(
                                        "scorer '{slug}' label '{value}' score {s} must be in [0, 1]"
                                    ),
                                });
                            }
                            s
                        }
                        None => {
                            errors.push(ValidationError {
                                file: rel_file.clone(),
                                line: fm_idx.key_line_of(&lpath),
                                message: format!(
                                    "scorer '{slug}' label '{value}' is missing required 'score'"
                                ),
                            });
                            0.0
                        }
                    };
                    labels.push(ScorerLabel {
                        value,
                        score,
                        description: rl.description,
                        extensions: extract_extensions(rl.extra),
                    });
                }
                if labels.len() >= 2 && (0.0..=1.0).contains(&passing_score) {
                    let has_pass = labels.iter().any(|l| l.score >= passing_score);
                    let has_fail = labels.iter().any(|l| l.score < passing_score);
                    if !has_pass || !has_fail {
                        errors.push(ValidationError {
                            file: rel_file.clone(),
                            line: fm_idx.key_line_of("labels"),
                            message: format!(
                                "scorer '{slug}' labels must include at least one score >= passingScore ({passing_score}) and at least one score < passingScore"
                            ),
                        });
                    }
                }
            }
            None => {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: 1,
                    message: format!("scorer '{slug}' is missing required 'labels' field"),
                });
            }
        }

        // `samplingRate` in [0, 100], defaults to 100
        let sampling_rate = raw_fm.sampling_rate.unwrap_or(100.0);
        if !(0.0..=100.0).contains(&sampling_rate) {
            errors.push(ValidationError {
                file: rel_file.clone(),
                line: fm_idx.line_of("samplingRate"),
                message: format!(
                    "scorer '{slug}' samplingRate {sampling_rate} must be in [0, 100]"
                ),
            });
        }

        if let Some(ref m) = raw_fm.model {
            if m.trim().is_empty() {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: fm_idx.line_of("model"),
                    message: format!("scorer '{slug}' model must not be empty"),
                });
            }
        }

        validate_runner_ref(
            raw_fm.runner.as_deref(),
            runners,
            &rel_file,
            &fm_idx,
            "runner",
            errors,
        );
        let secrets = raw_fm
            .secrets
            .map(|s| validate_secret_list(s, false, &rel_file, &fm_idx, "secrets", errors));
        let mcp_servers = raw_fm
            .mcp_servers
            .map(|m| validate_mcp_servers(m, &rel_file, &fm_idx, "mcpServers", errors));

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
                slug,
                name,
                source_file: rel_file,
                description: raw_fm.description,
                output,
                labels,
                passing_score,
                workers: raw_fm.workers,
                stages: raw_fm.stages,
                scope_mode: raw_fm.scope_mode,
                sampling_rate,
                model: raw_fm.model,
                runner: raw_fm.runner,
                secrets,
                mcp_servers,
                x_command: raw_fm.x_command,
                prompt: parts.body.to_string(),
                extensions,
            },
        );
    }

    scorers
}

// ---------------------------------------------------------------------------
// Benchmarks (`benchmarks/<suite>/suite.yaml` + `tasks/<task>.yaml`, OFS §5.8)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn load_benchmarks(
    root: &Path,
    factory_repos: &[RepositoryConfig],
    workers: &BTreeMap<String, WorkerDoc>,
    stage_names: &BTreeSet<String>,
    scorers: &BTreeMap<String, ScorerDoc>,
    runners: &BTreeMap<String, RunnerDoc>,
    has_blueprint: bool,
    errors: &mut Vec<ValidationError>,
) -> BTreeMap<String, BenchmarkSuite> {
    let mut suites = BTreeMap::new();
    let bench_dir = root.join("benchmarks");
    if !bench_dir.is_dir() {
        return suites;
    }

    let mut seen_suite_names: BTreeMap<String, PathBuf> = BTreeMap::new();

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

        let text = match read_text(&suite_abs) {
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

        check_unknown_keys(&raw_suite.extra, &suite_rel, &suite_idx, "", errors);

        let name = match raw_suite.name.as_deref() {
            Some(n) if !n.trim().is_empty() => n.to_string(),
            Some(_) => {
                errors.push(ValidationError {
                    file: suite_rel.clone(),
                    line: suite_idx.line_of("name"),
                    message: format!("benchmark suite '{slug}' 'name' must not be empty"),
                });
                slug.clone()
            }
            None => {
                errors.push(ValidationError {
                    file: suite_rel.clone(),
                    line: 1,
                    message: format!("benchmark suite '{slug}' is missing required 'name' field"),
                });
                slug.clone()
            }
        };

        if let Some(prev) = seen_suite_names.insert(name.clone(), suite_rel.clone()) {
            errors.push(ValidationError {
                file: suite_rel.clone(),
                line: suite_idx.line_of("name"),
                message: format!(
                    "duplicate benchmark suite name '{name}' (already declared in {})",
                    prev.display()
                ),
            });
        }

        // Scope XOR: exactly one of `worker`, `stage`, `scopeMode: task`
        let scope_count = usize::from(raw_suite.worker.is_some())
            + usize::from(raw_suite.stage.is_some())
            + usize::from(raw_suite.scope_mode.is_some());
        if scope_count != 1 {
            errors.push(ValidationError {
                file: suite_rel.clone(),
                line: 1,
                message: format!(
                    "benchmark suite '{slug}' must declare exactly one of 'worker', 'stage', or 'scopeMode: task'"
                ),
            });
        }

        if let Some(ref sm) = raw_suite.scope_mode {
            if sm != "task" {
                errors.push(ValidationError {
                    file: suite_rel.clone(),
                    line: suite_idx.line_of("scopeMode"),
                    message: format!(
                        "benchmark suite '{slug}' invalid scopeMode '{sm}' (expected 'task')"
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
            if !has_blueprint {
                errors.push(ValidationError {
                    file: suite_rel.clone(),
                    line: suite_idx.line_of("stage"),
                    message: format!(
                        "benchmark suite '{slug}' targets blueprint 'stage' but factory.yaml has no blueprint"
                    ),
                });
            }
            if !stage_names.contains(s) {
                errors.push(ValidationError {
                    file: suite_rel.clone(),
                    line: suite_idx.line_of("stage"),
                    message: format!("benchmark suite '{slug}' references unknown stage '{s}'"),
                });
            }
        }

        let correctness_scorer = raw_suite.correctness_scorer.map(|cs| {
            check_unknown_keys(
                &cs.extra,
                &suite_rel,
                &suite_idx,
                "correctnessScorer",
                errors,
            );
            validate_runner_ref(
                cs.runner.as_deref(),
                runners,
                &suite_rel,
                &suite_idx,
                "correctnessScorer.runner",
                errors,
            );
            if let Some(ref m) = cs.model {
                if m.trim().is_empty() {
                    errors.push(ValidationError {
                        file: suite_rel.clone(),
                        line: suite_idx.line_of("correctnessScorer.model"),
                        message: "correctnessScorer.model must not be empty".to_string(),
                    });
                }
            }
            CorrectnessScorerConfig {
                runner: cs.runner,
                model: cs.model,
                extensions: extract_extensions(cs.extra),
            }
        });

        let mut configurations = Vec::new();
        if let Some(raw_cfgs) = raw_suite.configurations {
            if raw_cfgs.is_empty() {
                errors.push(ValidationError {
                    file: suite_rel.clone(),
                    line: suite_idx.key_line_of("configurations"),
                    message: format!(
                        "benchmark suite '{slug}' 'configurations' list must not be empty"
                    ),
                });
            }
            let mut seen_cfg_names = BTreeSet::new();
            for (ci, cfg) in raw_cfgs.into_iter().enumerate() {
                let cpath = format!("configurations[{ci}]");
                check_unknown_keys(&cfg.extra, &suite_rel, &suite_idx, &cpath, errors);
                let cname = cfg.name.unwrap_or_default();
                if cname.trim().is_empty() {
                    errors.push(ValidationError {
                        file: suite_rel.clone(),
                        line: suite_idx.line_of(&format!("{cpath}.name")),
                        message: format!(
                            "benchmark suite '{slug}' configuration[{ci}] requires non-empty 'name'"
                        ),
                    });
                } else if !seen_cfg_names.insert(cname.clone()) {
                    errors.push(ValidationError {
                        file: suite_rel.clone(),
                        line: suite_idx.line_of(&format!("{cpath}.name")),
                        message: format!(
                            "benchmark suite '{slug}' has duplicate configuration name '{cname}'"
                        ),
                    });
                }
                let mut cfg_workers = Vec::new();
                for (wi, wo) in cfg.workers.unwrap_or_default().into_iter().enumerate() {
                    let wpath = format!("{cpath}.workers[{wi}]");
                    check_unknown_keys(&wo.extra, &suite_rel, &suite_idx, &wpath, errors);
                    let wname = wo.worker.unwrap_or_default();
                    if wname.trim().is_empty() {
                        errors.push(ValidationError {
                            file: suite_rel.clone(),
                            line: suite_idx.line_of(&format!("{wpath}.worker")),
                            message: format!("{wpath} requires non-empty 'worker'"),
                        });
                    } else if !workers.contains_key(&wname) {
                        errors.push(ValidationError {
                            file: suite_rel.clone(),
                            line: suite_idx.line_of(&format!("{wpath}.worker")),
                            message: format!(
                                "benchmark suite '{slug}' configuration '{cname}' references unknown worker '{wname}'"
                            ),
                        });
                    }
                    if wo.model.is_some() == wo.harness.is_some() {
                        errors.push(ValidationError {
                            file: suite_rel.clone(),
                            line: suite_idx.key_line_of(&wpath),
                            message: format!(
                                "{wpath} must declare exactly one of 'model' or 'harness'"
                            ),
                        });
                    }
                    if let Some(ref m) = wo.model {
                        if m.trim().is_empty() {
                            errors.push(ValidationError {
                                file: suite_rel.clone(),
                                line: suite_idx.line_of(&format!("{wpath}.model")),
                                message: format!("{wpath}.model must not be empty"),
                            });
                        }
                    }
                    let harness = wo.harness.map(|h| {
                        validate_harness(
                            h,
                            HarnessMode::BenchmarkWorker,
                            &suite_rel,
                            &suite_idx,
                            &format!("{wpath}.harness"),
                            errors,
                        )
                    });
                    cfg_workers.push(BenchmarkWorkerOverride {
                        worker: wname,
                        model: wo.model,
                        harness,
                        extensions: extract_extensions(wo.extra),
                    });
                }
                configurations.push(BenchmarkConfiguration {
                    name: cname,
                    workers: cfg_workers,
                    extensions: extract_extensions(cfg.extra),
                });
            }
        }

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

        if let Some(ref sc_list) = raw_suite.x_scorers {
            for (i, sc) in sc_list.iter().enumerate() {
                if !scorers.contains_key(sc) {
                    errors.push(ValidationError {
                        file: suite_rel.clone(),
                        line: suite_idx.line_of(&format!("x-scorers[{i}]")),
                        message: format!(
                            "benchmark suite '{slug}' x-scorers references unknown scorer '{sc}'"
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
                    load_benchmark_task(&task_entry, &task_rel, &task_slug, factory_repos, errors)
                {
                    tasks.insert(task_slug, task);
                }
            }
        }

        // 1:1 bijection between suite.yaml `tasks` and `tasks/<slug>.yaml` (OFS §5.8)
        let mut task_order = Vec::new();
        let mut declared_set = BTreeSet::new();
        if let Some(ref declared_tasks) = raw_suite.tasks {
            for (i, t_slug) in declared_tasks.iter().enumerate() {
                let line = suite_idx.line_of(&format!("tasks[{i}]"));
                if !declared_set.insert(t_slug.clone()) {
                    errors.push(ValidationError {
                        file: suite_rel.clone(),
                        line,
                        message: format!(
                            "benchmark suite '{slug}' lists duplicate task '{t_slug}'"
                        ),
                    });
                    continue;
                }
                if !tasks.contains_key(t_slug) {
                    errors.push(ValidationError {
                        file: suite_rel.clone(),
                        line,
                        message: format!(
                            "benchmark suite '{slug}' lists task '{t_slug}' but tasks/{t_slug}.yaml does not exist"
                        ),
                    });
                }
                task_order.push(t_slug.clone());
            }
            for task_slug in tasks.keys() {
                if !declared_set.contains(task_slug) {
                    errors.push(ValidationError {
                        file: suite_rel.clone(),
                        line: suite_idx.key_line_of("tasks"),
                        message: format!(
                            "benchmark task file 'tasks/{task_slug}.yaml' is not listed in suite.yaml 'tasks'"
                        ),
                    });
                }
            }
        } else if !tasks.is_empty() {
            for task_slug in tasks.keys() {
                errors.push(ValidationError {
                    file: suite_rel.clone(),
                    line: 1,
                    message: format!(
                        "benchmark task file 'tasks/{task_slug}.yaml' is not listed in suite.yaml 'tasks'"
                    ),
                });
            }
        }

        let mut extensions = extract_extensions(raw_suite.extra);
        if let Some(ref policy) = raw_suite.x_gate_policy {
            extensions.insert(
                "x-gate-policy".to_string(),
                serde_yaml::Value::String(policy.clone()),
            );
        }
        if let Some(ref sc_list) = raw_suite.x_scorers {
            extensions.insert(
                "x-scorers".to_string(),
                serde_yaml::Value::Sequence(
                    sc_list
                        .iter()
                        .map(|s| serde_yaml::Value::String(s.clone()))
                        .collect(),
                ),
            );
        }

        suites.insert(
            slug.clone(),
            BenchmarkSuite {
                slug,
                name,
                source_file: suite_rel,
                description: raw_suite.description,
                worker: raw_suite.worker,
                stage: raw_suite.stage,
                scope_mode: raw_suite.scope_mode,
                correctness_scorer,
                configurations,
                task_order,
                x_scorers: raw_suite.x_scorers,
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
    factory_repos: &[RepositoryConfig],
    errors: &mut Vec<ValidationError>,
) -> Option<BenchmarkTask> {
    let text = match read_text(abs_path) {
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

    check_unknown_keys(&raw.extra, rel_path, &idx, "", errors);

    let title = match raw.title {
        Some(t) if !t.trim().is_empty() => t,
        Some(_) => {
            errors.push(ValidationError {
                file: rel_path.to_path_buf(),
                line: idx.line_of("title"),
                message: format!("benchmark task '{slug}' has an empty 'title'"),
            });
            slug.to_string()
        }
        None => {
            errors.push(ValidationError {
                file: rel_path.to_path_buf(),
                line: 1,
                message: format!("benchmark task '{slug}' is missing required 'title'"),
            });
            slug.to_string()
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

    let success_criteria = match raw.success_criteria {
        Some(sc) if !sc.trim().is_empty() => sc,
        Some(_) => {
            errors.push(ValidationError {
                file: rel_path.to_path_buf(),
                line: idx.line_of("successCriteria"),
                message: format!("benchmark task '{slug}' has an empty 'successCriteria'"),
            });
            String::new()
        }
        None => {
            errors.push(ValidationError {
                file: rel_path.to_path_buf(),
                line: 1,
                message: format!("benchmark task '{slug}' is missing required 'successCriteria'"),
            });
            String::new()
        }
    };

    let mut starting_repo_refs = Vec::new();
    for (i, raw_ref) in raw
        .starting_repo_refs
        .unwrap_or_default()
        .into_iter()
        .enumerate()
    {
        let rpath = format!("startingRepoRefs[{i}]");
        let line = idx.line_of(&rpath);
        match raw_ref {
            RawStartingRepoRef::Shorthand(s) => {
                if let Some((owner, repo)) = parse_shorthand_repo_ref(&s) {
                    if !factory_repos.is_empty()
                        && !factory_repos
                            .iter()
                            .any(|r| r.owner == owner && r.name == repo)
                    {
                        errors.push(ValidationError {
                            file: rel_path.to_path_buf(),
                            line,
                            message: format!(
                                "benchmark task '{slug}' startingRepoRef references unknown repository '{owner}/{repo}'"
                            ),
                        });
                    }
                } else {
                    errors.push(ValidationError {
                        file: rel_path.to_path_buf(),
                        line,
                        message: format!(
                            "benchmark task '{slug}' startingRepoRefs[{i}] must match '<host>:<owner>/<repo>@<40-hex-sha>'"
                        ),
                    });
                }
                starting_repo_refs.push(StartingRepoRef::Shorthand(s));
            }
            RawStartingRepoRef::Object {
                code_forge,
                owner,
                repo,
                git_ref,
                extra,
            } => {
                check_unknown_keys(&extra, rel_path, &idx, &rpath, errors);
                let cf = code_forge.unwrap_or_default();
                let own = owner.unwrap_or_default();
                let rep = repo.unwrap_or_default();
                let sha = git_ref.unwrap_or_default();
                if cf.trim().is_empty() {
                    errors.push(ValidationError {
                        file: rel_path.to_path_buf(),
                        line: idx.line_of(&format!("{rpath}.codeForge")),
                        message: format!("{rpath} is missing required 'codeForge'"),
                    });
                }
                if own.trim().is_empty() || own.contains(char::is_whitespace) {
                    errors.push(ValidationError {
                        file: rel_path.to_path_buf(),
                        line: idx.line_of(&format!("{rpath}.owner")),
                        message: format!("{rpath} requires valid 'owner'"),
                    });
                }
                if rep.trim().is_empty() || rep.contains('/') || rep.contains(char::is_whitespace) {
                    errors.push(ValidationError {
                        file: rel_path.to_path_buf(),
                        line: idx.line_of(&format!("{rpath}.repo")),
                        message: format!("{rpath} requires valid single-segment 'repo'"),
                    });
                }
                if !is_sha40(&sha) {
                    errors.push(ValidationError {
                        file: rel_path.to_path_buf(),
                        line: idx.line_of(&format!("{rpath}.ref")),
                        message: format!(
                            "{rpath}.ref '{sha}' must be a full 40-character hexadecimal commit SHA"
                        ),
                    });
                }
                if !factory_repos.is_empty()
                    && !own.is_empty()
                    && !rep.is_empty()
                    && !factory_repos
                        .iter()
                        .any(|r| r.owner == own && r.name == rep)
                {
                    errors.push(ValidationError {
                        file: rel_path.to_path_buf(),
                        line,
                        message: format!(
                            "benchmark task '{slug}' startingRepoRef references unknown repository '{own}/{rep}'"
                        ),
                    });
                }
                starting_repo_refs.push(StartingRepoRef::Object {
                    code_forge: cf,
                    owner: own,
                    repo: rep,
                    git_ref: sha,
                });
            }
        }
    }

    Some(BenchmarkTask {
        slug: slug.to_string(),
        title,
        source_file: rel_path.to_path_buf(),
        prompt,
        success_criteria,
        tags: raw.tags.unwrap_or_default(),
        starting_repo_refs,
        extensions: extract_extensions(raw.extra),
    })
}

fn is_sha40(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Validates `<host>:<owner>/<repo>@<40-hex-sha>` (supporting nested `/` in owner) and returns `(owner, repo)`.
fn parse_shorthand_repo_ref(s: &str) -> Option<(&str, &str)> {
    let (lhs, sha) = s.rsplit_once('@')?;
    if !is_sha40(sha) || lhs.contains('@') || lhs.contains(char::is_whitespace) {
        return None;
    }
    let (host, path) = lhs.split_once(':')?;
    if host.is_empty() || host.contains('/') || path.contains(':') {
        return None;
    }
    let (owner, repo) = path.rsplit_once('/')?;
    if owner.is_empty() || repo.is_empty() || owner.split('/').any(str::is_empty) {
        return None;
    }
    Some((owner, repo))
}

// ---------------------------------------------------------------------------
// Automations (`automations/<name>/automation.md`, OFS §5.4)
// ---------------------------------------------------------------------------

fn load_automations(
    root: &Path,
    factory_repos: &[RepositoryConfig],
    workers: &BTreeMap<String, WorkerDoc>,
    stage_names: &BTreeSet<String>,
    runners: &BTreeMap<String, RunnerDoc>,
    has_blueprint: bool,
    errors: &mut Vec<ValidationError>,
) -> BTreeMap<String, AutomationDoc> {
    let mut automations = BTreeMap::new();
    let dir = root.join("automations");
    if !dir.is_dir() {
        return automations;
    }

    for entry in sorted_dir_entries(&dir) {
        if !entry.is_dir() {
            continue;
        }
        let slug = match entry.file_name().and_then(|n| n.to_str()) {
            Some(s) => s.to_string(),
            None => continue,
        };
        let rel_file = PathBuf::from("automations")
            .join(&slug)
            .join("automation.md");
        let abs_file = root.join(&rel_file);
        if !abs_file.is_file() {
            errors.push(ValidationError {
                file: rel_file,
                line: 1,
                message: format!("automation directory '{slug}' is missing automation.md"),
            });
            continue;
        }

        let text = match read_text(&abs_file) {
            Ok(t) => t,
            Err(e) => {
                errors.push(ValidationError {
                    file: rel_file,
                    line: 1,
                    message: format!("failed to read automation.md: {e}"),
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

        let (raw_fm, fm_idx) = match parts.frontmatter {
            Some(fm) => {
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
                let parsed = match serde_yaml::from_str::<RawAutomationFrontmatter>(fm) {
                    Ok(v) => v,
                    Err(e) => {
                        let line =
                            e.location().map(|l| l.line()).unwrap_or(1) + parts.fm_line_offset;
                        errors.push(ValidationError {
                            file: rel_file,
                            line,
                            message: format!("invalid automation frontmatter: {e}"),
                        });
                        continue;
                    }
                };
                (parsed, idx)
            }
            None => {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: 1,
                    message: format!(
                        "automation '{slug}' must begin with YAML frontmatter fenced by '---'"
                    ),
                });
                (
                    RawAutomationFrontmatter::default(),
                    YamlLineIndex::default(),
                )
            }
        };

        check_unknown_keys(&raw_fm.extra, &rel_file, &fm_idx, "", errors);

        if let Some(ref dn) = raw_fm.display_name {
            if dn.trim().is_empty() {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: fm_idx.line_of("displayName"),
                    message: format!("automation '{slug}' displayName must not be empty"),
                });
            }
        }

        // Target validation: worker XOR stage (stage forbids overrides)
        if let Some(ref stage) = raw_fm.stage {
            if !has_blueprint {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: fm_idx.line_of("stage"),
                    message: format!(
                        "automation '{slug}' targets 'stage' but factory.yaml has no blueprint"
                    ),
                });
            } else if !stage_names.contains(stage) {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: fm_idx.line_of("stage"),
                    message: format!("automation '{slug}' references unknown stage '{stage}'"),
                });
            }
            for (present, field) in [
                (raw_fm.worker.is_some(), "worker"),
                (raw_fm.model.is_some(), "model"),
                (raw_fm.harness.is_some(), "harness"),
                (raw_fm.runner.is_some(), "runner"),
                (raw_fm.secrets.is_some(), "secrets"),
                (raw_fm.mcp_servers.is_some(), "mcpServers"),
                (raw_fm.required_repos.is_some(), "requiredRepos"),
            ] {
                if present {
                    errors.push(ValidationError {
                        file: rel_file.clone(),
                        line: fm_idx.key_line_of(field),
                        message: format!(
                            "automation '{slug}' targeting 'stage' must not declare '{field}'"
                        ),
                    });
                }
            }
        } else if let Some(ref w) = raw_fm.worker {
            if !workers.contains_key(w) {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: fm_idx.line_of("worker"),
                    message: format!("automation '{slug}' references unknown worker '{w}'"),
                });
            }
        }

        if raw_fm.model.is_some() && raw_fm.harness.is_some() {
            errors.push(ValidationError {
                file: rel_file.clone(),
                line: fm_idx.key_line_of("harness"),
                message: format!(
                    "automation '{slug}': 'model' and 'harness' are mutually exclusive"
                ),
            });
        }

        let model = raw_fm.model.flatten();
        if let Some(ref m) = model {
            if m.trim().is_empty() {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: fm_idx.line_of("model"),
                    message: format!("automation '{slug}' model must not be empty"),
                });
            }
        }

        let harness = raw_fm.harness.map(|h| {
            validate_harness(
                h,
                HarnessMode::Override,
                &rel_file,
                &fm_idx,
                "harness",
                errors,
            )
        });
        validate_runner_ref(
            raw_fm.runner.as_deref(),
            runners,
            &rel_file,
            &fm_idx,
            "runner",
            errors,
        );
        let secrets = raw_fm
            .secrets
            .map(|s| validate_secret_list(s, false, &rel_file, &fm_idx, "secrets", errors));
        let mcp_servers = raw_fm
            .mcp_servers
            .map(|m| validate_mcp_servers(m, &rel_file, &fm_idx, "mcpServers", errors));
        let required_repos = raw_fm
            .required_repos
            .map(|rr| {
                validate_required_repos(
                    rr,
                    factory_repos,
                    &rel_file,
                    &fm_idx,
                    "requiredRepos",
                    &format!("automation '{slug}'"),
                    errors,
                )
            })
            .unwrap_or_default();

        // Triggers (required, non-empty)
        let mut triggers = Vec::new();
        let mut unnamed_schedules = 0usize;
        let mut named_schedules = BTreeSet::new();
        match raw_fm.triggers {
            Some(raw_triggers) if !raw_triggers.is_empty() => {
                for (i, tr) in raw_triggers.into_iter().enumerate() {
                    let tpath = format!("triggers[{i}]");
                    check_unknown_keys(&tr.extra, &rel_file, &fm_idx, &tpath, errors);
                    let provider = tr.provider.unwrap_or_default();
                    let event = tr.event.unwrap_or_default();
                    if provider.trim().is_empty() {
                        errors.push(ValidationError {
                            file: rel_file.clone(),
                            line: fm_idx.line_of(&format!("{tpath}.provider")),
                            message: format!("{tpath} requires non-empty 'provider'"),
                        });
                    }
                    if event.trim().is_empty() {
                        errors.push(ValidationError {
                            file: rel_file.clone(),
                            line: fm_idx.line_of(&format!("{tpath}.event")),
                            message: format!("{tpath} requires non-empty 'event'"),
                        });
                    }
                    let is_schedule = provider == "schedule" && event == "cron_fired";
                    let schedule = match (is_schedule, tr.schedule) {
                        (true, Some(sc)) => {
                            let spath = format!("{tpath}.schedule");
                            check_unknown_keys(&sc.extra, &rel_file, &fm_idx, &spath, errors);
                            let cron = sc.cron.unwrap_or_default();
                            if !is_valid_ofs_cron(&cron) {
                                errors.push(ValidationError {
                                    file: rel_file.clone(),
                                    line: fm_idx.line_of(&format!("{spath}.cron")),
                                    message: format!(
                                        "automation '{slug}' invalid cron expression '{cron}'"
                                    ),
                                });
                            }
                            match sc.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
                                None => {
                                    unnamed_schedules += 1;
                                    if unnamed_schedules > 1 {
                                        errors.push(ValidationError {
                                            file: rel_file.clone(),
                                            line: fm_idx.key_line_of(&spath),
                                            message: format!(
                                                "automation '{slug}' has multiple inline schedules without 'name'"
                                            ),
                                        });
                                    }
                                }
                                Some(sname) => {
                                    if !named_schedules.insert(sname.to_string()) {
                                        errors.push(ValidationError {
                                            file: rel_file.clone(),
                                            line: fm_idx.line_of(&format!("{spath}.name")),
                                            message: format!(
                                                "automation '{slug}' has duplicate inline schedule name '{sname}'"
                                            ),
                                        });
                                    }
                                }
                            }
                            Some(InlineSchedule {
                                name: sc.name,
                                cron,
                                extensions: extract_extensions(sc.extra),
                            })
                        }
                        (true, None) => {
                            errors.push(ValidationError {
                                file: rel_file.clone(),
                                line: fm_idx.key_line_of(&tpath),
                                message: format!(
                                    "automation '{slug}' schedule/cron_fired trigger requires 'schedule.cron'"
                                ),
                            });
                            None
                        }
                        (false, Some(_)) => {
                            errors.push(ValidationError {
                                file: rel_file.clone(),
                                line: fm_idx.key_line_of(&format!("{tpath}.schedule")),
                                message: format!(
                                    "automation '{slug}' non-schedule trigger must not declare 'schedule'"
                                ),
                            });
                            None
                        }
                        (false, None) => None,
                    };

                    triggers.push(AutomationTrigger {
                        provider,
                        event,
                        filter: tr.filter,
                        schedule,
                        extensions: extract_extensions(tr.extra),
                    });
                }
            }
            _ => {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: 1,
                    message: format!(
                        "automation '{slug}' must declare at least one entry in 'triggers'"
                    ),
                });
            }
        }

        automations.insert(
            slug.clone(),
            AutomationDoc {
                name: slug,
                display_name: raw_fm.display_name,
                source_file: rel_file,
                enabled: raw_fm.enabled.unwrap_or(true),
                worker: raw_fm.worker,
                stage: raw_fm.stage,
                model,
                harness,
                runner: raw_fm.runner,
                secrets,
                mcp_servers,
                required_repos,
                triggers,
                prompt: parts.body.to_string(),
                extensions: extract_extensions(raw_fm.extra),
            },
        );
    }

    automations
}

fn is_valid_ofs_cron(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    if let Some(rest) = trimmed.strip_prefix("@every") {
        let dur = rest.trim();
        return !dur.is_empty() && !dur.contains(char::is_whitespace);
    }
    CronExpr::parse(trimmed).is_ok()
}

// ---------------------------------------------------------------------------
// Runners (`runners/<name>.yaml`, OFS §5.5)
// ---------------------------------------------------------------------------

fn load_runners(root: &Path, errors: &mut Vec<ValidationError>) -> BTreeMap<String, RunnerDoc> {
    let mut runners = BTreeMap::new();
    let dir = root.join("runners");
    if !dir.is_dir() {
        return runners;
    }

    for entry in sorted_dir_entries(&dir) {
        if !entry.is_file() {
            continue;
        }
        let ext = entry.extension().and_then(|e| e.to_str());
        if !matches!(ext, Some("yaml" | "yml")) {
            continue;
        }
        let name = match entry.file_stem().and_then(|s| s.to_str()) {
            Some(s) => s.to_string(),
            None => continue,
        };
        let rel_file = PathBuf::from("runners").join(entry.file_name().unwrap());
        let text = match read_text(&entry) {
            Ok(t) => t,
            Err(e) => {
                errors.push(ValidationError {
                    file: rel_file,
                    line: 1,
                    message: format!("failed to read runner file: {e}"),
                });
                continue;
            }
        };
        let idx = match YamlLineIndex::parse(&text, 0) {
            Ok(i) => i,
            Err((line, msg)) => {
                errors.push(ValidationError {
                    file: rel_file,
                    line,
                    message: format!("invalid YAML: {msg}"),
                });
                continue;
            }
        };
        let raw: RawRunnerConfig = match serde_yaml::from_str(&text) {
            Ok(r) => r,
            Err(e) => {
                let line = e.location().map(|l| l.line()).unwrap_or(1);
                errors.push(ValidationError {
                    file: rel_file,
                    line,
                    message: format!("failed to parse runner file: {e}"),
                });
                continue;
            }
        };

        check_unknown_keys(&raw.extra, &rel_file, &idx, "", errors);

        let instance_shape = raw.instance_shape.map(|shape| {
            check_unknown_keys(&shape.extra, &rel_file, &idx, "instanceShape", errors);
            let vcpus = match shape.vcpus {
                Some(v) if v >= 1 => v as u32,
                _ => {
                    errors.push(ValidationError {
                        file: rel_file.clone(),
                        line: idx.line_of("instanceShape.vcpus"),
                        message: "instanceShape.vcpus must be an integer >= 1".to_string(),
                    });
                    1
                }
            };
            let memory_gb = match shape.memory_gb {
                Some(m) if m >= 1 => m as u32,
                _ => {
                    errors.push(ValidationError {
                        file: rel_file.clone(),
                        line: idx.line_of("instanceShape.memoryGb"),
                        message: "instanceShape.memoryGb must be an integer >= 1".to_string(),
                    });
                    1
                }
            };
            InstanceShape { vcpus, memory_gb }
        });

        let computer_use = raw
            .capabilities
            .map(|cap| {
                check_unknown_keys(&cap.extra, &rel_file, &idx, "capabilities", errors);
                cap.computer_use.unwrap_or(false)
            })
            .unwrap_or(false);

        let mut platform_os = "linux".to_string();
        let mut platform_arch = None;
        let mut linux_docker_image = None;
        let mut linux_registry_secret = None;
        let mut mac_version = None;

        match raw.platform {
            None => {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: 1,
                    message: format!(
                        "runner '{name}' defaults to linux and must declare 'platform.linux.dockerImage'"
                    ),
                });
            }
            Some(plat) => {
                check_unknown_keys(&plat.extra, &rel_file, &idx, "platform", errors);
                platform_os = plat.os.unwrap_or_else(|| "linux".to_string());
                if !matches!(platform_os.as_str(), "linux" | "macos" | "windows") {
                    errors.push(ValidationError {
                        file: rel_file.clone(),
                        line: idx.line_of("platform.os"),
                        message: format!(
                            "runner '{name}' invalid platform.os '{platform_os}' (expected linux, macos, or windows)"
                        ),
                    });
                }
                if let Some(ref arch) = plat.arch {
                    if !matches!(arch.as_str(), "x86_64" | "aarch64") {
                        errors.push(ValidationError {
                            file: rel_file.clone(),
                            line: idx.line_of("platform.arch"),
                            message: format!(
                                "runner '{name}' invalid platform.arch '{arch}' (expected x86_64 or aarch64)"
                            ),
                        });
                    }
                    platform_arch = Some(arch.clone());
                }
                match platform_os.as_str() {
                    "linux" => {
                        if plat.mac.is_some() {
                            errors.push(ValidationError {
                                file: rel_file.clone(),
                                line: idx.key_line_of("platform.mac"),
                                message: format!(
                                    "linux runner '{name}' must not declare 'platform.mac'"
                                ),
                            });
                        }
                        match plat.linux {
                            Some(lin) => {
                                check_unknown_keys(
                                    &lin.extra,
                                    &rel_file,
                                    &idx,
                                    "platform.linux",
                                    errors,
                                );
                                if !is_non_empty(lin.docker_image.as_deref()) {
                                    errors.push(ValidationError {
                                        file: rel_file.clone(),
                                        line: idx.line_of("platform.linux.dockerImage"),
                                        message: format!(
                                            "linux runner '{name}' requires non-empty 'platform.linux.dockerImage'"
                                        ),
                                    });
                                }
                                linux_docker_image = lin.docker_image;
                                linux_registry_secret = lin.registry_credential_secret_name;
                            }
                            None => {
                                errors.push(ValidationError {
                                    file: rel_file.clone(),
                                    line: idx.key_line_of("platform"),
                                    message: format!(
                                        "linux runner '{name}' must declare 'platform.linux.dockerImage'"
                                    ),
                                });
                            }
                        }
                    }
                    "macos" => {
                        if plat.linux.is_some() {
                            errors.push(ValidationError {
                                file: rel_file.clone(),
                                line: idx.key_line_of("platform.linux"),
                                message: format!(
                                    "macos runner '{name}' must not declare 'platform.linux'"
                                ),
                            });
                        }
                        if let Some(mac) = plat.mac {
                            check_unknown_keys(&mac.extra, &rel_file, &idx, "platform.mac", errors);
                            if let Some(ref v) = mac.version {
                                if v.trim().is_empty() {
                                    errors.push(ValidationError {
                                        file: rel_file.clone(),
                                        line: idx.line_of("platform.mac.version"),
                                        message: "platform.mac.version must not be empty"
                                            .to_string(),
                                    });
                                }
                            }
                            mac_version = mac.version;
                        }
                    }
                    "windows" => {
                        if plat.linux.is_some() {
                            errors.push(ValidationError {
                                file: rel_file.clone(),
                                line: idx.key_line_of("platform.linux"),
                                message: format!(
                                    "windows runner '{name}' must not declare 'platform.linux'"
                                ),
                            });
                        }
                        if plat.mac.is_some() {
                            errors.push(ValidationError {
                                file: rel_file.clone(),
                                line: idx.key_line_of("platform.mac"),
                                message: format!(
                                    "windows runner '{name}' must not declare 'platform.mac'"
                                ),
                            });
                        }
                    }
                    _ => {}
                }
            }
        }

        let setup_commands = raw
            .setup_commands
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .collect();

        runners.insert(
            name.clone(),
            RunnerDoc {
                name,
                source_file: rel_file,
                description: raw.description,
                setup_commands,
                instance_shape,
                computer_use,
                platform_os,
                platform_arch,
                linux_docker_image,
                linux_registry_secret,
                mac_version,
                extensions: extract_extensions(raw.extra),
            },
        );
    }

    runners
}

// ---------------------------------------------------------------------------
// Webhooks (`webhooks/<name>.yaml`, OFS §5.6)
// ---------------------------------------------------------------------------

fn load_webhooks(root: &Path, errors: &mut Vec<ValidationError>) -> BTreeMap<String, WebhookDoc> {
    let mut webhooks = BTreeMap::new();
    let dir = root.join("webhooks");
    if !dir.is_dir() {
        return webhooks;
    }

    for entry in sorted_dir_entries(&dir) {
        if !entry.is_file() {
            continue;
        }
        let ext = entry.extension().and_then(|e| e.to_str());
        if !matches!(ext, Some("yaml" | "yml")) {
            continue;
        }
        let name = match entry.file_stem().and_then(|s| s.to_str()) {
            Some(s) => s.to_string(),
            None => continue,
        };
        let rel_file = PathBuf::from("webhooks").join(entry.file_name().unwrap());
        let text = match read_text(&entry) {
            Ok(t) => t,
            Err(e) => {
                errors.push(ValidationError {
                    file: rel_file,
                    line: 1,
                    message: format!("failed to read webhook file: {e}"),
                });
                continue;
            }
        };
        let idx = match YamlLineIndex::parse(&text, 0) {
            Ok(i) => i,
            Err((line, msg)) => {
                errors.push(ValidationError {
                    file: rel_file,
                    line,
                    message: format!("invalid YAML: {msg}"),
                });
                continue;
            }
        };
        let raw: RawWebhookConfig = match serde_yaml::from_str(&text) {
            Ok(w) => w,
            Err(e) => {
                let line = e.location().map(|l| l.line()).unwrap_or(1);
                errors.push(ValidationError {
                    file: rel_file,
                    line,
                    message: format!("failed to parse webhook file: {e}"),
                });
                continue;
            }
        };

        check_unknown_keys(&raw.extra, &rel_file, &idx, "", errors);

        let auth_mode = raw.auth_mode.unwrap_or_else(|| "token".to_string());
        if !matches!(auth_mode.as_str(), "token" | "url-token" | "signature") {
            errors.push(ValidationError {
                file: rel_file.clone(),
                line: idx.line_of("authMode"),
                message: format!(
                    "webhook '{name}' invalid authMode '{auth_mode}' (expected token, url-token, or signature)"
                ),
            });
        }

        let secret_name = raw.secret_name.unwrap_or_default();
        if secret_name.trim().is_empty() {
            errors.push(ValidationError {
                file: rel_file.clone(),
                line: 1,
                message: format!("webhook '{name}' is missing required 'secretName' field"),
            });
        }

        if auth_mode == "signature" {
            if !is_non_empty(raw.signature_scheme.as_deref()) {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: idx.key_line_of("authMode"),
                    message: format!(
                        "webhook '{name}' requires 'signatureScheme' when authMode is 'signature'"
                    ),
                });
            }
        } else if raw.signature_scheme.is_some() {
            errors.push(ValidationError {
                file: rel_file.clone(),
                line: idx.key_line_of("signatureScheme"),
                message: format!(
                    "webhook '{name}' must not declare 'signatureScheme' unless authMode is 'signature'"
                ),
            });
        }

        if let Some(ref hdr) = raw.delivery_id_header {
            if !is_valid_http_header_name(hdr) {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: idx.line_of("deliveryIdHeader"),
                    message: format!("webhook '{name}' invalid deliveryIdHeader '{hdr}'"),
                });
            } else if is_credential_header(hdr) {
                errors.push(ValidationError {
                    file: rel_file.clone(),
                    line: idx.line_of("deliveryIdHeader"),
                    message: format!(
                        "webhook '{name}' deliveryIdHeader must not name a credential-bearing header ('{hdr}')"
                    ),
                });
            }
        }

        webhooks.insert(
            name.clone(),
            WebhookDoc {
                name,
                source_file: rel_file,
                auth_mode,
                signature_scheme: raw.signature_scheme,
                secret_name,
                delivery_id_header: raw.delivery_id_header,
                enabled: raw.enabled.unwrap_or(true),
                extensions: extract_extensions(raw.extra),
            },
        );
    }

    webhooks
}

fn is_valid_http_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

fn is_credential_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "authorization" | "proxy-authorization" | "cookie" | "set-cookie" | "x-api-key" | "api-key"
    )
}

// ---------------------------------------------------------------------------
// Directory helpers & inheritance merging
// ---------------------------------------------------------------------------

fn sorted_dir_entries(dir: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<PathBuf> = match fs::read_dir(dir) {
        Ok(rd) => rd
            .filter_map(|e| {
                let entry = e.ok()?;
                // OFS §2: Symlinks SHOULD NOT be followed inside a Factory tree.
                if entry.file_type().ok()?.is_symlink() {
                    return None;
                }
                Some(entry.path())
            })
            .collect(),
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

fn absolutize_stages(base_root: &Path, stages: &mut BTreeMap<String, StageConfig>) {
    for st in stages.values_mut() {
        st.source_file = absolutize(base_root, &st.source_file);
        if let Some(pf) = &st.prompt_file {
            st.prompt_file = Some(absolutize(base_root, pf));
        }
        absolutize_stages(base_root, &mut st.stages);
    }
}

fn absolutize_blueprint(base_root: &Path, bp: &mut BlueprintConfig) {
    absolutize_stages(base_root, &mut bp.stages);
}

fn merge_worker_defaults(base: Option<WorkerDefaults>, child: WorkerDefaults) -> WorkerDefaults {
    let Some(mut b) = base else {
        return child;
    };
    if child.model.is_some() {
        b.model = child.model;
        b.harness = None;
    } else if child.harness.is_some() {
        b.harness = child.harness;
        b.model = None;
    }
    if child.runner.is_some() {
        b.runner = child.runner;
    }
    if child.secrets.is_some() {
        b.secrets = child.secrets;
    }
    if child.mcp_servers.is_some() {
        b.mcp_servers = child.mcp_servers;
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
    if child.runner.is_some() {
        b.runner = child.runner;
    }
    if child.secrets.is_some() {
        b.secrets = child.secrets;
    }
    if child.mcp_servers.is_some() {
        b.mcp_servers = child.mcp_servers;
    }
    b.extensions.extend(child.extensions);
    b
}
