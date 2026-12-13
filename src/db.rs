use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Resolve the data directory (`LFACTORY_DATA_DIR` > `$XDG_DATA_HOME/lfactory` > `$HOME/.local/share/lfactory`).
pub fn default_data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("LFACTORY_DATA_DIR") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("lfactory");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home).join(".local/share/lfactory");
        }
    }
    PathBuf::from("/tmp/lfactory-data")
}

/// Resolve the cache directory (`LFACTORY_CACHE_DIR` > `$XDG_CACHE_HOME/lfactory` > `$HOME/.cache/lfactory`).
pub fn default_cache_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("LFACTORY_CACHE_DIR") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    if let Ok(xdg) = std::env::var("XDG_CACHE_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("lfactory");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home).join(".cache/lfactory");
        }
    }
    PathBuf::from("/tmp/lfactory-cache")
}

/// Resolve the runtime directory (`LFACTORY_RUNTIME_DIR` > `$XDG_RUNTIME_DIR/lfactory` > `/tmp/lfactory-runtime`).
pub fn default_runtime_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("LFACTORY_RUNTIME_DIR") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("lfactory");
        }
    }
    #[cfg(target_os = "macos")]
    {
        std::env::temp_dir().join("lfactory-runtime")
    }
    #[cfg(not(target_os = "macos"))]
    PathBuf::from("/tmp/lfactory-runtime")
}

/// Resolve the UI snapshot directory (`LFACTORY_UI_DIR` > `<runtime_dir>/ui`).
pub fn default_ui_dir(runtime_dir_override: Option<&Path>) -> PathBuf {
    if let Ok(dir) = std::env::var("LFACTORY_UI_DIR") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    match runtime_dir_override {
        Some(rt) => rt.join("ui"),
        None => default_runtime_dir().join("ui"),
    }
}

/// Resolve the Unix socket path (`LFACTORY_SOCKET` > `$XDG_RUNTIME_DIR/lfactory.sock` > `/tmp/lfactory.sock`).
pub fn default_socket_path() -> PathBuf {
    if let Ok(sock) = std::env::var("LFACTORY_SOCKET") {
        if !sock.trim().is_empty() {
            return PathBuf::from(sock);
        }
    }
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("lfactory.sock");
        }
    }
    #[cfg(target_os = "macos")]
    {
        std::env::temp_dir().join("lfactory.sock")
    }
    #[cfg(not(target_os = "macos"))]
    PathBuf::from("/tmp/lfactory.sock")
}

pub fn now_iso() -> String {
    Utc::now().to_rfc3339()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FactoryRecord {
    pub id: String,
    pub name: String,
    pub path: String,
    pub git_ref: Option<String>,
    #[serde(default)]
    pub client: Option<String>,
    #[serde(default)]
    pub archived: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    pub id: String,
    pub factory_id: String,
    pub factory_name: String,
    pub task: String,
    pub mode: String,
    pub session_id: String,
    pub worktree: Option<String>,
    pub branch: Option<String>,
    pub status: String,
    pub current_stage: Option<String>,
    pub transcript_path: Option<String>,
    pub last_activity: Option<String>,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub cost_usd: f64,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub blueprint: Option<String>,
    #[serde(default)]
    pub repository: Option<String>,
    #[serde(default)]
    pub base_sha: Option<String>,
    #[serde(default)]
    pub profile: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageEventRecord {
    pub id: i64,
    pub run_id: String,
    pub stage: String,
    pub kind: String,
    pub payload_json: String,
    pub at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GateRecord {
    pub id: String,
    pub run_id: String,
    pub factory_name: String,
    pub task: String,
    pub stage: String,
    pub gate: String,
    pub summary: String,
    pub decision: Option<String>,
    pub feedback: Option<String>,
    pub requested_at: String,
    pub decided_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScoreRecord {
    pub id: i64,
    pub run_id: String,
    pub factory_name: String,
    pub task: String,
    pub scorer: String,
    pub score: f64,
    pub max: f64,
    pub rationale: String,
    pub violations_json: String,
    pub at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchResultRecord {
    pub id: i64,
    pub factory_name: String,
    pub suite: String,
    pub task: String,
    pub factory_ref: String,
    pub run_id: String,
    pub status: String,
    pub score: f64,
    pub max: f64,
    pub cost_usd: f64,
    pub scorers_json: String,
    pub at: String,
}

/// A schedule made in the app rather than in factory.yaml.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalScheduleRecord {
    pub factory_name: String,
    pub name: String,
    pub cron: String,
    pub task: String,
    pub blueprint: Option<String>,
    pub profile: Option<String>,
    pub repository: Option<String>,
    pub enabled: bool,
    pub created_at: String,
}

impl LocalScheduleRecord {
    pub fn spec(&self) -> crate::ofs::ScheduleSpec {
        crate::ofs::ScheduleSpec {
            name: self.name.clone(),
            cron: self.cron.clone(),
            task: self.task.clone(),
            blueprint: self.blueprint.clone(),
            profile: self.profile.clone(),
            repository: self.repository.clone(),
            enabled: self.enabled,
            utc: false,
        }
    }
}

/// When a schedule (from either source) was last checked and when it last started a run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScheduleStateRecord {
    pub factory_name: String,
    pub name: String,
    pub last_run_at: Option<String>,
    pub last_run_id: Option<String>,
    pub checked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImproveProposalRecord {
    pub id: String,
    pub factory_name: String,
    pub branch: String,
    pub base_ref: String,
    pub created_at: String,
    pub summary: String,
    pub changed_files_json: String,
    pub score_delta: f64,
    pub max_score: f64,
    pub cost_delta_usd: f64,
    pub task_deltas_json: String,
    pub diff: Option<String>,
}

#[derive(Debug, Default)]
pub struct NewRun {
    pub id: Option<String>,
    pub factory_id: String,
    pub task: String,
    pub mode: String,
    pub session_id: Option<String>,
    pub worktree: Option<String>,
    pub branch: Option<String>,
    pub blueprint: Option<String>,
    pub repository: Option<String>,
    pub base_sha: Option<String>,
    pub profile: Option<String>,
}

#[derive(Debug, Default)]
pub struct RunPatch {
    pub status: Option<String>,
    pub current_stage: Option<String>,
    pub worktree: Option<String>,
    pub branch: Option<String>,
    pub transcript_path: Option<String>,
    pub last_activity: Option<String>,
    pub ended_at: Option<String>,
    pub clear_ended_at: bool,
    pub cost_usd: Option<f64>,
    pub tokens_in: Option<i64>,
    pub tokens_out: Option<i64>,
}

pub struct Database {
    conn: Connection,
}

impl Database {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create db parent dir {}", parent.display()))?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("failed to open sqlite db {}", path.display()))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;",
        )?;
        let db = Self { conn };
        db.migrate()?;
        Ok(db)
    }

    fn migrate(&self) -> Result<()> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS factories (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL UNIQUE,
                path TEXT NOT NULL,
                git_ref TEXT,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS runs (
                id TEXT PRIMARY KEY,
                factory_id TEXT NOT NULL REFERENCES factories(id),
                task TEXT NOT NULL,
                mode TEXT NOT NULL,
                session_id TEXT NOT NULL,
                worktree TEXT,
                branch TEXT,
                status TEXT NOT NULL,
                current_stage TEXT,
                transcript_path TEXT,
                last_activity TEXT,
                started_at TEXT NOT NULL,
                ended_at TEXT,
                cost_usd REAL NOT NULL DEFAULT 0.0,
                tokens_in INTEGER NOT NULL DEFAULT 0,
                tokens_out INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS stage_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                run_id TEXT NOT NULL REFERENCES runs(id),
                stage TEXT NOT NULL,
                kind TEXT NOT NULL,
                payload_json TEXT NOT NULL,
                at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS gates (
                id TEXT PRIMARY KEY,
                run_id TEXT NOT NULL REFERENCES runs(id),
                stage TEXT NOT NULL,
                gate TEXT NOT NULL,
                summary TEXT NOT NULL,
                decision TEXT,
                feedback TEXT,
                requested_at TEXT NOT NULL,
                decided_at TEXT
            );

            CREATE TABLE IF NOT EXISTS scores (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                run_id TEXT NOT NULL REFERENCES runs(id),
                scorer TEXT NOT NULL,
                score REAL NOT NULL,
                max REAL NOT NULL,
                rationale TEXT NOT NULL,
                violations_json TEXT NOT NULL DEFAULT '[]',
                at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS bench_results (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                factory_name TEXT NOT NULL,
                suite TEXT NOT NULL,
                task TEXT NOT NULL,
                factory_ref TEXT NOT NULL,
                run_id TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'done',
                score REAL NOT NULL DEFAULT 0.0,
                max REAL NOT NULL DEFAULT 0.0,
                cost_usd REAL NOT NULL DEFAULT 0.0,
                scorers_json TEXT NOT NULL DEFAULT '[]',
                at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS improve_proposals (
                id TEXT PRIMARY KEY,
                factory_name TEXT NOT NULL,
                branch TEXT NOT NULL,
                base_ref TEXT NOT NULL,
                created_at TEXT NOT NULL,
                summary TEXT NOT NULL,
                changed_files_json TEXT NOT NULL DEFAULT '[]',
                score_delta REAL NOT NULL DEFAULT 0.0,
                max_score REAL NOT NULL DEFAULT 0.0,
                cost_delta_usd REAL NOT NULL DEFAULT 0.0,
                task_deltas_json TEXT NOT NULL DEFAULT '[]',
                diff TEXT
            );

            CREATE TABLE IF NOT EXISTS local_schedules (
                factory_name TEXT NOT NULL,
                name TEXT NOT NULL,
                cron TEXT NOT NULL,
                task TEXT NOT NULL,
                blueprint TEXT,
                profile TEXT,
                repository TEXT,
                enabled INTEGER NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL,
                PRIMARY KEY (factory_name, name)
            );

            CREATE TABLE IF NOT EXISTS schedule_state (
                factory_name TEXT NOT NULL,
                name TEXT NOT NULL,
                last_run_at TEXT,
                last_run_id TEXT,
                checked_at TEXT,
                PRIMARY KEY (factory_name, name)
            );",
        )?;
        self.ensure_column("runs", "blueprint", "TEXT")?;
        self.ensure_column("runs", "repository", "TEXT")?;
        self.ensure_column("runs", "base_sha", "TEXT")?;
        self.ensure_column("runs", "profile", "TEXT")?;
        self.ensure_column("factories", "client", "TEXT")?;
        self.ensure_column("factories", "archived", "INTEGER NOT NULL DEFAULT 0")?;
        self.ensure_column("schedule_state", "checked_at", "TEXT")?;
        Ok(())
    }

    fn ensure_column(&self, table: &str, column: &str, col_def: &str) -> Result<()> {
        let exists: bool = self
            .conn
            .prepare(&format!(
                "SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1"
            ))?
            .exists(params![column])?;
        if !exists {
            self.conn.execute(
                &format!("ALTER TABLE {table} ADD COLUMN {column} {col_def}"),
                [],
            )?;
        }
        Ok(())
    }

    // ---- Factories ----

    pub fn upsert_factory(
        &self,
        name: &str,
        path: &str,
        git_ref: Option<&str>,
    ) -> Result<FactoryRecord> {
        self.upsert_factory_with_client(name, path, git_ref, None)
    }

    pub fn upsert_factory_with_client(
        &self,
        name: &str,
        path: &str,
        git_ref: Option<&str>,
        client: Option<&str>,
    ) -> Result<FactoryRecord> {
        if let Some(existing) = self.get_factory_by_name(name)? {
            let next_client = client.or(existing.client.as_deref());
            self.conn.execute(
                "UPDATE factories SET path = ?1, git_ref = ?2, client = ?3 WHERE id = ?4",
                params![path, git_ref, next_client, existing.id],
            )?;
            return Ok(self
                .get_factory_by_id(&existing.id)?
                .expect("updated factory exists"));
        }
        let id = Uuid::new_v4().to_string();
        let created_at = now_iso();
        self.conn.execute(
            "INSERT INTO factories (id, name, path, git_ref, client, archived, created_at) VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6)",
            params![id, name, path, git_ref, client, created_at],
        )?;
        Ok(FactoryRecord {
            id,
            name: name.to_string(),
            path: path.to_string(),
            git_ref: git_ref.map(ToString::to_string),
            client: client.map(ToString::to_string),
            archived: false,
            created_at,
        })
    }

    pub fn set_factory_archived(&self, name_or_id: &str, archived: bool) -> Result<FactoryRecord> {
        let existing = self
            .get_factory_by_name(name_or_id)?
            .or(self.get_factory_by_id(name_or_id)?)
            .ok_or_else(|| anyhow::anyhow!("unknown factory '{name_or_id}'"))?;
        self.conn.execute(
            "UPDATE factories SET archived = ?1 WHERE id = ?2",
            params![if archived { 1 } else { 0 }, existing.id],
        )?;
        Ok(self
            .get_factory_by_id(&existing.id)?
            .expect("updated factory exists"))
    }

    pub fn get_factory_by_id(&self, id: &str) -> Result<Option<FactoryRecord>> {
        self.conn
            .query_row(
                "SELECT id, name, path, git_ref, client, archived, created_at FROM factories WHERE id = ?1",
                params![id],
                row_to_factory,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn get_factory_by_name(&self, name: &str) -> Result<Option<FactoryRecord>> {
        self.conn
            .query_row(
                "SELECT id, name, path, git_ref, client, archived, created_at FROM factories WHERE name = ?1",
                params![name],
                row_to_factory,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn list_factories(&self) -> Result<Vec<FactoryRecord>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name, path, git_ref, client, archived, created_at FROM factories WHERE archived = 0 ORDER BY COALESCE(client, ''), name ASC")?;
        let rows = stmt.query_map([], row_to_factory)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    // ---- Runs ----

    pub fn create_run(&self, new_run: NewRun) -> Result<RunRecord> {
        let id = new_run.id.unwrap_or_else(|| Uuid::new_v4().to_string());
        let session_id = new_run
            .session_id
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let started_at = now_iso();
        self.conn.execute(
            "INSERT INTO runs (
                id, factory_id, task, mode, session_id, worktree, branch, status,
                started_at, last_activity, blueprint, repository, base_sha, profile
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'working', ?8, ?8, ?9, ?10, ?11, ?12)",
            params![
                id,
                new_run.factory_id,
                new_run.task,
                new_run.mode,
                session_id,
                new_run.worktree,
                new_run.branch,
                started_at,
                new_run.blueprint,
                new_run.repository,
                new_run.base_sha,
                new_run.profile,
            ],
        )?;
        Ok(self.get_run(&id)?.expect("inserted run exists"))
    }

    pub fn get_run(&self, run_id: &str) -> Result<Option<RunRecord>> {
        self.conn
            .query_row(
                "SELECT r.id, r.factory_id, f.name, r.task, r.mode, r.session_id,
                        r.worktree, r.branch, r.status, r.current_stage,
                        r.transcript_path, r.last_activity, r.started_at, r.ended_at,
                        r.cost_usd, r.tokens_in, r.tokens_out, r.blueprint,
                        r.repository, r.base_sha, r.profile
                 FROM runs r
                 JOIN factories f ON f.id = r.factory_id
                 WHERE r.id = ?1",
                params![run_id],
                row_to_run,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn get_run_by_session(&self, session_id: &str) -> Result<Option<RunRecord>> {
        self.conn
            .query_row(
                "SELECT r.id, r.factory_id, f.name, r.task, r.mode, r.session_id,
                        r.worktree, r.branch, r.status, r.current_stage,
                        r.transcript_path, r.last_activity, r.started_at, r.ended_at,
                        r.cost_usd, r.tokens_in, r.tokens_out, r.blueprint,
                        r.repository, r.base_sha, r.profile
                 FROM runs r
                 JOIN factories f ON f.id = r.factory_id
                 WHERE r.session_id = ?1",
                params![session_id],
                row_to_run,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn list_runs(&self) -> Result<Vec<RunRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT r.id, r.factory_id, f.name, r.task, r.mode, r.session_id,
                    r.worktree, r.branch, r.status, r.current_stage,
                    r.transcript_path, r.last_activity, r.started_at, r.ended_at,
                    r.cost_usd, r.tokens_in, r.tokens_out, r.blueprint,
                    r.repository, r.base_sha, r.profile
             FROM runs r
             JOIN factories f ON f.id = r.factory_id
             ORDER BY r.started_at DESC",
        )?;
        let rows = stmt.query_map([], row_to_run)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    // ---- Schedules ----

    pub fn list_local_schedules(&self) -> Result<Vec<LocalScheduleRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT factory_name, name, cron, task, blueprint, profile, repository, enabled, created_at
             FROM local_schedules ORDER BY factory_name, name",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(LocalScheduleRecord {
                factory_name: r.get(0)?,
                name: r.get(1)?,
                cron: r.get(2)?,
                task: r.get(3)?,
                blueprint: r.get(4)?,
                profile: r.get(5)?,
                repository: r.get(6)?,
                enabled: r.get::<_, i64>(7)? != 0,
                created_at: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Creates or replaces the local schedule `(factory_name, name)`; `created_at` is kept on replace.
    pub fn save_local_schedule(&self, rec: &LocalScheduleRecord) -> Result<()> {
        self.conn.execute(
            "INSERT INTO local_schedules
                (factory_name, name, cron, task, blueprint, profile, repository, enabled, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(factory_name, name) DO UPDATE SET
                cron = excluded.cron, task = excluded.task, blueprint = excluded.blueprint,
                profile = excluded.profile, repository = excluded.repository,
                enabled = excluded.enabled",
            params![
                rec.factory_name,
                rec.name,
                rec.cron,
                rec.task,
                rec.blueprint,
                rec.profile,
                rec.repository,
                rec.enabled as i64,
                rec.created_at,
            ],
        )?;
        Ok(())
    }

    pub fn delete_local_schedule(&self, factory_name: &str, name: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM local_schedules WHERE factory_name = ?1 AND name = ?2",
            params![factory_name, name],
        )?;
        Ok(())
    }

    pub fn delete_schedule_state(&self, factory_name: &str, name: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM schedule_state WHERE factory_name = ?1 AND name = ?2",
            params![factory_name, name],
        )?;
        Ok(())
    }

    pub fn list_schedule_state(&self) -> Result<Vec<ScheduleStateRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT factory_name, name, last_run_at, last_run_id, checked_at FROM schedule_state",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(ScheduleStateRecord {
                factory_name: r.get(0)?,
                name: r.get(1)?,
                last_run_at: r.get(2)?,
                last_run_id: r.get(3)?,
                checked_at: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Advances the schedule's watermark (`checked_at`) to `at`; also records `last_run_at` and
    /// `last_run_id` when a run actually started (`run_id` is `Some`).
    pub fn set_schedule_state(
        &self,
        factory_name: &str,
        name: &str,
        at: &str,
        run_id: Option<&str>,
    ) -> Result<()> {
        let last_run_at = run_id.map(|_| at);
        self.conn.execute(
            "INSERT INTO schedule_state (factory_name, name, last_run_at, last_run_id, checked_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(factory_name, name) DO UPDATE SET
                checked_at = excluded.checked_at,
                last_run_at = COALESCE(excluded.last_run_at, schedule_state.last_run_at),
                last_run_id = COALESCE(excluded.last_run_id, schedule_state.last_run_id)",
            params![factory_name, name, last_run_at, run_id, at],
        )?;
        Ok(())
    }

    /// Removes a run with its stage events, gates and scores.
    pub fn delete_run(&self, run_id: &str) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for table in ["scores", "gates", "stage_events"] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE run_id = ?1"),
                params![run_id],
            )?;
        }
        tx.execute("DELETE FROM runs WHERE id = ?1", params![run_id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn update_run(&self, run_id: &str, patch: RunPatch) -> Result<RunRecord> {
        let existing = self
            .get_run(run_id)?
            .ok_or_else(|| anyhow::anyhow!("unknown run '{run_id}'"))?;
        self.conn.execute(
            "UPDATE runs SET
                status = ?1,
                current_stage = ?2,
                worktree = ?3,
                branch = ?4,
                transcript_path = ?5,
                last_activity = ?6,
                ended_at = ?7,
                cost_usd = ?8,
                tokens_in = ?9,
                tokens_out = ?10
             WHERE id = ?11",
            params![
                patch.status.unwrap_or(existing.status),
                patch.current_stage.or(existing.current_stage),
                patch.worktree.or(existing.worktree),
                patch.branch.or(existing.branch),
                patch.transcript_path.or(existing.transcript_path),
                patch.last_activity.or(existing.last_activity),
                if patch.clear_ended_at {
                    None
                } else {
                    patch.ended_at.or(existing.ended_at)
                },
                patch.cost_usd.unwrap_or(existing.cost_usd),
                patch.tokens_in.unwrap_or(existing.tokens_in),
                patch.tokens_out.unwrap_or(existing.tokens_out),
                run_id,
            ],
        )?;
        Ok(self.get_run(run_id)?.expect("updated run exists"))
    }

    // ---- Stage events ----

    pub fn add_stage_event(
        &self,
        run_id: &str,
        stage: &str,
        kind: &str,
        payload: &serde_json::Value,
    ) -> Result<StageEventRecord> {
        let payload_json = serde_json::to_string(payload)?;
        let at = now_iso();
        self.conn.execute(
            "INSERT INTO stage_events (run_id, stage, kind, payload_json, at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![run_id, stage, kind, payload_json, at],
        )?;
        let id = self.conn.last_insert_rowid();
        Ok(StageEventRecord {
            id,
            run_id: run_id.to_string(),
            stage: stage.to_string(),
            kind: kind.to_string(),
            payload_json,
            at,
        })
    }

    pub fn list_stage_events(&self, run_id: &str) -> Result<Vec<StageEventRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, run_id, stage, kind, payload_json, at
             FROM stage_events WHERE run_id = ?1 ORDER BY id ASC",
        )?;
        let rows = stmt.query_map(params![run_id], |row| {
            Ok(StageEventRecord {
                id: row.get(0)?,
                run_id: row.get(1)?,
                stage: row.get(2)?,
                kind: row.get(3)?,
                payload_json: row.get(4)?,
                at: row.get(5)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    // ---- Gates ----

    pub fn create_gate(
        &self,
        run_id: &str,
        stage: &str,
        gate: &str,
        summary: &str,
    ) -> Result<GateRecord> {
        let id = Uuid::new_v4().to_string();
        let requested_at = now_iso();
        self.conn.execute(
            "INSERT INTO gates (id, run_id, stage, gate, summary, requested_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, run_id, stage, gate, summary, requested_at],
        )?;
        Ok(self.get_gate(&id)?.expect("inserted gate exists"))
    }

    pub fn get_gate(&self, gate_id: &str) -> Result<Option<GateRecord>> {
        self.conn
            .query_row(
                "SELECT g.id, g.run_id, f.name, r.task, g.stage, g.gate, g.summary,
                        g.decision, g.feedback, g.requested_at, g.decided_at
                 FROM gates g
                 JOIN runs r ON r.id = g.run_id
                 JOIN factories f ON f.id = r.factory_id
                 WHERE g.id = ?1",
                params![gate_id],
                row_to_gate,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn resolve_gate(
        &self,
        gate_id: &str,
        decision: &str,
        feedback: Option<&str>,
    ) -> Result<GateRecord> {
        let decided_at = now_iso();
        let changed = self.conn.execute(
            "UPDATE gates SET decision = ?1, feedback = ?2, decided_at = ?3 WHERE id = ?4",
            params![decision, feedback, decided_at, gate_id],
        )?;
        if changed == 0 {
            anyhow::bail!("unknown gate '{gate_id}'");
        }
        Ok(self.get_gate(gate_id)?.expect("resolved gate exists"))
    }

    pub fn list_gates(&self, run_id: Option<&str>, pending_only: bool) -> Result<Vec<GateRecord>> {
        let mut sql = String::from(
            "SELECT g.id, g.run_id, f.name, r.task, g.stage, g.gate, g.summary,
                    g.decision, g.feedback, g.requested_at, g.decided_at
             FROM gates g
             JOIN runs r ON r.id = g.run_id
             JOIN factories f ON f.id = r.factory_id",
        );
        let mut clauses = Vec::new();
        if run_id.is_some() {
            clauses.push("g.run_id = ?1");
        }
        if pending_only {
            clauses.push("g.decision IS NULL");
        }
        if !clauses.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&clauses.join(" AND "));
        }
        sql.push_str(" ORDER BY g.requested_at DESC");

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = if let Some(rid) = run_id {
            stmt.query_map(params![rid], row_to_gate)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            stmt.query_map([], row_to_gate)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        Ok(rows)
    }

    pub fn count_pending_gates(&self, run_id: &str) -> Result<i64> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM gates WHERE run_id = ?1 AND decision IS NULL",
            params![run_id],
            |row| row.get(0),
        )?;
        Ok(count)
    }

    // ---- Scores ----

    pub fn add_score(
        &self,
        run_id: &str,
        scorer: &str,
        score: f64,
        max: f64,
        rationale: &str,
        violations: &serde_json::Value,
    ) -> Result<ScoreRecord> {
        let violations_json = serde_json::to_string(violations)?;
        let at = now_iso();
        self.conn.execute(
            "INSERT INTO scores (run_id, scorer, score, max, rationale, violations_json, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![run_id, scorer, score, max, rationale, violations_json, at],
        )?;
        let id = self.conn.last_insert_rowid();
        let run = self
            .get_run(run_id)?
            .ok_or_else(|| anyhow::anyhow!("unknown run '{run_id}'"))?;
        Ok(ScoreRecord {
            id,
            run_id: run_id.to_string(),
            factory_name: run.factory_name,
            task: run.task,
            scorer: scorer.to_string(),
            score,
            max,
            rationale: rationale.to_string(),
            violations_json,
            at,
        })
    }

    pub fn list_scores(&self, run_id: Option<&str>) -> Result<Vec<ScoreRecord>> {
        let base = "SELECT s.id, s.run_id, f.name, r.task, s.scorer, s.score, s.max,
                           s.rationale, s.violations_json, s.at
                    FROM scores s
                    JOIN runs r ON r.id = s.run_id
                    JOIN factories f ON f.id = r.factory_id";
        if let Some(rid) = run_id {
            let mut stmt = self
                .conn
                .prepare(&format!("{base} WHERE s.run_id = ?1 ORDER BY s.id DESC"))?;
            let rows = stmt.query_map(params![rid], row_to_score)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(Into::into)
        } else {
            let mut stmt = self.conn.prepare(&format!("{base} ORDER BY s.id DESC"))?;
            let rows = stmt.query_map([], row_to_score)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(Into::into)
        }
    }

    // ---- Benchmarks ----

    #[allow(clippy::too_many_arguments)]
    pub fn add_bench_result(
        &self,
        factory_name: &str,
        suite: &str,
        task: &str,
        factory_ref: &str,
        run_id: &str,
        status: &str,
        score: f64,
        max: f64,
        cost_usd: f64,
        scorers: &serde_json::Value,
    ) -> Result<BenchResultRecord> {
        let scorers_json = serde_json::to_string(scorers)?;
        let at = now_iso();
        self.conn.execute(
            "INSERT INTO bench_results (
                factory_name, suite, task, factory_ref, run_id, status,
                score, max, cost_usd, scorers_json, at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                factory_name,
                suite,
                task,
                factory_ref,
                run_id,
                status,
                score,
                max,
                cost_usd,
                scorers_json,
                at
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        Ok(BenchResultRecord {
            id,
            factory_name: factory_name.to_string(),
            suite: suite.to_string(),
            task: task.to_string(),
            factory_ref: factory_ref.to_string(),
            run_id: run_id.to_string(),
            status: status.to_string(),
            score,
            max,
            cost_usd,
            scorers_json,
            at,
        })
    }

    pub fn list_bench_results(&self) -> Result<Vec<BenchResultRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, factory_name, suite, task, factory_ref, run_id, status,
                    score, max, cost_usd, scorers_json, at
             FROM bench_results ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(BenchResultRecord {
                id: row.get(0)?,
                factory_name: row.get(1)?,
                suite: row.get(2)?,
                task: row.get(3)?,
                factory_ref: row.get(4)?,
                run_id: row.get(5)?,
                status: row.get(6)?,
                score: row.get(7)?,
                max: row.get(8)?,
                cost_usd: row.get(9)?,
                scorers_json: row.get(10)?,
                at: row.get(11)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    // ---- Improve proposals ----

    #[allow(clippy::too_many_arguments)]
    pub fn add_improve_proposal(
        &self,
        id: Option<&str>,
        factory_name: &str,
        branch: &str,
        base_ref: &str,
        summary: &str,
        changed_files: &serde_json::Value,
        score_delta: f64,
        max_score: f64,
        cost_delta_usd: f64,
        task_deltas: &serde_json::Value,
        diff: Option<&str>,
    ) -> Result<ImproveProposalRecord> {
        let id = id
            .map(ToString::to_string)
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let created_at = now_iso();
        let changed_files_json = serde_json::to_string(changed_files)?;
        let task_deltas_json = serde_json::to_string(task_deltas)?;
        self.conn.execute(
            "INSERT OR REPLACE INTO improve_proposals (
                id, factory_name, branch, base_ref, created_at, summary,
                changed_files_json, score_delta, max_score, cost_delta_usd,
                task_deltas_json, diff
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                id,
                factory_name,
                branch,
                base_ref,
                created_at,
                summary,
                changed_files_json,
                score_delta,
                max_score,
                cost_delta_usd,
                task_deltas_json,
                diff
            ],
        )?;
        Ok(ImproveProposalRecord {
            id,
            factory_name: factory_name.to_string(),
            branch: branch.to_string(),
            base_ref: base_ref.to_string(),
            created_at,
            summary: summary.to_string(),
            changed_files_json,
            score_delta,
            max_score,
            cost_delta_usd,
            task_deltas_json,
            diff: diff.map(ToString::to_string),
        })
    }

    pub fn list_improve_proposals(&self) -> Result<Vec<ImproveProposalRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, factory_name, branch, base_ref, created_at, summary,
                    changed_files_json, score_delta, max_score, cost_delta_usd,
                    task_deltas_json, diff
             FROM improve_proposals ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(ImproveProposalRecord {
                id: row.get(0)?,
                factory_name: row.get(1)?,
                branch: row.get(2)?,
                base_ref: row.get(3)?,
                created_at: row.get(4)?,
                summary: row.get(5)?,
                changed_files_json: row.get(6)?,
                score_delta: row.get(7)?,
                max_score: row.get(8)?,
                cost_delta_usd: row.get(9)?,
                task_deltas_json: row.get(10)?,
                diff: row.get(11)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }
}

fn row_to_factory(row: &rusqlite::Row<'_>) -> rusqlite::Result<FactoryRecord> {
    Ok(FactoryRecord {
        id: row.get(0)?,
        name: row.get(1)?,
        path: row.get(2)?,
        git_ref: row.get(3)?,
        client: row.get(4)?,
        archived: row.get::<_, i64>(5)? != 0,
        created_at: row.get(6)?,
    })
}

fn row_to_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<RunRecord> {
    Ok(RunRecord {
        id: row.get(0)?,
        factory_id: row.get(1)?,
        factory_name: row.get(2)?,
        task: row.get(3)?,
        mode: row.get(4)?,
        session_id: row.get(5)?,
        worktree: row.get(6)?,
        branch: row.get(7)?,
        status: row.get(8)?,
        current_stage: row.get(9)?,
        transcript_path: row.get(10)?,
        last_activity: row.get(11)?,
        started_at: row.get(12)?,
        ended_at: row.get(13)?,
        cost_usd: row.get(14)?,
        tokens_in: row.get(15)?,
        tokens_out: row.get(16)?,
        blueprint: row.get(17)?,
        repository: row.get(18)?,
        base_sha: row.get(19)?,
        profile: row.get(20)?,
    })
}

fn row_to_gate(row: &rusqlite::Row<'_>) -> rusqlite::Result<GateRecord> {
    Ok(GateRecord {
        id: row.get(0)?,
        run_id: row.get(1)?,
        factory_name: row.get(2)?,
        task: row.get(3)?,
        stage: row.get(4)?,
        gate: row.get(5)?,
        summary: row.get(6)?,
        decision: row.get(7)?,
        feedback: row.get(8)?,
        requested_at: row.get(9)?,
        decided_at: row.get(10)?,
    })
}

fn row_to_score(row: &rusqlite::Row<'_>) -> rusqlite::Result<ScoreRecord> {
    Ok(ScoreRecord {
        id: row.get(0)?,
        run_id: row.get(1)?,
        factory_name: row.get(2)?,
        task: row.get(3)?,
        scorer: row.get(4)?,
        score: row.get(5)?,
        max: row.get(6)?,
        rationale: row.get(7)?,
        violations_json: row.get(8)?,
        at: row.get(9)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_client_archive_and_run_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("state.db")).unwrap();

        let f1 = db
            .upsert_factory_with_client("api", "/tmp/acme/api", None, Some("acme"))
            .unwrap();
        assert_eq!(f1.client.as_deref(), Some("acme"));
        assert!(!f1.archived);

        let run = db
            .create_run(NewRun {
                factory_id: f1.id.clone(),
                task: "Add endpoint".into(),
                mode: "headless".into(),
                repository: Some("acme-api".into()),
                base_sha: Some("abc1234".into()),
                profile: Some("acme-prod".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(run.repository.as_deref(), Some("acme-api"));
        assert_eq!(run.base_sha.as_deref(), Some("abc1234"));
        assert_eq!(run.profile.as_deref(), Some("acme-prod"));

        db.set_factory_archived("api", true).unwrap();
        assert!(db.list_factories().unwrap().is_empty());

        // Sync and run launches register factories again: an archived one must stay archived.
        db.upsert_factory_with_client("api", "/tmp/acme/api", None, None)
            .unwrap();
        assert!(db.list_factories().unwrap().is_empty());
    }

    #[test]
    fn local_schedules_and_their_state_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("state.db")).unwrap();
        let mut rec = LocalScheduleRecord {
            factory_name: "api".into(),
            name: "deps".into(),
            cron: "0 9 * * 1".into(),
            task: "Update deps".into(),
            blueprint: None,
            profile: Some("claude".into()),
            repository: None,
            enabled: true,
            created_at: "2026-12-13T09:00:00Z".into(),
        };
        db.save_local_schedule(&rec).unwrap();
        rec.enabled = false;
        rec.created_at = "later".into();
        db.save_local_schedule(&rec).unwrap();
        let listed = db.list_local_schedules().unwrap();
        assert_eq!(listed.len(), 1);
        assert!(!listed[0].enabled);
        assert_eq!(listed[0].created_at, "2026-12-13T09:00:00Z");

        db.set_schedule_state("api", "deps", "t1", Some("run-1"))
            .unwrap();
        db.set_schedule_state("api", "deps", "t2", None).unwrap();
        let state = db.list_schedule_state().unwrap();
        assert_eq!(state[0].last_run_at.as_deref(), Some("t1"));
        assert_eq!(state[0].last_run_id.as_deref(), Some("run-1"));
        assert_eq!(state[0].checked_at.as_deref(), Some("t2"));

        db.delete_local_schedule("api", "deps").unwrap();
        db.delete_schedule_state("api", "deps").unwrap();
        assert!(db.list_local_schedules().unwrap().is_empty());
        assert!(db.list_schedule_state().unwrap().is_empty());
    }

    #[test]
    fn delete_run_removes_its_events_gates_and_scores() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("state.db")).unwrap();
        let f = db.upsert_factory("api", "/tmp/api", None).unwrap();
        let new_run = |task: &str| NewRun {
            factory_id: f.id.clone(),
            task: task.into(),
            mode: "interactive".into(),
            ..Default::default()
        };
        let gone = db.create_run(new_run("gone")).unwrap();
        let kept = db.create_run(new_run("kept")).unwrap();
        for run in [&gone, &kept] {
            db.add_stage_event(&run.id, "plan", "enter", &serde_json::json!({}))
                .unwrap();
            db.create_gate(&run.id, "plan", "review", "ok").unwrap();
            db.add_score(&run.id, "lint", 1.0, 1.0, "ok", &serde_json::json!([]))
                .unwrap();
        }

        db.delete_run(&gone.id).unwrap();

        assert!(db.get_run(&gone.id).unwrap().is_none());
        assert!(db.list_stage_events(&gone.id).unwrap().is_empty());
        assert!(db.list_gates(Some(&gone.id), false).unwrap().is_empty());
        assert!(db.get_run(&kept.id).unwrap().is_some());
        assert_eq!(db.list_stage_events(&kept.id).unwrap().len(), 1);
        assert_eq!(db.list_gates(Some(&kept.id), false).unwrap().len(), 1);
    }
}
