use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{oneshot, Mutex as AsyncMutex};

use crate::db::{now_iso, Database, NewRun, RunPatch};
use crate::ofs::{self, Factory};
use crate::protocol::{RpcRequest, RpcResponse};
use crate::snapshots;

#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub socket_path: PathBuf,
    pub data_dir: PathBuf,
    pub ui_dir: PathBuf,
}

type GateDecisionPayload = (String, Option<String>);

struct DaemonState {
    db: Mutex<Database>,
    data_dir: PathBuf,
    ui_dir: PathBuf,
    gate_waiters: AsyncMutex<HashMap<String, Vec<oneshot::Sender<GateDecisionPayload>>>>,
}

impl DaemonState {
    fn refresh_snapshots(&self, db: &Database) -> Result<()> {
        snapshots::refresh_all(db, &self.ui_dir)
    }
}

/// Start the daemon and serve until Ctrl-C / SIGTERM.
pub async fn serve(config: DaemonConfig) -> Result<()> {
    let (tx, rx) = oneshot::channel();
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        let _ = tx.send(());
    });
    serve_until(config, rx).await
}

/// Start the daemon and serve until `shutdown` resolves.
pub async fn serve_until(config: DaemonConfig, mut shutdown: oneshot::Receiver<()>) -> Result<()> {
    let db_path = config.data_dir.join("state.db");
    let db = Database::open(&db_path)?;
    snapshots::refresh_all(&db, &config.ui_dir)?;

    if let Some(parent) = config.socket_path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create socket parent dir {}", parent.display()))?;
    }
    if config.socket_path.exists() {
        let _ = std::fs::remove_file(&config.socket_path);
    }

    let listener = UnixListener::bind(&config.socket_path).with_context(|| {
        format!(
            "failed to bind Unix socket at {}",
            config.socket_path.display()
        )
    })?;

    let state = Arc::new(DaemonState {
        db: Mutex::new(db),
        data_dir: config.data_dir.clone(),
        ui_dir: config.ui_dir.clone(),
        gate_waiters: AsyncMutex::new(HashMap::new()),
    });

    loop {
        tokio::select! {
            _ = &mut shutdown => {
                break;
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _)) => {
                        let st = Arc::clone(&state);
                        tokio::spawn(async move {
                            let _ = handle_connection(stream, st).await;
                        });
                    }
                    Err(e) => {
                        eprintln!("daemon accept error: {e}");
                    }
                }
            }
        }
    }

    let _ = std::fs::remove_file(&config.socket_path);
    Ok(())
}

async fn handle_connection(stream: UnixStream, state: Arc<DaemonState>) -> Result<()> {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();

    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<RpcRequest>(trimmed) {
            Ok(req) => dispatch(req, &state).await,
            Err(e) => RpcResponse::err(format!("invalid request JSON: {e}")),
        };
        let mut out = serde_json::to_string(&resp)?;
        out.push('\n');
        writer.write_all(out.as_bytes()).await?;
        writer.flush().await?;
    }
    Ok(())
}

async fn dispatch(req: RpcRequest, state: &Arc<DaemonState>) -> RpcResponse {
    match dispatch_inner(&req.method, &req.params, state).await {
        Ok(val) => RpcResponse::ok(val),
        Err(e) => RpcResponse::err(e.to_string()),
    }
}

async fn dispatch_inner(method: &str, params: &Value, state: &Arc<DaemonState>) -> Result<Value> {
    match method {
        "health" => Ok(json!({
            "status": "ok",
            "pid": std::process::id(),
        })),

        "factory.register" => {
            let path_str = req_str(params, "path")?;
            let path = Path::new(path_str);
            let parsed = ofs::load_factory(path).map_err(|errs| {
                let joined = errs
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; ");
                anyhow!("invalid factory at {}: {joined}", path.display())
            })?;
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&parsed.name);
            let git_ref = params.get("git_ref").and_then(Value::as_str);
            let client = params
                .get("client")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| parsed.client());
            let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            let db = state.db.lock().unwrap();
            let rec =
                db.upsert_factory_with_client(name, &canonical.to_string_lossy(), git_ref, client)?;
            let rec = if params
                .get("unarchive")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                && rec.archived
            {
                db.set_factory_archived(&rec.id, false)?
            } else {
                rec
            };
            state.refresh_snapshots(&db)?;
            Ok(serde_json::to_value(rec)?)
        }

        "factory.archive" => {
            let target = req_str(params, "factory")?;
            let archived = params
                .get("archived")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let db = state.db.lock().unwrap();
            let rec = db.set_factory_archived(target, archived)?;
            state.refresh_snapshots(&db)?;
            Ok(serde_json::to_value(rec)?)
        }

        "factory.list" => {
            let db = state.db.lock().unwrap();
            let factories = db.list_factories()?;
            Ok(serde_json::to_value(factories)?)
        }

        "run.create" => {
            let factory_arg = req_str(params, "factory")?;
            let task = req_str(params, "task")?;
            let mode = params
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("interactive");

            let db = state.db.lock().unwrap();
            let factory_rec = if let Some(f) = db.get_factory_by_name(factory_arg)? {
                f
            } else if let Some(f) = db.get_factory_by_id(factory_arg)? {
                f
            } else {
                let p = Path::new(factory_arg);
                if p.is_dir() {
                    let parsed = ofs::load_factory(p).map_err(|errs| {
                        let joined = errs
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join("; ");
                        anyhow!("invalid factory at {}: {joined}", p.display())
                    })?;
                    let canonical = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
                    db.upsert_factory_with_client(
                        &parsed.name,
                        &canonical.to_string_lossy(),
                        None,
                        parsed.client(),
                    )?
                } else {
                    return Err(anyhow!("unknown factory '{factory_arg}'"));
                }
            };

            let run = db.create_run(NewRun {
                id: opt_str(params, "id"),
                factory_id: factory_rec.id,
                task: task.to_string(),
                mode: mode.to_string(),
                session_id: opt_str(params, "session_id"),
                worktree: opt_str(params, "worktree"),
                branch: opt_str(params, "branch"),
                blueprint: opt_str(params, "blueprint"),
                repository: opt_str(params, "repository"),
                base_sha: opt_str(params, "base_sha"),
                profile: opt_str(params, "profile"),
            })?;
            state.refresh_snapshots(&db)?;
            Ok(serde_json::to_value(run)?)
        }

        "run.get" => {
            let run_id = req_str(params, "run_id")?;
            let db = state.db.lock().unwrap();
            let run = db
                .get_run(run_id)?
                .ok_or_else(|| anyhow!("unknown run '{run_id}'"))?;
            let events = db.list_stage_events(run_id)?;
            let gates = db.list_gates(Some(run_id), false)?;
            let scores = db.list_scores(Some(run_id))?;
            Ok(json!({
                "run": run,
                "stage_events": events,
                "gates": gates,
                "scores": scores,
            }))
        }

        "run.list" => {
            let db = state.db.lock().unwrap();
            let runs = db.list_runs()?;
            Ok(serde_json::to_value(runs)?)
        }

        "run.update" => {
            let run_id = req_str(params, "run_id")?;
            let db = state.db.lock().unwrap();
            let updated = db.update_run(
                run_id,
                RunPatch {
                    status: opt_str(params, "status"),
                    current_stage: opt_str(params, "current_stage"),
                    worktree: opt_str(params, "worktree"),
                    branch: opt_str(params, "branch"),
                    transcript_path: opt_str(params, "transcript_path"),
                    last_activity: Some(now_iso()),
                    ended_at: opt_str(params, "ended_at"),
                    clear_ended_at: params
                        .get("clear_ended_at")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    cost_usd: params.get("cost_usd").and_then(Value::as_f64),
                    tokens_in: params.get("tokens_in").and_then(Value::as_i64),
                    tokens_out: params.get("tokens_out").and_then(Value::as_i64),
                },
            )?;
            state.refresh_snapshots(&db)?;
            Ok(serde_json::to_value(updated)?)
        }

        "run.delete" => {
            let run_id = req_str(params, "run_id")?;
            let db = state.db.lock().unwrap();
            db.delete_run(run_id)?;
            state.refresh_snapshots(&db)?;
            Ok(json!({ "deleted": run_id }))
        }

        "mcp.get_blueprint" => {
            let run_id = req_str(params, "run_id")?;
            let db = state.db.lock().unwrap();
            let (run, factory) = load_run_and_factory(&db, run_id)?;
            let bp = factory
                .blueprint
                .as_ref()
                .ok_or_else(|| anyhow!("factory '{}' has no blueprint", factory.name))?;
            let allowed = allowed_next_stages(bp, run.current_stage.as_deref());
            Ok(json!({
                "factory": factory.name,
                "run_id": run.id,
                "current_stage": run.current_stage,
                "start": bp.start,
                "allowed_next_stages": allowed,
                "stages": bp.stages,
            }))
        }

        "mcp.enter_stage" => {
            let run_id = req_str(params, "run_id")?;
            let target_stage = req_str(params, "stage")?;
            let db = state.db.lock().unwrap();
            let (run, factory) = load_run_and_factory(&db, run_id)?;
            let bp = factory
                .blueprint
                .as_ref()
                .ok_or_else(|| anyhow!("factory '{}' has no blueprint", factory.name))?;

            let allowed = allowed_next_stages(bp, run.current_stage.as_deref());
            if !allowed.iter().any(|s| s == target_stage) {
                let from_desc = run.current_stage.as_deref().unwrap_or("<start>");
                return Err(anyhow!(
                    "invalid transition from '{from_desc}' to '{target_stage}'; allowed next stages: [{}]",
                    allowed.join(", ")
                ));
            }

            if target_stage != "end" && !bp.stages.contains_key(target_stage) {
                return Err(anyhow!(
                    "unknown stage '{target_stage}'; allowed next stages: [{}]",
                    allowed.join(", ")
                ));
            }

            let next_status = if target_stage == "end" {
                "done".to_string()
            } else {
                "working".to_string()
            };
            let ended_at = if target_stage == "end" {
                Some(now_iso())
            } else {
                None
            };

            db.update_run(
                run_id,
                RunPatch {
                    status: Some(next_status),
                    current_stage: Some(target_stage.to_string()),
                    last_activity: Some(now_iso()),
                    ended_at,
                    ..Default::default()
                },
            )?;
            db.add_stage_event(
                run_id,
                target_stage,
                "enter",
                &json!({ "from": run.current_stage, "to": target_stage }),
            )?;
            state.refresh_snapshots(&db)?;

            let next_allowed = allowed_next_stages(bp, Some(target_stage));
            let gates = bp
                .stages
                .get(target_stage)
                .map(|s| serde_json::to_value(&s.gates).unwrap_or_else(|_| json!({})))
                .unwrap_or_else(|| json!({}));

            Ok(json!({
                "stage": target_stage,
                "allowed_next_stages": next_allowed,
                "gates": gates,
            }))
        }

        "mcp.report_output" => {
            let run_id = req_str(params, "run_id")?;
            let stage = req_str(params, "stage")?;
            let outputs = params
                .get("outputs")
                .cloned()
                .unwrap_or_else(|| Value::String(String::new()));
            let artifacts = params
                .get("artifacts")
                .cloned()
                .unwrap_or_else(|| Value::Array(vec![]));

            let db = state.db.lock().unwrap();
            let _ = db
                .get_run(run_id)?
                .ok_or_else(|| anyhow!("unknown run '{run_id}'"))?;
            let ev = db.add_stage_event(
                run_id,
                stage,
                "output",
                &json!({ "outputs": outputs, "artifacts": artifacts }),
            )?;
            db.update_run(
                run_id,
                RunPatch {
                    last_activity: Some(now_iso()),
                    ..Default::default()
                },
            )?;
            state.refresh_snapshots(&db)?;
            Ok(json!({
                "recorded": true,
                "event_id": ev.id,
                "stage": stage,
            }))
        }

        "mcp.request_gate" => {
            let run_id = req_str(params, "run_id")?;
            let gate_name = req_str(params, "gate")?;
            let summary = req_str(params, "summary")?;

            let (gate_rec, rx) = {
                let db = state.db.lock().unwrap();
                let run = db
                    .get_run(run_id)?
                    .ok_or_else(|| anyhow!("unknown run '{run_id}'"))?;
                let stage = opt_str(params, "stage")
                    .or(run.current_stage)
                    .unwrap_or_else(|| "unknown".to_string());

                let gate_rec = db.create_gate(run_id, &stage, gate_name, summary)?;
                db.update_run(
                    run_id,
                    RunPatch {
                        status: Some("blocked".to_string()),
                        last_activity: Some(now_iso()),
                        ..Default::default()
                    },
                )?;
                db.add_stage_event(
                    run_id,
                    &stage,
                    "gate_request",
                    &json!({ "gate_id": gate_rec.id, "gate": gate_name, "summary": summary }),
                )?;
                state.refresh_snapshots(&db)?;

                let (tx, rx) = oneshot::channel();
                (gate_rec, (tx, rx))
            };

            let (tx, rx) = rx;
            {
                let mut waiters = state.gate_waiters.lock().await;
                waiters.entry(gate_rec.id.clone()).or_default().push(tx);
            }

            // Block until `gate.resolve` resolves this gate.
            let (decision, feedback) = rx
                .await
                .map_err(|_| anyhow!("gate waiter cancelled before decision"))?;

            Ok(json!({
                "gate_id": gate_rec.id,
                "gate": gate_rec.gate,
                "decision": decision,
                "feedback": feedback,
            }))
        }

        "mcp.gate_status" => {
            let db = state.db.lock().unwrap();
            let gate_rec = if let Some(gid) = opt_str(params, "gate_id") {
                db.get_gate(&gid)?
                    .ok_or_else(|| anyhow!("unknown gate '{gid}'"))?
            } else {
                let run_id = req_str(params, "run_id")?;
                let gate_filter = opt_str(params, "gate");
                let gates = db.list_gates(Some(run_id), false)?;
                gates
                    .into_iter()
                    .find(|g| gate_filter.as_deref().is_none_or(|n| g.gate == n))
                    .ok_or_else(|| anyhow!("no gate found for run '{run_id}'"))?
            };

            let status = if gate_rec.decision.is_some() {
                "resolved"
            } else {
                "pending"
            };
            Ok(json!({
                "gate_id": gate_rec.id,
                "gate": gate_rec.gate,
                "status": status,
                "decision": gate_rec.decision,
                "feedback": gate_rec.feedback,
            }))
        }

        "mcp.complete" => {
            let run_id = req_str(params, "run_id")?;
            let summary = params.get("summary").and_then(Value::as_str).unwrap_or("");

            let (run_for_scoring, factory_for_scoring, executed_stages) = {
                let db = state.db.lock().unwrap();
                let run = db
                    .get_run(run_id)?
                    .ok_or_else(|| anyhow!("unknown run '{run_id}'"))?;
                let factory_opt = db
                    .get_factory_by_id(&run.factory_id)?
                    .and_then(|f| ofs::load_factory(Path::new(&f.path)).ok());
                let stage = run
                    .current_stage
                    .clone()
                    .unwrap_or_else(|| "end".to_string());
                let now = now_iso();
                db.update_run(
                    run_id,
                    RunPatch {
                        status: Some("done".to_string()),
                        last_activity: Some(now.clone()),
                        ended_at: Some(now),
                        ..Default::default()
                    },
                )?;
                db.add_stage_event(
                    run_id,
                    &stage,
                    "output",
                    &json!({ "complete": true, "summary": summary }),
                )?;
                let stages: Vec<String> = db
                    .list_stage_events(run_id)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|e| !e.stage.is_empty() && e.stage != "end")
                    .map(|e| e.stage)
                    .collect();
                state.refresh_snapshots(&db)?;
                (run, factory_opt, stages)
            };

            // Trigger applicable OFS scorers asynchronously when the run has a real worktree on disk.
            if let (Some(wt_str), Some(factory)) = (run_for_scoring.worktree, factory_for_scoring) {
                let wt_path = PathBuf::from(wt_str);
                if wt_path.is_dir() && !factory.scorers.is_empty() {
                    let st = Arc::clone(state);
                    let rid = run_id.to_string();
                    let task_prompt = run_for_scoring.task.clone();
                    let transcript = run_for_scoring.transcript_path.map(PathBuf::from);
                    let base_ref = run_for_scoring
                        .base_sha
                        .unwrap_or_else(|| "HEAD~1".to_string());
                    let executed_workers: Vec<String> = factory
                        .blueprint_named(run_for_scoring.blueprint.as_deref())
                        .map(|bp| {
                            executed_stages
                                .iter()
                                .filter_map(|s| {
                                    bp.find_stage(s)
                                        .and_then(|st| st.worker.clone())
                                        .or_else(|| bp.worker.clone())
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let settings = crate::ui::settings::Settings::load(&state.data_dir);
                    let resolved = settings.resolve_profile(
                        run_for_scoring.profile.as_deref(),
                        factory.default_profile(),
                    );
                    let prof_env = resolved.map(|p| p.env()).unwrap_or_default();
                    let prof_model = resolved.and_then(|p| p.model());
                    tokio::spawn(async move {
                        let rid_for_ctx = rid.clone();
                        let res = tokio::task::spawn_blocking(move || {
                            let ctx = crate::scorers::ScoreContext {
                                executed_stages: (!executed_stages.is_empty())
                                    .then_some(executed_stages.as_slice()),
                                executed_workers: (!executed_workers.is_empty())
                                    .then_some(executed_workers.as_slice()),
                                task_prompt: Some(&task_prompt),
                                success_criteria: None,
                                respect_sampling: true,
                                run_id: Some(&rid_for_ctx),
                            };
                            crate::scorers::run_applicable_scorers(
                                &factory,
                                &wt_path,
                                &base_ref,
                                transcript.as_deref(),
                                &prof_env,
                                prof_model.as_deref(),
                                &ctx,
                            )
                        })
                        .await;
                        if let Ok(Ok(outputs)) = res {
                            let db = st.db.lock().unwrap();
                            for out in outputs {
                                let violations = serde_json::to_value(&out.violations)
                                    .unwrap_or_else(|_| Value::Array(vec![]));
                                let _ = db.add_score(
                                    &rid,
                                    &out.scorer,
                                    out.score,
                                    out.max,
                                    &out.rationale,
                                    &violations,
                                );
                            }
                            let _ = st.refresh_snapshots(&db);
                        }
                    });
                }
            }

            Ok(json!({
                "run_id": run_id,
                "status": "done",
                "summary": summary,
            }))
        }

        "gate.resolve" => {
            let gate_id = req_str(params, "gate_id")?;
            let raw_decision = req_str(params, "decision")?;
            let decision = match raw_decision {
                "approve" | "approved" => "approved",
                "revise" => "revise",
                other => {
                    return Err(anyhow!(
                        "invalid gate decision '{other}' (expected 'approved' or 'revise')"
                    ));
                }
            };
            let feedback = opt_str(params, "feedback");

            let resolved = {
                let db = state.db.lock().unwrap();
                let gate_rec = db.resolve_gate(gate_id, decision, feedback.as_deref())?;
                db.add_stage_event(
                    &gate_rec.run_id,
                    &gate_rec.stage,
                    "gate_decision",
                    &json!({
                        "gate_id": gate_rec.id,
                        "gate": gate_rec.gate,
                        "decision": decision,
                        "feedback": feedback,
                    }),
                )?;
                if db.count_pending_gates(&gate_rec.run_id)? == 0 {
                    db.update_run(
                        &gate_rec.run_id,
                        RunPatch {
                            status: Some("working".to_string()),
                            last_activity: Some(now_iso()),
                            ..Default::default()
                        },
                    )?;
                }
                state.refresh_snapshots(&db)?;
                gate_rec
            };

            let waiters = {
                let mut map = state.gate_waiters.lock().await;
                map.remove(gate_id).unwrap_or_default()
            };
            for tx in waiters {
                let _ = tx.send((decision.to_string(), feedback.clone()));
            }

            Ok(serde_json::to_value(resolved)?)
        }

        "gate.list" => {
            let run_id = opt_str(params, "run_id");
            let pending_only = params
                .get("pending_only")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let db = state.db.lock().unwrap();
            let gates = db.list_gates(run_id.as_deref(), pending_only)?;
            Ok(serde_json::to_value(gates)?)
        }

        "hook.event" => {
            let event = req_str(params, "event")?;
            let payload = params.get("payload").cloned().unwrap_or_else(|| json!({}));
            let session_id = payload
                .get("session_id")
                .and_then(Value::as_str)
                .or_else(|| params.get("session_id").and_then(Value::as_str));
            let explicit_run_id = params.get("run_id").and_then(Value::as_str);

            let run = {
                let db = state.db.lock().unwrap();
                if let Some(rid) = explicit_run_id {
                    db.get_run(rid)?
                } else if let Some(sid) = session_id {
                    db.get_run_by_session(sid)?
                } else {
                    None
                }
            };

            if let Some(run) = run {
                // Interactive runs report no usage: read it from the transcript off the async
                // runtime once Claude stops, without clobbering headless costs or zeroing out
                // usage on an empty transcript.
                let usage = if event == "Stop" && run.mode == "interactive" {
                    if let Some(p) = payload
                        .get("transcript_path")
                        .and_then(Value::as_str)
                        .map(std::path::PathBuf::from)
                    {
                        tokio::task::spawn_blocking(move || {
                            crate::runner::transcript_usage(&p).ok()
                        })
                        .await
                        .ok()
                        .flatten()
                        .filter(|u| u.tokens_in > 0 || u.tokens_out > 0)
                    } else {
                        None
                    }
                } else {
                    None
                };

                let transcript_path = payload
                    .get("transcript_path")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
                let next_status = match (event, run.status.as_str()) {
                    ("Stop", "working") => Some("idle".to_string()),
                    ("PostToolUse", "idle") => Some("working".to_string()),
                    _ => None,
                };
                let stage = run
                    .current_stage
                    .clone()
                    .unwrap_or_else(|| "hook".to_string());
                let db = state.db.lock().unwrap();
                db.update_run(
                    &run.id,
                    RunPatch {
                        status: next_status,
                        transcript_path,
                        last_activity: Some(now_iso()),
                        cost_usd: usage.map(|u| u.cost_usd),
                        tokens_in: usage.map(|u| u.tokens_in as i64),
                        tokens_out: usage.map(|u| u.tokens_out as i64),
                        ..Default::default()
                    },
                )?;
                db.add_stage_event(
                    &run.id,
                    &stage,
                    "hook",
                    &json!({ "event": event, "payload": payload }),
                )?;
                snapshots::refresh_run_snapshot(&db, &state.ui_dir, &run.id)?;
                Ok(json!({ "matched": true, "run_id": run.id }))
            } else {
                Ok(json!({ "matched": false }))
            }
        }

        "score.record" => {
            let run_id = req_str(params, "run_id")?;
            let scorer = req_str(params, "scorer")?;
            let score = params
                .get("score")
                .and_then(Value::as_f64)
                .ok_or_else(|| anyhow!("missing numeric 'score'"))?;
            let max = params
                .get("max")
                .and_then(Value::as_f64)
                .ok_or_else(|| anyhow!("missing numeric 'max'"))?;
            let rationale = params
                .get("rationale")
                .and_then(Value::as_str)
                .unwrap_or("");
            let violations = params
                .get("violations")
                .cloned()
                .unwrap_or_else(|| Value::Array(vec![]));

            let db = state.db.lock().unwrap();
            let rec = db.add_score(run_id, scorer, score, max, rationale, &violations)?;
            state.refresh_snapshots(&db)?;
            Ok(serde_json::to_value(rec)?)
        }

        "score.list" => {
            let run_id = opt_str(params, "run_id");
            let db = state.db.lock().unwrap();
            let scores = db.list_scores(run_id.as_deref())?;
            Ok(serde_json::to_value(scores)?)
        }

        "bench.record" => {
            let factory_name = req_str(params, "factory_name")?;
            let suite = req_str(params, "suite")?;
            let task = req_str(params, "task")?;
            let factory_ref = req_str(params, "factory_ref")?;
            let run_id = req_str(params, "run_id")?;
            let status = params
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("done");
            let score = params.get("score").and_then(Value::as_f64).unwrap_or(0.0);
            let max = params.get("max").and_then(Value::as_f64).unwrap_or(0.0);
            let cost_usd = params
                .get("cost_usd")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let scorers = params
                .get("scorers")
                .cloned()
                .unwrap_or_else(|| Value::Array(vec![]));

            let db = state.db.lock().unwrap();
            let rec = db.add_bench_result(
                factory_name,
                suite,
                task,
                factory_ref,
                run_id,
                status,
                score,
                max,
                cost_usd,
                &scorers,
            )?;
            state.refresh_snapshots(&db)?;
            Ok(serde_json::to_value(rec)?)
        }

        "improve.record" => {
            let factory_name = req_str(params, "factory_name")?;
            let branch = req_str(params, "branch")?;
            let base_ref = params
                .get("base_ref")
                .and_then(Value::as_str)
                .unwrap_or("main");
            let summary = params.get("summary").and_then(Value::as_str).unwrap_or("");
            let changed_files = params
                .get("changed_files")
                .cloned()
                .unwrap_or_else(|| Value::Array(vec![]));
            let score_delta = params
                .get("score_delta")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let max_score = params
                .get("max_score")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let cost_delta_usd = params
                .get("cost_delta_usd")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let task_deltas = params
                .get("task_deltas")
                .cloned()
                .unwrap_or_else(|| Value::Array(vec![]));
            let diff = opt_str(params, "diff");

            let db = state.db.lock().unwrap();
            let rec = db.add_improve_proposal(
                opt_str(params, "id").as_deref(),
                factory_name,
                branch,
                base_ref,
                summary,
                &changed_files,
                score_delta,
                max_score,
                cost_delta_usd,
                &task_deltas,
                diff.as_deref(),
            )?;
            state.refresh_snapshots(&db)?;
            Ok(serde_json::to_value(rec)?)
        }

        other => Err(anyhow!("unknown RPC method '{other}'")),
    }
}

fn load_run_and_factory(db: &Database, run_id: &str) -> Result<(crate::db::RunRecord, Factory)> {
    let run = db
        .get_run(run_id)?
        .ok_or_else(|| anyhow!("unknown run '{run_id}'"))?;
    let factory_rec = db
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
    let factory = factory
        .with_blueprint(run.blueprint.as_deref())
        .map_err(|e| anyhow!(e))?;
    Ok((run, factory))
}

fn allowed_next_stages(bp: &ofs::BlueprintConfig, current_stage: Option<&str>) -> Vec<String> {
    match current_stage {
        None => bp.start.clone().into_iter().collect(),
        Some("end") => Vec::new(),
        Some(cur) => bp
            .stages
            .get(cur)
            .map(|st| st.transitions.iter().map(|t| t.stage.clone()).collect())
            .unwrap_or_default(),
    }
}

fn req_str<'a>(params: &'a Value, key: &str) -> Result<&'a str> {
    params
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("missing required string parameter '{key}'"))
}

fn opt_str(params: &Value, key: &str) -> Option<String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(ToString::to_string)
}
