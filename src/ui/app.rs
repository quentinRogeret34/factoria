use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{anyhow, Result};
use eframe::egui;
use serde_json::json;
use uuid::Uuid;

use crate::bench;
use crate::db::{
    default_cache_dir, now_iso, BenchResultRecord, Database, FactoryRecord, GateRecord,
    ImproveProposalRecord, LocalScheduleRecord, NewRun, RunPatch, RunRecord, ScheduleStateRecord,
    ScoreRecord, StageEventRecord,
};
use crate::harness;
use crate::improve::{self, LowScoreRunInput};
use crate::ofs::{
    self, BlueprintConfig, CronExpr, Factory, RunEndPolicy, ScheduleSpec, StageConfig,
};
use crate::protocol;
use crate::pty::TerminalManager;
use crate::runner::{self, GatePolicy};
use crate::scorers::{self, ScoreOutput, Violation};
use crate::ui::i18n::{tr, trf};
use crate::ui::settings::{Profile, Settings};
use crate::ui::{desktop, github, i18n, theme, views, AppLaunchConfig};

const REFRESH_INTERVAL: Duration = Duration::from_millis(300);
const HEALTH_CHECK_INTERVAL: Duration = Duration::from_millis(1500);
const PTY_REPAINT_INTERVAL: Duration = Duration::from_millis(50);
const SCHEDULE_CHECK_INTERVAL: Duration = Duration::from_secs(30);
const SCHEDULE_RETRY_COOLDOWN: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavTab {
    Runs,
    Projects,
    Terminal,
    Blueprint,
    Gates,
    Scores,
    Bench,
    Improve,
    GitHub,
    Editor,
    Run,
    Scheduler,
}

/// In-app update: found, being installed, or installed and waiting for a restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateState {
    Available(String),
    Installing(String),
    Installed(String),
}

/// Sections of the run hub, the one view a run opens in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunHubTab {
    Terminal,
    Graph,
    Gates,
    Scores,
    Pr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderPickerTarget {
    ProfileClaudeDir(usize),
    ProfileGhDir(usize),
    WorkspaceDir(usize),
    AddFactoryDir,
    NewProjectDir,
    NewProjectRepoDir,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeEdit {
    NewFile(PathBuf),
    NewFolder(PathBuf),
    Rename(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunMode {
    InteractivePty,
    Headless,
}

pub enum BgEvent {
    RescoreDone {
        run_id: String,
        result: Result<usize, String>,
    },
    BenchDone {
        factory: String,
        result: Result<String, String>,
    },
    ImproveDone {
        factory: String,
        result: Result<String, String>,
    },
    HeadlessDone {
        run_id: String,
        result: Result<String, String>,
    },
    GateResolved {
        gate_id: String,
        result: Result<String, String>,
    },
    Snapshot(Box<DbSnapshot>),
    UpdateFound(String),
    UpdateInstalled(Result<String, String>),
    DaemonHealth(bool),
    GitHub {
        key: String,
        result: Result<github::Snapshot, String>,
    },
    Harnesses(Vec<harness::Detected>),
    Models {
        key: String,
        result: Result<Vec<(String, String)>, String>,
    },
    Lint {
        generation: u64,
        errors: Vec<ofs::ValidationError>,
    },
    FolderPicked {
        target: FolderPickerTarget,
        path: Result<Option<String>, String>,
    },
}

pub struct Completion {
    pub items: Vec<String>,
    pub selected: usize,
    pub start: usize,
}

pub struct DbSnapshot {
    factories: Option<Vec<FactoryRecord>>,
    parsed_factories: Vec<(String, Result<Factory, String>, Option<SystemTime>)>,
    runs: Option<Vec<RunRecord>>,
    gates: Option<Vec<GateRecord>>,
    scores: Option<Vec<ScoreRecord>>,
    bench_results: Option<Vec<BenchResultRecord>>,
    improve_proposals: Option<Vec<ImproveProposalRecord>>,
    stage_events: Option<(String, Vec<StageEventRecord>)>,
}

fn factory_yaml_mtime(factory_dir: &Path) -> Option<SystemTime> {
    std::fs::metadata(factory_dir.join("factory.yaml"))
        .ok()
        .and_then(|m| m.modified().ok())
}

fn load_snapshot(
    db_path: &Path,
    selected_run_id: Option<&str>,
    known_mtimes: &HashMap<String, Option<SystemTime>>,
) -> Option<DbSnapshot> {
    let db = Database::open(db_path).ok()?;
    let factories = db.list_factories().ok();
    let parsed_factories = factories
        .iter()
        .flatten()
        .filter_map(|f| {
            let root = Path::new(&f.path);
            let mtime = factory_yaml_mtime(root);
            if known_mtimes.get(&f.name) == Some(&mtime) {
                return None;
            }
            let parsed = ofs::load_factory(root).map_err(|errs| {
                errs.iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; ")
            });
            Some((f.name.clone(), parsed, mtime))
        })
        .collect();
    Some(DbSnapshot {
        factories,
        parsed_factories,
        runs: db.list_runs().ok(),
        gates: db.list_gates(None, false).ok(),
        scores: db.list_scores(None).ok(),
        bench_results: db.list_bench_results().ok(),
        improve_proposals: db.list_improve_proposals().ok(),
        stage_events: selected_run_id.and_then(|rid| {
            db.list_stage_events(rid)
                .ok()
                .map(|ev| (rid.to_string(), ev))
        }),
    })
}

fn daemon_healthy(socket_path: &Path) -> bool {
    protocol::call_daemon_blocking(
        socket_path,
        "health",
        json!({}),
        Some(Duration::from_millis(200)),
    )
    .map(|r| r.ok)
    .unwrap_or(false)
}

/// Polls SQLite and the daemon off the UI thread so a slow disk or a dead socket never stalls a frame.
fn spawn_poller(
    db_path: PathBuf,
    socket_path: PathBuf,
    selected_run: Arc<Mutex<Option<String>>>,
    tx: mpsc::Sender<BgEvent>,
) {
    std::thread::Builder::new()
        .name("lfactory-ui-poller".to_string())
        .spawn(move || {
            let mut known_mtimes: HashMap<String, Option<SystemTime>> = HashMap::new();
            let mut last_health = Instant::now();
            loop {
                std::thread::sleep(REFRESH_INTERVAL);
                let rid = selected_run.lock().ok().and_then(|g| g.clone());
                if let Some(snap) = load_snapshot(&db_path, rid.as_deref(), &known_mtimes) {
                    for (n, _, mtime) in &snap.parsed_factories {
                        known_mtimes.insert(n.clone(), *mtime);
                    }
                    if tx.send(BgEvent::Snapshot(Box::new(snap))).is_err() {
                        return;
                    }
                }
                if last_health.elapsed() >= HEALTH_CHECK_INTERVAL {
                    last_health = Instant::now();
                    if tx
                        .send(BgEvent::DaemonHealth(daemon_healthy(&socket_path)))
                        .is_err()
                    {
                        return;
                    }
                }
            }
        })
        .expect("spawn ui poller thread");
}

pub struct LocalFactoryApp {
    pub cfg: AppLaunchConfig,
    pub terminal_manager: TerminalManager,
    pub active_terminal_run_id: Option<String>,

    pub selected_tab: NavTab,
    pub selected_factory_name: Option<String>,
    pub selected_run_id: Option<String>,

    pub factories: Vec<FactoryRecord>,
    pub runs: Vec<RunRecord>,
    pub gates: Vec<GateRecord>,
    pub scores: Vec<ScoreRecord>,
    pub bench_results: Vec<BenchResultRecord>,
    pub improve_proposals: Vec<ImproveProposalRecord>,
    pub stage_events: HashMap<String, Vec<StageEventRecord>>,
    pub loaded_factories: HashMap<String, Factory>,
    pub daemon_alive: bool,
    pub update: Option<UpdateState>,
    /// Gates and run statuses already seen, so only changes raise a notification.
    seen_gates: HashSet<String>,
    seen_run_status: HashMap<String, String>,
    window_focused: bool,
    #[cfg(target_os = "macos")]
    menu_bar: Option<desktop::MenuBar>,

    // Top bar & modal state
    pub add_factory_open: bool,
    pub add_factory_path: String,
    pub new_project_open: bool,
    pub new_project_name: String,
    pub new_project_dir: String,
    pub new_project_repo_name: String,
    pub new_project_repo_path: String,
    pub new_project_profile: String,
    pub new_project_template: String,
    pub new_project_group: String,
    pub new_run_open: bool,
    pub new_run_factory: String,
    pub new_run_repo: String,
    pub new_run_task: String,
    pub new_run_mode: RunMode,
    pub new_run_profile: String,
    pub new_run_base: String,
    pub new_run_blueprint: String,
    pub new_run_kind: String,
    /// End-of-run steps picked in the New run dialog, used when the factory has no `x-run`.
    pub new_run_end: RunEndPolicy,
    /// End-of-run steps and profile environment of the interactive runs started here,
    /// applied when their terminal exits cleanly.
    run_end: HashMap<String, (RunEndPolicy, Vec<(String, String)>)>,
    pub new_run_branch: String,
    /// Set once the branch name is typed by hand; until then it follows the task.
    pub new_run_branch_edited: bool,
    pub editor_root: Option<PathBuf>,
    /// Factory tree: (path, is_dir), sorted.
    pub editor_entries: Vec<(PathBuf, bool)>,
    pub editor_expanded: HashSet<PathBuf>,
    pub editor_pending: Option<TreeEdit>,
    pub editor_pending_name: String,
    pub editor_confirm_delete: Option<PathBuf>,
    /// Validation errors of the factory as edited (paths relative to the factory root).
    pub editor_diagnostics: Vec<ofs::ValidationError>,
    pub editor_lint_due: Option<Instant>,
    pub editor_lint_generation: u64,
    pub editor_completion: Option<Completion>,
    pub editor_jump_line: Option<usize>,
    pub editor_file: Option<PathBuf>,
    pub editor_text: String,
    pub editor_saved: String,

    pub settings: Settings,
    pub settings_open: bool,
    pub settings_draft: Settings,

    pub github: HashMap<String, Result<github::Snapshot, String>>,
    pub github_loading: HashSet<String>,
    pub github_fetched: HashMap<String, Instant>,
    pub github_repo: HashMap<String, String>,

    /// Agent CLIs found on this machine; `None` until the first detection ends.
    pub harnesses: Option<Vec<harness::Detected>>,
    /// Model lists keyed by `models_key`.
    pub models: HashMap<String, Result<Vec<(String, String)>, String>>,
    pub models_loading: HashSet<String>,

    // View-specific state
    pub gate_feedback: HashMap<String, String>,
    pub bench_suite: String,
    pub bench_ref_a: String,
    pub bench_ref_b: String,
    pub bench_running: HashSet<String>,
    pub bench_compare_suite: String,
    pub bench_compare_ref_a: String,
    pub bench_compare_ref_b: String,

    pub improve_suite: String,
    pub improve_running: HashSet<String>,
    pub selected_proposal_id: Option<String>,
    pub rescoring_runs: HashSet<String>,
    pub factory_mtimes: HashMap<String, Option<SystemTime>>,
    pub factory_errors: HashMap<String, String>,

    pub status_banner: Option<(String, bool)>,
    pub palette_open: bool,
    pub palette_query: String,
    pub palette_selected: usize,
    pub run_filter: Option<&'static str>,
    pub blueprint_stage: Option<String>,
    /// Plan shown in the Plans view, per project.
    pub plan_by_factory: HashMap<String, String>,
    /// Plans view mode: false shows the structure, true follows a run.
    pub plans_follow: bool,
    pub run_hub_tab: RunHubTab,
    pub sessions_history: bool,
    pub local_schedules: Vec<LocalScheduleRecord>,
    pub schedule_state: Vec<ScheduleStateRecord>,
    /// The local schedule being created or edited, and its `(factory, name)` before the edit.
    pub schedule_draft: Option<(LocalScheduleRecord, Option<(String, String)>)>,
    schedule_checked: Option<Instant>,
    schedule_failed_at: HashMap<(String, String), Instant>,
    pub history_selected: HashSet<String>,
    pub history_confirm_delete: Option<Vec<String>>,
    pub history_delete_worktrees: bool,
    /// Blueprint canvas view rect and dragged node offsets, keyed by `factory/blueprint`.
    /// Kept in memory only.
    pub bp_scene: HashMap<String, egui::Rect>,
    pub bp_node_offsets: HashMap<String, HashMap<String, egui::Vec2>>,

    poll_selected_run: Arc<Mutex<Option<String>>>,
    bg_tx: mpsc::Sender<BgEvent>,
    bg_rx: mpsc::Receiver<BgEvent>,
}

impl LocalFactoryApp {
    pub fn new(cfg: AppLaunchConfig) -> Self {
        let (bg_tx, bg_rx) = mpsc::channel();
        let mut app = Self {
            cfg,
            terminal_manager: TerminalManager::new(),
            active_terminal_run_id: None,
            selected_tab: NavTab::Runs,
            selected_factory_name: None,
            selected_run_id: None,
            factories: Vec::new(),
            runs: Vec::new(),
            gates: Vec::new(),
            scores: Vec::new(),
            bench_results: Vec::new(),
            improve_proposals: Vec::new(),
            stage_events: HashMap::new(),
            loaded_factories: HashMap::new(),
            daemon_alive: false,
            update: None,
            seen_gates: HashSet::new(),
            seen_run_status: HashMap::new(),
            window_focused: true,
            #[cfg(target_os = "macos")]
            menu_bar: None,
            add_factory_open: false,
            add_factory_path: String::new(),
            new_project_open: false,
            new_project_name: String::new(),
            new_project_dir: String::new(),
            new_project_repo_name: String::new(),
            new_project_repo_path: String::new(),
            new_project_profile: String::new(),
            new_project_template: String::new(),
            new_project_group: String::new(),
            new_run_open: false,
            new_run_factory: String::new(),
            new_run_repo: String::new(),
            new_run_task: String::new(),
            new_run_mode: RunMode::InteractivePty,
            new_run_profile: String::new(),
            new_run_base: String::new(),
            new_run_blueprint: String::new(),
            new_run_kind: "feat".to_string(),
            new_run_end: RunEndPolicy::default(),
            run_end: HashMap::new(),
            new_run_branch: String::new(),
            new_run_branch_edited: false,
            editor_root: None,
            editor_entries: Vec::new(),
            editor_expanded: HashSet::new(),
            editor_pending: None,
            editor_pending_name: String::new(),
            editor_confirm_delete: None,
            editor_diagnostics: Vec::new(),
            editor_lint_due: None,
            editor_lint_generation: 0,
            editor_completion: None,
            editor_jump_line: None,
            editor_file: None,
            editor_text: String::new(),
            editor_saved: String::new(),
            settings: Settings::default(),
            settings_open: false,
            settings_draft: Settings::default(),
            github: HashMap::new(),
            github_loading: HashSet::new(),
            github_fetched: HashMap::new(),
            github_repo: HashMap::new(),
            harnesses: None,
            models: HashMap::new(),
            models_loading: HashSet::new(),
            gate_feedback: HashMap::new(),
            bench_suite: String::new(),
            bench_ref_a: "HEAD".to_string(),
            bench_ref_b: String::new(),
            bench_running: HashSet::new(),
            bench_compare_suite: String::new(),
            bench_compare_ref_a: String::new(),
            bench_compare_ref_b: String::new(),
            improve_suite: String::new(),
            improve_running: HashSet::new(),
            selected_proposal_id: None,
            rescoring_runs: HashSet::new(),
            factory_mtimes: HashMap::new(),
            factory_errors: HashMap::new(),
            status_banner: None,
            palette_open: false,
            palette_query: String::new(),
            palette_selected: 0,
            run_filter: None,
            blueprint_stage: None,
            plan_by_factory: HashMap::new(),
            plans_follow: false,
            run_hub_tab: RunHubTab::Terminal,
            sessions_history: false,
            local_schedules: Vec::new(),
            schedule_state: Vec::new(),
            schedule_draft: None,
            schedule_checked: None,
            schedule_failed_at: HashMap::new(),
            history_selected: HashSet::new(),
            history_confirm_delete: None,
            history_delete_worktrees: false,
            bp_scene: HashMap::new(),
            bp_node_offsets: HashMap::new(),
            poll_selected_run: Arc::new(Mutex::new(None)),
            bg_tx,
            bg_rx,
        };
        app.settings = Settings::load(&app.cfg.data_dir);
        i18n::set_french(app.settings.french);
        theme::set_light(app.settings.light);
        app.new_run_profile = app.settings.default_profile.clone();
        app.refresh_from_db();
        // Interactive runs live in this process's terminals: any still marked live came from an app that has quit.
        let orphans: Vec<String> = app
            .runs
            .iter()
            .filter(|r| r.mode == "interactive" && theme::is_live_status(&r.status))
            .map(|r| r.id.clone())
            .collect();
        for id in orphans {
            app.close_pty_session(&id, false);
        }
        app.check_daemon_health();
        app.detect_harnesses();
        app.check_for_update();
        #[cfg(target_os = "macos")]
        {
            app.menu_bar = desktop::MenuBar::new();
        }
        app.note_activity(false);
        spawn_poller(
            app.db_path(),
            app.cfg.socket_path.clone(),
            app.poll_selected_run.clone(),
            app.bg_tx.clone(),
        );
        if let Some(first) = app.factories.first() {
            app.new_run_factory = first.name.clone();
        }
        app
    }

    pub fn db_path(&self) -> PathBuf {
        self.cfg.data_dir.join("state.db")
    }

    pub fn pending_gate_count(&self) -> usize {
        self.filtered_gates()
            .into_iter()
            .filter(|g| g.decision.is_none())
            .count()
    }

    pub fn filtered_gates(&self) -> Vec<&GateRecord> {
        match &self.selected_factory_name {
            Some(name) => self
                .gates
                .iter()
                .filter(|g| &g.factory_name == name)
                .collect(),
            None => self.gates.iter().collect(),
        }
    }

    pub fn filtered_runs(&self) -> Vec<&RunRecord> {
        match &self.selected_factory_name {
            Some(name) => self
                .runs
                .iter()
                .filter(|r| &r.factory_name == name)
                .collect(),
            None => self.runs.iter().collect(),
        }
    }

    pub fn active_factory_record(&self) -> Option<&FactoryRecord> {
        if let Some(name) = &self.selected_factory_name {
            if let Some(f) = self.factories.iter().find(|f| &f.name == name) {
                return Some(f);
            }
        }
        self.factories.first()
    }

    /// Loads a factory that is not in the list, such as an archived one whose runs are still shown.
    pub fn load_factory_on_demand(&mut self, factory_name: &str) -> Option<&Factory> {
        if !self.loaded_factories.contains_key(factory_name) {
            let rec = Database::open(&self.db_path())
                .ok()?
                .get_factory_by_name(factory_name)
                .ok()??;
            let parsed = ofs::load_factory(Path::new(&rec.path)).ok()?;
            self.loaded_factories
                .insert(factory_name.to_string(), parsed);
        }
        self.loaded_factories.get(factory_name)
    }

    pub fn get_loaded_factory(&self, factory_name: &str) -> Option<&Factory> {
        self.loaded_factories.get(factory_name)
    }

    pub fn run_by_id(&self, run_id: &str) -> Option<&RunRecord> {
        self.runs.iter().find(|r| r.id == run_id)
    }

    pub fn scores_for_run(&self, run_id: &str) -> Vec<&ScoreRecord> {
        self.scores.iter().filter(|s| s.run_id == run_id).collect()
    }

    pub fn latest_score_for_run(&self, run_id: &str) -> Option<(f64, f64)> {
        let run_scores = self.scores_for_run(run_id);
        aggregate_run_score(&run_scores)
    }

    pub fn default_workspace_root(&self) -> String {
        if let Some(first) = self
            .settings
            .workspaces
            .first()
            .filter(|s| !s.trim().is_empty())
        {
            return first.trim().trim_end_matches('/').to_string();
        }
        "~/Developer/factories".to_string()
    }

    pub fn open_new_project(&mut self) {
        self.new_project_name.clear();
        self.new_project_dir = self.default_workspace_root();
        self.new_project_repo_name.clear();
        self.new_project_repo_path.clear();
        self.new_project_profile = self.settings.default_profile.clone();
        self.new_project_template.clear();
        let root = expand_home_path(&self.new_project_dir).unwrap_or_default();
        if Path::new(&root)
            .join("_templates/base/factory.yaml")
            .is_file()
        {
            self.new_project_template = "../_templates/base".to_string();
        }
        self.new_project_group.clear();
        self.new_project_open = true;
    }

    /// Launch a native OS folder picker off the UI thread (`zenity` or `kdialog`).
    pub fn pick_folder(&self, target: FolderPickerTarget, title: &str, start_hint: &str) {
        let tx = self.bg_tx.clone();
        let title = title.to_string();
        let start = expand_home_path(start_hint);
        std::thread::spawn(move || {
            let res = run_native_folder_picker(&title, start.as_deref());
            let _ = tx.send(BgEvent::FolderPicked { target, path: res });
        });
    }

    /// Scaffold a minimal OFS v0.1 project directory, validate it, and register it.
    pub fn create_new_project(&mut self) {
        let name = self.new_project_name.trim().to_string();
        if name.is_empty() {
            self.set_status(tr("Project name cannot be empty"), true);
            return;
        }
        let slug = runner::slugify_branch(&name);
        let raw_dir = self.new_project_dir.trim();
        let base_dir = if raw_dir.is_empty() {
            self.default_workspace_root()
        } else {
            raw_dir.to_string()
        };
        let expanded_base = expand_home_path(&base_dir)
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(&base_dir));
        let target_dir = if expanded_base
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n == slug || n == name)
        {
            expanded_base
        } else {
            expanded_base.join(&slug)
        };

        if target_dir.join("factory.yaml").exists() {
            self.set_status(
                trf(
                    "factory.yaml already exists in {}",
                    &[&target_dir.display()],
                ),
                true,
            );
            return;
        }
        // Resolve `..` by hand: the project folder does not exist yet, and the OS cannot walk out of a missing folder.
        let template = expand_home_path(&self.new_project_template).map(|t| {
            let mut resolved = PathBuf::new();
            for part in target_dir.join(t).components() {
                match part {
                    std::path::Component::ParentDir => {
                        resolved.pop();
                    }
                    std::path::Component::CurDir => {}
                    other => resolved.push(other),
                }
            }
            resolved
        });
        if let Some(dir) = &template {
            if !dir.join("factory.yaml").is_file() {
                self.set_status(
                    trf("No factory.yaml in template {}", &[&dir.display()]),
                    true,
                );
                return;
            }
        }
        if let Err(e) = std::fs::create_dir_all(&target_dir) {
            self.set_status(
                trf("Cannot create {}: {}", &[&target_dir.display(), &e]),
                true,
            );
            return;
        }

        let repo_path = expand_home_path(&self.new_project_repo_path);
        let repo_name = {
            let trimmed = self.new_project_repo_name.trim();
            if !trimmed.is_empty() {
                Some(trimmed.to_string())
            } else {
                repo_path.as_deref().and_then(|p| {
                    Path::new(p)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(str::to_string)
                })
            }
        };

        let profile = self.new_project_profile.trim();
        let group = self.new_project_group.trim();

        let (detected_owner, detected_forge) = repo_path
            .as_deref()
            .map(Path::new)
            .filter(|p| p.is_dir())
            .map(runner::detect_git_repo_meta)
            .unwrap_or((None, None));
        let repo_owner = detected_owner
            .or_else(|| (!group.is_empty()).then(|| group.to_string()))
            .unwrap_or_else(|| "local".to_string());

        let yaml = if let Some(dir) = &template {
            // The template is copied rather than referenced with x-extends: a reference breaks as soon as
            // either folder is moved or renamed in the Finder.
            let copied = copy_template(dir, &target_dir).and_then(|()| {
                let raw = std::fs::read_to_string(dir.join("factory.yaml"))?;
                let mut doc: serde_yaml::Mapping = serde_yaml::from_str(&raw)?;
                doc.insert("name".into(), slug.clone().into());
                if !group.is_empty() {
                    doc.insert("x-client".into(), group.into());
                }
                if !profile.is_empty() {
                    doc.insert("x-profile".into(), profile.into());
                }
                if let Some(forge) = &detected_forge {
                    doc.insert(
                        "codeForges".into(),
                        vec![serde_yaml::Value::String(forge.clone())].into(),
                    );
                }
                if let Some(rname) = &repo_name {
                    let mut repo = serde_yaml::Mapping::new();
                    repo.insert("owner".into(), repo_owner.clone().into());
                    repo.insert("name".into(), rname.clone().into());
                    doc.insert(
                        "repositories".into(),
                        vec![serde_yaml::Value::Mapping(repo)].into(),
                    );
                }
                Ok(serde_yaml::to_string(&doc)?)
            });
            match copied {
                Ok(yaml) => yaml,
                Err(e) => {
                    self.set_status(trf("Cannot copy template: {}", &[&e]), true);
                    return;
                }
            }
        } else {
            let mut yaml = format!("schemaVersion: \"0.1\"\nname: {slug}\n");
            if !group.is_empty() {
                yaml.push_str(&format!("x-client: {group}\n"));
            }
            if !profile.is_empty() {
                yaml.push_str(&format!("x-profile: {profile}\n"));
            }
            if let Some(forge) = &detected_forge {
                yaml.push_str(&format!("codeForges:\n  - {forge}\n"));
            }
            if let Some(rname) = &repo_name {
                yaml.push_str(&format!(
                    "repositories:\n  - owner: {repo_owner}\n    name: {rname}\n"
                ));
            } else {
                yaml.push_str("repositories: []\n");
            }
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
            let _ = std::fs::create_dir_all(target_dir.join("workers/foreman"));
            let _ = std::fs::create_dir_all(target_dir.join("workers/implementer"));
            let _ = std::fs::write(
                target_dir.join("workers/foreman/worker.md"),
                "---\nworkerRole: foreman\ndescription: Coordinates blueprint stages\n---\nCoordinate the run, follow stage transitions, and report outputs clearly.\n",
            );
            let _ = std::fs::write(
                target_dir.join("workers/implementer/worker.md"),
                "---\nworkerRole: implement\ndescription: Implements and verifies code changes\n---\nImplement the requested task cleanly and verify with the repository's test suite.\n",
            );
            yaml
        };

        if let Err(e) = std::fs::write(target_dir.join("factory.yaml"), yaml) {
            self.set_status(trf("Cannot write factory.yaml: {}", &[&e]), true);
            return;
        }
        let _ = std::fs::write(target_dir.join(".gitignore"), "targets.local.yaml\n");
        if let (Some(rname), Some(rpath)) = (&repo_name, &repo_path) {
            let _ = std::fs::write(
                target_dir.join("targets.local.yaml"),
                format!("repositories:\n  {rname}: {rpath}\n"),
            );
        }

        self.new_project_open = false;
        self.register_factory(&target_dir.to_string_lossy());
        self.selected_tab = NavTab::Editor;
        self.editor_sync_root(&target_dir);
        self.editor_open(target_dir.join("factory.yaml"));
        self.set_status(trf("Created project '{}'", &[&slug]), false);
    }

    pub fn save_settings(&mut self) {
        if self
            .settings_draft
            .profile(&self.settings_draft.default_profile)
            .is_none()
        {
            self.settings_draft.default_profile = self
                .settings_draft
                .profiles
                .first()
                .map(|p| p.name.clone())
                .unwrap_or_default();
        }
        self.settings = self.settings_draft.clone();
        i18n::set_french(self.settings.french);
        theme::set_light(self.settings.light);
        if self.settings.profile(&self.new_run_profile).is_none() {
            self.new_run_profile = self.settings.default_profile.clone();
        }
        match self.settings.save(&self.cfg.data_dir) {
            Ok(()) => {
                self.settings_open = false;
                self.set_status(tr("Settings saved"), false);
            }
            Err(e) => self.set_status(trf("Failed to save settings: {}", &[&e]), true),
        }
    }

    pub fn set_sidebar_projects_height(&mut self, height: Option<f32>) {
        self.settings.sidebar_projects_height = height;
        self.settings_draft.sidebar_projects_height = height;
        let _ = self.settings.save(&self.cfg.data_dir);
    }

    pub fn toggle_sidebar(&mut self) {
        self.settings.sidebar_collapsed = !self.settings.sidebar_collapsed;
        self.settings_draft.sidebar_collapsed = self.settings.sidebar_collapsed;
        let _ = self.settings.save(&self.cfg.data_dir);
    }

    /// Cache key for GitHub snapshots scoped to `(factory, repo)`.
    pub fn github_key(factory_name: &str, repo_name: Option<&str>) -> String {
        match repo_name.map(str::trim).filter(|s| !s.is_empty()) {
            Some(r) => format!("{factory_name}::{r}"),
            None => factory_name.to_string(),
        }
    }

    /// Fetches PRs and branch health for a factory's selected repo on a background thread,
    /// using the factory's profile `GH_CONFIG_DIR` / `GH_HOST` when configured.
    /// Live runs, pending gates and the line that sums them up, shared by the top bar and the menu bar icon.
    pub fn activity(&self) -> (usize, usize, String) {
        let live = self
            .runs
            .iter()
            .filter(|r| theme::is_live_status(&r.status))
            .count();
        let pending = self.pending_gate_count();
        let text = match (pending, live) {
            (1, _) => tr("1 gate waiting").to_string(),
            (p, _) if p > 1 => trf("{} gates waiting", &[&p]),
            (_, 0) => tr("Idle").to_string(),
            (_, 1) => trf("{} live run", &[&live]),
            _ => trf("{} live runs", &[&live]),
        };
        (live, pending, text)
    }

    #[cfg(target_os = "macos")]
    fn sync_menu_bar(&mut self, ctx: &egui::Context) {
        let (live, pending, text) = self.activity();
        let Some(bar) = self.menu_bar.as_mut() else {
            return;
        };
        bar.update(live, pending, &text);
        if live > 0 {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let Some(action) = bar.poll() else {
            return;
        };
        match action {
            desktop::MenuAction::Open | desktop::MenuAction::Gates => {
                if matches!(action, desktop::MenuAction::Gates) {
                    self.selected_tab = NavTab::Gates;
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            desktop::MenuAction::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }

    fn check_for_update(&self) {
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            if let Ok(Some((version, _notes))) = desktop::check() {
                let _ = tx.send(BgEvent::UpdateFound(version));
            }
        });
    }

    pub fn install_update(&mut self) {
        let Some(UpdateState::Available(version)) = self.update.clone() else {
            return;
        };
        self.update = Some(UpdateState::Installing(version));
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let result = desktop::install().map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::UpdateInstalled(result));
        });
    }

    /// Restarts on the installed update; the caller closes the window.
    pub fn restart_for_update(&mut self) -> bool {
        match desktop::relaunch_after_exit() {
            Ok(()) => true,
            Err(e) => {
                self.set_status(trf("Restart failed: {}", &[&e]), true);
                false
            }
        }
    }

    /// Notifies new pending gates and finished runs while the window is in the background.
    /// The first call only records what exists, so launching the app notifies nothing.
    fn note_activity(&mut self, notify: bool) {
        let notify = notify && !self.window_focused;
        for g in self.gates.iter().filter(|g| g.decision.is_none()) {
            if self.seen_gates.insert(g.id.clone()) && notify {
                desktop::notify(
                    tr("Gate waiting for you").to_string(),
                    format!("{} · {} · {}", g.factory_name, g.stage, g.gate),
                );
            }
        }
        for r in &self.runs {
            let before = self.seen_run_status.insert(r.id.clone(), r.status.clone());
            let was_live = before.as_deref().is_some_and(theme::is_live_status);
            if !notify || !was_live || theme::is_live_status(&r.status) {
                continue;
            }
            let title = match r.status.as_str() {
                "done" => tr("Run finished"),
                "failed" => tr("Run failed"),
                _ => continue,
            };
            desktop::notify(
                title.to_string(),
                format!("#{} {} · {}", short_id(&r.id), r.task, r.factory_name),
            );
        }
    }

    pub fn detect_harnesses(&self) {
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(BgEvent::Harnesses(harness::detect()));
        });
    }

    pub fn models_key(p: &Profile) -> String {
        let key_part = if p.provider == "custom" {
            p.api_key.trim()
        } else {
            ""
        };
        format!(
            "{}|{}|{}|{}",
            harness::info(&p.harness).id,
            p.provider,
            p.base_url.trim(),
            key_part
        )
    }

    /// Fetches the model list for a profile once; `force` refetches it.
    pub fn fetch_models(&mut self, p: &Profile, force: bool) {
        let key = Self::models_key(p);
        if (!force && self.models.contains_key(&key)) || !self.models_loading.insert(key.clone()) {
            return;
        }
        let (h, prov, base, api_key) = (
            p.harness.clone(),
            p.provider.clone(),
            p.base_url.clone(),
            p.api_key.clone(),
        );
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let result =
                harness::list_models(&h, &prov, &base, &api_key).map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::Models { key, result });
        });
    }

    pub fn refresh_github(&mut self, factory_name: &str, repo_name: Option<&str>) {
        let key = Self::github_key(factory_name, repo_name);
        if !self.github_loading.insert(key.clone()) {
            return;
        }
        let Some(frec) = self.factories.iter().find(|f| f.name == factory_name) else {
            self.github_loading.remove(&key);
            return;
        };
        let factory_path = PathBuf::from(&frec.path);
        let factory = self.loaded_factories.get(factory_name).cloned();
        let requested_repo = repo_name.map(str::to_string);
        let settings = self.settings.clone();
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let factory = match factory {
                    Some(f) => f,
                    None => ofs::load_factory(&factory_path).map_err(|errs| {
                        anyhow!(errs
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join("; "))
                    })?,
                };
                let repo = match factory.resolve_repo_path(requested_repo.as_deref()) {
                    Ok((_, p)) => p,
                    Err(_) => resolve_target_repo(&factory, &factory_path),
                };
                let gh_env = settings
                    .resolve_profile(None, factory.default_profile())
                    .map(|p| p.gh_env())
                    .unwrap_or_default();
                github::fetch_with_env(&repo, &github::tracked_branches(&factory), &gh_env)
            })();
            let _ = tx.send(BgEvent::GitHub {
                key,
                result: result.map_err(|e| e.to_string()),
            });
        });
    }

    /// Close or kill an interactive PTY session and sync the run's terminal status to DB.
    pub fn close_pty_session(&mut self, run_id: &str, killed: bool) {
        let (was_alive, exit_code) = self
            .terminal_manager
            .get(run_id)
            .map(|s| (s.is_alive(), s.exit_code()))
            .unwrap_or((false, None));

        self.terminal_manager.remove_and_kill(run_id);
        if self.active_terminal_run_id.as_deref() == Some(run_id) {
            self.active_terminal_run_id = self.terminal_manager.ids().into_iter().next();
        }

        let current_live = self
            .run_by_id(run_id)
            .map(|r| crate::ui::theme::is_live_status(&r.status))
            .unwrap_or(false);
        if !current_live {
            return;
        }

        let next_status = if was_alive && killed {
            "cancelled"
        } else if exit_code == Some(0) {
            "done"
        } else if exit_code.is_some() {
            "failed"
        } else {
            "cancelled"
        };
        let ended = now_iso();
        let rpc_ok = protocol::call_daemon_blocking(
            &self.cfg.socket_path,
            "run.update",
            json!({
                "run_id": run_id,
                "status": next_status,
                "ended_at": ended,
            }),
            Some(Duration::from_secs(2)),
        )
        .map(|r| r.ok)
        .unwrap_or(false);
        if !rpc_ok {
            if let Ok(db) = Database::open(&self.db_path()) {
                let _ = db.update_run(
                    run_id,
                    RunPatch {
                        status: Some(next_status.to_string()),
                        ended_at: Some(ended),
                        ..Default::default()
                    },
                );
            }
        }
        let end = self.run_end.remove(run_id);
        if let (Some((policy, env)), Some(run), "done") =
            (end, self.run_by_id(run_id).cloned(), next_status)
        {
            if let (Some(wt), Some(branch)) = (run.worktree, run.branch) {
                let db_path = self.db_path();
                std::thread::spawn(move || {
                    finish_run_now(
                        &db_path,
                        &run.id,
                        Path::new(&wt),
                        &branch,
                        &run.task,
                        &policy,
                        &env,
                    );
                });
            }
        }
        self.refresh_from_db();
    }

    /// Loads the tree when the edited factory changes.
    pub fn editor_sync_root(&mut self, root: &Path) {
        if self.editor_root.as_deref() == Some(root) {
            return;
        }
        self.editor_root = Some(root.to_path_buf());
        self.editor_expanded.clear();
        self.editor_pending = None;
        self.editor_file = None;
        self.editor_text.clear();
        self.editor_saved.clear();
        self.editor_rescan();
    }

    pub fn editor_rescan(&mut self) {
        fn walk(dir: &Path, out: &mut Vec<(PathBuf, bool)>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for e in entries.flatten() {
                if e.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                let p = e.path();
                if p.is_dir() {
                    out.push((p.clone(), true));
                    walk(&p, out);
                } else {
                    out.push((p, false));
                }
            }
        }
        let mut entries = Vec::new();
        if let Some(root) = &self.editor_root {
            walk(root, &mut entries);
        }
        entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        self.editor_entries = entries;
    }

    pub fn editor_start(&mut self, edit: TreeEdit) {
        self.editor_pending_name = match &edit {
            TreeEdit::Rename(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default(),
            TreeEdit::NewFile(dir) | TreeEdit::NewFolder(dir) => {
                self.editor_expanded.insert(dir.clone());
                String::new()
            }
        };
        self.editor_pending = Some(edit);
    }

    pub fn editor_commit_pending(&mut self) {
        let Some(edit) = self.editor_pending.take() else {
            return;
        };
        let name = self.editor_pending_name.trim().to_string();
        if name.is_empty() || name.contains('/') || name == "." || name == ".." {
            if !name.is_empty() {
                self.set_status(trf("Invalid name: {}", &[&name]), true);
            }
            return;
        }
        let result = match &edit {
            TreeEdit::NewFile(dir) => {
                let p = dir.join(&name);
                if p.exists() {
                    Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists))
                } else {
                    std::fs::write(&p, "").map(|_| Some(p))
                }
            }
            TreeEdit::NewFolder(dir) => {
                let p = dir.join(&name);
                std::fs::create_dir(&p).map(|_| {
                    self.editor_expanded.insert(p);
                    None
                })
            }
            TreeEdit::Rename(old) => {
                let p = old.with_file_name(&name);
                if p.exists() {
                    Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists))
                } else {
                    std::fs::rename(old, &p).map(|_| {
                        if let Some(open) = self.editor_file.as_mut().filter(|f| f.starts_with(old))
                        {
                            *open = p.join(open.strip_prefix(old).unwrap_or(Path::new("")));
                        }
                        None
                    })
                }
            }
        };
        match result {
            Ok(Some(new_file)) => {
                self.editor_rescan();
                if self.editor_text == self.editor_saved {
                    self.editor_open(new_file);
                }
            }
            Ok(None) => self.editor_rescan(),
            Err(e) => self.set_status(trf("Cannot create or rename {}: {}", &[&name, &e]), true),
        }
    }

    pub fn editor_delete(&mut self, path: &Path) {
        let res = if path.is_dir() {
            std::fs::remove_dir_all(path)
        } else {
            std::fs::remove_file(path)
        };
        if let Err(e) = res {
            self.set_status(trf("Cannot delete {}: {}", &[&path.display(), &e]), true);
            return;
        }
        if self
            .editor_file
            .as_deref()
            .is_some_and(|f| f.starts_with(path))
        {
            self.editor_file = None;
            self.editor_text.clear();
            self.editor_saved.clear();
        }
        self.editor_rescan();
    }

    /// Validates a temporary copy of the factory with the unsaved buffer in place, off the UI thread.
    pub fn editor_lint(&mut self) {
        self.editor_lint_due = None;
        let Some(root) = self.editor_root.clone() else {
            return;
        };
        self.editor_lint_generation += 1;
        let generation = self.editor_lint_generation;
        let edited = self
            .editor_file
            .clone()
            .map(|f| (f, self.editor_text.clone()));
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            fn copy(src: &Path, dst: &Path) -> std::io::Result<()> {
                std::fs::create_dir_all(dst)?;
                for e in std::fs::read_dir(src)?.flatten() {
                    if e.file_name().to_string_lossy().starts_with('.') {
                        continue;
                    }
                    let to = dst.join(e.file_name());
                    if e.path().is_dir() {
                        copy(&e.path(), &to)?;
                    } else {
                        std::fs::copy(e.path(), &to)?;
                    }
                }
                Ok(())
            }
            let tmp = std::env::temp_dir().join(format!("lfactory-lint-{}", Uuid::new_v4()));
            let errors = match copy(&root, &tmp) {
                Ok(()) => {
                    if let Some((file, text)) = &edited {
                        if let Ok(rel) = file.strip_prefix(&root) {
                            let _ = std::fs::write(tmp.join(rel), text);
                        }
                    }
                    let (_, report) = ofs::load_and_validate(&tmp);
                    report
                        .errors
                        .into_iter()
                        .map(|mut e| {
                            if let Ok(rel) = e.file.strip_prefix(&tmp) {
                                e.file = rel.to_path_buf();
                            }
                            e
                        })
                        .collect()
                }
                Err(e) => vec![ofs::ValidationError {
                    file: PathBuf::new(),
                    line: 1,
                    message: format!("lint copy failed: {e}"),
                }],
            };
            let _ = std::fs::remove_dir_all(&tmp);
            let _ = tx.send(BgEvent::Lint { generation, errors });
        });
    }

    pub fn editor_open(&mut self, path: PathBuf) {
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                self.editor_text = text.clone();
                self.editor_saved = text;
                if let Some(root) = self.editor_root.clone() {
                    self.editor_expanded.extend(
                        path.ancestors()
                            .skip(1)
                            .take_while(|a| a.starts_with(&root))
                            .map(Path::to_path_buf),
                    );
                }
                self.editor_file = Some(path);
                self.editor_completion = None;
                self.editor_lint_due = Some(Instant::now());
            }
            Err(e) => self.set_status(trf("Cannot read {}: {}", &[&path.display(), &e]), true),
        }
    }

    /// Writes the open file, then reloads the factory so the views and the next run use it.
    pub fn editor_save(&mut self, factory_name: &str) {
        let (Some(path), Some(root)) = (self.editor_file.clone(), self.editor_root.clone()) else {
            return;
        };
        if let Err(e) = std::fs::write(&path, &self.editor_text) {
            self.set_status(trf("Cannot write {}: {}", &[&path.display(), &e]), true);
            return;
        }
        self.editor_saved = self.editor_text.clone();
        match ofs::load_factory(&root) {
            Ok(f) => {
                self.loaded_factories.insert(factory_name.to_string(), f);
                self.set_status(tr("Saved. Factory reloaded."), false);
            }
            Err(errs) => {
                let joined = errs
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; ");
                self.set_status(
                    trf("Saved, but the factory is invalid: {}", &[&joined]),
                    true,
                );
            }
        }
    }

    /// Writes `x-model` on a stage by editing its lines, so comments and layout of the file survive.
    pub fn set_stage_model(
        &mut self,
        factory_name: &str,
        stage_path: &str,
        stage: &StageConfig,
        model: &str,
    ) {
        let Some(root) = self
            .get_loaded_factory(factory_name)
            .map(|f| f.root.clone())
        else {
            return;
        };
        let path = root.join(&stage.source_file);
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                self.set_status(trf("Cannot read {}: {}", &[&path.display(), &e]), true);
                return;
            }
        };
        let Ok(idx) = ofs::yaml_span::YamlLineIndex::parse(&text, 0) else {
            self.set_status(trf("Cannot parse {}", &[&path.display()]), true);
            return;
        };
        let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
        let indent_of = |l: &str| l.len() - l.trim_start().len();
        if let Some(line) = idx.exact_key_line(&format!("{stage_path}.x-model")) {
            let i = line - 1;
            if model.is_empty() {
                lines.remove(i);
            } else {
                lines[i] = format!("{}x-model: {model}", " ".repeat(indent_of(&lines[i])));
            }
        } else if !model.is_empty() {
            let Some(line) = idx.exact_key_line(stage_path) else {
                self.set_status(
                    trf(
                        "Stage '{}' is not defined in {}",
                        &[&stage.name, &path.display()],
                    ),
                    true,
                );
                return;
            };
            if lines[line - 1].contains('{') {
                self.set_status(
                    tr("Inline stages cannot be edited here; use the file editor."),
                    true,
                );
                return;
            }
            let stage_indent = indent_of(&lines[line - 1]);
            let child_indent = lines[line..]
                .iter()
                .find(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
                .map(|l| indent_of(l))
                .filter(|&n| n > stage_indent)
                .unwrap_or(stage_indent + 2);
            lines.insert(
                line,
                format!("{}x-model: {model}", " ".repeat(child_indent)),
            );
        } else {
            return;
        }
        let mut out = lines.join("\n");
        if text.ends_with('\n') {
            out.push('\n');
        }
        if let Err(e) = std::fs::write(&path, out) {
            self.set_status(trf("Cannot write {}: {}", &[&path.display(), &e]), true);
            return;
        }
        match ofs::load_factory(&root) {
            Ok(f) => {
                self.loaded_factories.insert(factory_name.to_string(), f);
                self.set_status(tr("Stage model saved."), false);
            }
            Err(errs) => {
                let joined = errs
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; ");
                self.set_status(
                    trf("Saved, but the factory is invalid: {}", &[&joined]),
                    true,
                );
            }
        }
    }

    pub fn set_status(&mut self, msg: impl Into<String>, is_error: bool) {
        self.status_banner = Some((msg.into(), is_error));
    }

    pub fn check_daemon_health(&mut self) {
        self.daemon_alive = daemon_healthy(&self.cfg.socket_path);
    }

    pub fn refresh_from_db(&mut self) {
        if let Some(snap) = load_snapshot(
            &self.db_path(),
            self.selected_run_id.as_deref(),
            &self.factory_mtimes,
        ) {
            self.apply_snapshot(snap);
        }
    }

    pub fn sync_workspaces(&mut self) {
        let mut roots = self.settings.workspace_paths();
        if roots.is_empty() {
            if let Ok(home) = std::env::var("HOME") {
                roots.push(PathBuf::from(home).join("Developer/factories"));
            }
        }
        let mut count = 0usize;
        for root in roots {
            for factory_dir in ofs::discover_factories(&root) {
                let Ok(parsed) = ofs::load_factory(&factory_dir) else {
                    continue;
                };
                let rpc_ok = protocol::call_daemon_blocking(
                    &self.cfg.socket_path,
                    "factory.register",
                    json!({ "path": factory_dir.to_string_lossy() }),
                    Some(Duration::from_secs(2)),
                )
                .map(|r| r.ok)
                .unwrap_or(false);
                if !rpc_ok {
                    if let Ok(db) = Database::open(&self.db_path()) {
                        let _ = db.upsert_factory_with_client(
                            &parsed.name,
                            &factory_dir.to_string_lossy(),
                            None,
                            parsed.client(),
                        );
                    }
                }
                self.factory_mtimes
                    .insert(parsed.name.clone(), factory_yaml_mtime(&factory_dir));
                self.loaded_factories.insert(parsed.name.clone(), parsed);
                count += 1;
            }
        }
        self.refresh_from_db();
        self.set_status(trf("Synced {} factor(ies)", &[&count]), false);
    }

    fn apply_snapshot(&mut self, snap: DbSnapshot) {
        for (name, parsed, mtime) in snap.parsed_factories {
            self.factory_mtimes.insert(name.clone(), mtime);
            match parsed {
                Ok(factory) => {
                    self.factory_errors.remove(&name);
                    self.loaded_factories.insert(name, factory);
                }
                Err(err) => {
                    self.loaded_factories.remove(&name);
                    self.factory_errors.insert(name, err);
                }
            }
        }
        if let Some(factories) = snap.factories {
            self.factories = factories;
            if self.new_run_factory.is_empty() {
                if let Some(first) = self.factories.first() {
                    self.new_run_factory = first.name.clone();
                }
            }
        }
        if let Some(runs) = snap.runs {
            self.runs = runs;
            if self.selected_run_id.is_none() {
                self.selected_run_id = self.runs.first().map(|r| r.id.clone());
            }
        }
        if let Some(gates) = snap.gates {
            self.gates = gates;
        }
        if let Some(scores) = snap.scores {
            self.scores = scores;
        }
        if let Some(bench_results) = snap.bench_results {
            self.bench_results = bench_results;
        }
        if let Some(proposals) = snap.improve_proposals {
            self.improve_proposals = proposals;
            if self.selected_proposal_id.is_none() {
                self.selected_proposal_id = self.improve_proposals.first().map(|p| p.id.clone());
            }
        }
        if let Some((rid, events)) = snap.stage_events {
            self.stage_events.insert(rid, events);
        }
    }

    fn drain_bg_events(&mut self) {
        let mut need_refresh = false;
        while let Ok(ev) = self.bg_rx.try_recv() {
            match ev {
                BgEvent::Snapshot(snap) => {
                    self.apply_snapshot(*snap);
                    self.note_activity(true);
                }
                BgEvent::UpdateFound(version) => {
                    if self.update.is_none() {
                        self.update = Some(UpdateState::Available(version));
                    }
                }
                BgEvent::UpdateInstalled(result) => match result {
                    Ok(version) => self.update = Some(UpdateState::Installed(version)),
                    Err(e) => {
                        if let Some(UpdateState::Installing(v)) = self.update.take() {
                            self.update = Some(UpdateState::Available(v));
                        }
                        self.set_status(trf("Update failed: {}", &[&e]), true);
                    }
                },
                BgEvent::DaemonHealth(alive) => self.daemon_alive = alive,
                BgEvent::Lint { generation, errors } => {
                    if generation == self.editor_lint_generation {
                        self.editor_diagnostics = errors;
                    }
                }
                BgEvent::FolderPicked { target, path } => match path {
                    Ok(Some(chosen)) => {
                        let display = collapse_home_path(&chosen);
                        match target {
                            FolderPickerTarget::ProfileClaudeDir(i) => {
                                if let Some(p) = self.settings_draft.profiles.get_mut(i) {
                                    p.config_dir = display;
                                }
                            }
                            FolderPickerTarget::ProfileGhDir(i) => {
                                if let Some(p) = self.settings_draft.profiles.get_mut(i) {
                                    p.gh_config_dir = display;
                                }
                            }
                            FolderPickerTarget::WorkspaceDir(i) => {
                                if let Some(w) = self.settings_draft.workspaces.get_mut(i) {
                                    *w = display;
                                }
                            }
                            FolderPickerTarget::AddFactoryDir => {
                                self.add_factory_path = display;
                            }
                            FolderPickerTarget::NewProjectDir => {
                                self.new_project_dir = display;
                            }
                            FolderPickerTarget::NewProjectRepoDir => {
                                if self.new_project_repo_name.trim().is_empty() {
                                    if let Some(name) =
                                        Path::new(&chosen).file_name().and_then(|n| n.to_str())
                                    {
                                        self.new_project_repo_name = name.to_string();
                                    }
                                }
                                self.new_project_repo_path = chosen;
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(e) => self.set_status(e, true),
                },
                BgEvent::GitHub { key, result } => {
                    self.github_loading.remove(&key);
                    self.github_fetched.insert(key.clone(), Instant::now());
                    self.github.insert(key, result);
                }
                BgEvent::Harnesses(found) => {
                    self.harnesses = Some(found);
                }
                BgEvent::Models { key, result } => {
                    self.models_loading.remove(&key);
                    self.models.insert(key, result);
                }
                BgEvent::RescoreDone { run_id, result } => {
                    need_refresh = true;
                    self.rescoring_runs.remove(&run_id);
                    match result {
                        Ok(count) => self.set_status(
                            trf(
                                "Re-scored run {} ({} scorer(s))",
                                &[&short_id(&run_id), &count],
                            ),
                            false,
                        ),
                        Err(e) => self.set_status(trf("Re-score failed: {}", &[&e]), true),
                    }
                }
                BgEvent::BenchDone { factory, result } => {
                    need_refresh = true;
                    self.bench_running.remove(&factory);
                    match result {
                        Ok(msg) => self.set_status(msg, false),
                        Err(e) => self.set_status(trf("Benchmark failed: {}", &[&e]), true),
                    }
                }
                BgEvent::ImproveDone { factory, result } => {
                    need_refresh = true;
                    self.improve_running.remove(&factory);
                    match result {
                        Ok(msg) => self.set_status(msg, false),
                        Err(e) => self.set_status(trf("Improve failed: {}", &[&e]), true),
                    }
                }
                BgEvent::HeadlessDone { run_id, result } => {
                    need_refresh = true;
                    match result {
                        Ok(msg) => self.set_status(
                            trf(
                                "Headless run {} finished: {}",
                                &[&short_id(&run_id), &tr(&msg)],
                            ),
                            false,
                        ),
                        Err(e) => self.set_status(
                            trf("Headless run {} failed: {}", &[&short_id(&run_id), &e]),
                            true,
                        ),
                    }
                }
                BgEvent::GateResolved { gate_id, result } => {
                    need_refresh = true;
                    match result {
                        Ok(msg) => self.set_status(msg, false),
                        Err(e) => self.set_status(
                            trf("Failed to resolve gate {}: {}", &[&short_id(&gate_id), &e]),
                            true,
                        ),
                    }
                }
            }
        }
        if need_refresh {
            self.refresh_from_db();
        }
    }

    pub fn register_factory(&mut self, raw_path: &str) {
        let trimmed = raw_path.trim();
        if trimmed.is_empty() {
            self.set_status(tr("Factory path cannot be empty"), true);
            return;
        }
        let path = PathBuf::from(trimmed);
        let parsed = match ofs::load_factory(&path) {
            Ok(f) => f,
            Err(errs) => {
                let joined = errs
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; ");
                self.set_status(trf("Invalid factory: {}", &[&joined]), true);
                return;
            }
        };

        let canonical = std::fs::canonicalize(&path).unwrap_or(path);
        let rpc_ok = protocol::call_daemon_blocking(
            &self.cfg.socket_path,
            "factory.register",
            json!({ "path": canonical.to_string_lossy(), "unarchive": true }),
            Some(Duration::from_secs(3)),
        )
        .map(|r| r.ok)
        .unwrap_or(false);

        if !rpc_ok {
            if let Ok(db) = Database::open(&self.db_path()) {
                let _ = db
                    .upsert_factory_with_client(
                        &parsed.name,
                        &canonical.to_string_lossy(),
                        None,
                        parsed.client(),
                    )
                    .and_then(|rec| db.set_factory_archived(&rec.id, false));
            }
        }

        self.loaded_factories
            .insert(parsed.name.clone(), parsed.clone());
        self.selected_factory_name = Some(parsed.name.clone());
        self.new_run_factory = parsed.name.clone();
        self.new_run_repo.clear();
        if let Some(p) = parsed.default_profile() {
            if self.settings.profile(p).is_some() {
                self.new_run_profile = p.to_string();
            }
        }
        self.add_factory_path.clear();
        self.add_factory_open = false;
        self.set_status(trf("Registered factory '{}'", &[&parsed.name]), false);
        self.refresh_from_db();
    }

    pub fn archive_factory(&mut self, factory_name: &str) {
        let rpc_ok = protocol::call_daemon_blocking(
            &self.cfg.socket_path,
            "factory.archive",
            json!({ "factory": factory_name, "archived": true }),
            Some(Duration::from_secs(3)),
        )
        .map(|r| r.ok)
        .unwrap_or(false);

        if !rpc_ok {
            if let Ok(db) = Database::open(&self.db_path()) {
                let _ = db.set_factory_archived(factory_name, true);
            }
        }

        if self.selected_factory_name.as_deref() == Some(factory_name) {
            self.selected_factory_name = None;
        }
        if self.new_run_factory == factory_name {
            self.new_run_factory.clear();
            self.new_run_repo.clear();
        }
        self.loaded_factories.remove(factory_name);
        self.set_status(trf("Archived factory '{}'", &[&factory_name]), false);
        self.refresh_from_db();
    }

    pub fn reload_schedules(&mut self) {
        if let Ok(db) = Database::open(&self.db_path()) {
            self.local_schedules = db.list_local_schedules().unwrap_or_default();
            self.schedule_state = db.list_schedule_state().unwrap_or_default();
        }
    }

    /// Every schedule of the registered projects: factory.yaml first, then the local ones
    /// whose name factory.yaml does not already use.
    pub fn all_schedules(&self) -> Vec<ScheduleRow> {
        let mut rows = Vec::new();
        for f in &self.factories {
            let name = &f.name;
            let (yaml, error) = match self.loaded_factories.get(name) {
                Some(fac) => match fac.schedules() {
                    Ok(specs) => (specs, None),
                    Err(e) => (Vec::new(), Some(e)),
                },
                None => (Vec::new(), self.factory_errors.get(name).cloned()),
            };
            if let Some(e) = error {
                rows.push(ScheduleRow {
                    factory: name.clone(),
                    spec: None,
                    local: false,
                    error: Some(e),
                });
            }
            let local: Vec<ScheduleSpec> = self
                .local_schedules
                .iter()
                .filter(|l| l.factory_name == *name && !yaml.iter().any(|y| y.name == l.name))
                .map(LocalScheduleRecord::spec)
                .collect();
            rows.extend(yaml.into_iter().map(|spec| ScheduleRow {
                factory: name.clone(),
                spec: Some(spec),
                local: false,
                error: None,
            }));
            rows.extend(local.into_iter().map(|spec| ScheduleRow {
                factory: name.clone(),
                spec: Some(spec),
                local: true,
                error: None,
            }));
        }
        rows
    }

    pub fn schedule_state_of(&self, factory: &str, name: &str) -> Option<&ScheduleStateRecord> {
        self.schedule_state
            .iter()
            .find(|s| s.factory_name == factory && s.name == name)
    }

    /// Starts every enabled schedule whose next time since its last check/run has passed. A
    /// schedule missed while the app was closed runs once, and one seen for the first time starts
    /// counting from now.
    pub fn run_due_schedules(&mut self) {
        self.reload_schedules();
        let now_local = chrono::Local::now().naive_local();
        let now_utc = chrono::Utc::now().naive_utc();
        for row in self.all_schedules() {
            let Some(spec) = row.spec.filter(|s| s.enabled) else {
                continue;
            };
            let Ok(cron) = CronExpr::parse(&spec.cron) else {
                continue;
            };
            let key = (row.factory.clone(), spec.name.clone());
            if self
                .schedule_failed_at
                .get(&key)
                .is_some_and(|t| t.elapsed() < SCHEDULE_RETRY_COOLDOWN)
            {
                continue;
            }
            let state = self.schedule_state_of(&row.factory, &spec.name).cloned();
            let now = if spec.utc { now_utc } else { now_local };
            let watermark = state
                .as_ref()
                .and_then(|s| s.checked_at.as_deref().or(s.last_run_at.as_deref()))
                .and_then(|iso| {
                    if spec.utc {
                        utc_time(iso)
                    } else {
                        local_time(iso)
                    }
                });
            let Some(watermark) = watermark else {
                self.record_schedule(&row.factory, &spec.name, None);
                continue;
            };
            let still_running = state
                .and_then(|s| s.last_run_id)
                .and_then(|id| {
                    self.run_by_id(&id)
                        .map(|r| theme::is_live_status(&r.status))
                })
                .unwrap_or(false);
            if !still_running && cron.next_after(&watermark).is_some_and(|next| next <= now) {
                self.launch_schedule(&row.factory, &spec);
            }
        }
    }

    /// Launches a schedule's headless run now, with the factory's own end-of-run steps only.
    pub fn launch_schedule(&mut self, factory: &str, spec: &ScheduleSpec) {
        let saved = (
            self.new_run_blueprint.clone(),
            self.new_run_repo.clone(),
            self.new_run_profile.clone(),
            self.new_run_base.clone(),
            self.new_run_kind.clone(),
            self.new_run_branch.clone(),
            self.new_run_branch_edited,
            self.new_run_end,
            self.new_run_task.clone(),
            self.new_run_open,
            self.selected_run_id.take(),
        );
        self.new_run_blueprint = spec.blueprint.clone().unwrap_or_default();
        self.new_run_repo = spec.repository.clone().unwrap_or_default();
        self.new_run_profile = spec
            .profile
            .clone()
            .unwrap_or_else(|| self.settings.default_profile.clone());
        self.new_run_base.clear();
        self.new_run_kind = "chore".to_string();
        self.new_run_branch.clear();
        self.new_run_branch_edited = false;
        self.new_run_end = RunEndPolicy::default();
        self.launch_new_run(factory, &spec.task, RunMode::Headless);
        let run_id = self.selected_run_id.take();
        (
            self.new_run_blueprint,
            self.new_run_repo,
            self.new_run_profile,
            self.new_run_base,
            self.new_run_kind,
            self.new_run_branch,
            self.new_run_branch_edited,
            self.new_run_end,
            self.new_run_task,
            self.new_run_open,
            self.selected_run_id,
        ) = saved;
        let key = (factory.to_string(), spec.name.clone());
        if let Some(rid) = run_id {
            self.schedule_failed_at.remove(&key);
            self.record_schedule(factory, &spec.name, Some(&rid));
            desktop::notify(
                tr("Scheduled run started").to_string(),
                format!("{} · {}", factory, spec.name),
            );
        } else {
            self.schedule_failed_at.insert(key, Instant::now());
        }
    }

    fn record_schedule(&mut self, factory: &str, name: &str, run_id: Option<&str>) {
        if let Ok(db) = Database::open(&self.db_path()) {
            let _ = db.set_schedule_state(factory, name, &now_iso(), run_id);
            self.schedule_state = db.list_schedule_state().unwrap_or_default();
        }
    }

    /// Saves the schedule draft; a renamed or moved one replaces its previous `(factory, name)`.
    pub fn save_schedule_draft(&mut self) {
        let Some((rec, old_key)) = self.schedule_draft.clone() else {
            return;
        };
        let spec = rec.spec();
        if let Err(e) = CronExpr::parse(&spec.cron) {
            self.set_status(e, true);
            return;
        }
        let Ok(db) = Database::open(&self.db_path()) else {
            return;
        };
        if let Some((old_factory, old_name)) =
            old_key.filter(|(of, on)| *of != rec.factory_name || *on != rec.name)
        {
            let _ = db.delete_local_schedule(&old_factory, &old_name);
            let _ = db.delete_schedule_state(&old_factory, &old_name);
            self.schedule_failed_at.remove(&(old_factory, old_name));
        }
        match db.save_local_schedule(&rec) {
            Ok(()) => {
                self.schedule_draft = None;
                self.set_status(trf("Schedule '{}' saved", &[&rec.name]), false);
            }
            Err(e) => self.set_status(trf("Failed to save schedule: {}", &[&e]), true),
        }
        self.reload_schedules();
    }

    pub fn delete_local_schedule(&mut self, factory: &str, name: &str) {
        if let Ok(db) = Database::open(&self.db_path()) {
            let _ = db.delete_local_schedule(factory, name);
            let _ = db.delete_schedule_state(factory, name);
        }
        self.schedule_failed_at
            .remove(&(factory.to_string(), name.to_string()));
        self.reload_schedules();
    }

    pub fn set_local_schedule_enabled(&mut self, factory: &str, name: &str, enabled: bool) {
        let Some(mut rec) = self
            .local_schedules
            .iter()
            .find(|l| l.factory_name == factory && l.name == name)
            .cloned()
        else {
            return;
        };
        rec.enabled = enabled;
        if let Ok(db) = Database::open(&self.db_path()) {
            let _ = db.save_local_schedule(&rec);
            // Resuming starts counting from now rather than firing runs missed while paused.
            if enabled {
                let _ = db.set_schedule_state(factory, name, &now_iso(), None);
            }
        }
        self.schedule_failed_at
            .remove(&(factory.to_string(), name.to_string()));
        self.reload_schedules();
    }

    /// Moves a local schedule into `x-schedules` of factory.yaml, as text so comments stay.
    pub fn promote_schedule(&mut self, factory: &str, name: &str) {
        let Some(rec) = self
            .local_schedules
            .iter()
            .find(|l| l.factory_name == factory && l.name == name)
            .cloned()
        else {
            return;
        };
        let Some(factory_dir) = self
            .factories
            .iter()
            .find(|f| f.name == factory)
            .map(|f| PathBuf::from(&f.path))
        else {
            return;
        };
        let path = factory_dir.join("factory.yaml");
        let result = (|| -> Result<Factory> {
            let original = std::fs::read_to_string(&path)?;
            let updated = insert_schedule_yaml(&original, &rec.spec())?;
            std::fs::write(&path, &updated)?;
            match ofs::load_factory(&factory_dir) {
                Ok(parsed) => Ok(parsed),
                Err(errs) => {
                    std::fs::write(&path, &original)?;
                    let joined = errs
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("; ");
                    anyhow::bail!("factory.yaml would not validate: {joined}");
                }
            }
        })();
        match result {
            Ok(parsed) => {
                if let Ok(db) = Database::open(&self.db_path()) {
                    let _ = db.delete_local_schedule(factory, name);
                }
                self.factory_mtimes
                    .insert(factory.to_string(), factory_yaml_mtime(&factory_dir));
                self.factory_errors.remove(factory);
                self.loaded_factories.insert(factory.to_string(), parsed);
                self.reload_schedules();
                self.set_status(trf("Schedule '{}' moved to factory.yaml", &[&name]), false);
            }
            Err(e) => self.set_status(trf("Failed to update factory.yaml: {}", &[&e]), true),
        }
    }

    /// Removes ended runs from history, and their worktrees when asked. Live runs are skipped.
    pub fn delete_runs(&mut self, run_ids: &[String], remove_worktrees: bool) {
        let mut deleted = 0usize;
        let mut errors = Vec::new();
        for id in run_ids {
            let Some(run) = self.run_by_id(id).cloned() else {
                continue;
            };
            if theme::is_live_status(&run.status) {
                continue;
            }
            if remove_worktrees {
                if let Some(wt) = run.worktree.as_deref() {
                    if let Err(e) = runner::remove_worktree_dir(Path::new(wt)) {
                        errors.push(e.to_string());
                    }
                }
            }
            let rpc_ok = protocol::call_daemon_blocking(
                &self.cfg.socket_path,
                "run.delete",
                json!({ "run_id": id }),
                Some(Duration::from_secs(3)),
            )
            .map(|r| r.ok)
            .unwrap_or(false);
            let ok = rpc_ok
                || Database::open(&self.db_path())
                    .and_then(|db| db.delete_run(id))
                    .is_ok();
            if ok {
                deleted += 1;
                if self.selected_run_id.as_deref() == Some(id.as_str()) {
                    self.selected_run_id = None;
                }
            }
        }
        self.refresh_from_db();
        match errors.first() {
            Some(e) => {
                self.set_status(trf("Deleted {} run(s); worktree: {}", &[&deleted, e]), true)
            }
            None => self.set_status(trf("Deleted {} run(s)", &[&deleted]), false),
        }
    }

    /// Opens an ended interactive Claude Code run again in a terminal, in the same session and worktree.
    pub fn resume_interactive_run(&mut self, run_id: &str) {
        let Some(run) = self.run_by_id(run_id).cloned() else {
            return;
        };
        let Some(wt) = run.worktree.clone().filter(|w| Path::new(w).is_dir()) else {
            self.set_status(tr("The run's worktree no longer exists"), true);
            return;
        };
        let Some(frec) = self
            .factories
            .iter()
            .find(|f| f.name == run.factory_name)
            .cloned()
        else {
            return;
        };
        let Ok(factory) = ofs::load_factory(Path::new(&frec.path)) else {
            self.set_status(trf("Unknown factory '{}'", &[&run.factory_name]), true);
            return;
        };
        let profile = run
            .profile
            .as_deref()
            .and_then(|p| self.settings.profile(p))
            .cloned()
            .unwrap_or_default();
        let lfactory_bin = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("lfactory"));
        let mut gen_cfg = match runner::generate_run_config(
            &factory,
            &run.id,
            &run.session_id,
            &lfactory_bin,
            &default_cache_dir(),
        ) {
            Ok(cfg) => cfg,
            Err(e) => {
                self.set_status(trf("Failed to generate run config: {}", &[&e]), true);
                return;
            }
        };
        gen_cfg.env = profile.env();
        gen_cfg.model = profile.model();
        let Some(cmd) =
            runner::prepare_resume_command(&factory, &run.session_id, Path::new(&wt), &gen_cfg)
        else {
            self.set_status(tr("Only Claude Code sessions can be resumed"), true);
            return;
        };
        let env = self.pty_env(&gen_cfg, &cmd);
        if let Err(e) = self.terminal_manager.spawn_session(
            run.id.clone(),
            &cmd.program,
            &cmd.args,
            &cmd.cwd,
            &env,
            120,
            36,
        ) {
            self.set_status(trf("Failed to spawn PTY terminal: {}", &[&e]), true);
            return;
        }
        if let Ok(Some(policy)) = factory.run_end_policy() {
            self.run_end
                .insert(run.id.clone(), (policy, gen_cfg.env.clone()));
        }
        let rpc_ok = protocol::call_daemon_blocking(
            &self.cfg.socket_path,
            "run.update",
            json!({ "run_id": run.id, "status": "working", "clear_ended_at": true }),
            Some(Duration::from_secs(3)),
        )
        .map(|r| r.ok)
        .unwrap_or(false);
        if !rpc_ok {
            if let Ok(db) = Database::open(&self.db_path()) {
                let _ = db.update_run(
                    &run.id,
                    RunPatch {
                        status: Some("working".to_string()),
                        clear_ended_at: true,
                        ..Default::default()
                    },
                );
            }
        }
        self.active_terminal_run_id = Some(run.id.clone());
        self.selected_run_id = Some(run.id.clone());
        self.selected_tab = NavTab::Run;
        self.run_hub_tab = RunHubTab::Terminal;
        self.refresh_from_db();
    }

    fn pty_env(
        &self,
        gen_cfg: &runner::GeneratedConfig,
        cmd: &runner::InteractiveCommand,
    ) -> Vec<(String, String)> {
        let mut env = vec![
            (
                "LFACTORY_SOCKET".to_string(),
                self.cfg.socket_path.to_string_lossy().to_string(),
            ),
            (
                "LFACTORY_DATA_DIR".to_string(),
                self.cfg.data_dir.to_string_lossy().to_string(),
            ),
            (
                "LFACTORY_RUNTIME_DIR".to_string(),
                self.cfg.runtime_dir.to_string_lossy().to_string(),
            ),
        ];
        env.extend(gen_cfg.env.iter().cloned());
        env.extend(cmd.env.iter().cloned());
        env
    }

    pub fn launch_new_run(&mut self, factory_name: &str, task: &str, mode: RunMode) {
        let task = task.trim().to_string();
        if task.is_empty() {
            self.set_status(tr("Task prompt cannot be empty"), true);
            return;
        }
        let Some(frec) = self
            .factories
            .iter()
            .find(|f| f.name == factory_name)
            .cloned()
        else {
            self.set_status(trf("Unknown factory '{}'", &[&factory_name]), true);
            return;
        };

        let factory = match ofs::load_factory(Path::new(&frec.path)) {
            Ok(f) => f,
            Err(errs) => {
                let joined = errs
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; ");
                self.set_status(trf("Failed to load factory: {}", &[&joined]), true);
                return;
            }
        };
        self.loaded_factories
            .insert(factory.name.clone(), factory.clone());
        let blueprint = Some(self.new_run_blueprint.clone()).filter(|b| !b.is_empty());
        let factory = match factory.with_blueprint(blueprint.as_deref()) {
            Ok(f) => f,
            Err(e) => {
                self.set_status(e, true);
                return;
            }
        };

        let end_policy = match factory.run_end_policy() {
            Ok(Some(p)) => p,
            Ok(None) => self.new_run_end,
            Err(e) => {
                self.set_status(e, true);
                return;
            }
        };

        let requested_repo = Some(self.new_run_repo.trim()).filter(|s| !s.is_empty());
        let (repo_name, target_repo) = match factory.resolve_repo_path(requested_repo) {
            Ok((name, path)) => (Some(name), path),
            Err(_) => (
                requested_repo.map(str::to_string),
                resolve_target_repo(&factory, Path::new(&frec.path)),
            ),
        };
        let run_id = Uuid::new_v4().to_string();
        let session_id = Uuid::new_v4().to_string();
        let (branch, base) = runner::run_branch_for_repo(
            &factory,
            &target_repo,
            repo_name.as_deref(),
            &task,
            &run_id,
            Some(&self.new_run_base),
            &self.new_run_kind,
            Some(&self.new_run_branch),
        );
        let worktree_dir = self
            .cfg
            .data_dir
            .join("worktrees")
            .join(&factory.name)
            .join(&run_id);

        let wt_info =
            match runner::create_worktree(&target_repo, &worktree_dir, &branch, base.as_deref()) {
                Ok(info) => info,
                Err(e) => {
                    self.set_status(trf("Failed to create worktree: {}", &[&e]), true);
                    return;
                }
            };

        let lfactory_bin = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("lfactory"));
        let cache_root = default_cache_dir();
        let profile = self
            .settings
            .profile(&self.new_run_profile)
            .cloned()
            .unwrap_or_default();
        let profile_name = if profile.name.is_empty() {
            "claude".to_string()
        } else {
            profile.name.clone()
        };
        let mut gen_cfg = match runner::generate_run_config(
            &factory,
            &run_id,
            &session_id,
            &lfactory_bin,
            &cache_root,
        ) {
            Ok(cfg) => cfg,
            Err(e) => {
                self.set_status(trf("Failed to generate run config: {}", &[&e]), true);
                return;
            }
        };
        gen_cfg.env = profile.env();
        gen_cfg.model = profile.model();

        let mode_str = match mode {
            RunMode::InteractivePty => "interactive",
            RunMode::Headless => "headless",
        };

        let rpc_ok = protocol::call_daemon_blocking(
            &self.cfg.socket_path,
            "run.create",
            json!({
                "id": run_id,
                "factory": factory.name,
                "task": task,
                "mode": mode_str,
                "session_id": session_id,
                "blueprint": blueprint,
                "repository": repo_name,
                "base_sha": wt_info.base_sha,
                "profile": (!profile.name.is_empty()).then_some(profile.name.clone()),
                "worktree": wt_info.path.to_string_lossy(),
                "branch": wt_info.branch,
            }),
            Some(Duration::from_secs(3)),
        )
        .map(|r| r.ok)
        .unwrap_or(false);

        if !rpc_ok {
            if let Ok(db) = Database::open(&self.db_path()) {
                let _ = db.create_run(NewRun {
                    id: Some(run_id.clone()),
                    factory_id: frec.id.clone(),
                    task: task.clone(),
                    mode: mode_str.to_string(),
                    session_id: Some(session_id.clone()),
                    worktree: Some(wt_info.path.to_string_lossy().to_string()),
                    branch: Some(wt_info.branch.clone()),
                    blueprint: blueprint.clone(),
                    repository: repo_name.clone(),
                    base_sha: Some(wt_info.base_sha.clone()),
                    profile: (!profile.name.is_empty()).then_some(profile.name.clone()),
                });
            }
        }

        self.selected_run_id = Some(run_id.clone());
        self.new_run_open = false;
        self.new_run_task.clear();
        self.new_run_base.clear();
        self.new_run_branch.clear();
        self.new_run_branch_edited = false;

        match mode {
            RunMode::InteractivePty => {
                let cmd = runner::prepare_interactive_command(
                    &factory,
                    &run_id,
                    &session_id,
                    &task,
                    &wt_info.path,
                    &gen_cfg,
                );
                let env = self.pty_env(&gen_cfg, &cmd);
                self.run_end
                    .insert(run_id.clone(), (end_policy, gen_cfg.env.clone()));
                match self.terminal_manager.spawn_session(
                    run_id.clone(),
                    &cmd.program,
                    &cmd.args,
                    &cmd.cwd,
                    &env,
                    120,
                    36,
                ) {
                    Ok(()) => {
                        self.active_terminal_run_id = Some(run_id.clone());
                        self.selected_tab = NavTab::Run;
                        self.run_hub_tab = RunHubTab::Terminal;
                        self.set_status(
                            trf(
                                "Started interactive PTY run {} ({})",
                                &[&short_id(&run_id), &profile_name],
                            ),
                            false,
                        );
                    }
                    Err(e) => {
                        self.set_status(trf("Failed to spawn PTY terminal: {}", &[&e]), true);
                    }
                }
            }
            RunMode::Headless => {
                let tx = self.bg_tx.clone();
                let socket_path = self.cfg.socket_path.clone();
                let db_path = self.db_path();
                let rid = run_id.clone();
                let base_sha = wt_info.base_sha.clone();
                let wt_path = wt_info.path.clone();
                let wt_branch = wt_info.branch.clone();
                std::thread::spawn(move || {
                    let res = runner::run_headless_with_progress(
                        &factory,
                        &rid,
                        &session_id,
                        &task,
                        &wt_path,
                        &gen_cfg,
                        GatePolicy::Approve,
                        &mut |cost, tokens_in, tokens_out| {
                            let _ = protocol::call_daemon_blocking(
                                &socket_path,
                                "run.update",
                                json!({
                                    "run_id": rid,
                                    "cost_usd": cost,
                                    "tokens_in": tokens_in as i64,
                                    "tokens_out": tokens_out as i64,
                                }),
                                Some(Duration::from_secs(3)),
                            );
                        },
                    );
                    match res {
                        Ok(hr) => {
                            let ended = now_iso();
                            let updated = protocol::call_daemon_blocking(
                                &socket_path,
                                "run.update",
                                json!({
                                    "run_id": rid,
                                    "status": hr.status,
                                    "cost_usd": hr.cost_usd,
                                    "tokens_in": hr.tokens_in as i64,
                                    "tokens_out": hr.tokens_out as i64,
                                    "transcript_path": hr.transcript_path.as_ref().map(|p| p.to_string_lossy().to_string()),
                                    "ended_at": ended,
                                }),
                                Some(Duration::from_secs(3)),
                            )
                            .map(|r| r.ok)
                            .unwrap_or(false);

                            if !updated {
                                if let Ok(db) = Database::open(&db_path) {
                                    let _ = db.update_run(
                                        &rid,
                                        RunPatch {
                                            status: Some(hr.status.clone()),
                                            cost_usd: Some(hr.cost_usd),
                                            tokens_in: Some(hr.tokens_in as i64),
                                            tokens_out: Some(hr.tokens_out as i64),
                                            transcript_path: hr
                                                .transcript_path
                                                .as_ref()
                                                .map(|p| p.to_string_lossy().to_string()),
                                            ended_at: Some(ended),
                                            ..Default::default()
                                        },
                                    );
                                }
                            }

                            if !factory.scorers.is_empty() {
                                let executed_stages: Vec<String> =
                                    hr.stage_events.iter().map(|e| e.stage.clone()).collect();
                                let executed_workers: Vec<String> = factory
                                    .blueprint
                                    .as_ref()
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
                                let ctx = scorers::ScoreContext {
                                    executed_stages: (!executed_stages.is_empty())
                                        .then_some(executed_stages.as_slice()),
                                    executed_workers: (!executed_workers.is_empty())
                                        .then_some(executed_workers.as_slice()),
                                    task_prompt: Some(&task),
                                    success_criteria: None,
                                    respect_sampling: true,
                                    run_id: Some(&rid),
                                };
                                if let Ok(outputs) = scorers::run_applicable_scorers(
                                    &factory,
                                    &wt_path,
                                    &base_sha,
                                    hr.transcript_path.as_deref(),
                                    &gen_cfg.env,
                                    gen_cfg.model.as_deref(),
                                    &ctx,
                                ) {
                                    persist_scores(&socket_path, &db_path, &rid, &outputs);
                                }
                            }

                            if hr.status == "done" {
                                finish_run_now(
                                    &db_path,
                                    &rid,
                                    &wt_path,
                                    &wt_branch,
                                    &task,
                                    &end_policy,
                                    &gen_cfg.env,
                                );
                            }
                            let _ = tx.send(BgEvent::HeadlessDone {
                                run_id: rid,
                                result: Ok(hr.status),
                            });
                        }
                        Err(e) => {
                            let _ = protocol::call_daemon_blocking(
                                &socket_path,
                                "run.update",
                                json!({
                                    "run_id": rid,
                                    "status": "failed",
                                    "ended_at": now_iso(),
                                }),
                                Some(Duration::from_secs(3)),
                            );
                            let _ = tx.send(BgEvent::HeadlessDone {
                                run_id: rid,
                                result: Err(e.to_string()),
                            });
                        }
                    }
                });
                self.set_status(
                    trf(
                        "Started headless run {} in background ({})",
                        &[&short_id(&run_id), &profile_name],
                    ),
                    false,
                );
            }
        }

        self.refresh_from_db();
    }

    pub fn resolve_gate(
        &mut self,
        gate_id: String,
        decision: &'static str,
        feedback: Option<String>,
    ) {
        let socket_path = self.cfg.socket_path.clone();
        let db_path = self.db_path();
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let clean_feedback = feedback.and_then(|s| {
                let t = s.trim().to_string();
                if t.is_empty() {
                    None
                } else {
                    Some(t)
                }
            });
            let rpc = protocol::call_daemon_blocking(
                &socket_path,
                "gate.resolve",
                json!({
                    "gate_id": gate_id,
                    "decision": decision,
                    "feedback": clean_feedback,
                }),
                Some(Duration::from_secs(5)),
            );

            let result = match rpc {
                Ok(resp) if resp.ok => Ok(trf(
                    "Gate {} marked '{}'",
                    &[&short_id(&gate_id), &tr(decision)],
                )),
                Ok(resp) => Err(resp
                    .error
                    .unwrap_or_else(|| "daemon rejected gate.resolve".to_string())),
                Err(_) => match Database::open(&db_path)
                    .and_then(|db| db.resolve_gate(&gate_id, decision, clean_feedback.as_deref()))
                {
                    Ok(_) => Ok(trf(
                        "Gate {} marked '{}' (offline DB)",
                        &[&short_id(&gate_id), &tr(decision)],
                    )),
                    Err(e) => Err(e.to_string()),
                },
            };

            let _ = tx.send(BgEvent::GateResolved { gate_id, result });
        });
    }

    pub fn rescore_run(&mut self, run_id: String) {
        let Some(run) = self.run_by_id(&run_id).cloned() else {
            self.set_status(tr("Run not found"), true);
            return;
        };
        let Some(frec) = self
            .factories
            .iter()
            .find(|f| f.id == run.factory_id || f.name == run.factory_name)
            .cloned()
        else {
            self.set_status(tr("Factory not found for run"), true);
            return;
        };
        let Some(wt_str) = run.worktree.clone() else {
            self.set_status(tr("Run has no worktree on disk to score"), true);
            return;
        };

        self.rescoring_runs.insert(run_id.clone());
        let socket_path = self.cfg.socket_path.clone();
        let db_path = self.db_path();
        let settings = self.settings.clone();
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let res: Result<usize> = (|| {
                let factory = ofs::load_factory(Path::new(&frec.path)).map_err(|errs| {
                    anyhow!(errs
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("; "))
                })?;
                let wt_path = PathBuf::from(&wt_str);
                let transcript = run.transcript_path.as_ref().map(PathBuf::from);
                let base_ref = run.base_sha.clone().unwrap_or_else(|| "HEAD~1".to_string());
                let resolved =
                    settings.resolve_profile(run.profile.as_deref(), factory.default_profile());
                let prof_env = resolved.map(|p| p.env()).unwrap_or_default();
                let prof_model = resolved.and_then(|p| p.model());
                let outputs = scorers::run_all_scorers_with_profile(
                    &factory,
                    &wt_path,
                    &base_ref,
                    transcript.as_deref(),
                    &prof_env,
                    prof_model.as_deref(),
                )?;
                let count = outputs.len();
                persist_scores(&socket_path, &db_path, &run_id, &outputs);
                Ok(count)
            })();
            let _ = tx.send(BgEvent::RescoreDone {
                run_id,
                result: res.map_err(|e| e.to_string()),
            });
        });
    }

    pub fn start_benchmark(
        &mut self,
        factory_name: String,
        suite: String,
        ref_a: String,
        ref_b: String,
    ) {
        if self.bench_running.contains(&factory_name) {
            return;
        }
        let Some(frec) = self
            .factories
            .iter()
            .find(|f| f.name == factory_name)
            .cloned()
        else {
            self.set_status(trf("Unknown factory '{}'", &[&factory_name]), true);
            return;
        };
        let suite = suite.trim().to_string();
        if suite.is_empty() {
            self.set_status(tr("Benchmark suite name cannot be empty"), true);
            return;
        }

        self.bench_running.insert(factory_name.clone());
        let socket_path = self.cfg.socket_path.clone();
        let data_dir = self.cfg.data_dir.clone();
        let db_path = self.db_path();
        let cache_root = default_cache_dir();
        let lfactory_bin = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("lfactory"));
        let settings = self.settings.clone();
        let factory_profile = self
            .loaded_factories
            .get(&factory_name)
            .and_then(|f| f.default_profile())
            .map(str::to_string);
        let tx = self.bg_tx.clone();

        std::thread::spawn(move || {
            let res: Result<String> = (|| {
                let factory_path = PathBuf::from(&frec.path);
                let resolved = settings.resolve_profile(None, factory_profile.as_deref());
                let prof_env = resolved.map(|p| p.env()).unwrap_or_default();
                let prof_model = resolved.and_then(|p| p.model());
                let ref_a_opt = (!ref_a.trim().is_empty()).then_some(ref_a.trim());
                let res_a = bench::run_benchmark_suite_with_profile(
                    &factory_path,
                    &suite,
                    ref_a_opt,
                    &lfactory_bin,
                    &data_dir,
                    &cache_root,
                    &prof_env,
                    prof_model.as_deref(),
                )?;
                persist_bench_suite(&socket_path, &db_path, &res_a);

                let mut summary = trf(
                    "Benchmark '{}' completed for {} ({} task(s))",
                    &[&suite, &res_a.factory_ref, &res_a.tasks.len()],
                );

                if !ref_b.trim().is_empty() {
                    let res_b = bench::run_benchmark_suite_with_profile(
                        &factory_path,
                        &suite,
                        Some(ref_b.trim()),
                        &lfactory_bin,
                        &data_dir,
                        &cache_root,
                        &prof_env,
                        prof_model.as_deref(),
                    )?;
                    persist_bench_suite(&socket_path, &db_path, &res_b);
                    summary.push_str(&trf(" and {}", &[&res_b.factory_ref]));
                }
                Ok(summary)
            })();

            let _ = tx.send(BgEvent::BenchDone {
                factory: factory_name,
                result: res.map_err(|e| e.to_string()),
            });
        });
    }

    pub fn start_improve(&mut self, factory_name: String, suite_opt: Option<String>) {
        if self.improve_running.contains(&factory_name) {
            return;
        }
        let Some(frec) = self
            .factories
            .iter()
            .find(|f| f.name == factory_name)
            .cloned()
        else {
            self.set_status(trf("Unknown factory '{}'", &[&factory_name]), true);
            return;
        };

        // Gather failing / lowest-scoring runs for this factory using OFS `passingScore` when known.
        let loaded_factory = self.loaded_factories.get(&factory_name);
        let mut failing_runs: Vec<(f64, LowScoreRunInput)> = Vec::new();
        let mut all_scored_runs: Vec<(f64, LowScoreRunInput)> = Vec::new();
        for run in self.runs.iter().filter(|r| r.factory_name == factory_name) {
            let run_scores: Vec<ScoreOutput> = self
                .scores
                .iter()
                .filter(|s| s.run_id == run.id)
                .map(|s| ScoreOutput {
                    scorer: s.scorer.clone(),
                    score: s.score,
                    max: s.max,
                    rationale: s.rationale.clone(),
                    violations: serde_json::from_str::<Vec<Violation>>(&s.violations_json)
                        .unwrap_or_default(),
                })
                .collect();
            if run_scores.is_empty() {
                continue;
            }
            let total: f64 = run_scores.iter().map(|s| s.score).sum();
            let max: f64 = run_scores.iter().map(|s| s.max).sum();
            let ratio = if max > 0.0 { total / max } else { 0.0 };
            let has_fail = run_scores.iter().any(|s| {
                let threshold = loaded_factory
                    .and_then(|f| f.scorers.get(&s.scorer))
                    .map(|sc| sc.passing_score)
                    .unwrap_or(0.9);
                s.max > 0.0 && (s.score / s.max) < threshold
            });
            let input = LowScoreRunInput {
                run_id: run.id.clone(),
                task: run.task.clone(),
                transcript_path: run.transcript_path.as_ref().map(PathBuf::from),
                scores: run_scores,
            };
            if has_fail {
                failing_runs.push((ratio, input.clone()));
            }
            all_scored_runs.push((ratio, input));
        }
        let mut chosen = if !failing_runs.is_empty() {
            failing_runs
        } else {
            all_scored_runs
        };
        chosen.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let low_runs: Vec<LowScoreRunInput> = chosen.into_iter().take(5).map(|(_, i)| i).collect();

        self.improve_running.insert(factory_name.clone());
        let socket_path = self.cfg.socket_path.clone();
        let data_dir = self.cfg.data_dir.clone();
        let db_path = self.db_path();
        let cache_root = default_cache_dir();
        let lfactory_bin = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("lfactory"));
        let settings = self.settings.clone();
        let factory_profile = self
            .loaded_factories
            .get(&factory_name)
            .and_then(|f| f.default_profile())
            .map(str::to_string);
        let tx = self.bg_tx.clone();

        std::thread::spawn(move || {
            let res: Result<String> = (|| {
                let resolved = settings.resolve_profile(None, factory_profile.as_deref());
                let prof_env = resolved.map(|p| p.env()).unwrap_or_default();
                let prof_model = resolved.and_then(|p| p.model());
                let proposal = improve::run_improve_with_profile(
                    Path::new(&frec.path),
                    &low_runs,
                    suite_opt.as_deref(),
                    &lfactory_bin,
                    &data_dir,
                    &cache_root,
                    &prof_env,
                    prof_model.as_deref(),
                )?;

                let changed_files_val =
                    serde_json::to_value(&proposal.changed_files).unwrap_or_else(|_| json!([]));
                let task_deltas_val =
                    serde_json::to_value(&proposal.task_deltas).unwrap_or_else(|_| json!([]));

                let rpc_ok = protocol::call_daemon_blocking(
                    &socket_path,
                    "improve.record",
                    json!({
                        "id": proposal.id,
                        "factory_name": proposal.factory_name,
                        "branch": proposal.branch,
                        "base_ref": proposal.base_ref,
                        "summary": proposal.summary,
                        "changed_files": changed_files_val,
                        "score_delta": proposal.score_delta,
                        "max_score": proposal.max_score,
                        "cost_delta_usd": proposal.cost_delta_usd,
                        "task_deltas": task_deltas_val,
                        "diff": proposal.diff,
                    }),
                    Some(Duration::from_secs(3)),
                )
                .map(|r| r.ok)
                .unwrap_or(false);

                if !rpc_ok {
                    if let Ok(db) = Database::open(&db_path) {
                        let _ = db.add_improve_proposal(
                            Some(&proposal.id),
                            &proposal.factory_name,
                            &proposal.branch,
                            &proposal.base_ref,
                            &proposal.summary,
                            &changed_files_val,
                            proposal.score_delta,
                            proposal.max_score,
                            proposal.cost_delta_usd,
                            &task_deltas_val,
                            Some(&proposal.diff),
                        );
                    }
                }

                Ok(trf(
                    "Created improvement proposal branch '{}'",
                    &[&proposal.branch],
                ))
            })();

            let _ = tx.send(BgEvent::ImproveDone {
                factory: factory_name,
                result: res.map_err(|e| e.to_string()),
            });
        });
    }
}

impl eframe::App for LocalFactoryApp {
    // The 1px gaps between panels show the clear color; eframe's default near-black reads as a hard line in light mode.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::bg_base().to_normalized_gamma_f32()
    }

    // eframe skips `ui` while the window is minimized or hidden but still calls `logic`, so
    // everything the menu bar icon depends on must happen here.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.window_focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        self.drain_bg_events();
        if self
            .schedule_checked
            .is_none_or(|t| t.elapsed() >= SCHEDULE_CHECK_INTERVAL)
        {
            self.schedule_checked = Some(Instant::now());
            self.run_due_schedules();
        }
        #[cfg(target_os = "macos")]
        self.sync_menu_bar(ctx);
        if let Ok(mut rid) = self.poll_selected_run.lock() {
            rid.clone_from(&self.selected_run_id);
        }

        // Keep live UI responsive: 50ms when a PTY terminal is active, 300ms otherwise.
        let has_active_pty = !self.terminal_manager.ids().is_empty();
        let terminal_shown = self.selected_tab == NavTab::Terminal
            || (self.selected_tab == NavTab::Run && self.run_hub_tab == RunHubTab::Terminal);
        if has_active_pty && terminal_shown {
            ctx.request_repaint_after(PTY_REPAINT_INTERVAL);
        } else {
            ctx.request_repaint_after(REFRESH_INTERVAL);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        views::render_sidebar(ui, self);
        views::render_top_bar(ui, self);
        views::render_central_panel(ui, self);
        views::render_modals(ctx, self);
        views::render_toast(ctx, self);
        views::window_resize_edges(ctx);
    }
}

/// A schedule as listed in the Scheduler, or a factory whose `x-schedules` does not parse.
#[derive(Debug, Clone)]
pub struct ScheduleRow {
    pub factory: String,
    pub spec: Option<ScheduleSpec>,
    pub local: bool,
    pub error: Option<String>,
}

/// An RFC 3339 time as local wall-clock time, the zone local/`x-schedules` cron expressions are read in.
pub fn local_time(iso: &str) -> Option<chrono::NaiveDateTime> {
    chrono::DateTime::parse_from_rfc3339(iso)
        .ok()
        .map(|t| t.with_timezone(&chrono::Local).naive_local())
}

/// An RFC 3339 time in UTC, the zone OFS `automations/` cron expressions are read in.
pub fn utc_time(iso: &str) -> Option<chrono::NaiveDateTime> {
    chrono::DateTime::parse_from_rfc3339(iso)
        .ok()
        .map(|t| t.with_timezone(&chrono::Utc).naive_utc())
}

/// Adds `x-schedules.<name>` to factory.yaml text: under an existing top-level `x-schedules:`
/// key (including `x-schedules: {}` or with a trailing comment), or as a new block at the end.
fn insert_schedule_yaml(original: &str, spec: &ScheduleSpec) -> Result<String> {
    let mut entry = serde_yaml::Mapping::new();
    entry.insert(spec.name.clone().into(), spec.to_yaml());
    let body = serde_yaml::to_string(&serde_yaml::Value::Mapping(entry))?;
    let indented: String = body.lines().map(|l| format!("  {l}\n")).collect();
    let lines: Vec<&str> = original.lines().collect();
    let key = lines.iter().position(|l| {
        l.strip_prefix("x-schedules:").is_some_and(|rest| {
            let t = rest.trim();
            t.is_empty() || t == "{}" || t.starts_with('#')
        })
    });
    Ok(match key {
        Some(i) => {
            let next_top = lines[i + 1..]
                .iter()
                .position(|l| !l.trim().is_empty() && !l.starts_with(' ') && !l.starts_with('#'))
                .map_or(lines.len(), |p| i + 1 + p);
            let mut end = next_top;
            while end > i + 1
                && (lines[end - 1].trim().is_empty() || lines[end - 1].starts_with('#'))
            {
                end -= 1;
            }
            let mut out = String::new();
            for (idx, l) in lines[..end].iter().enumerate() {
                if idx == i && l.strip_prefix("x-schedules:").unwrap_or_default().trim() == "{}" {
                    out.push_str("x-schedules:\n");
                } else {
                    out.push_str(l);
                    out.push('\n');
                }
            }
            out.push_str(&indented);
            for l in &lines[end..] {
                out.push_str(l);
                out.push('\n');
            }
            out
        }
        None => {
            let mut out = original.trim_end().to_string();
            out.push_str("\n\nx-schedules:\n");
            out.push_str(&indented);
            out
        }
    })
}

/// Runs the end-of-run steps and records what they did as a `finish` event on the run.
fn finish_run_now(
    db_path: &Path,
    run_id: &str,
    worktree: &Path,
    branch: &str,
    task: &str,
    policy: &RunEndPolicy,
    env: &[(String, String)],
) {
    if policy.is_noop() {
        return;
    }
    let payload = match runner::finish_run(worktree, branch, task, policy, env) {
        Ok(done) => json!({ "done": done }),
        Err(e) => json!({ "error": e.to_string() }),
    };
    if let Ok(db) = Database::open(db_path) {
        let _ = db.add_stage_event(run_id, "end", "finish", &payload);
    }
}

/// Copies a template factory folder, except the files that belong to the new project.
fn copy_template(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        if matches!(
            name.to_str(),
            Some("factory.yaml" | "targets.local.yaml" | ".git")
        ) {
            continue;
        }
        let to = dst.join(&name);
        if entry.file_type()?.is_dir() {
            copy_template(&entry.path(), &to)?;
        } else {
            std::fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}

fn expand_home_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            return Some(format!("{home}/{rest}"));
        }
    }
    Some(trimmed.to_string())
}

pub(crate) fn collapse_home_path(path: &str) -> String {
    if let Ok(home) = std::env::var("HOME") {
        if let Some(rest) = path.strip_prefix(&format!("{home}/")) {
            return format!("~/{rest}");
        }
    }
    path.to_string()
}

#[cfg(target_os = "macos")]
fn run_native_folder_picker(title: &str, start: Option<&str>) -> Result<Option<String>, String> {
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let script = match start.filter(|p| Path::new(p).is_dir()) {
        Some(dir) => format!(
            "POSIX path of (choose folder with prompt \"{}\" default location POSIX file \"{}\")",
            esc(title),
            esc(dir)
        ),
        None => format!(
            "POSIX path of (choose folder with prompt \"{}\")",
            esc(title)
        ),
    };
    let out = std::process::Command::new("osascript")
        .args(["-e", &script])
        .output()
        .map_err(|e| format!("osascript error: {e}"))?;
    if out.status.success() {
        let p = String::from_utf8_lossy(&out.stdout)
            .trim()
            .trim_end_matches('/')
            .to_string();
        Ok((!p.is_empty()).then_some(p))
    } else {
        Ok(None)
    }
}

#[cfg(not(target_os = "macos"))]
fn run_native_folder_picker(title: &str, start: Option<&str>) -> Result<Option<String>, String> {
    let start_dir = start
        .filter(|p| Path::new(p).is_dir())
        .map(|p| format!("{}/", p.trim_end_matches('/')));

    // 1. Try zenity (GTK / GNOME / standard Linux desktop)
    let mut zenity = std::process::Command::new("zenity");
    zenity.args(["--file-selection", "--directory", "--title", title]);
    if let Some(ref s) = start_dir {
        zenity.args(["--filename", s]);
    }
    match zenity.output() {
        Ok(out) => {
            if out.status.success() {
                let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
                return Ok((!p.is_empty()).then_some(p));
            }
            return Ok(None);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("zenity error: {e}")),
    }

    // 2. Fallback to kdialog (KDE Plasma)
    let mut kdialog = std::process::Command::new("kdialog");
    kdialog.args([
        "--getexistingdirectory",
        start.unwrap_or("."),
        "--title",
        title,
    ]);
    match kdialog.output() {
        Ok(out) => {
            if out.status.success() {
                let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
                return Ok((!p.is_empty()).then_some(p));
            }
            Ok(None)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(tr("No folder picker found (install zenity or kdialog).").to_string())
        }
        Err(e) => Err(format!("kdialog error: {e}")),
    }
}

fn resolve_target_repo(factory: &Factory, fallback_root: &Path) -> PathBuf {
    if let Some(targets) = &factory.targets {
        for repo in &factory.repositories {
            if let Some(path) = targets.repositories.get(&repo.name) {
                return path.clone();
            }
        }
        if let Some(first_path) = targets.repositories.values().next() {
            return first_path.clone();
        }
    }
    fallback_root.to_path_buf()
}

fn persist_scores(socket_path: &Path, db_path: &Path, run_id: &str, outputs: &[ScoreOutput]) {
    for out in outputs {
        let violations = serde_json::to_value(&out.violations).unwrap_or_else(|_| json!([]));
        let rpc_ok = protocol::call_daemon_blocking(
            socket_path,
            "score.record",
            json!({
                "run_id": run_id,
                "scorer": out.scorer,
                "score": out.score,
                "max": out.max,
                "rationale": out.rationale,
                "violations": violations,
            }),
            Some(Duration::from_secs(3)),
        )
        .map(|r| r.ok)
        .unwrap_or(false);

        if !rpc_ok {
            if let Ok(db) = Database::open(db_path) {
                let _ = db.add_score(
                    run_id,
                    &out.scorer,
                    out.score,
                    out.max,
                    &out.rationale,
                    &violations,
                );
            }
        }
    }
}

fn persist_bench_suite(socket_path: &Path, db_path: &Path, suite_res: &bench::BenchSuiteResult) {
    for task in &suite_res.tasks {
        let scorers_val = serde_json::to_value(&task.scores).unwrap_or_else(|_| json!([]));
        let rpc_ok = protocol::call_daemon_blocking(
            socket_path,
            "bench.record",
            json!({
                "factory_name": suite_res.factory_name,
                "suite": suite_res.suite,
                "task": task.task,
                "factory_ref": task.factory_ref,
                "run_id": task.run_id,
                "status": task.status,
                "score": task.score,
                "max": task.max,
                "cost_usd": task.cost_usd,
                "scorers": scorers_val,
            }),
            Some(Duration::from_secs(3)),
        )
        .map(|r| r.ok)
        .unwrap_or(false);

        if !rpc_ok {
            if let Ok(db) = Database::open(db_path) {
                let _ = db.add_bench_result(
                    &suite_res.factory_name,
                    &suite_res.suite,
                    &task.task,
                    &task.factory_ref,
                    &task.run_id,
                    &task.status,
                    task.score,
                    task.max,
                    task.cost_usd,
                    &scorers_val,
                );
            }
        }
    }
}

/// Return a short 8-char prefix of a UUID or identifier for display.
pub fn short_id(id: &str) -> &str {
    let end = id.len().min(8);
    &id[..end]
}

/// Aggregate the latest score per scorer for a run into `(sum_score, sum_max)`.
pub fn aggregate_run_score(scores: &[&ScoreRecord]) -> Option<(f64, f64)> {
    if scores.is_empty() {
        return None;
    }
    // `list_scores` is ordered by id DESC, so the first entry per scorer is the latest.
    let mut latest: BTreeMap<&str, (f64, f64)> = BTreeMap::new();
    for s in scores {
        latest.entry(s.scorer.as_str()).or_insert((s.score, s.max));
    }
    let total_score: f64 = latest.values().map(|(s, _)| *s).sum();
    let total_max: f64 = latest.values().map(|(_, m)| *m).sum();
    Some((total_score, total_max))
}

/// Order blueprint stages via BFS starting from `blueprint.start`, appending any unreachable stages.
pub fn ordered_blueprint_stages(bp: &BlueprintConfig) -> Vec<&StageConfig> {
    let mut visited: HashSet<&str> = HashSet::new();
    let mut ordered: Vec<&StageConfig> = Vec::with_capacity(bp.stages.len());
    let mut queue: VecDeque<&str> = VecDeque::new();

    if let Some(start) = bp.start.as_deref() {
        queue.push_back(start);
    }

    while let Some(name) = queue.pop_front() {
        if !visited.insert(name) {
            continue;
        }
        if let Some(stage) = bp.stages.get(name) {
            ordered.push(stage);
            for tr in &stage.transitions {
                if tr.stage != "end" && !visited.contains(tr.stage.as_str()) {
                    queue.push_back(tr.stage.as_str());
                }
            }
        }
    }

    for (name, stage) in &bp.stages {
        if visited.insert(name.as_str()) {
            ordered.push(stage);
        }
    }

    ordered
}

#[cfg(test)]
mod tests {
    #[test]
    fn schedule_yaml_goes_under_x_schedules_and_keeps_comments() {
        let spec = ScheduleSpec {
            name: "deps".into(),
            cron: "0 9 * * 1".into(),
            task: "Update deps".into(),
            blueprint: None,
            profile: None,
            repository: None,
            enabled: true,
            utc: false,
        };
        let fresh = insert_schedule_yaml("name: api # main\n", &spec).unwrap();
        assert_eq!(
            fresh,
            "name: api # main\n\nx-schedules:\n  deps:\n    cron: 0 9 * * 1\n    task: Update deps\n"
        );
        let existing =
            "x-schedules:\n  other:\n    cron: '@daily'\n    task: x\n# tail\nname: api\n";
        let merged = insert_schedule_yaml(existing, &spec).unwrap();
        let parsed: serde_yaml::Value = serde_yaml::from_str(&merged).unwrap();
        let specs = ScheduleSpec::list_from_yaml(&parsed["x-schedules"]).unwrap();
        assert_eq!(specs.len(), 2);
        assert!(merged.contains("# tail\nname: api\n"));
        assert_eq!(parsed["name"].as_str(), Some("api"));

        let inline_empty = "name: api\nx-schedules: {}\n";
        let filled = insert_schedule_yaml(inline_empty, &spec).unwrap();
        let parsed_empty: serde_yaml::Value = serde_yaml::from_str(&filled).unwrap();
        assert_eq!(
            ScheduleSpec::list_from_yaml(&parsed_empty["x-schedules"])
                .unwrap()
                .len(),
            1
        );

        let commented = "x-schedules: # recurring\n  other:\n    cron: '@daily'\n    task: x\n";
        let merged_comment = insert_schedule_yaml(commented, &spec).unwrap();
        let parsed_comment: serde_yaml::Value = serde_yaml::from_str(&merged_comment).unwrap();
        assert_eq!(
            ScheduleSpec::list_from_yaml(&parsed_comment["x-schedules"])
                .unwrap()
                .len(),
            2
        );
        assert!(merged_comment.contains("# recurring"));
    }

    use super::*;
    use crate::ofs::{Extensions, Transition};

    #[test]
    fn orders_blueprint_stages_from_start() {
        let mut stages = BTreeMap::new();
        stages.insert(
            "verify".to_string(),
            StageConfig {
                name: "verify".to_string(),
                display_name: None,
                description: None,
                source_file: PathBuf::new(),
                worker: None,
                inputs: None,
                prompt: None,
                prompt_file: None,
                outputs: None,
                gates: BTreeMap::new(),
                transitions: vec![Transition {
                    stage: "end".to_string(),
                    when: None,
                    extensions: Extensions::new(),
                }],
                start: None,
                start_transitions: Vec::new(),
                stages: BTreeMap::new(),
                extensions: Extensions::new(),
            },
        );
        stages.insert(
            "plan".to_string(),
            StageConfig {
                name: "plan".to_string(),
                display_name: None,
                description: None,
                source_file: PathBuf::new(),
                worker: None,
                inputs: None,
                prompt: None,
                prompt_file: None,
                outputs: None,
                gates: BTreeMap::new(),
                transitions: vec![Transition {
                    stage: "implement".to_string(),
                    when: None,
                    extensions: Extensions::new(),
                }],
                start: None,
                start_transitions: Vec::new(),
                stages: BTreeMap::new(),
                extensions: Extensions::new(),
            },
        );
        stages.insert(
            "implement".to_string(),
            StageConfig {
                name: "implement".to_string(),
                display_name: None,
                description: None,
                source_file: PathBuf::new(),
                worker: None,
                inputs: None,
                prompt: None,
                prompt_file: None,
                outputs: None,
                gates: BTreeMap::new(),
                transitions: vec![Transition {
                    stage: "verify".to_string(),
                    when: None,
                    extensions: Extensions::new(),
                }],
                start: None,
                start_transitions: Vec::new(),
                stages: BTreeMap::new(),
                extensions: Extensions::new(),
            },
        );

        let bp = BlueprintConfig {
            worker: None,
            start: Some("plan".to_string()),
            start_transitions: Vec::new(),
            stages,
            extensions: Extensions::new(),
        };

        let names: Vec<&str> = ordered_blueprint_stages(&bp)
            .into_iter()
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(names, vec!["plan", "implement", "verify"]);
    }

    #[test]
    fn aggregates_latest_score_per_scorer() {
        let s1 = ScoreRecord {
            id: 2,
            run_id: "r1".to_string(),
            factory_name: "f".to_string(),
            task: "t".to_string(),
            scorer: "lint".to_string(),
            score: 0.9,
            max: 1.0,
            rationale: String::new(),
            violations_json: "[]".to_string(),
            at: String::new(),
        };
        let s2 = ScoreRecord {
            id: 1,
            run_id: "r1".to_string(),
            factory_name: "f".to_string(),
            task: "t".to_string(),
            scorer: "lint".to_string(),
            score: 0.2,
            max: 1.0,
            rationale: String::new(),
            violations_json: "[]".to_string(),
            at: String::new(),
        };
        let s3 = ScoreRecord {
            id: 3,
            run_id: "r1".to_string(),
            factory_name: "f".to_string(),
            task: "t".to_string(),
            scorer: "tests".to_string(),
            score: 1.0,
            max: 1.0,
            rationale: String::new(),
            violations_json: "[]".to_string(),
            at: String::new(),
        };
        let refs = vec![&s1, &s2, &s3];
        let (sum, max) = aggregate_run_score(&refs).unwrap();
        assert!((sum - 1.9).abs() < 1e-6);
        assert!((max - 2.0).abs() < 1e-6);
    }
}
