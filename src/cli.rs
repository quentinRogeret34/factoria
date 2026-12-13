use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{bench, daemon, db, hooks, improve, mcp, ofs, protocol, runner, scorers, snapshots};

/// Local software-factory runtime driving Claude Code CLI.
#[derive(Debug, Parser)]
#[command(name = "lfactory", version, about)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Launch the standalone Factoria desktop app.
    App {
        /// Optional factory directory to open on launch.
        factory: Option<PathBuf>,
        /// Override Unix socket path (defaults to $XDG_RUNTIME_DIR/lfactory.sock).
        #[arg(long)]
        socket: Option<PathBuf>,
        /// Override data directory (defaults to $XDG_DATA_HOME/lfactory).
        #[arg(long)]
        data_dir: Option<PathBuf>,
        /// Override runtime directory for UI snapshots (defaults to $XDG_RUNTIME_DIR/lfactory).
        #[arg(long)]
        runtime_dir: Option<PathBuf>,
    },
    /// Validate an Open Factory Spec (OFS) v0.1 factory directory.
    Validate {
        /// Path to the factory directory.
        factory: PathBuf,
        /// Emit validation results as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Run the background daemon (SQLite state, Unix socket, UI snapshots).
    Server {
        /// Override Unix socket path (defaults to $XDG_RUNTIME_DIR/lfactory.sock).
        #[arg(long)]
        socket: Option<PathBuf>,
        /// Override data directory (defaults to $XDG_DATA_HOME/lfactory).
        #[arg(long)]
        data_dir: Option<PathBuf>,
        /// Override runtime directory for UI snapshots (defaults to $XDG_RUNTIME_DIR/lfactory).
        #[arg(long)]
        runtime_dir: Option<PathBuf>,
    },
    /// Send a generic JSON request to the daemon and print the JSON response.
    Api {
        /// RPC method name.
        method: String,
        /// Optional JSON payload.
        json: Option<String>,
    },
    /// Resolve a pending gate (approve or revise).
    Gate {
        /// Gate identifier.
        gate_id: String,
        /// Gate decision.
        #[arg(value_enum)]
        decision: GateDecision,
        /// Optional feedback text (typically used with revise).
        #[arg(long)]
        feedback: Option<String>,
    },
    /// Run the MCP stdio server shim launched by Claude Code via --mcp-config.
    Mcp {
        /// Run identifier to bind MCP tool calls to.
        #[arg(long)]
        run: String,
    },
    /// Forward a Claude Code hook event from stdin to the daemon socket.
    Hook {
        /// Hook event name (e.g. PostToolUse, Stop, SubagentStop, Notification).
        event: String,
        /// Optional run identifier (preferred over session_id lookup).
        #[arg(long)]
        run: Option<String>,
    },
    /// Start a factory run for a task.
    Run {
        /// Factory name or path.
        factory: String,
        /// Task description.
        task: String,
        /// Execution mode.
        #[arg(long, value_enum, default_value_t = RunMode::Interactive)]
        mode: RunMode,
        /// Target repository name (defaults to the first repository in factory.yaml).
        #[arg(long)]
        repo: Option<String>,
        /// Launch profile name from settings.json (defaults to factory `x-profile` or global default).
        #[arg(long)]
        profile: Option<String>,
        /// Base branch (defaults to the repository's `defaultBranch`).
        #[arg(long)]
        base: Option<String>,
        /// Blueprint name from `x-blueprints` (defaults to the main `blueprint`).
        #[arg(long)]
        blueprint: Option<String>,
        /// Branch type: feat, fix or chore.
        #[arg(long = "type", default_value = "feat")]
        kind: String,
        /// Branch name without the type prefix (defaults to a slug of the task).
        #[arg(long)]
        branch: Option<String>,
    },
    /// Run all scorers on a finished run.
    Score {
        /// Run identifier.
        run_id: String,
    },
    /// Run a benchmark suite against a factory git ref or OFS configuration variant.
    Bench {
        /// Factory name or path.
        factory: String,
        /// Benchmark suite name.
        suite: String,
        /// Git ref of the factory repository to benchmark.
        #[arg(long = "ref")]
        git_ref: Option<String>,
        /// Optional second git ref to compare against.
        #[arg(long)]
        compare: Option<String>,
        /// Optional OFS `suite.yaml` configuration name to apply for the first run.
        #[arg(long)]
        config: Option<String>,
        /// Optional second OFS `suite.yaml` configuration name to compare against.
        #[arg(long)]
        compare_config: Option<String>,
        /// Launch profile name from settings.json.
        #[arg(long)]
        profile: Option<String>,
    },
    /// Run the self-improvement loop on a factory.
    Improve {
        /// Factory name or path.
        factory: String,
        /// Number of lowest-scored runs to analyze.
        #[arg(long, default_value_t = 5)]
        limit: usize,
        /// Optional benchmark suite name to evaluate the improvement against.
        #[arg(long)]
        suite: Option<String>,
        /// Launch profile name from settings.json.
        #[arg(long)]
        profile: Option<String>,
    },
    /// Prune finished run worktrees and generated caches older than N days.
    Gc {
        /// Minimum age in days for finished runs to prune (0 = all finished runs).
        #[arg(long, default_value_t = 7)]
        days: u64,
        /// Restrict cleanup to a single factory name.
        #[arg(long)]
        factory: Option<String>,
        /// Report what would be removed without deleting anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Scaffold a new OFS v0.1 client/project factory directory.
    Init {
        /// Target directory to create the factory in.
        dir: PathBuf,
        /// Factory name (defaults to directory name).
        #[arg(long)]
        name: Option<String>,
        /// Client / tenant label (`x-client`).
        #[arg(long)]
        client: Option<String>,
        /// Target repository mapping (`name=/abs/path`, repeatable).
        #[arg(long = "repo")]
        repos: Vec<String>,
        /// Parent template factory to inherit via `x-extends`.
        #[arg(long)]
        extends: Option<String>,
        /// Default launch profile (`x-profile`).
        #[arg(long)]
        profile: Option<String>,
        /// Optional per-run budget cap in USD (`x-budget-usd`).
        #[arg(long)]
        budget: Option<f64>,
    },
    /// Discover and register all OFS factories under one or more workspace folders.
    Sync {
        /// Workspace folder to scan (defaults to configured workspaces or ~/Developer/factories).
        dir: Option<PathBuf>,
    },
    /// List the schedules of the registered factories (x-schedules and the app's own) with their next run.
    Schedules {
        /// Restrict the list to a single factory name.
        #[arg(long)]
        factory: Option<String>,
    },
    /// Aggregate runs, costs, tokens, and scores per client and factory.
    Report {
        /// Filter by client label (`x-client`).
        #[arg(long)]
        client: Option<String>,
        /// Filter by factory name.
        #[arg(long)]
        factory: Option<String>,
        /// Output format: table, json, or csv.
        #[arg(long, value_enum, default_value_t = ReportFormat::Table)]
        format: ReportFormat,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ReportFormat {
    Table,
    Json,
    Csv,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum GateDecision {
    Approve,
    Revise,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum RunMode {
    Interactive,
    Headless,
}

pub fn run() -> ExitCode {
    let cli = Cli::parse();
    execute(cli)
}

pub fn execute(cli: Cli) -> ExitCode {
    match cli.command {
        None => cmd_app(None, None, None, None),
        Some(Commands::App {
            factory,
            socket,
            data_dir,
            runtime_dir,
        }) => cmd_app(factory, socket, data_dir, runtime_dir),
        Some(Commands::Validate { factory, json }) => cmd_validate(&factory, json),
        Some(Commands::Schedules { factory }) => {
            wrap_result("schedules", cmd_schedules(factory.as_deref()))
        }
        Some(Commands::Server {
            socket,
            data_dir,
            runtime_dir,
        }) => cmd_server(socket, data_dir, runtime_dir),
        Some(Commands::Api { method, json }) => cmd_api(&method, json.as_deref()),
        Some(Commands::Gate {
            gate_id,
            decision,
            feedback,
        }) => cmd_gate(&gate_id, decision, feedback.as_deref()),
        Some(Commands::Mcp { run }) => cmd_mcp(&run),
        Some(Commands::Hook { event, run }) => {
            hooks::forward_hook_for_run(&event, run.as_deref(), &db::default_socket_path());
            ExitCode::SUCCESS
        }
        Some(Commands::Run {
            factory,
            task,
            mode,
            repo,
            profile,
            base,
            blueprint,
            kind,
            branch,
        }) => wrap_result(
            "run",
            cmd_run(
                &factory,
                &task,
                mode,
                repo.as_deref(),
                profile.as_deref(),
                base.as_deref(),
                blueprint.as_deref(),
                &kind,
                branch.as_deref(),
            ),
        ),
        Some(Commands::Score { run_id }) => wrap_result("score", cmd_score(&run_id)),
        Some(Commands::Bench {
            factory,
            suite,
            git_ref,
            compare,
            config,
            compare_config,
            profile,
        }) => wrap_result(
            "bench",
            cmd_bench(
                &factory,
                &suite,
                git_ref.as_deref(),
                compare.as_deref(),
                config.as_deref(),
                compare_config.as_deref(),
                profile.as_deref(),
            ),
        ),
        Some(Commands::Improve {
            factory,
            limit,
            suite,
            profile,
        }) => wrap_result(
            "improve",
            cmd_improve(&factory, limit, suite.as_deref(), profile.as_deref()),
        ),
        Some(Commands::Gc {
            days,
            factory,
            dry_run,
        }) => wrap_result("gc", cmd_gc(days, factory.as_deref(), dry_run)),
        Some(Commands::Init {
            dir,
            name,
            client,
            repos,
            extends,
            profile,
            budget,
        }) => wrap_result(
            "init",
            cmd_init(
                &dir,
                name.as_deref(),
                client.as_deref(),
                &repos,
                extends.as_deref(),
                profile.as_deref(),
                budget,
            ),
        ),
        Some(Commands::Sync { dir }) => wrap_result("sync", cmd_sync(dir.as_deref())),
        Some(Commands::Report {
            client,
            factory,
            format,
        }) => wrap_result(
            "report",
            cmd_report(client.as_deref(), factory.as_deref(), format),
        ),
    }
}

fn cmd_app(
    factory: Option<PathBuf>,
    socket: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    runtime_dir: Option<PathBuf>,
) -> ExitCode {
    let socket_path = socket.unwrap_or_else(db::default_socket_path);
    let data_dir = data_dir.unwrap_or_else(db::default_data_dir);
    let runtime_dir = db::default_ui_dir(runtime_dir.as_deref());
    let cfg = crate::ui::AppLaunchConfig {
        initial_factory: factory,
        socket_path,
        data_dir,
        runtime_dir,
    };
    wrap_result("app", crate::ui::launch_desktop_app(cfg))
}

fn wrap_result(cmd: &str, res: Result<()>) -> ExitCode {
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("lfactory {cmd} error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn current_lfactory_bin() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("lfactory"))
}

fn open_db_and_ui() -> Result<(db::Database, PathBuf, PathBuf, PathBuf)> {
    let data_dir = db::default_data_dir();
    let cache_dir = db::default_cache_dir();
    let ui_dir = db::default_ui_dir(None);
    let database = db::Database::open(&data_dir.join("state.db"))?;
    Ok((database, data_dir, cache_dir, ui_dir))
}

fn resolve_factory_path(factory_arg: &str, database: &db::Database) -> Result<PathBuf> {
    let candidate = PathBuf::from(factory_arg);
    if candidate.is_dir() {
        return Ok(std::fs::canonicalize(&candidate).unwrap_or(candidate));
    }
    if let Some(rec) = database.get_factory_by_name(factory_arg)? {
        let p = PathBuf::from(&rec.path);
        if p.is_dir() {
            return Ok(p);
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let fallback = PathBuf::from(home)
            .join("Developer/factories")
            .join(factory_arg);
        if fallback.is_dir() {
            return Ok(fallback);
        }
    }
    Err(anyhow!(
        "factory '{factory_arg}' not found as directory or registered factory"
    ))
}

fn cmd_validate(factory_path: &Path, json_output: bool) -> ExitCode {
    let report = ofs::validate_factory(factory_path);
    if json_output {
        match serde_json::to_string_pretty(&report) {
            Ok(s) => println!("{s}"),
            Err(e) => {
                eprintln!("failed to serialize validation report: {e}");
                return ExitCode::FAILURE;
            }
        }
    } else if report.is_ok() {
        let name = report.factory_name.as_deref().unwrap_or("<unknown>");
        let mut extras = String::new();
        if report.summary.automations > 0 {
            extras.push_str(&format!(", {} automations", report.summary.automations));
        }
        if report.summary.runners > 0 {
            extras.push_str(&format!(", {} runners", report.summary.runners));
        }
        if report.summary.webhooks > 0 {
            extras.push_str(&format!(", {} webhooks", report.summary.webhooks));
        }
        println!(
            "OK: factory '{}' ({} stages, {} workers, {} skills, {} scorers, {} benchmark suites{})",
            name,
            report.summary.stages,
            report.summary.workers,
            report.summary.skills,
            report.summary.scorers,
            report.summary.benchmarks,
            extras,
        );
    } else {
        for err in &report.errors {
            eprintln!("{err}");
        }
    }

    if report.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn cmd_server(
    socket: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    runtime_dir: Option<PathBuf>,
) -> ExitCode {
    let socket_path = socket.unwrap_or_else(db::default_socket_path);
    let data_dir = data_dir.unwrap_or_else(db::default_data_dir);
    let ui_dir = db::default_ui_dir(runtime_dir.as_deref());

    let cfg = daemon::DaemonConfig {
        socket_path,
        data_dir,
        ui_dir,
    };

    let rt = match tokio::runtime::Runtime::new() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("failed to create tokio runtime: {e}");
            return ExitCode::FAILURE;
        }
    };

    match rt.block_on(daemon::serve(cfg)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("lfactory server error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_api(method: &str, json_arg: Option<&str>) -> ExitCode {
    let params: Value = match json_arg {
        Some(raw) => match serde_json::from_str(raw) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("invalid JSON argument: {e}");
                return ExitCode::FAILURE;
            }
        },
        None => json!({}),
    };

    let socket = db::default_socket_path();
    match protocol::call_daemon_blocking(&socket, method, params, Some(Duration::from_secs(30))) {
        Ok(resp) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&resp).unwrap_or_else(|_| "{}".to_string())
            );
            if resp.ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(e) => {
            eprintln!("lfactory api error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_gate(gate_id: &str, decision: GateDecision, feedback: Option<&str>) -> ExitCode {
    let decision_str = match decision {
        GateDecision::Approve => "approved",
        GateDecision::Revise => "revise",
    };
    let mut params = json!({
        "gate_id": gate_id,
        "decision": decision_str,
    });
    if let Some(fb) = feedback {
        params["feedback"] = Value::String(fb.to_string());
    }

    let socket = db::default_socket_path();
    match protocol::call_daemon_blocking(
        &socket,
        "gate.resolve",
        params,
        Some(Duration::from_secs(30)),
    ) {
        Ok(resp) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&resp).unwrap_or_else(|_| "{}".to_string())
            );
            if resp.ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(e) => {
            eprintln!("lfactory gate error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_mcp(run_id: &str) -> ExitCode {
    let socket = db::default_socket_path();
    match mcp::serve_stdio(run_id, &socket) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("lfactory mcp error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn cmd_run(
    factory_arg: &str,
    task: &str,
    mode: RunMode,
    repo: Option<&str>,
    profile_arg: Option<&str>,
    base: Option<&str>,
    blueprint: Option<&str>,
    kind: &str,
    branch_name: Option<&str>,
) -> Result<()> {
    let (database, data_dir, cache_dir, ui_dir) = open_db_and_ui()?;
    let factory_path = resolve_factory_path(factory_arg, &database)?;
    let factory = ofs::load_factory(&factory_path).map_err(|errs| {
        let joined = errs
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ");
        anyhow!("invalid factory at {}: {joined}", factory_path.display())
    })?;
    let factory = factory.with_blueprint(blueprint).map_err(|e| anyhow!(e))?;

    let (repo_name, target_repo) = factory.resolve_repo_path(repo).map_err(|e| anyhow!(e))?;
    let run_id = Uuid::new_v4().to_string();
    let session_id = Uuid::new_v4().to_string();
    let (branch, base) = runner::run_branch_for_repo(
        &factory,
        &target_repo,
        Some(&repo_name),
        task,
        &run_id,
        base,
        kind,
        branch_name,
    );
    let worktree_dir = data_dir.join("worktrees").join(&factory.name).join(&run_id);

    let wt = runner::create_worktree(&target_repo, &worktree_dir, &branch, base.as_deref())?;
    let lfactory_bin = current_lfactory_bin();
    let mut gen_cfg =
        runner::generate_run_config(&factory, &run_id, &session_id, &lfactory_bin, &cache_dir)?;

    let settings = crate::ui::settings::Settings::load(&data_dir);
    let requested_profile = profile_arg
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| factory.default_profile());
    let resolved_profile = requested_profile.and_then(|name| settings.profile(name));
    if let Some(p) = resolved_profile {
        gen_cfg.env = p.env();
        gen_cfg.model = p.model();
    } else if let Some(explicit) = profile_arg.filter(|s| !s.trim().is_empty()) {
        return Err(anyhow!("unknown launch profile '{explicit}'"));
    }

    let factory_rec = database.upsert_factory_with_client(
        &factory.name,
        &factory_path.to_string_lossy(),
        None,
        factory.client(),
    )?;
    let mode_str = match mode {
        RunMode::Interactive => "interactive",
        RunMode::Headless => "headless",
    };
    database.create_run(db::NewRun {
        id: Some(run_id.clone()),
        factory_id: factory_rec.id,
        task: task.to_string(),
        mode: mode_str.to_string(),
        session_id: Some(session_id.clone()),
        worktree: Some(wt.path.to_string_lossy().to_string()),
        branch: Some(wt.branch.clone()),
        blueprint: blueprint.map(str::to_string),
        repository: Some(repo_name.clone()),
        base_sha: Some(wt.base_sha.clone()),
        profile: resolved_profile.map(|p| p.name.clone()),
    })?;
    snapshots::refresh_all(&database, &ui_dir)?;

    match mode {
        RunMode::Interactive => {
            let cmd = runner::prepare_interactive_command(
                &factory,
                &run_id,
                &session_id,
                task,
                &wt.path,
                &gen_cfg,
            );
            database.update_run(
                &run_id,
                db::RunPatch {
                    last_activity: Some(db::now_iso()),
                    ..Default::default()
                },
            )?;
            snapshots::refresh_all(&database, &ui_dir)?;

            let mut proc = std::process::Command::new(&cmd.program);
            proc.args(&cmd.args).current_dir(&cmd.cwd);
            runner::apply_env(&mut proc, &gen_cfg);
            proc.envs(cmd.env.iter().cloned());
            match proc.status() {
                Ok(status) => {
                    let now = db::now_iso();
                    let final_status = if status.success() { "done" } else { "error" };
                    database.update_run(
                        &run_id,
                        db::RunPatch {
                            status: Some(final_status.to_string()),
                            last_activity: Some(now.clone()),
                            ended_at: Some(now),
                            ..Default::default()
                        },
                    )?;
                    snapshots::refresh_all(&database, &ui_dir)?;
                    if !status.success() {
                        return Err(anyhow!(
                            "interactive claude exited with status {status} (run {run_id})"
                        ));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    println!("Run {run_id} prepared (worktree: {}).", wt.path.display());
                    println!(
                        "claude CLI not found on PATH; run manually:\n  {}",
                        cmd.display_command
                    );
                }
                Err(e) => {
                    return Err(anyhow!(
                        "failed to spawn '{}' in {}: {e}",
                        cmd.program,
                        cmd.cwd.display()
                    ));
                }
            }
        }
        RunMode::Headless => {
            let res = runner::run_headless_with_progress(
                &factory,
                &run_id,
                &session_id,
                task,
                &wt.path,
                &gen_cfg,
                runner::GatePolicy::Approve,
                &mut |cost, tokens_in, tokens_out| {
                    let _ = database.update_run(
                        &run_id,
                        db::RunPatch {
                            cost_usd: Some(cost),
                            tokens_in: Some(tokens_in as i64),
                            tokens_out: Some(tokens_out as i64),
                            ..Default::default()
                        },
                    );
                },
            )?;

            let mut last_stage = None;
            for ev in &res.stage_events {
                database.add_stage_event(
                    &run_id,
                    &ev.stage,
                    "enter",
                    &json!({ "stage": ev.stage }),
                )?;
                database.add_stage_event(
                    &run_id,
                    &ev.stage,
                    "output",
                    &json!({
                        "outputs": ev.outputs,
                        "next": ev.next_stage,
                        "reason": ev.reason,
                        "cost_usd": ev.cost_usd,
                    }),
                )?;
                last_stage = Some(ev.stage.clone());
            }

            let now = db::now_iso();
            database.update_run(
                &run_id,
                db::RunPatch {
                    status: Some(res.status.clone()),
                    current_stage: last_stage,
                    transcript_path: res
                        .transcript_path
                        .as_ref()
                        .map(|p| p.to_string_lossy().to_string()),
                    last_activity: Some(now.clone()),
                    ended_at: Some(now),
                    cost_usd: Some(res.cost_usd),
                    tokens_in: Some(res.tokens_in as i64),
                    tokens_out: Some(res.tokens_out as i64),
                    ..Default::default()
                },
            )?;
            let finished = match factory.run_end_policy() {
                Ok(Some(policy)) if res.status == "done" => {
                    let outcome =
                        runner::finish_run(&wt.path, &wt.branch, task, &policy, &gen_cfg.env)
                            .map(|done| json!({ "done": done }))
                            .unwrap_or_else(|e| json!({ "error": e.to_string() }));
                    database.add_stage_event(&run_id, "end", "finish", &outcome)?;
                    Some(outcome)
                }
                _ => None,
            };
            snapshots::refresh_all(&database, &ui_dir)?;

            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "run_id": run_id,
                    "status": res.status,
                    "finish": finished,
                    "worktree": wt.path,
                    "branch": wt.branch,
                    "stages": res.stage_events.len(),
                    "cost_usd": res.cost_usd,
                    "tokens_in": res.tokens_in,
                    "tokens_out": res.tokens_out,
                }))?
            );
        }
    }

    Ok(())
}

fn cmd_score(run_id: &str) -> Result<()> {
    let (database, data_dir, _cache_dir, ui_dir) = open_db_and_ui()?;
    let run = database
        .get_run(run_id)?
        .ok_or_else(|| anyhow!("unknown run '{run_id}'"))?;
    let factory_rec = database
        .get_factory_by_id(&run.factory_id)?
        .ok_or_else(|| anyhow!("unknown factory '{}'", run.factory_id))?;
    let factory = ofs::load_factory(Path::new(&factory_rec.path)).map_err(|errs| {
        let joined = errs
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ");
        anyhow!("failed to load factory '{}': {joined}", factory_rec.name)
    })?;

    let wt_str = run
        .worktree
        .as_deref()
        .ok_or_else(|| anyhow!("run '{run_id}' has no worktree recorded"))?;
    let wt_path = Path::new(wt_str);
    if !wt_path.is_dir() {
        anyhow::bail!("run worktree does not exist on disk: {}", wt_path.display());
    }

    let base_ref = run
        .base_sha
        .clone()
        .unwrap_or_else(|| detect_base_ref(wt_path));
    let transcript = run.transcript_path.as_deref().map(Path::new);
    let settings = crate::ui::settings::Settings::load(&data_dir);
    let resolved = settings.resolve_profile(run.profile.as_deref(), factory.default_profile());
    let prof_env = resolved.map(|p| p.env()).unwrap_or_default();
    let prof_model = resolved.and_then(|p| p.model());
    let outputs = scorers::run_all_scorers_with_profile(
        &factory,
        wt_path,
        &base_ref,
        transcript,
        &prof_env,
        prof_model.as_deref(),
    )?;

    for out in &outputs {
        let violations = serde_json::to_value(&out.violations)?;
        database.add_score(
            run_id,
            &out.scorer,
            out.score,
            out.max,
            &out.rationale,
            &violations,
        )?;
    }
    snapshots::refresh_all(&database, &ui_dir)?;

    println!("{}", serde_json::to_string_pretty(&outputs)?);
    Ok(())
}

fn detect_base_ref(worktree: &Path) -> String {
    let ok = std::process::Command::new("git")
        .args([
            "-C",
            &worktree.to_string_lossy(),
            "rev-parse",
            "--verify",
            "HEAD~1",
        ])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if ok {
        "HEAD~1".to_string()
    } else {
        "HEAD".to_string()
    }
}

type ProfileEnvAndModel = (Vec<(String, String)>, Option<String>);

fn resolve_profile_env_model(
    data_dir: &Path,
    explicit: Option<&str>,
    factory_default: Option<&str>,
) -> Result<ProfileEnvAndModel> {
    let settings = crate::ui::settings::Settings::load(data_dir);
    if let Some(name) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        let p = settings
            .profile(name)
            .ok_or_else(|| anyhow!("unknown launch profile '{name}'"))?;
        return Ok((p.env(), p.model()));
    }
    let resolved = settings.resolve_profile(None, factory_default);
    Ok((
        resolved.map(|p| p.env()).unwrap_or_default(),
        resolved.and_then(|p| p.model()),
    ))
}

#[allow(clippy::too_many_arguments)]
fn cmd_bench(
    factory_arg: &str,
    suite_name: &str,
    git_ref: Option<&str>,
    compare_ref: Option<&str>,
    config_name: Option<&str>,
    compare_config: Option<&str>,
    profile_arg: Option<&str>,
) -> Result<()> {
    let (database, data_dir, cache_dir, ui_dir) = open_db_and_ui()?;
    let factory_path = resolve_factory_path(factory_arg, &database)?;
    let factory_default_profile = ofs::load_factory(&factory_path)
        .ok()
        .and_then(|f| f.default_profile().map(str::to_string));
    let (prof_env, prof_model) =
        resolve_profile_env_model(&data_dir, profile_arg, factory_default_profile.as_deref())?;
    let lfactory_bin = current_lfactory_bin();

    let res_a = bench::run_benchmark_suite_with_config(
        &factory_path,
        suite_name,
        git_ref,
        config_name,
        &lfactory_bin,
        &data_dir,
        &cache_dir,
        &prof_env,
        prof_model.as_deref(),
    )?;
    persist_bench_suite(&database, &res_a)?;

    if compare_ref.is_some() || compare_config.is_some() {
        let res_b = bench::run_benchmark_suite_with_config(
            &factory_path,
            suite_name,
            compare_ref.or(git_ref),
            compare_config.or(config_name),
            &lfactory_bin,
            &data_dir,
            &cache_dir,
            &prof_env,
            prof_model.as_deref(),
        )?;
        persist_bench_suite(&database, &res_b)?;
        snapshots::refresh_all(&database, &ui_dir)?;
        println!("{}", bench::format_comparison_table(&res_a, &res_b));
    } else {
        snapshots::refresh_all(&database, &ui_dir)?;
        println!("{}", serde_json::to_string_pretty(&res_a)?);
    }

    Ok(())
}

fn persist_bench_suite(database: &db::Database, suite_res: &bench::BenchSuiteResult) -> Result<()> {
    for task in &suite_res.tasks {
        let scorers_json = serde_json::to_value(
            task.scores
                .iter()
                .map(|s| json!({ "scorer": s.scorer, "score": s.score, "max": s.max }))
                .collect::<Vec<_>>(),
        )?;
        database.add_bench_result(
            &suite_res.factory_name,
            &suite_res.suite,
            &task.task,
            &task.factory_ref,
            &task.run_id,
            &task.status,
            task.score,
            task.max,
            task.cost_usd,
            &scorers_json,
        )?;
    }
    Ok(())
}

fn cmd_improve(
    factory_arg: &str,
    limit: usize,
    suite_name: Option<&str>,
    profile_arg: Option<&str>,
) -> Result<()> {
    let (database, data_dir, cache_dir, ui_dir) = open_db_and_ui()?;
    let factory_path = resolve_factory_path(factory_arg, &database)?;
    let factory = ofs::load_factory(&factory_path).map_err(|errs| {
        let joined = errs
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ");
        anyhow!("invalid factory at {}: {joined}", factory_path.display())
    })?;
    let (prof_env, prof_model) =
        resolve_profile_env_model(&data_dir, profile_arg, factory.default_profile())?;

    // Collect lowest-scored runs for this factory from SQLite.
    let runs = database.list_runs()?;
    let all_scores = database.list_scores(None)?;
    let mut scores_by_run: BTreeMap<String, Vec<scorers::ScoreOutput>> = BTreeMap::new();
    for s in all_scores {
        let violations: Vec<scorers::Violation> =
            serde_json::from_str(&s.violations_json).unwrap_or_default();
        scores_by_run
            .entry(s.run_id)
            .or_default()
            .push(scorers::ScoreOutput {
                scorer: s.scorer,
                score: s.score,
                max: s.max,
                rationale: s.rationale,
                violations,
            });
    }

    let mut candidates: Vec<(f64, improve::LowScoreRunInput)> = runs
        .into_iter()
        .filter(|r| r.factory_name == factory.name)
        .filter_map(|r| {
            let sc = scores_by_run.remove(&r.id)?;
            if sc.is_empty() {
                return None;
            }
            let total: f64 = sc.iter().map(|x| x.score).sum();
            let max: f64 = sc.iter().map(|x| x.max).sum();
            let ratio = if max > 0.0 { total / max } else { 0.0 };
            Some((
                ratio,
                improve::LowScoreRunInput {
                    run_id: r.id,
                    task: r.task,
                    transcript_path: r.transcript_path.map(PathBuf::from),
                    scores: sc,
                },
            ))
        })
        .collect();

    candidates.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let low_runs: Vec<improve::LowScoreRunInput> = candidates
        .into_iter()
        .take(limit)
        .map(|(_, input)| input)
        .collect();

    let lfactory_bin = current_lfactory_bin();
    let proposal = improve::run_improve_with_profile(
        &factory_path,
        &low_runs,
        suite_name,
        &lfactory_bin,
        &data_dir,
        &cache_dir,
        &prof_env,
        prof_model.as_deref(),
    )
    .context("improve loop failed")?;

    let changed_files = serde_json::to_value(&proposal.changed_files)?;
    let task_deltas = serde_json::to_value(&proposal.task_deltas)?;
    database.add_improve_proposal(
        Some(&proposal.id),
        &proposal.factory_name,
        &proposal.branch,
        &proposal.base_ref,
        &proposal.summary,
        &changed_files,
        proposal.score_delta,
        proposal.max_score,
        proposal.cost_delta_usd,
        &task_deltas,
        Some(&proposal.diff),
    )?;
    snapshots::refresh_all(&database, &ui_dir)?;

    println!("{}", serde_json::to_string_pretty(&proposal)?);
    Ok(())
}

fn cmd_schedules(factory_filter: Option<&str>) -> Result<()> {
    let (database, _data_dir, _cache_dir, _ui_dir) = open_db_and_ui()?;
    let local = database.list_local_schedules()?;
    let state = database.list_schedule_state()?;
    let now = chrono::Local::now().naive_local();
    let mut rows = Vec::new();
    for f in database.list_factories()? {
        if factory_filter.is_some_and(|n| n != f.name) {
            continue;
        }
        let yaml = ofs::load_factory(Path::new(&f.path))
            .ok()
            .and_then(|fac| fac.schedules().ok())
            .unwrap_or_default();
        let locals = local
            .iter()
            .filter(|l| l.factory_name == f.name && !yaml.iter().any(|y| y.name == l.name))
            .map(|l| ("local", l.spec()))
            .collect::<Vec<_>>();
        for (source, spec) in yaml.into_iter().map(|s| ("factory.yaml", s)).chain(locals) {
            let ref_now = if spec.utc {
                chrono::Utc::now().naive_utc()
            } else {
                now
            };
            let next = ofs::CronExpr::parse(&spec.cron)
                .ok()
                .filter(|_| spec.enabled)
                .and_then(|c| c.next_after(&ref_now))
                .map(|t| {
                    if spec.utc {
                        t.and_utc()
                            .with_timezone(&chrono::Local)
                            .format("%Y-%m-%d %H:%M")
                            .to_string()
                    } else {
                        t.format("%Y-%m-%d %H:%M").to_string()
                    }
                });
            let last = state
                .iter()
                .find(|s| s.factory_name == f.name && s.name == spec.name)
                .and_then(|s| s.last_run_at.clone());
            rows.push(json!({
                "factory": f.name,
                "name": spec.name,
                "source": source,
                "cron": spec.cron,
                "enabled": spec.enabled,
                "next_run": next,
                "last_run_at": last,
                "task": spec.task,
            }));
        }
    }
    println!("{}", serde_json::to_string_pretty(&rows)?);
    Ok(())
}

fn cmd_gc(days: u64, factory_filter: Option<&str>, dry_run: bool) -> Result<()> {
    let (database, _data_dir, cache_dir, _ui_dir) = open_db_and_ui()?;
    let cutoff = chrono::Utc::now() - chrono::Duration::days(days as i64);
    let factories = database.list_factories()?;
    let factory_paths: BTreeMap<String, PathBuf> = factories
        .into_iter()
        .map(|f| (f.id, PathBuf::from(f.path)))
        .collect();

    let mut pruned_worktrees = Vec::new();
    let mut pruned_caches = Vec::new();

    for run in database.list_runs()? {
        if let Some(f) = factory_filter {
            if run.factory_name != f {
                continue;
            }
        }
        if matches!(run.status.as_str(), "working" | "blocked" | "idle") {
            continue;
        }
        let ts_str = run.ended_at.as_deref().unwrap_or(&run.started_at);
        let Ok(ts) = chrono::DateTime::parse_from_rfc3339(ts_str) else {
            continue;
        };
        if days > 0 && ts.with_timezone(&chrono::Utc) > cutoff {
            continue;
        }

        if let Some(wt_str) = &run.worktree {
            let wt_path = PathBuf::from(wt_str);
            if wt_path.exists() {
                if !dry_run {
                    let repo_path = factory_paths
                        .get(&run.factory_id)
                        .and_then(|fp| ofs::load_factory(fp).ok())
                        .and_then(|f| f.resolve_repo_path(run.repository.as_deref()).ok())
                        .map(|(_, p)| p);
                    if let Some(repo) = repo_path {
                        let _ = runner::remove_worktree(&repo, &wt_path);
                    }
                    if wt_path.exists() {
                        let _ = std::fs::remove_dir_all(&wt_path);
                    }
                }
                pruned_worktrees.push(wt_path);
            }
        }

        let run_cache = cache_dir.join(&run.factory_name).join(&run.id);
        if run_cache.exists() {
            if !dry_run {
                let _ = std::fs::remove_dir_all(&run_cache);
            }
            pruned_caches.push(run_cache);
        }
    }

    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "dry_run": dry_run,
            "days": days,
            "pruned_worktrees": pruned_worktrees.len(),
            "pruned_caches": pruned_caches.len(),
            "worktrees": pruned_worktrees,
            "caches": pruned_caches,
        }))?
    );
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn cmd_init(
    dir: &Path,
    name: Option<&str>,
    client: Option<&str>,
    repos: &[String],
    extends: Option<&str>,
    profile: Option<&str>,
    budget: Option<f64>,
) -> Result<()> {
    if dir.join("factory.yaml").exists() {
        anyhow::bail!("factory.yaml already exists in {}", dir.display());
    }
    std::fs::create_dir_all(dir)
        .with_context(|| format!("failed to create factory directory {}", dir.display()))?;

    let factory_name = name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| dir.file_name().and_then(|n| n.to_str()).map(str::to_string))
        .unwrap_or_else(|| "project".to_string());

    let mut parsed_repos: Vec<(String, Option<String>)> = Vec::new();
    for spec in repos {
        if let Some((rname, rpath)) = spec.split_once('=') {
            parsed_repos.push((rname.trim().to_string(), Some(rpath.trim().to_string())));
        } else if !spec.trim().is_empty() {
            parsed_repos.push((spec.trim().to_string(), None));
        }
    }

    let mut yaml = format!("schemaVersion: \"0.1\"\nname: {factory_name}\n");
    if let Some(c) = client.map(str::trim).filter(|s| !s.is_empty()) {
        yaml.push_str(&format!("x-client: {c}\n"));
    }
    if let Some(p) = profile.map(str::trim).filter(|s| !s.is_empty()) {
        yaml.push_str(&format!("x-profile: {p}\n"));
    }
    if let Some(ext) = extends.map(str::trim).filter(|s| !s.is_empty()) {
        yaml.push_str(&format!("x-extends: {ext}\n"));
    }
    if let Some(b) = budget.filter(|v| *v > 0.0) {
        yaml.push_str(&format!("x-budget-usd: {b:.2}\n"));
    }

    let mut detected_forges: Vec<String> = Vec::new();
    let mut repo_entries: Vec<(String, String, Option<String>)> = Vec::new();
    for (rname, rpath) in &parsed_repos {
        let (owner, forge) = rpath
            .as_deref()
            .map(Path::new)
            .filter(|p| p.is_dir())
            .map(runner::detect_git_repo_meta)
            .unwrap_or((None, None));
        if let Some(ref f) = forge {
            if !detected_forges.contains(f) {
                detected_forges.push(f.clone());
            }
        }
        let owner = owner
            .or_else(|| {
                client
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "local".to_string());
        repo_entries.push((owner, rname.clone(), forge));
    }

    if !detected_forges.is_empty() {
        yaml.push_str("codeForges:\n");
        for f in &detected_forges {
            yaml.push_str(&format!("  - {f}\n"));
        }
    }

    if repo_entries.is_empty() {
        yaml.push_str("repositories: []\n");
    } else {
        yaml.push_str("repositories:\n");
        for (owner, rname, forge) in &repo_entries {
            yaml.push_str(&format!("  - owner: {owner}\n    name: {rname}\n"));
            if detected_forges.len() > 1 {
                if let Some(cf) = forge {
                    yaml.push_str(&format!("    codeForge: {cf}\n"));
                }
            }
        }
    }

    if extends.is_none() {
        yaml.push_str(
            "workerDefaults:\n\
             \x20 model: claude-sonnet-4-6\n\
             blueprint:\n\
             \x20 worker: foreman\n\
             \x20 start:\n\
             \x20   to: plan\n\
             \x20 stages:\n\
             \x20   plan:\n\
             \x20     worker: foreman\n\
             \x20     prompt: Analyze the task, inspect relevant files, and outline a concise plan.\n\
             \x20     outputs: Implementation plan.\n\
             \x20     to: implement\n\
             \x20   implement:\n\
             \x20     worker: implementer\n\
             \x20     inputs: Plan from plan stage.\n\
             \x20     prompt: Implement the planned changes and add tests.\n\
             \x20     outputs: Changed files and test summary.\n\
             \x20     to: verify\n\
             \x20   verify:\n\
             \x20     worker: implementer\n\
             \x20     prompt: Run linters and tests to confirm everything passes.\n\
             \x20     outputs: Verification output.\n\
             \x20     to:\n\
             \x20       - stage: end\n\
             \x20         when: All checks pass.\n\
             \x20       - stage: implement\n\
             \x20         when: Checks fail and need fixes.\n",
        );

        let foreman_dir = dir.join("workers/foreman");
        let impl_dir = dir.join("workers/implementer");
        std::fs::create_dir_all(&foreman_dir)?;
        std::fs::create_dir_all(&impl_dir)?;
        std::fs::write(
            foreman_dir.join("worker.md"),
            "---\nworkerRole: foreman\ndescription: Coordinates blueprint stages\n---\nCoordinate the run, follow stage transitions, and report outputs clearly.\n",
        )?;
        std::fs::write(
            impl_dir.join("worker.md"),
            "---\nworkerRole: implement\ndescription: Implements and verifies code changes\n---\nImplement the requested task cleanly and verify with the repository's test suite.\n",
        )?;
    }

    std::fs::write(dir.join("factory.yaml"), yaml)?;
    std::fs::write(dir.join(".gitignore"), "targets.local.yaml\n")?;

    let mapped: Vec<(&str, &str)> = parsed_repos
        .iter()
        .filter_map(|(n, p)| p.as_deref().map(|path| (n.as_str(), path)))
        .collect();
    if !mapped.is_empty() {
        let mut targets = String::from("repositories:\n");
        for (n, p) in mapped {
            targets.push_str(&format!("  {n}: {p}\n"));
        }
        std::fs::write(dir.join("targets.local.yaml"), targets)?;
    }

    let parsed = ofs::load_factory(dir).map_err(|errs| {
        let joined = errs
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ");
        anyhow!("generated factory failed validation: {joined}")
    })?;
    let (database, _data_dir, _cache_dir, ui_dir) = open_db_and_ui()?;
    let canonical = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    database.upsert_factory_with_client(
        &parsed.name,
        &canonical.to_string_lossy(),
        None,
        parsed.client(),
    )?;
    snapshots::refresh_all(&database, &ui_dir)?;

    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "factory": parsed.name,
            "client": parsed.client(),
            "path": canonical,
        }))?
    );
    Ok(())
}

fn cmd_sync(dir: Option<&Path>) -> Result<()> {
    let (database, data_dir, _cache_dir, ui_dir) = open_db_and_ui()?;
    let settings = crate::ui::settings::Settings::load(&data_dir);
    let roots: Vec<PathBuf> = if let Some(d) = dir {
        vec![d.to_path_buf()]
    } else if !settings.workspaces.is_empty() {
        settings.workspace_paths()
    } else if let Ok(home) = std::env::var("HOME") {
        vec![PathBuf::from(home).join("Developer/factories")]
    } else {
        Vec::new()
    };

    let mut registered = Vec::new();
    let mut skipped = Vec::new();

    for root in roots {
        for factory_dir in ofs::discover_factories(&root) {
            match ofs::load_factory(&factory_dir) {
                Ok(parsed) => {
                    let rec = database.upsert_factory_with_client(
                        &parsed.name,
                        &factory_dir.to_string_lossy(),
                        None,
                        parsed.client(),
                    )?;
                    registered.push(json!({
                        "name": rec.name,
                        "client": rec.client,
                        "path": rec.path,
                    }));
                }
                Err(errs) => {
                    skipped.push(json!({
                        "path": factory_dir,
                        "errors": errs.iter().map(ToString::to_string).collect::<Vec<_>>(),
                    }));
                }
            }
        }
    }

    snapshots::refresh_all(&database, &ui_dir)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "registered": registered.len(),
            "skipped": skipped.len(),
            "factories": registered,
            "errors": skipped,
        }))?
    );
    Ok(())
}

fn cmd_report(
    client_filter: Option<&str>,
    factory_filter: Option<&str>,
    format: ReportFormat,
) -> Result<()> {
    let (database, _data_dir, _cache_dir, _ui_dir) = open_db_and_ui()?;
    let factories = database.list_factories()?;
    let runs = database.list_runs()?;
    let scores = database.list_scores(None)?;

    let mut client_by_factory: BTreeMap<String, String> = BTreeMap::new();
    for f in &factories {
        client_by_factory.insert(
            f.name.clone(),
            f.client.clone().unwrap_or_else(|| "unassigned".to_string()),
        );
    }

    let mut scores_by_run: BTreeMap<String, Vec<&db::ScoreRecord>> = BTreeMap::new();
    for s in &scores {
        scores_by_run.entry(s.run_id.clone()).or_default().push(s);
    }

    #[derive(Default, serde::Serialize)]
    struct Row {
        client: String,
        factory: String,
        runs: usize,
        done: usize,
        failed: usize,
        cost_usd: f64,
        tokens_in: i64,
        tokens_out: i64,
        avg_score_pct: Option<f64>,
    }

    let mut grouped: BTreeMap<(String, String), (Row, Vec<f64>)> = BTreeMap::new();
    for run in &runs {
        let client = client_by_factory
            .get(&run.factory_name)
            .cloned()
            .unwrap_or_else(|| "unassigned".to_string());
        if let Some(cf) = client_filter {
            if client != cf {
                continue;
            }
        }
        if let Some(ff) = factory_filter {
            if run.factory_name != ff {
                continue;
            }
        }
        let entry = grouped
            .entry((client.clone(), run.factory_name.clone()))
            .or_insert_with(|| {
                (
                    Row {
                        client,
                        factory: run.factory_name.clone(),
                        ..Default::default()
                    },
                    Vec::new(),
                )
            });
        entry.0.runs += 1;
        if run.status == "done" {
            entry.0.done += 1;
        } else if matches!(run.status.as_str(), "failed" | "error") {
            entry.0.failed += 1;
        }
        entry.0.cost_usd += run.cost_usd;
        entry.0.tokens_in += run.tokens_in;
        entry.0.tokens_out += run.tokens_out;
        if let Some(run_scores) = scores_by_run.get(&run.id) {
            if let Some((s, m)) = crate::ui::app::aggregate_run_score(run_scores) {
                if m > 0.0 {
                    entry.1.push((s / m) * 100.0);
                }
            }
        }
    }

    let rows: Vec<Row> = grouped
        .into_values()
        .map(|(mut r, pcts)| {
            if !pcts.is_empty() {
                r.avg_score_pct = Some(pcts.iter().sum::<f64>() / pcts.len() as f64);
            }
            r
        })
        .collect();

    match format {
        ReportFormat::Json => {
            println!("{}", serde_json::to_string_pretty(&rows)?);
        }
        ReportFormat::Csv => {
            println!("client,factory,runs,done,failed,cost_usd,tokens_in,tokens_out,avg_score_pct");
            for r in &rows {
                let score = r
                    .avg_score_pct
                    .map(|v| format!("{v:.1}"))
                    .unwrap_or_default();
                println!(
                    "{},{},{},{},{},{:.4},{},{},{}",
                    r.client,
                    r.factory,
                    r.runs,
                    r.done,
                    r.failed,
                    r.cost_usd,
                    r.tokens_in,
                    r.tokens_out,
                    score
                );
            }
        }
        ReportFormat::Table => {
            println!(
                "{:<16} {:<18} {:>5} {:>5} {:>10} {:>10} {:>8}",
                "CLIENT", "FACTORY", "RUNS", "DONE", "COST", "TOKENS", "SCORE"
            );
            for r in &rows {
                let score = r
                    .avg_score_pct
                    .map(|v| format!("{v:.0}%"))
                    .unwrap_or_else(|| "-".to_string());
                println!(
                    "{:<16} {:<18} {:>5} {:>5} {:>10} {:>10} {:>8}",
                    r.client,
                    r.factory,
                    r.runs,
                    r.done,
                    format!("${:.4}", r.cost_usd),
                    r.tokens_in + r.tokens_out,
                    score
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_cli_subcommands() {
        let bare = Cli::try_parse_from(["lfactory"]).expect("bare lfactory parses");
        assert!(bare.command.is_none());

        let cases: &[&[&str]] = &[
            &["lfactory"],
            &["lfactory", "app"],
            &[
                "lfactory",
                "app",
                "/tmp/lamy",
                "--socket",
                "/tmp/lf.sock",
                "--data-dir",
                "/tmp/data",
                "--runtime-dir",
                "/tmp/rt",
            ],
            &["lfactory", "validate", "/tmp/lamy"],
            &["lfactory", "validate", "/tmp/lamy", "--json"],
            &["lfactory", "server"],
            &["lfactory", "server", "--socket", "/tmp/lf.sock"],
            &["lfactory", "api", "runs.list", "{}"],
            &["lfactory", "api", "health"],
            &["lfactory", "gate", "g-1", "approve"],
            &[
                "lfactory",
                "gate",
                "g-1",
                "revise",
                "--feedback",
                "fix schema",
            ],
            &["lfactory", "mcp", "--run", "run-42"],
            &["lfactory", "hook", "PostToolUse"],
            &["lfactory", "run", "lamy", "Migrate billing"],
            &[
                "lfactory",
                "run",
                "lamy",
                "Migrate billing",
                "--mode",
                "headless",
            ],
            &["lfactory", "score", "run-42"],
            &["lfactory", "bench", "lamy", "sql-refacto"],
            &[
                "lfactory",
                "bench",
                "lamy",
                "sql-refacto",
                "--ref",
                "main",
                "--compare",
                "improve/test",
            ],
            &["lfactory", "improve", "lamy"],
            &[
                "lfactory",
                "improve",
                "lamy",
                "--limit",
                "3",
                "--suite",
                "sql-refacto",
                "--profile",
                "acme",
            ],
            &["lfactory", "gc", "--days", "14", "--dry-run"],
            &[
                "lfactory",
                "run",
                "lamy",
                "Task",
                "--repo",
                "api",
                "--profile",
                "acme",
            ],
            &[
                "lfactory",
                "init",
                "/tmp/acme-api",
                "--client",
                "acme",
                "--repo",
                "api=/tmp/api",
            ],
            &["lfactory", "sync", "/tmp/factories"],
            &["lfactory", "report", "--client", "acme", "--format", "csv"],
        ];

        for args in cases {
            Cli::try_parse_from(*args)
                .unwrap_or_else(|e| panic!("failed to parse {:?}: {e}", args));
        }
    }
}
