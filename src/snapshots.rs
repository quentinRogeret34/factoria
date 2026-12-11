use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::db::{now_iso, Database, GateRecord, RunRecord, ScoreRecord};
use crate::ofs::{self, BlueprintConfig, StringOrList};

/// Atomically write JSON to `dir/filename` via temp file + rename.
pub fn write_atomic_json<T: Serialize>(dir: &Path, filename: &str, value: &T) -> Result<()> {
    fs::create_dir_all(dir)
        .with_context(|| format!("failed to create snapshot dir {}", dir.display()))?;
    let target = dir.join(filename);
    let tmp = dir.join(format!(".{filename}.{}.tmp", Uuid::new_v4()));
    let bytes = serde_json::to_vec_pretty(value)?;
    fs::write(&tmp, bytes)
        .with_context(|| format!("failed to write temp snapshot {}", tmp.display()))?;
    fs::rename(&tmp, &target).with_context(|| {
        format!(
            "failed to rename {} -> {}",
            tmp.display(),
            target.display()
        )
    })?;
    Ok(())
}

/// Incremental snapshot update for high-frequency events (e.g. `hook.event`):
/// rewrites only `runs.json` and `run-<run_id>.json` without re-parsing all factories
/// or rewriting unrelated runs.
pub fn refresh_run_snapshot(db: &Database, ui_dir: &Path, run_id: &str) -> Result<()> {
    let updated_at = now_iso();
    let runs = db.list_runs()?;
    let all_scores = db.list_scores(None)?;
    let mut run_items = Vec::with_capacity(runs.len());

    for run in &runs {
        let pending_gates = db.count_pending_gates(&run.id)? as usize;
        let run_scores: Vec<&ScoreRecord> =
            all_scores.iter().filter(|s| s.run_id == run.id).collect();
        let last_score = if run_scores.is_empty() {
            None
        } else {
            let total_score: f64 = run_scores.iter().map(|s| s.score).sum();
            let total_max: f64 = run_scores.iter().map(|s| s.max).sum();
            Some(LastScoreSnapshot {
                score: total_score,
                max: total_max,
            })
        };
        let run_snap = run_to_snapshot(run, pending_gates, last_score);

        if run.id == run_id {
            let events = db.list_stage_events(&run.id)?;
            let mut completed_set = BTreeSet::new();
            let mut event_snaps = Vec::with_capacity(events.len());
            for ev in &events {
                if ev.kind == "output" && !ev.stage.is_empty() {
                    completed_set.insert(ev.stage.clone());
                }
                let payload: Value =
                    serde_json::from_str(&ev.payload_json).unwrap_or(Value::Null);
                event_snaps.push(StageEventSnapshot {
                    id: ev.id,
                    stage: ev.stage.clone(),
                    kind: ev.kind.clone(),
                    payload,
                    at: ev.at.clone(),
                });
            }
            if let Some(ref cur) = run.current_stage {
                for ev in &events {
                    if ev.kind == "enter" && ev.stage != *cur {
                        completed_set.insert(ev.stage.clone());
                    }
                }
            } else if run.status == "done" {
                for ev in &events {
                    if ev.kind == "enter" {
                        completed_set.insert(ev.stage.clone());
                    }
                }
            }

            let run_gates: Vec<GateSnapshotItem> = db
                .list_gates(Some(&run.id), false)?
                .iter()
                .map(gate_to_snapshot)
                .collect();
            let run_score_items: Vec<ScoreSnapshotItem> =
                run_scores.iter().map(|s| score_to_snapshot(s)).collect();
            let bp = db
                .get_factory_by_id(&run.factory_id)?
                .and_then(|f| ofs::load_and_validate(Path::new(&f.path)).0)
                .and_then(|parsed| parsed.blueprint_named(run.blueprint.as_deref()).cloned())
                .map(|b| blueprint_to_snapshot(&b));

            write_atomic_json(
                ui_dir,
                &format!("run-{}.json", run.id),
                &RunDetailSnapshot {
                    updated_at: updated_at.clone(),
                    run: run_snap.clone(),
                    blueprint: bp,
                    completed_stages: completed_set.into_iter().collect(),
                    stage_events: event_snaps,
                    gates: run_gates,
                    scores: run_score_items,
                },
            )?;
        }

        run_items.push(run_snap);
    }

    write_atomic_json(
        ui_dir,
        "runs.json",
        &RunsSnapshot {
            updated_at,
            runs: run_items,
        },
    )?;

    Ok(())
}

/// Regenerate all 7 UI snapshot files (+ `run-<id>.json` per run) from SQLite state.
pub fn refresh_all(db: &Database, ui_dir: &Path) -> Result<()> {
    let updated_at = now_iso();

    // 1. factories.json
    let factory_records = db.list_factories()?;
    let mut blueprints_by_factory_id: BTreeMap<String, Option<BlueprintSnapshot>> = BTreeMap::new();
    let mut factory_items = Vec::with_capacity(factory_records.len());

    for f in &factory_records {
        let bp = ofs::load_and_validate(Path::new(&f.path))
            .0
            .and_then(|parsed| parsed.blueprint)
            .map(|b| blueprint_to_snapshot(&b));
        blueprints_by_factory_id.insert(f.id.clone(), bp.clone());
        factory_items.push(FactorySnapshotItem {
            id: f.id.clone(),
            name: f.name.clone(),
            path: f.path.clone(),
            git_ref: f.git_ref.clone(),
            blueprint: bp,
        });
    }

    write_atomic_json(
        ui_dir,
        "factories.json",
        &FactoriesSnapshot {
            updated_at: updated_at.clone(),
            factories: factory_items,
        },
    )?;

    // 2. Load runs, gates, scores
    let runs = db.list_runs()?;
    let all_gates = db.list_gates(None, false)?;
    let all_scores = db.list_scores(None)?;

    let mut run_items = Vec::with_capacity(runs.len());
    for run in &runs {
        let pending_gates = db.count_pending_gates(&run.id)? as usize;
        let run_scores: Vec<&ScoreRecord> =
            all_scores.iter().filter(|s| s.run_id == run.id).collect();
        let last_score = if run_scores.is_empty() {
            None
        } else {
            let total_score: f64 = run_scores.iter().map(|s| s.score).sum();
            let total_max: f64 = run_scores.iter().map(|s| s.max).sum();
            Some(LastScoreSnapshot {
                score: total_score,
                max: total_max,
            })
        };

        let run_snap = run_to_snapshot(run, pending_gates, last_score);

        // 3. run-<id>.json
        let events = db.list_stage_events(&run.id)?;
        let mut completed_set = BTreeSet::new();
        let mut event_snaps = Vec::with_capacity(events.len());
        for ev in &events {
            if ev.kind == "output" && !ev.stage.is_empty() {
                completed_set.insert(ev.stage.clone());
            }
            let payload: Value =
                serde_json::from_str(&ev.payload_json).unwrap_or(Value::Null);
            event_snaps.push(StageEventSnapshot {
                id: ev.id,
                stage: ev.stage.clone(),
                kind: ev.kind.clone(),
                payload,
                at: ev.at.clone(),
            });
        }
        // Also mark earlier entered stages as completed once the run moves past them.
        if let Some(ref cur) = run.current_stage {
            for ev in &events {
                if ev.kind == "enter" && ev.stage != *cur {
                    completed_set.insert(ev.stage.clone());
                }
            }
        } else if run.status == "done" {
            for ev in &events {
                if ev.kind == "enter" {
                    completed_set.insert(ev.stage.clone());
                }
            }
        }

        let run_gates: Vec<GateSnapshotItem> = all_gates
            .iter()
            .filter(|g| g.run_id == run.id)
            .map(gate_to_snapshot)
            .collect();
        let run_score_items: Vec<ScoreSnapshotItem> =
            run_scores.iter().map(|s| score_to_snapshot(s)).collect();
        let bp = blueprints_by_factory_id
            .get(&run.factory_id)
            .cloned()
            .flatten();

        write_atomic_json(
            ui_dir,
            &format!("run-{}.json", run.id),
            &RunDetailSnapshot {
                updated_at: updated_at.clone(),
                run: run_snap.clone(),
                blueprint: bp,
                completed_stages: completed_set.into_iter().collect(),
                stage_events: event_snaps,
                gates: run_gates,
                scores: run_score_items,
            },
        )?;

        run_items.push(run_snap);
    }

    write_atomic_json(
        ui_dir,
        "runs.json",
        &RunsSnapshot {
            updated_at: updated_at.clone(),
            runs: run_items,
        },
    )?;

    // 4. gates.json
    write_atomic_json(
        ui_dir,
        "gates.json",
        &GatesSnapshot {
            updated_at: updated_at.clone(),
            gates: all_gates.iter().map(gate_to_snapshot).collect(),
        },
    )?;

    // 5. scores.json
    write_atomic_json(
        ui_dir,
        "scores.json",
        &ScoresSnapshot {
            updated_at: updated_at.clone(),
            scores: all_scores.iter().map(score_to_snapshot).collect(),
        },
    )?;

    // 6. bench.json
    let bench_rows = db.list_bench_results()?;
    let mut suite_groups: BTreeMap<(String, String), BenchSuiteAcc> = BTreeMap::new();
    for row in bench_rows {
        let key = (row.factory_name.clone(), row.suite.clone());
        let acc = suite_groups.entry(key).or_default();
        if !acc.refs.contains(&row.factory_ref) {
            acc.refs.push(row.factory_ref.clone());
        }
        let scorers_val: Value =
            serde_json::from_str(&row.scorers_json).unwrap_or_else(|_| Value::Array(vec![]));
        let task_map = acc.tasks.entry(row.task.clone()).or_default();
        task_map.insert(
            row.factory_ref,
            BenchRefResultSnapshot {
                run_id: row.run_id,
                score: row.score,
                max: row.max,
                cost_usd: row.cost_usd,
                status: row.status,
                scorers: scorers_val,
                at: row.at,
            },
        );
    }

    let bench_suites = suite_groups
        .into_iter()
        .map(|((factory_name, suite), acc)| BenchSuiteSnapshot {
            factory_name,
            suite,
            refs: acc.refs,
            tasks: acc
                .tasks
                .into_iter()
                .map(|(task, results)| BenchTaskSnapshot { task, results })
                .collect(),
        })
        .collect();

    write_atomic_json(
        ui_dir,
        "bench.json",
        &BenchSnapshot {
            updated_at: updated_at.clone(),
            suites: bench_suites,
        },
    )?;

    // 7. improve.json
    let proposals = db.list_improve_proposals()?;
    let proposal_items = proposals
        .into_iter()
        .map(|p| ImproveProposalSnapshot {
            id: p.id,
            factory_name: p.factory_name,
            branch: p.branch,
            base_ref: p.base_ref,
            created_at: p.created_at,
            summary: p.summary,
            changed_files: serde_json::from_str(&p.changed_files_json)
                .unwrap_or_else(|_| Value::Array(vec![])),
            score_delta: p.score_delta,
            max_score: p.max_score,
            cost_delta_usd: p.cost_delta_usd,
            task_deltas: serde_json::from_str(&p.task_deltas_json)
                .unwrap_or_else(|_| Value::Array(vec![])),
            diff: p.diff,
        })
        .collect();

    write_atomic_json(
        ui_dir,
        "improve.json",
        &ImproveSnapshot {
            updated_at,
            proposals: proposal_items,
        },
    )?;

    Ok(())
}

fn string_or_list_to_option(val: &Option<StringOrList>) -> Option<String> {
    val.as_ref().map(|s| match s {
        StringOrList::Single(v) => v.clone(),
        StringOrList::List(v) => v.join("\n"),
    })
}

fn blueprint_to_snapshot(bp: &BlueprintConfig) -> BlueprintSnapshot {
    let stages = bp
        .stages
        .values()
        .map(|st| StageSnapshot {
            name: st.name.clone(),
            worker: st.worker.clone().or_else(|| bp.worker.clone()),
            prompt: st.prompt.clone(),
            inputs: string_or_list_to_option(&st.inputs),
            outputs: string_or_list_to_option(&st.outputs),
            gates: st
                .gates
                .values()
                .map(|g| StageGateSnapshot {
                    name: g.name.clone(),
                    when: g.when.clone(),
                    prompt: g.prompt.clone(),
                })
                .collect(),
            transitions: st
                .transitions
                .iter()
                .map(|t| StageTransitionSnapshot {
                    to: t.stage.clone(),
                    when: t.when.clone(),
                })
                .collect(),
        })
        .collect();

    BlueprintSnapshot {
        worker: bp.worker.clone(),
        start: bp.start.clone(),
        stages,
    }
}

fn run_to_snapshot(
    run: &RunRecord,
    pending_gates: usize,
    last_score: Option<LastScoreSnapshot>,
) -> RunSnapshotItem {
    RunSnapshotItem {
        id: run.id.clone(),
        factory_id: run.factory_id.clone(),
        factory_name: run.factory_name.clone(),
        task: run.task.clone(),
        mode: run.mode.clone(),
        status: run.status.clone(),
        current_stage: run.current_stage.clone(),
        pending_gates,
        cost_usd: run.cost_usd,
        tokens_in: run.tokens_in,
        tokens_out: run.tokens_out,
        last_score,
        worktree: run.worktree.clone(),
        branch: run.branch.clone(),
        session_id: run.session_id.clone(),
        transcript_path: run.transcript_path.clone(),
        last_activity: run.last_activity.clone(),
        started_at: run.started_at.clone(),
        ended_at: run.ended_at.clone(),
    }
}

fn gate_to_snapshot(g: &GateRecord) -> GateSnapshotItem {
    GateSnapshotItem {
        id: g.id.clone(),
        run_id: g.run_id.clone(),
        factory_name: g.factory_name.clone(),
        task: g.task.clone(),
        stage: g.stage.clone(),
        gate: g.gate.clone(),
        summary: g.summary.clone(),
        decision: g.decision.clone(),
        feedback: g.feedback.clone(),
        requested_at: g.requested_at.clone(),
        decided_at: g.decided_at.clone(),
    }
}

fn score_to_snapshot(s: &ScoreRecord) -> ScoreSnapshotItem {
    let violations: Value =
        serde_json::from_str(&s.violations_json).unwrap_or_else(|_| Value::Array(vec![]));
    ScoreSnapshotItem {
        id: s.id,
        run_id: s.run_id.clone(),
        factory_name: s.factory_name.clone(),
        task: s.task.clone(),
        scorer: s.scorer.clone(),
        score: s.score,
        max: s.max,
        rationale: s.rationale.clone(),
        violations,
        at: s.at.clone(),
    }
}

#[derive(Default)]
struct BenchSuiteAcc {
    refs: Vec<String>,
    tasks: BTreeMap<String, BTreeMap<String, BenchRefResultSnapshot>>,
}

#[derive(Debug, Clone, Serialize)]
struct FactoriesSnapshot {
    updated_at: String,
    factories: Vec<FactorySnapshotItem>,
}

#[derive(Debug, Clone, Serialize)]
struct FactorySnapshotItem {
    id: String,
    name: String,
    path: String,
    git_ref: Option<String>,
    blueprint: Option<BlueprintSnapshot>,
}

#[derive(Debug, Clone, Serialize)]
struct BlueprintSnapshot {
    worker: Option<String>,
    start: Option<String>,
    stages: Vec<StageSnapshot>,
}

#[derive(Debug, Clone, Serialize)]
struct StageSnapshot {
    name: String,
    worker: Option<String>,
    prompt: Option<String>,
    inputs: Option<String>,
    outputs: Option<String>,
    gates: Vec<StageGateSnapshot>,
    transitions: Vec<StageTransitionSnapshot>,
}

#[derive(Debug, Clone, Serialize)]
struct StageGateSnapshot {
    name: String,
    when: Option<String>,
    prompt: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct StageTransitionSnapshot {
    to: String,
    when: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct RunsSnapshot {
    updated_at: String,
    runs: Vec<RunSnapshotItem>,
}

#[derive(Debug, Clone, Serialize)]
struct LastScoreSnapshot {
    score: f64,
    max: f64,
}

#[derive(Debug, Clone, Serialize)]
struct RunSnapshotItem {
    id: String,
    factory_id: String,
    factory_name: String,
    task: String,
    mode: String,
    status: String,
    current_stage: Option<String>,
    pending_gates: usize,
    cost_usd: f64,
    tokens_in: i64,
    tokens_out: i64,
    last_score: Option<LastScoreSnapshot>,
    worktree: Option<String>,
    branch: Option<String>,
    session_id: String,
    transcript_path: Option<String>,
    last_activity: Option<String>,
    started_at: String,
    ended_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct RunDetailSnapshot {
    updated_at: String,
    run: RunSnapshotItem,
    blueprint: Option<BlueprintSnapshot>,
    completed_stages: Vec<String>,
    stage_events: Vec<StageEventSnapshot>,
    gates: Vec<GateSnapshotItem>,
    scores: Vec<ScoreSnapshotItem>,
}

#[derive(Debug, Clone, Serialize)]
struct StageEventSnapshot {
    id: i64,
    stage: String,
    kind: String,
    payload: Value,
    at: String,
}

#[derive(Debug, Clone, Serialize)]
struct GatesSnapshot {
    updated_at: String,
    gates: Vec<GateSnapshotItem>,
}

#[derive(Debug, Clone, Serialize)]
struct GateSnapshotItem {
    id: String,
    run_id: String,
    factory_name: String,
    task: String,
    stage: String,
    gate: String,
    summary: String,
    decision: Option<String>,
    feedback: Option<String>,
    requested_at: String,
    decided_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct ScoresSnapshot {
    updated_at: String,
    scores: Vec<ScoreSnapshotItem>,
}

#[derive(Debug, Clone, Serialize)]
struct ScoreSnapshotItem {
    id: i64,
    run_id: String,
    factory_name: String,
    task: String,
    scorer: String,
    score: f64,
    max: f64,
    rationale: String,
    violations: Value,
    at: String,
}

#[derive(Debug, Clone, Serialize)]
struct BenchSnapshot {
    updated_at: String,
    suites: Vec<BenchSuiteSnapshot>,
}

#[derive(Debug, Clone, Serialize)]
struct BenchSuiteSnapshot {
    factory_name: String,
    suite: String,
    refs: Vec<String>,
    tasks: Vec<BenchTaskSnapshot>,
}

#[derive(Debug, Clone, Serialize)]
struct BenchTaskSnapshot {
    task: String,
    results: BTreeMap<String, BenchRefResultSnapshot>,
}

#[derive(Debug, Clone, Serialize)]
struct BenchRefResultSnapshot {
    run_id: String,
    score: f64,
    max: f64,
    cost_usd: f64,
    status: String,
    scorers: Value,
    at: String,
}

#[derive(Debug, Clone, Serialize)]
struct ImproveSnapshot {
    updated_at: String,
    proposals: Vec<ImproveProposalSnapshot>,
}

#[derive(Debug, Clone, Serialize)]
struct ImproveProposalSnapshot {
    id: String,
    factory_name: String,
    branch: String,
    base_ref: String,
    created_at: String,
    summary: String,
    changed_files: Value,
    score_delta: f64,
    max_score: f64,
    cost_delta_usd: f64,
    task_deltas: Value,
    diff: Option<String>,
}
