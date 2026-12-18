use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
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
use crate::ui::settings::{ForgeAuthMode, ForgeConnection, ForgeKind, Profile, Settings};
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
    NewProjectScanDir,
    DiscoverReposRoot,
    EditRepoPath,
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

#[derive(Debug, Clone)]
pub struct BenchLiveState {
    pub suite: String,
    pub label_a: String,
    pub label_b: Option<String>,
    pub started_at: Instant,
    pub total_runs: usize,
    pub done_runs: usize,
    pub current_side: bench::BenchSide,
    pub current_task_index: usize,
    pub current_task_total: usize,
    pub current_task: String,
    pub current_branch: String,
    pub current_base_sha: Option<String>,
    pub live_cost_usd: f64,
    pub results_a: HashMap<String, bench::BenchTaskResult>,
    pub results_b: HashMap<String, bench::BenchTaskResult>,
    pub cancel: Arc<AtomicBool>,
    pub stopping: bool,
}

#[derive(Debug, Clone)]
pub struct BenchSourceRunSummary {
    pub run_id: String,
    pub title: String,
    pub meta: String,
}

#[derive(Debug, Clone)]
pub struct BenchTaskDraft {
    pub factory_name: String,
    pub suite_slug: String,
    pub creating_new_suite: bool,
    pub new_suite_slug: String,
    pub slug: String,
    pub title: String,
    pub prompt: String,
    pub success_criteria: String,
    pub starting_repo_ref: String,
    pub source_run: Option<BenchSourceRunSummary>,
    pub editing_existing: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersioningTab {
    Issues,
    PullRequests,
    Pipelines,
    Branches,
}

#[derive(Debug, Clone)]
pub struct ForgeConnectDraft {
    pub factory_name: String,
    pub repo_name: Option<String>,
    pub repo_dir: PathBuf,
    pub origin_url: String,
    pub kind: ForgeKind,
    pub host: String,
    pub auth: ForgeAuthMode,
    pub token: String,
    pub config_dir: String,
    pub show_token: bool,
    pub testing: bool,
    pub test_result: Option<Result<String, String>>,
}

#[derive(Debug, Clone)]
pub struct NewPrDraft {
    pub factory_name: String,
    pub repo_name: Option<String>,
    pub repo_dir: PathBuf,
    pub forge: github::Forge,
    pub host: String,
    pub repo_path: String,
    pub source_branch: String,
    pub target_branch: String,
    pub title: String,
    pub body: String,
    pub push_first: bool,
    pub draft: bool,
    pub submitting: bool,
}

#[derive(Debug, Clone)]
pub struct NewIssueDraft {
    pub factory_name: String,
    pub repo_name: Option<String>,
    pub repo_dir: PathBuf,
    pub forge: github::Forge,
    pub host: String,
    pub repo_path: String,
    pub title: String,
    pub body: String,
    pub labels: String,
    pub launch_run_after: bool,
    pub submitting: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoverFilter {
    All,
    Selected,
    Submodules,
}

#[derive(Debug, Clone)]
pub struct DiscoveredRepoDraft {
    pub selected: bool,
    pub repo: runner::DiscoveredRepo,
    pub access: ofs::RepoAccessMode,
}

#[derive(Debug, Clone)]
pub struct DiscoverReposDraft {
    pub factory_name: String,
    pub create_new_project: bool,
    pub new_project_name: String,
    pub root_dir: String,
    pub filter: DiscoverFilter,
    pub auto_deps: bool,
    pub elapsed_ms: u128,
    pub scanning: bool,
    pub items: Vec<DiscoveredRepoDraft>,
}

#[derive(Debug, Clone)]
pub struct EditRepoDraft {
    pub factory_name: String,
    pub original_name: Option<String>,
    pub name: String,
    pub owner: String,
    pub code_forge: String,
    pub local_path: String,
    pub default_branch: String,
    pub default_access: ofs::RepoAccessMode,
    pub depends_on: Vec<String>,
    pub description: String,
}

pub enum BgEvent {
    RescoreDone {
        run_id: String,
        result: Result<usize, String>,
    },
    BenchProgress {
        factory: String,
        progress: bench::BenchProgress,
    },
    BenchDone {
        factory: String,
        suite: String,
        ref_a: Option<String>,
        ref_b: Option<String>,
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
        result: Result<Box<github::Snapshot>, String>,
    },
    ForgeTestDone {
        result: Result<String, String>,
    },
    GitActionDone {
        factory_name: String,
        repo_name: Option<String>,
        result: Result<String, String>,
    },
    PrCreated {
        factory_name: String,
        repo_name: Option<String>,
        result: Result<String, String>,
    },
    IssueCreated {
        factory_name: String,
        repo_name: Option<String>,
        launch_run: bool,
        result: Result<github::Issue, String>,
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
    ReposDiscovered {
        root_dir: String,
        elapsed_ms: u128,
        repos: Vec<runner::DiscoveredRepo>,
    },
    MultiRepoFinished {
        run_id: String,
        result: Result<Vec<String>, String>,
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
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    menu_bar: Option<desktop::MenuBar>,

    // Top bar & modal state
    pub add_factory_open: bool,
    pub add_factory_path: String,
    pub new_project_open: bool,
    pub new_project_name: String,
    pub new_project_dir: String,
    pub new_project_repo_name: String,
    pub new_project_repo_path: String,
    pub new_project_multi_repo: bool,
    pub new_project_scan_dir: String,
    pub new_project_scan_busy: bool,
    pub new_project_scan_ms: u128,
    pub new_project_scan_auto_deps: bool,
    pub new_project_scan_items: Vec<DiscoveredRepoDraft>,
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
    pub versioning_tab: VersioningTab,
    pub forge_connect_modal: Option<ForgeConnectDraft>,
    pub new_pr_modal: Option<NewPrDraft>,
    pub new_issue_modal: Option<NewIssueDraft>,
    pub discover_repos_modal: Option<DiscoverReposDraft>,
    pub edit_repo_modal: Option<EditRepoDraft>,
    pub new_run_repo_modes: BTreeMap<String, ofs::RepoAccessMode>,
    pub new_run_repo_synced_key: String,
    pub versioning_all_repos: bool,
    pub run_hub_selected_repo: HashMap<String, String>,
    pub run_hub_selected_file: HashMap<String, String>,
    pub multi_repo_finish_busy: HashSet<String>,
    pub track_branch_input: String,
    pub git_action_busy: HashSet<String>,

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
    pub bench_enable_b: bool,
    pub bench_profile_a: String,
    pub bench_profile_b: String,
    pub bench_running: HashSet<String>,
    pub bench_live: HashMap<String, BenchLiveState>,
    pub bench_expanded_task: Option<String>,
    pub bench_git_refs: HashMap<String, Vec<String>>,
    pub bench_new_suite_open: bool,
    pub bench_new_suite_slug: String,
    pub bench_new_suite_name: String,
    pub bench_new_suite_desc: String,
    pub bench_task_modal: Option<BenchTaskDraft>,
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
    pub archive_confirm_factory: Option<String>,
    pub archive_confirm_input: String,
    /// Blueprint canvas view rect and dragged node offsets, keyed by `factory/blueprint`.
    /// Kept in memory only.
    pub bp_scene: HashMap<String, egui::Rect>,
    pub bp_node_offsets: HashMap<String, HashMap<String, egui::Vec2>>,

    poll_selected_run: Arc<Mutex<Option<String>>>,
    bg_tx: mpsc::Sender<BgEvent>,
    bg_rx: mpsc::Receiver<BgEvent>,
}

impl LocalFactoryApp {
    fn empty(cfg: AppLaunchConfig) -> Self {
        let (bg_tx, bg_rx) = mpsc::channel();
        Self {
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
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            menu_bar: None,
            add_factory_open: false,
            add_factory_path: String::new(),
            new_project_open: false,
            new_project_name: String::new(),
            new_project_dir: String::new(),
            new_project_repo_name: String::new(),
            new_project_repo_path: String::new(),
            new_project_multi_repo: false,
            new_project_scan_dir: String::new(),
            new_project_scan_busy: false,
            new_project_scan_ms: 0,
            new_project_scan_auto_deps: true,
            new_project_scan_items: Vec::new(),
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
            versioning_tab: VersioningTab::PullRequests,
            forge_connect_modal: None,
            new_pr_modal: None,
            new_issue_modal: None,
            discover_repos_modal: None,
            edit_repo_modal: None,
            new_run_repo_modes: BTreeMap::new(),
            new_run_repo_synced_key: String::new(),
            versioning_all_repos: false,
            run_hub_selected_repo: HashMap::new(),
            run_hub_selected_file: HashMap::new(),
            multi_repo_finish_busy: HashSet::new(),
            track_branch_input: String::new(),
            git_action_busy: HashSet::new(),
            harnesses: None,
            models: HashMap::new(),
            models_loading: HashSet::new(),
            gate_feedback: HashMap::new(),
            bench_suite: String::new(),
            bench_ref_a: "HEAD".to_string(),
            bench_ref_b: String::new(),
            bench_enable_b: true,
            bench_profile_a: String::new(),
            bench_profile_b: String::new(),
            bench_running: HashSet::new(),
            bench_live: HashMap::new(),
            bench_expanded_task: None,
            bench_git_refs: HashMap::new(),
            bench_new_suite_open: false,
            bench_new_suite_slug: String::new(),
            bench_new_suite_name: String::new(),
            bench_new_suite_desc: String::new(),
            bench_task_modal: None,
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
            archive_confirm_factory: None,
            archive_confirm_input: String::new(),
            bp_scene: HashMap::new(),
            bp_node_offsets: HashMap::new(),
            poll_selected_run: Arc::new(Mutex::new(None)),
            bg_tx,
            bg_rx,
        }
    }

    pub fn new(cfg: AppLaunchConfig) -> Self {
        let mut app = Self::empty(cfg);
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
        #[cfg(any(target_os = "macos", target_os = "linux"))]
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

    #[cfg(test)]
    pub fn new_for_test(cfg: AppLaunchConfig) -> Self {
        Self::empty(cfg)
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

    pub fn reload_factory_now(&mut self, factory_name: &str) {
        let path = self
            .factories
            .iter()
            .find(|f| f.name == factory_name)
            .map(|f| PathBuf::from(&f.path));
        if let Some(root) = path {
            match ofs::load_factory(&root) {
                Ok(parsed) => {
                    self.loaded_factories
                        .insert(factory_name.to_string(), parsed);
                    self.factory_errors.remove(factory_name);
                }
                Err(errs) => {
                    let msg = errs
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("; ");
                    self.factory_errors.insert(factory_name.to_string(), msg);
                }
            }
        }
    }

    pub fn bench_refs_for(&mut self, factory_name: &str) -> Vec<String> {
        if let Some(cached) = self.bench_git_refs.get(factory_name) {
            return cached.clone();
        }
        self.refresh_bench_refs(factory_name);
        self.bench_git_refs
            .get(factory_name)
            .cloned()
            .unwrap_or_else(|| vec!["working-tree".to_string(), "HEAD".to_string()])
    }

    pub fn refresh_bench_refs(&mut self, factory_name: &str) {
        let Some(frec) = self.factories.iter().find(|f| f.name == factory_name) else {
            return;
        };
        let refs = bench::list_factory_git_refs(Path::new(&frec.path));
        self.bench_git_refs.insert(factory_name.to_string(), refs);
    }

    /// Unified model/profile/configuration options for A and B benchmark selectors.
    /// Key encoding:
    /// - `""` -> factory default profile/model
    /// - `"profile:<name>"` -> configured agent profile
    /// - `"config:<name>"` -> OFS `suite.yaml -> configurations` variant
    pub fn bench_target_options(
        &self,
        factory: &Factory,
        suite: Option<&ofs::BenchmarkSuite>,
    ) -> Vec<(String, String)> {
        let default_label = factory
            .default_profile()
            .map(|p| trf("Factory default ({})", &[&p]))
            .unwrap_or_else(|| tr("Factory default").to_string());
        let mut opts = vec![(String::new(), default_label)];
        for prof in &self.settings.profiles {
            let key = format!("profile:{}", prof.name);
            let label = if prof.model.trim().is_empty() {
                prof.name.clone()
            } else {
                format!("{} · {}", prof.name, prof.model.trim())
            };
            opts.push((key, label));
        }
        if let Some(s) = suite {
            for cfg in &s.configurations {
                opts.push((
                    format!("config:{}", cfg.name),
                    trf("Config · {}", &[&cfg.name]),
                ));
            }
        }
        opts
    }

    pub fn bench_target_display(&self, factory: &Factory, target_key: &str) -> String {
        if let Some(name) = target_key.strip_prefix("profile:") {
            if let Some(p) = self.settings.profiles.iter().find(|p| p.name == name) {
                return if p.model.trim().is_empty() {
                    p.name.clone()
                } else {
                    format!("{} · {}", p.name, p.model.trim())
                };
            }
            return name.to_string();
        }
        if let Some(name) = target_key.strip_prefix("config:") {
            return trf("Config · {}", &[&name]);
        }
        factory
            .default_profile()
            .and_then(|p| {
                self.settings
                    .profiles
                    .iter()
                    .find(|prof| prof.name == p)
                    .map(|prof| {
                        if prof.model.trim().is_empty() {
                            prof.name.clone()
                        } else {
                            format!("{} · {}", prof.name, prof.model.trim())
                        }
                    })
            })
            .unwrap_or_else(|| tr("Factory default").to_string())
    }

    pub fn open_new_bench_suite(&mut self) {
        self.bench_new_suite_slug.clear();
        self.bench_new_suite_name.clear();
        self.bench_new_suite_desc.clear();
        self.bench_new_suite_open = true;
    }

    pub fn save_new_bench_suite(&mut self, factory_name: &str) {
        let Some(frec) = self
            .factories
            .iter()
            .find(|f| f.name == factory_name)
            .cloned()
        else {
            self.set_status(trf("Unknown factory '{}'", &[&factory_name]), true);
            return;
        };
        let raw_slug = if self.bench_new_suite_slug.trim().is_empty() {
            self.bench_new_suite_name.clone()
        } else {
            self.bench_new_suite_slug.clone()
        };
        let slug = runner::slugify_branch(&raw_slug);
        if raw_slug.trim().is_empty() || slug.is_empty() {
            self.set_status(tr("Benchmark suite name cannot be empty"), true);
            return;
        }
        let name = if self.bench_new_suite_name.trim().is_empty() {
            slug.clone()
        } else {
            self.bench_new_suite_name.trim().to_string()
        };
        let desc = (!self.bench_new_suite_desc.trim().is_empty())
            .then_some(self.bench_new_suite_desc.trim());
        match bench::create_benchmark_suite(Path::new(&frec.path), &slug, &name, desc) {
            Ok(_) => {
                self.bench_new_suite_open = false;
                self.reload_factory_now(factory_name);
                self.bench_suite = slug.clone();
                self.bench_compare_suite = slug.clone();
                self.set_status(trf("Created benchmark suite '{}'", &[&slug]), false);
            }
            Err(e) => self.set_status(e.to_string(), true),
        }
    }

    pub fn open_new_bench_task(&mut self, factory_name: &str, suite_slug: &str) {
        let sref = self
            .load_factory_on_demand(factory_name)
            .and_then(|f| bench::build_starting_repo_ref(f, None, None))
            .unwrap_or_default();
        self.bench_task_modal = Some(BenchTaskDraft {
            factory_name: factory_name.to_string(),
            suite_slug: suite_slug.to_string(),
            creating_new_suite: suite_slug.is_empty(),
            new_suite_slug: String::new(),
            slug: String::new(),
            title: String::new(),
            prompt: String::new(),
            success_criteria: String::new(),
            starting_repo_ref: sref,
            source_run: None,
            editing_existing: false,
        });
    }

    pub fn open_edit_bench_task(
        &mut self,
        factory_name: &str,
        suite_slug: &str,
        task: &ofs::BenchmarkTask,
    ) {
        let sref = task
            .starting_repo_refs
            .first()
            .map(|r| match r {
                ofs::StartingRepoRef::Shorthand(s) => s.clone(),
                ofs::StartingRepoRef::Object {
                    code_forge,
                    owner,
                    repo,
                    git_ref,
                } => format!("{code_forge}:{owner}/{repo}@{git_ref}"),
            })
            .unwrap_or_default();
        self.bench_task_modal = Some(BenchTaskDraft {
            factory_name: factory_name.to_string(),
            suite_slug: suite_slug.to_string(),
            creating_new_suite: false,
            new_suite_slug: String::new(),
            slug: task.slug.clone(),
            title: task.title.clone(),
            prompt: task.prompt.clone(),
            success_criteria: task.success_criteria.clone(),
            starting_repo_ref: sref,
            source_run: None,
            editing_existing: true,
        });
    }

    pub fn open_promote_run_to_benchmark(&mut self, run: &RunRecord) {
        let factory = self.load_factory_on_demand(&run.factory_name).cloned();
        let existing_suites: Vec<String> = factory
            .as_ref()
            .map(|f| f.benchmarks.keys().cloned().collect())
            .unwrap_or_default();
        let suite_slug = existing_suites.first().cloned().unwrap_or_default();
        let creating_new_suite = suite_slug.is_empty();
        let sref = factory
            .as_ref()
            .and_then(|f| {
                bench::build_starting_repo_ref(
                    f,
                    run.repository.as_deref(),
                    run.base_sha.as_deref(),
                )
            })
            .unwrap_or_default();

        let first_line = run.task.lines().next().unwrap_or(&run.task).trim();
        let slug_src = run
            .branch
            .as_deref()
            .and_then(|b| b.rsplit('/').next())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(first_line);
        let slug = runner::slugify_branch(slug_src);
        let title: String = first_line.chars().take(80).collect();

        let mut meta_parts = vec![
            tr(&run.status).to_string(),
            theme::time_ago(&run.started_at),
        ];
        if let Some((s, m)) = self.latest_score_for_run(&run.id) {
            if m > 0.0 {
                meta_parts.push(trf("score {:.0}%", &[&(s / m * 100.0)]));
            }
        }
        meta_parts.push(theme::format_run_cost(run));
        if let Some(p) = &run.profile {
            meta_parts.push(p.clone());
        }

        self.bench_task_modal = Some(BenchTaskDraft {
            factory_name: run.factory_name.clone(),
            suite_slug,
            creating_new_suite,
            new_suite_slug: if creating_new_suite {
                "regression".to_string()
            } else {
                String::new()
            },
            slug,
            title: title.clone(),
            prompt: run.task.clone(),
            success_criteria: tr(
                "All tests and linters pass without regressions and the requested behavior is implemented cleanly.",
            )
            .to_string(),
            starting_repo_ref: sref,
            source_run: Some(BenchSourceRunSummary {
                run_id: run.id.clone(),
                title: format!("{} · {}", run.factory_name, title),
                meta: meta_parts.join(" · "),
            }),
            editing_existing: false,
        });
    }

    pub fn save_bench_task(&mut self) {
        let Some(draft) = self.bench_task_modal.clone() else {
            return;
        };
        let Some(frec) = self
            .factories
            .iter()
            .find(|f| f.name == draft.factory_name)
            .cloned()
        else {
            self.set_status(trf("Unknown factory '{}'", &[&draft.factory_name]), true);
            return;
        };
        let suite_slug = if draft.creating_new_suite {
            runner::slugify_branch(&draft.new_suite_slug)
        } else {
            draft.suite_slug.trim().to_string()
        };
        if suite_slug.is_empty()
            || (draft.creating_new_suite && draft.new_suite_slug.trim().is_empty())
        {
            self.set_status(tr("Benchmark suite name cannot be empty"), true);
            return;
        }
        let task_slug = runner::slugify_branch(&draft.slug);
        if draft.slug.trim().is_empty() || task_slug.is_empty() {
            self.set_status(tr("Task slug cannot be empty"), true);
            return;
        }
        let title = if draft.title.trim().is_empty() {
            draft
                .prompt
                .lines()
                .next()
                .unwrap_or(&task_slug)
                .trim()
                .chars()
                .take(80)
                .collect::<String>()
        } else {
            draft.title.trim().to_string()
        };
        let sref =
            (!draft.starting_repo_ref.trim().is_empty()).then_some(draft.starting_repo_ref.trim());
        match bench::upsert_benchmark_task(
            Path::new(&frec.path),
            &suite_slug,
            &bench::NewBenchmarkTask {
                slug: &task_slug,
                title: &title,
                prompt: &draft.prompt,
                success_criteria: &draft.success_criteria,
                starting_repo_ref: sref,
            },
        ) {
            Ok(_) => {
                self.bench_task_modal = None;
                self.reload_factory_now(&draft.factory_name);
                self.selected_factory_name = Some(draft.factory_name.clone());
                self.bench_suite = suite_slug.clone();
                self.bench_compare_suite = suite_slug.clone();
                self.set_status(
                    trf(
                        "Saved benchmark task '{}' in suite '{}'",
                        &[&task_slug, &suite_slug],
                    ),
                    false,
                );
            }
            Err(e) => self.set_status(e.to_string(), true),
        }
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
        self.new_project_multi_repo = false;
        self.new_project_scan_dir.clear();
        self.new_project_scan_busy = false;
        self.new_project_scan_ms = 0;
        self.new_project_scan_auto_deps = true;
        self.new_project_scan_items.clear();
        self.new_project_profile = self.settings.default_profile.clone();
        self.new_project_template.clear();
        self.new_project_group.clear();
        self.new_project_open = true;
    }

    /// Run a background recursive scan for the New Project modal's multi-repo folder.
    pub fn scan_new_project_repos(&mut self) {
        let root_str = self.new_project_scan_dir.trim().to_string();
        if root_str.is_empty() {
            return;
        }
        self.new_project_scan_busy = true;
        let expanded = expand_home_path(&root_str)
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(&root_str));
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let repos = runner::discover_git_repos(&expanded, 4);
            let elapsed_ms = t0.elapsed().as_millis();
            let _ = tx.send(BgEvent::ReposDiscovered {
                root_dir: root_str,
                elapsed_ms,
                repos,
            });
        });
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

        if let Err(msg) = self.prepare_new_project_dir(&slug, &target_dir) {
            self.set_status(msg, true);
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

        // The template is copied rather than referenced with x-extends: a reference breaks as soon as
        // either folder is moved or renamed in the Finder. Without a custom template, the one bundled
        // with the app is used, so new projects follow the app version.
        let copied = match &template {
            Some(dir) => copy_template(dir, &target_dir)
                .and_then(|()| Ok(std::fs::read_to_string(dir.join("factory.yaml"))?)),
            None => write_base_template(&target_dir).map(|()| BASE_TEMPLATE[0].1.to_string()),
        }
        .and_then(|raw| {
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
        let yaml = match copied {
            Ok(yaml) => yaml,
            Err(e) => {
                self.set_status(trf("Cannot copy template: {}", &[&e]), true);
                return;
            }
        };

        let multi_entries: Option<Vec<ofs::RepoEntryInput>> = if self.new_project_multi_repo {
            let entries = build_discovered_repo_entries(
                &self.new_project_scan_items,
                self.new_project_scan_auto_deps,
            );
            if entries.is_empty() {
                self.set_status(tr("Select at least one repository to import"), true);
                return;
            }
            Some(entries)
        } else {
            None
        };

        let _ = std::fs::write(target_dir.join(".gitignore"), "targets.local.yaml\n");
        if let Some(entries) = &multi_entries {
            if let Err(e) = std::fs::write(target_dir.join("factory.yaml"), yaml) {
                self.set_status(trf("Cannot write factory.yaml: {}", &[&e]), true);
                return;
            }
            if let Err(e) = ofs::save_factory_repositories(&target_dir, entries) {
                self.set_status(e, true);
                return;
            }
            self.new_project_open = false;
            self.register_factory(&target_dir.to_string_lossy());
            self.selected_factory_name = Some(slug.clone());
            self.loaded_factories.remove(&slug);
            self.load_factory_on_demand(&slug);
            self.selected_tab = NavTab::Projects;
            self.set_status(
                trf(
                    "Created project '{}' with {} repository(ies)",
                    &[&slug, &entries.len()],
                ),
                false,
            );
            return;
        }

        if let Err(e) = std::fs::write(target_dir.join("factory.yaml"), yaml) {
            self.set_status(trf("Cannot write factory.yaml: {}", &[&e]), true);
            return;
        }
        if let (Some(rname), Some(rpath)) = (&repo_name, &repo_path) {
            let _ = std::fs::write(
                target_dir.join("targets.local.yaml"),
                format!("repositories:\n  {rname}: {rpath}\n"),
            );
        }

        self.new_project_open = false;
        self.register_factory(&target_dir.to_string_lossy());
        self.selected_factory_name = Some(slug.clone());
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

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn sync_menu_bar(&mut self, ctx: &egui::Context) {
        let (live, pending, text) = self.activity();
        let Some(bar) = self.menu_bar.as_mut() else {
            return;
        };
        bar.update(live, pending, &text);
        if live > 0 {
            let interval = if cfg!(target_os = "macos") {
                Duration::from_millis(100)
            } else {
                Duration::from_millis(200)
            };
            ctx.request_repaint_after(interval);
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
                let local_host = runner::origin_remote_url(&repo)
                    .and_then(|u| runner::parse_remote_host_and_path(&u))
                    .map(|(h, _)| h)
                    .unwrap_or_default();
                let conn = settings.forge_connection_for_host(&local_host);
                github::fetch_full(
                    &repo,
                    &github::tracked_branches(&factory),
                    &factory.code_forges,
                    conn,
                    &gh_env,
                )
            })();
            let _ = tx.send(BgEvent::GitHub {
                key,
                result: result.map(Box::new).map_err(|e| e.to_string()),
            });
        });
    }

    pub fn open_forge_connect(
        &mut self,
        factory_name: &str,
        repo_name: Option<&str>,
        snap: Option<&github::Snapshot>,
    ) {
        let Some(frec) = self
            .factories
            .iter()
            .find(|f| f.name == factory_name)
            .cloned()
        else {
            return;
        };
        let factory = self.load_factory_on_demand(factory_name).cloned();
        let repo_dir = snap
            .map(|s| s.local.repo_dir.clone())
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| {
                factory
                    .as_ref()
                    .and_then(|f| f.resolve_repo_path(repo_name).ok().map(|(_, p)| p))
                    .unwrap_or_else(|| PathBuf::from(&frec.path))
            });
        let local = snap
            .map(|s| s.local.clone())
            .unwrap_or_else(|| github::inspect_local_git(&repo_dir));
        let gh_env = self
            .settings
            .resolve_profile(None, factory.as_ref().and_then(|f| f.default_profile()))
            .map(|p| p.gh_env())
            .unwrap_or_default();
        let existing = self
            .settings
            .forge_connection_for_host(&local.host)
            .cloned();
        let detected_kind = match existing.as_ref().map(|c| c.kind) {
            Some(k) => k,
            None => {
                let forges = factory
                    .as_ref()
                    .map(|f| f.code_forges.as_slice())
                    .unwrap_or(&[]);
                match runner::detect_forge_with_hints(&repo_dir, forges, &gh_env) {
                    github::Forge::GitLab => ForgeKind::GitLab,
                    github::Forge::GitHub => ForgeKind::GitHub,
                }
            }
        };
        let host = existing
            .as_ref()
            .map(|c| c.host.clone())
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| {
                if !local.host.is_empty() {
                    local.host.clone()
                } else {
                    match detected_kind {
                        ForgeKind::GitLab => "gitlab.com".to_string(),
                        ForgeKind::GitHub => "github.com".to_string(),
                    }
                }
            });
        let default_auth = if detected_kind == ForgeKind::GitLab
            && runner::is_glab_configured_host(&host, &gh_env)
        {
            ForgeAuthMode::Cli
        } else {
            ForgeAuthMode::ApiToken
        };
        self.forge_connect_modal = Some(ForgeConnectDraft {
            factory_name: factory_name.to_string(),
            repo_name: repo_name.map(str::to_string),
            repo_dir,
            origin_url: local.origin_url,
            kind: detected_kind,
            host,
            auth: existing.as_ref().map(|c| c.auth).unwrap_or(default_auth),
            token: existing
                .as_ref()
                .map(|c| c.token.clone())
                .unwrap_or_default(),
            config_dir: existing
                .as_ref()
                .map(|c| c.config_dir.clone())
                .unwrap_or_default(),
            show_token: false,
            testing: false,
            test_result: None,
        });
    }

    pub fn test_forge_connection(&mut self) {
        let Some(draft) = self.forge_connect_modal.as_mut() else {
            return;
        };
        if draft.testing {
            return;
        }
        draft.testing = true;
        draft.test_result = None;
        let conn = ForgeConnection {
            host: draft.host.clone(),
            kind: draft.kind,
            auth: draft.auth,
            token: draft.token.clone(),
            config_dir: draft.config_dir.clone(),
        };
        let repo_dir = draft.repo_dir.clone();
        let factory_profile = self
            .loaded_factories
            .get(&draft.factory_name)
            .and_then(|f| f.default_profile())
            .map(str::to_string);
        let gh_env = self
            .settings
            .resolve_profile(None, factory_profile.as_deref())
            .map(|p| p.gh_env())
            .unwrap_or_default();
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let res = github::test_connection(&conn, &repo_dir, &gh_env).map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::ForgeTestDone { result: res });
        });
    }

    pub fn save_forge_connection(&mut self) {
        let Some(draft) = self.forge_connect_modal.take() else {
            return;
        };
        let host = ForgeConnection::normalized_host(&draft.host);
        if host.is_empty() {
            self.set_status(tr("Host cannot be empty"), true);
            self.forge_connect_modal = Some(draft);
            return;
        }
        let conn = ForgeConnection {
            host: host.clone(),
            kind: draft.kind,
            auth: draft.auth,
            token: draft.token.trim().to_string(),
            config_dir: draft.config_dir.trim().to_string(),
        };
        self.settings.upsert_forge_connection(conn);
        if let Err(e) = self.settings.save(&self.cfg.data_dir) {
            self.set_status(trf("Could not save settings: {}", &[&e]), true);
            return;
        }
        self.set_status(trf("Saved forge connection for {}", &[&host]), false);
        self.refresh_github(&draft.factory_name, draft.repo_name.as_deref());
    }

    pub fn open_new_pr_modal(
        &mut self,
        factory_name: &str,
        repo_name: Option<&str>,
        snap: &github::Snapshot,
        source_branch: Option<&str>,
        push_first: bool,
    ) {
        let target = if !snap.local.default_branch.is_empty() {
            snap.local.default_branch.clone()
        } else {
            "main".to_string()
        };
        let chosen_branch = source_branch
            .map(str::to_string)
            .or_else(|| {
                snap.local
                    .branches
                    .iter()
                    .find(|b| b.name != target && (!b.has_upstream || b.ahead > 0))
                    .or_else(|| snap.local.branches.iter().find(|b| b.name != target))
                    .map(|b| b.name.clone())
            })
            .unwrap_or_else(|| snap.local.current_branch.clone());

        let branch_info = snap.local.branches.iter().find(|b| b.name == chosen_branch);
        let default_title = branch_info
            .map(|b| b.message.clone())
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| chosen_branch.clone());
        let need_push = push_first || branch_info.is_some_and(|b| !b.has_upstream || b.ahead > 0);

        self.new_pr_modal = Some(NewPrDraft {
            factory_name: factory_name.to_string(),
            repo_name: repo_name.map(str::to_string),
            repo_dir: snap.local.repo_dir.clone(),
            forge: snap.forge,
            host: snap.host.clone(),
            repo_path: snap.repo.clone(),
            source_branch: chosen_branch,
            target_branch: target,
            title: default_title,
            body: String::new(),
            push_first: need_push,
            draft: false,
            submitting: false,
        });
    }

    pub fn submit_new_pr(&mut self) {
        let Some(draft) = self.new_pr_modal.as_mut() else {
            return;
        };
        if draft.submitting {
            return;
        }
        draft.submitting = true;
        let d = draft.clone();
        let factory = self.loaded_factories.get(&d.factory_name).cloned();
        let code_forges = factory
            .as_ref()
            .map(|f| f.code_forges.clone())
            .unwrap_or_default();
        let gh_env = self
            .settings
            .resolve_profile(None, factory.as_ref().and_then(|f| f.default_profile()))
            .map(|p| p.gh_env())
            .unwrap_or_default();
        let conn = self.settings.forge_connection_for_host(&d.host).cloned();
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let res = github::create_pull_request(
                &d.repo_dir,
                &code_forges,
                conn.as_ref(),
                &gh_env,
                &d.source_branch,
                &d.target_branch,
                &d.title,
                &d.body,
                d.draft,
                d.push_first,
            )
            .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::PrCreated {
                factory_name: d.factory_name,
                repo_name: d.repo_name,
                result: res,
            });
        });
    }

    pub fn open_new_issue_modal(
        &mut self,
        factory_name: &str,
        repo_name: Option<&str>,
        snap: &github::Snapshot,
    ) {
        self.new_issue_modal = Some(NewIssueDraft {
            factory_name: factory_name.to_string(),
            repo_name: repo_name.map(str::to_string),
            repo_dir: snap.local.repo_dir.clone(),
            forge: snap.forge,
            host: snap.host.clone(),
            repo_path: snap.repo.clone(),
            title: String::new(),
            body: String::new(),
            labels: String::new(),
            launch_run_after: true,
            submitting: false,
        });
    }

    pub fn submit_new_issue(&mut self) {
        let Some(draft) = self.new_issue_modal.as_mut() else {
            return;
        };
        if draft.submitting {
            return;
        }
        draft.submitting = true;
        let d = draft.clone();
        let labels: Vec<String> = d
            .labels
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let factory = self.loaded_factories.get(&d.factory_name).cloned();
        let code_forges = factory
            .as_ref()
            .map(|f| f.code_forges.clone())
            .unwrap_or_default();
        let gh_env = self
            .settings
            .resolve_profile(None, factory.as_ref().and_then(|f| f.default_profile()))
            .map(|p| p.gh_env())
            .unwrap_or_default();
        let conn = self.settings.forge_connection_for_host(&d.host).cloned();
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let res = github::create_issue(
                &d.repo_dir,
                &code_forges,
                conn.as_ref(),
                &gh_env,
                &d.title,
                &d.body,
                &labels,
            )
            .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::IssueCreated {
                factory_name: d.factory_name,
                repo_name: d.repo_name,
                launch_run: d.launch_run_after,
                result: res,
            });
        });
    }

    pub fn push_local_branch(
        &mut self,
        factory_name: String,
        repo_name: Option<String>,
        repo_dir: PathBuf,
        branch: String,
    ) {
        let busy_key = format!("push:{branch}");
        if !self.git_action_busy.insert(busy_key) {
            return;
        }
        let factory_profile = self
            .loaded_factories
            .get(&factory_name)
            .and_then(|f| f.default_profile())
            .map(str::to_string);
        let gh_env = self
            .settings
            .resolve_profile(None, factory_profile.as_deref())
            .map(|p| p.gh_env())
            .unwrap_or_default();
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let res = github::push_branch(&repo_dir, &branch, &gh_env).map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::GitActionDone {
                factory_name,
                repo_name,
                result: res,
            });
        });
    }

    pub fn cleanup_local_worktree(
        &mut self,
        factory_name: String,
        repo_name: Option<String>,
        repo_dir: PathBuf,
        worktree: PathBuf,
    ) {
        let busy_key = format!("wt:{}", worktree.display());
        if !self.git_action_busy.insert(busy_key) {
            return;
        }
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let res = github::cleanup_worktree(&repo_dir, &worktree).map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::GitActionDone {
                factory_name,
                repo_name,
                result: res,
            });
        });
    }

    pub fn add_tracked_branch_for(&mut self, factory_name: &str, branch: &str) {
        let Some(frec) = self
            .factories
            .iter()
            .find(|f| f.name == factory_name)
            .cloned()
        else {
            return;
        };
        match github::add_tracked_branch(Path::new(&frec.path), branch) {
            Ok(()) => {
                self.track_branch_input.clear();
                self.reload_factory_now(factory_name);
                let repo = self.github_repo.get(factory_name).cloned();
                self.refresh_github(factory_name, repo.as_deref());
                self.set_status(trf("Now tracking branch '{}'", &[&branch.trim()]), false);
            }
            Err(e) => self.set_status(e.to_string(), true),
        }
    }

    /// Pre-fill the New Run dialog from a GitHub/GitLab issue, enabling commit + push + PR/MR with `Closes #<id>`.
    pub fn open_new_run_from_issue(
        &mut self,
        factory_name: &str,
        repo_name: Option<&str>,
        issue: &github::Issue,
    ) {
        let is_bug = issue
            .labels
            .iter()
            .any(|l| l.eq_ignore_ascii_case("bug") || l.eq_ignore_ascii_case("fix"));
        let is_chore = issue
            .labels
            .iter()
            .any(|l| l.eq_ignore_ascii_case("chore") || l.eq_ignore_ascii_case("deps"));
        let kind = if is_bug {
            "fix"
        } else if is_chore {
            "chore"
        } else {
            "feat"
        };
        let slug = runner::slugify_branch(&issue.title);
        let branch_suffix = if issue.number > 0 {
            format!("{}-{slug}", issue.number)
        } else {
            slug
        };
        let mut prompt = if issue.number > 0 {
            format!("Resolve issue #{}: {}", issue.number, issue.title)
        } else {
            issue.title.clone()
        };
        if !issue.body.trim().is_empty() {
            prompt.push_str("\n\n");
            prompt.push_str(issue.body.trim());
        }
        if issue.number > 0 {
            prompt.push_str(&format!("\n\nCloses #{}", issue.number));
        }

        self.new_run_factory = factory_name.to_string();
        self.new_run_repo = repo_name.unwrap_or_default().to_string();
        self.new_run_task = prompt;
        self.new_run_kind = kind.to_string();
        self.new_run_branch = branch_suffix;
        self.new_run_branch_edited = true;
        self.new_run_mode = RunMode::Headless;
        self.new_run_end = RunEndPolicy {
            commit: true,
            push: true,
            pr: true,
            cleanup: crate::ofs::WorktreeCleanup::Keep,
        };
        if let Some(p) = self
            .get_loaded_factory(factory_name)
            .and_then(|f| f.default_profile())
            .map(str::to_string)
        {
            if self.settings.profile(&p).is_some() {
                self.new_run_profile = p;
            }
        }
        self.new_run_open = true;
    }

    /// Pre-fill the New Run dialog to fix failing CI or review feedback on an open PR/MR.
    pub fn open_new_run_for_pr_fix(
        &mut self,
        factory_name: &str,
        repo_name: Option<&str>,
        pr: &github::PullRequest,
    ) {
        let prompt = format!(
            "Fix CI failures and review feedback on {} ({}): {}\n\nInvestigate failing checks/tests on branch '{}' and push a clean fix.",
            if pr.url.contains("merge_requests") {
                format!("MR !{}", pr.number)
            } else {
                format!("PR #{}", pr.number)
            },
            pr.head,
            pr.title,
            pr.head
        );
        self.new_run_factory = factory_name.to_string();
        self.new_run_repo = repo_name.unwrap_or_default().to_string();
        self.new_run_task = prompt;
        self.new_run_kind = "fix".to_string();
        self.new_run_branch = format!("pr-{}-fix", pr.number);
        self.new_run_branch_edited = true;
        self.new_run_base = pr.head.clone();
        self.new_run_end = RunEndPolicy {
            commit: true,
            push: true,
            pr: false,
            cleanup: crate::ofs::WorktreeCleanup::Keep,
        };
        self.new_run_open = true;
    }

    /// Pre-fill the New Run dialog to investigate and fix a failed CI pipeline / workflow run.
    pub fn open_new_run_for_pipeline_fix(
        &mut self,
        factory_name: &str,
        repo_name: Option<&str>,
        pipeline: &github::PipelineRun,
    ) {
        let prompt = format!(
            "Fix failing CI {} on '{}' (commit {}): {}\n\nInspect the CI failure, reproduce and fix it locally, and verify all checks pass.",
            pipeline.name, pipeline.ref_name, pipeline.sha, pipeline.url
        );
        self.new_run_factory = factory_name.to_string();
        self.new_run_repo = repo_name.unwrap_or_default().to_string();
        self.new_run_task = prompt;
        self.new_run_kind = "fix".to_string();
        self.new_run_branch = format!("ci-{}-fix", pipeline.iid.unwrap_or(pipeline.id));
        self.new_run_branch_edited = true;
        if !pipeline.ref_name.starts_with("refs/") {
            self.new_run_base = pipeline.ref_name.clone();
        }
        self.new_run_end = RunEndPolicy {
            commit: true,
            push: true,
            pr: true,
            cleanup: crate::ofs::WorktreeCleanup::Keep,
        };
        self.new_run_open = true;
    }

    /// Open the recursive git repository discovery modal for `factory_name`.
    pub fn open_discover_repos_modal(&mut self, factory_name: &str) {
        let initial_dir = self
            .load_factory_on_demand(factory_name)
            .and_then(|f| f.resolve_repo_path(None).ok().map(|(_, p)| p))
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .or_else(|| {
                self.factories
                    .iter()
                    .find(|f| f.name == factory_name)
                    .map(|f| PathBuf::from(&f.path))
            })
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();

        let suggested_name = Path::new(&initial_dir)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();

        self.discover_repos_modal = Some(DiscoverReposDraft {
            factory_name: factory_name.to_string(),
            create_new_project: false,
            new_project_name: suggested_name,
            root_dir: initial_dir,
            filter: DiscoverFilter::All,
            auto_deps: true,
            elapsed_ms: 0,
            scanning: false,
            items: Vec::new(),
        });
        self.scan_discover_repos();
    }

    /// Run a background recursive scan of `discover_repos_modal.root_dir`.
    pub fn scan_discover_repos(&mut self) {
        let Some(draft) = self.discover_repos_modal.as_mut() else {
            return;
        };
        let root_str = draft.root_dir.trim().to_string();
        if root_str.is_empty() {
            return;
        }
        draft.scanning = true;
        let expanded = expand_home_path(&root_str)
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(&root_str));
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let repos = runner::discover_git_repos(&expanded, 4);
            let elapsed_ms = t0.elapsed().as_millis();
            let _ = tx.send(BgEvent::ReposDiscovered {
                root_dir: root_str,
                elapsed_ms,
                repos,
            });
        });
    }

    /// Save all checked repositories from `discover_repos_modal` into an existing or new project.
    pub fn import_discovered_repos(&mut self) {
        let Some(draft) = self.discover_repos_modal.clone() else {
            return;
        };
        let entries = build_discovered_repo_entries(&draft.items, draft.auto_deps);
        if entries.is_empty() {
            self.set_status(tr("Select at least one repository to import"), true);
            return;
        }
        let count = entries.len();
        if draft.create_new_project {
            let raw_name = draft.new_project_name.trim();
            if raw_name.is_empty() {
                self.set_status(tr("Project name cannot be empty"), true);
                return;
            }
            let slug = runner::slugify_branch(raw_name);
            let base_dir = self.default_workspace_root();
            let expanded_base = expand_home_path(&base_dir)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(&base_dir));
            let target_dir = expanded_base.join(&slug);
            if let Err(msg) = self.prepare_new_project_dir(&slug, &target_dir) {
                self.set_status(msg, true);
                return;
            }
            if let Err(e) = std::fs::create_dir_all(&target_dir) {
                self.set_status(
                    trf("Cannot create {}: {}", &[&target_dir.display(), &e]),
                    true,
                );
                return;
            }
            let profile = self.settings.default_profile.trim().to_string();
            let yaml = match write_base_template(&target_dir).and_then(|()| {
                let mut doc: serde_yaml::Mapping = serde_yaml::from_str(BASE_TEMPLATE[0].1)?;
                doc.insert("name".into(), slug.clone().into());
                if !profile.is_empty() {
                    doc.insert("x-profile".into(), profile.into());
                }
                Ok(serde_yaml::to_string(&doc)?)
            }) {
                Ok(y) => y,
                Err(e) => {
                    self.set_status(trf("Cannot copy template: {}", &[&e]), true);
                    return;
                }
            };
            if let Err(e) = std::fs::write(target_dir.join("factory.yaml"), yaml) {
                self.set_status(trf("Cannot write factory.yaml: {}", &[&e]), true);
                return;
            }
            let _ = std::fs::write(target_dir.join(".gitignore"), "targets.local.yaml\n");
            match ofs::save_factory_repositories(&target_dir, &entries) {
                Ok(()) => {
                    self.discover_repos_modal = None;
                    self.register_factory(&target_dir.to_string_lossy());
                    self.selected_factory_name = Some(slug.clone());
                    self.loaded_factories.remove(&slug);
                    self.load_factory_on_demand(&slug);
                    self.new_run_repo_synced_key.clear();
                    self.selected_tab = NavTab::Projects;
                    self.set_status(
                        trf(
                            "Created project '{}' with {} repository(ies)",
                            &[&slug, &count],
                        ),
                        false,
                    );
                }
                Err(e) => self.set_status(e, true),
            }
            return;
        }

        let Some(frec) = self
            .factories
            .iter()
            .find(|f| f.name == draft.factory_name)
            .cloned()
        else {
            return;
        };
        match ofs::save_factory_repositories(Path::new(&frec.path), &entries) {
            Ok(()) => {
                self.discover_repos_modal = None;
                self.loaded_factories.remove(&draft.factory_name);
                self.load_factory_on_demand(&draft.factory_name);
                self.new_run_repo_synced_key.clear();
                self.set_status(trf("Imported {} repository(ies)", &[&count]), false);
            }
            Err(e) => self.set_status(e, true),
        }
    }

    /// Open the Add / Edit Repository modal for `factory_name`.
    pub fn open_edit_repo_modal(&mut self, factory_name: &str, existing_name: Option<&str>) {
        let factory = self.load_factory_on_demand(factory_name).cloned();
        let draft = if let (Some(f), Some(name)) = (&factory, existing_name) {
            let cfg = f.repo_config(name);
            let local_path = f
                .targets
                .as_ref()
                .and_then(|t| t.repositories.get(name))
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            EditRepoDraft {
                factory_name: factory_name.to_string(),
                original_name: Some(name.to_string()),
                name: name.to_string(),
                owner: cfg.map(|c| c.owner.clone()).unwrap_or_default(),
                code_forge: cfg.and_then(|c| c.code_forge.clone()).unwrap_or_default(),
                local_path,
                default_branch: cfg
                    .and_then(|c| c.default_branch().map(str::to_string))
                    .unwrap_or_default(),
                default_access: cfg
                    .map(ofs::RepositoryConfig::default_access)
                    .unwrap_or(ofs::RepoAccessMode::Writable),
                depends_on: cfg
                    .map(ofs::RepositoryConfig::depends_on)
                    .unwrap_or_default(),
                description: cfg
                    .and_then(|c| c.description().map(str::to_string))
                    .unwrap_or_default(),
            }
        } else {
            EditRepoDraft {
                factory_name: factory_name.to_string(),
                original_name: None,
                name: String::new(),
                owner: String::new(),
                code_forge: String::new(),
                local_path: String::new(),
                default_branch: String::new(),
                default_access: ofs::RepoAccessMode::ReadOnly,
                depends_on: Vec::new(),
                description: String::new(),
            }
        };
        self.edit_repo_modal = Some(draft);
    }

    /// Save changes from `edit_repo_modal` to `factory.yaml` + `targets.local.yaml`.
    pub fn save_edit_repo_modal(&mut self) {
        let Some(draft) = self.edit_repo_modal.clone() else {
            return;
        };
        let Some(frec) = self
            .factories
            .iter()
            .find(|f| f.name == draft.factory_name)
            .cloned()
        else {
            return;
        };
        let Some(factory) = self.load_factory_on_demand(&draft.factory_name).cloned() else {
            return;
        };
        let new_name = draft.name.trim().to_string();
        if new_name.is_empty() {
            self.set_status(tr("Repository name cannot be empty"), true);
            return;
        }
        let local_path = expand_home_path(&draft.local_path)
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(draft.local_path.trim()));

        let mut entries: Vec<ofs::RepoEntryInput> = factory
            .repositories
            .iter()
            .map(|r| {
                let lp = factory
                    .targets
                    .as_ref()
                    .and_then(|t| t.repositories.get(&r.name))
                    .cloned()
                    .unwrap_or_default();
                ofs::RepoEntryInput {
                    name: r.name.clone(),
                    owner: r.owner.clone(),
                    code_forge: r.code_forge.clone(),
                    local_path: lp,
                    default_branch: r.default_branch().map(str::to_string),
                    depends_on: r.depends_on(),
                    default_access: r.default_access(),
                    description: r.description().map(str::to_string),
                }
            })
            .collect();

        let edited = ofs::RepoEntryInput {
            name: new_name.clone(),
            owner: draft.owner.trim().to_string(),
            code_forge: (!draft.code_forge.trim().is_empty())
                .then(|| draft.code_forge.trim().to_string()),
            local_path,
            default_branch: (!draft.default_branch.trim().is_empty())
                .then(|| draft.default_branch.trim().to_string()),
            depends_on: draft.depends_on.clone(),
            default_access: draft.default_access,
            description: (!draft.description.trim().is_empty())
                .then(|| draft.description.trim().to_string()),
        };

        if let Some(orig) = &draft.original_name {
            if let Some(slot) = entries.iter_mut().find(|e| &e.name == orig) {
                *slot = edited;
            } else {
                entries.push(edited);
            }
            if orig != &new_name {
                for e in &mut entries {
                    for d in &mut e.depends_on {
                        if d == orig {
                            *d = new_name.clone();
                        }
                    }
                }
            }
        } else {
            entries.push(edited);
        }

        match ofs::save_factory_repositories(Path::new(&frec.path), &entries) {
            Ok(()) => {
                self.edit_repo_modal = None;
                self.loaded_factories.remove(&draft.factory_name);
                self.load_factory_on_demand(&draft.factory_name);
                self.new_run_repo_synced_key.clear();
                self.set_status(trf("Saved repository '{}'", &[&new_name]), false);
            }
            Err(e) => self.set_status(e, true),
        }
    }

    /// Remove a repository from a multi-repo factory.
    pub fn remove_repo_from_factory(&mut self, factory_name: &str, repo_name: &str) {
        let Some(frec) = self
            .factories
            .iter()
            .find(|f| f.name == factory_name)
            .cloned()
        else {
            return;
        };
        let Some(factory) = self.load_factory_on_demand(factory_name).cloned() else {
            return;
        };
        let entries: Vec<ofs::RepoEntryInput> = factory
            .repositories
            .iter()
            .filter(|r| r.name != repo_name)
            .map(|r| {
                let lp = factory
                    .targets
                    .as_ref()
                    .and_then(|t| t.repositories.get(&r.name))
                    .cloned()
                    .unwrap_or_default();
                ofs::RepoEntryInput {
                    name: r.name.clone(),
                    owner: r.owner.clone(),
                    code_forge: r.code_forge.clone(),
                    local_path: lp,
                    default_branch: r.default_branch().map(str::to_string),
                    depends_on: r
                        .depends_on()
                        .into_iter()
                        .filter(|d| d != repo_name)
                        .collect(),
                    default_access: r.default_access(),
                    description: r.description().map(str::to_string),
                }
            })
            .collect();
        match ofs::save_factory_repositories(Path::new(&frec.path), &entries) {
            Ok(()) => {
                self.loaded_factories.remove(factory_name);
                self.load_factory_on_demand(factory_name);
                self.new_run_repo_synced_key.clear();
                self.set_status(trf("Removed repository '{}'", &[&repo_name]), false);
            }
            Err(e) => self.set_status(e, true),
        }
    }

    /// Synchronize `new_run_repo_modes` when the selected factory or target repository changes:
    /// target repo is `Writable`, its transitive dependencies default to `ReadOnly` (or their
    /// configured default access), and unrelated repos default to `Excluded`.
    pub fn sync_new_run_repo_modes(&mut self) {
        let Some(factory) = self.get_loaded_factory(&self.new_run_factory).cloned() else {
            self.new_run_repo_modes.clear();
            self.new_run_repo_synced_key.clear();
            return;
        };
        let names: Vec<String> = factory
            .repo_names()
            .into_iter()
            .map(str::to_string)
            .collect();
        if names.len() <= 1 {
            self.new_run_repo_modes.clear();
            self.new_run_repo_synced_key.clear();
            return;
        }
        let target = if !self.new_run_repo.is_empty() && names.contains(&self.new_run_repo) {
            self.new_run_repo.clone()
        } else {
            names[0].clone()
        };
        let key = format!("{}::{target}::{}", factory.name, names.join(","));
        if self.new_run_repo_synced_key == key {
            return;
        }
        self.new_run_repo_synced_key = key;
        self.new_run_repo_modes.clear();
        let deps: HashSet<String> = factory
            .transitive_dependencies(&target)
            .into_iter()
            .collect();
        for n in names {
            let mode = if n == target {
                ofs::RepoAccessMode::Writable
            } else if deps.contains(&n) {
                ofs::RepoAccessMode::ReadOnly
            } else {
                ofs::RepoAccessMode::Excluded
            };
            self.new_run_repo_modes.insert(n, mode);
        }
    }

    /// Push all modified writable repositories and create chained MRs/PRs in topological order
    /// from the Run Hub PR tab.
    pub fn trigger_multi_repo_finish(
        &mut self,
        run_id: String,
        worktree: PathBuf,
        task: String,
        push: bool,
        pr: bool,
    ) {
        if self.multi_repo_finish_busy.contains(&run_id) {
            return;
        }
        self.multi_repo_finish_busy.insert(run_id.clone());
        let data_dir = self.cfg.data_dir.clone();
        let db_path = self.db_path();
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let res = (|| -> Result<Vec<String>> {
                let mut manifest = runner::load_workspace_manifest(&worktree)
                    .ok_or_else(|| anyhow!("Not a multi-repository workspace"))?;
                let settings = Settings::load(&data_dir);
                let policy = RunEndPolicy {
                    commit: true,
                    push,
                    pr,
                    cleanup: crate::ofs::WorktreeCleanup::Keep,
                };
                let done = runner::finish_run_workspace(&mut manifest, &task, &policy, |wt| {
                    let host = runner::origin_remote_url(wt)
                        .and_then(|u| runner::parse_remote_host_and_path(&u))
                        .map(|(h, _)| h)
                        .unwrap_or_default();
                    github::merge_forge_env(settings.forge_connection_for_host(&host), &[])
                })?;
                if let Ok(db) = Database::open(&db_path) {
                    let _ = db.add_stage_event(&run_id, "end", "finish", &json!({ "done": done }));
                }
                Ok(done)
            })()
            .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::MultiRepoFinished {
                run_id,
                result: res,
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
                                let chosen_path = Path::new(&chosen);
                                if !chosen_path.join(".git").exists() {
                                    // Parent folder without `.git`: switch straight to multi-repo scan.
                                    self.new_project_multi_repo = true;
                                    self.new_project_scan_dir = chosen.clone();
                                    if self.new_project_name.trim().is_empty() {
                                        if let Some(name) =
                                            chosen_path.file_name().and_then(|n| n.to_str())
                                        {
                                            self.new_project_name = name.to_string();
                                        }
                                    }
                                    self.scan_new_project_repos();
                                } else {
                                    if self.new_project_repo_name.trim().is_empty() {
                                        if let Some(name) =
                                            chosen_path.file_name().and_then(|n| n.to_str())
                                        {
                                            self.new_project_repo_name = name.to_string();
                                        }
                                    }
                                    if self.new_project_name.trim().is_empty() {
                                        if let Some(name) =
                                            chosen_path.file_name().and_then(|n| n.to_str())
                                        {
                                            self.new_project_name = name.to_string();
                                        }
                                    }
                                    self.new_project_repo_path = chosen;
                                }
                            }
                            FolderPickerTarget::NewProjectScanDir => {
                                if self.new_project_name.trim().is_empty() {
                                    if let Some(name) =
                                        Path::new(&chosen).file_name().and_then(|n| n.to_str())
                                    {
                                        self.new_project_name = name.to_string();
                                    }
                                }
                                self.new_project_scan_dir = chosen;
                                self.scan_new_project_repos();
                            }
                            FolderPickerTarget::DiscoverReposRoot => {
                                if let Some(d) = self.discover_repos_modal.as_mut() {
                                    if let Some(name) =
                                        Path::new(&chosen).file_name().and_then(|n| n.to_str())
                                    {
                                        d.new_project_name = name.to_string();
                                    }
                                    d.root_dir = chosen;
                                }
                                self.scan_discover_repos();
                            }
                            FolderPickerTarget::EditRepoPath => {
                                if let Some(d) = self.edit_repo_modal.as_mut() {
                                    d.local_path = chosen.clone();
                                    let p = Path::new(&chosen);
                                    if d.name.trim().is_empty() {
                                        if let Some(n) = p.file_name().and_then(|x| x.to_str()) {
                                            d.name = n.to_string();
                                        }
                                    }
                                    let (own, forge) = runner::detect_git_repo_meta(p);
                                    if d.owner.trim().is_empty() {
                                        if let Some(o) = own {
                                            d.owner = o;
                                        }
                                    }
                                    if d.code_forge.trim().is_empty() {
                                        if let Some(f) = forge {
                                            d.code_forge = f;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(e) => self.set_status(e, true),
                },
                BgEvent::ReposDiscovered {
                    root_dir,
                    elapsed_ms,
                    repos,
                } => {
                    if let Some(draft) = self.discover_repos_modal.as_mut() {
                        if draft.root_dir == root_dir {
                            draft.scanning = false;
                            draft.elapsed_ms = elapsed_ms;
                            let existing_names: HashSet<String> = self
                                .loaded_factories
                                .get(&draft.factory_name)
                                .map(|f| f.repositories.iter().map(|r| r.name.clone()).collect())
                                .unwrap_or_default();
                            draft.items = repos
                                .iter()
                                .enumerate()
                                .map(|(idx, r)| {
                                    let is_archive = r.rel_path.to_lowercase().contains("archive")
                                        || r.name.to_lowercase().contains("legacy");
                                    let access = if idx == 0 && !is_archive {
                                        ofs::RepoAccessMode::Writable
                                    } else if let Some(cfg) = self
                                        .loaded_factories
                                        .get(&draft.factory_name)
                                        .and_then(|f| f.repo_config(&r.name))
                                    {
                                        cfg.default_access()
                                    } else {
                                        ofs::RepoAccessMode::ReadOnly
                                    };
                                    DiscoveredRepoDraft {
                                        selected: !is_archive || existing_names.contains(&r.name),
                                        repo: r.clone(),
                                        access,
                                    }
                                })
                                .collect();
                        }
                    }
                    if self.new_project_open && self.new_project_scan_dir.trim() == root_dir {
                        self.new_project_scan_busy = false;
                        self.new_project_scan_ms = elapsed_ms;
                        self.new_project_scan_items = repos
                            .into_iter()
                            .enumerate()
                            .map(|(idx, r)| {
                                let is_archive = r.rel_path.to_lowercase().contains("archive")
                                    || r.name.to_lowercase().contains("legacy");
                                let access = if idx == 0 && !is_archive {
                                    ofs::RepoAccessMode::Writable
                                } else {
                                    ofs::RepoAccessMode::ReadOnly
                                };
                                DiscoveredRepoDraft {
                                    selected: !is_archive,
                                    repo: r,
                                    access,
                                }
                            })
                            .collect();
                    }
                }
                BgEvent::MultiRepoFinished { run_id, result } => {
                    self.multi_repo_finish_busy.remove(&run_id);
                    match result {
                        Ok(done) => {
                            let summary = if done.is_empty() {
                                tr("No modified writable repository to push.").to_string()
                            } else {
                                done.join(" · ")
                            };
                            self.set_status(summary, false);
                            self.refresh_from_db();
                        }
                        Err(e) => {
                            self.set_status(e, true);
                        }
                    }
                }
                BgEvent::GitHub { key, result } => {
                    self.github_loading.remove(&key);
                    self.github_fetched.insert(key.clone(), Instant::now());
                    self.github.insert(key, result.map(|s| *s));
                }
                BgEvent::ForgeTestDone { result } => {
                    if let Some(draft) = self.forge_connect_modal.as_mut() {
                        draft.testing = false;
                        draft.test_result = Some(result);
                    }
                }
                BgEvent::GitActionDone {
                    factory_name,
                    repo_name,
                    result,
                } => {
                    self.git_action_busy.clear();
                    match result {
                        Ok(msg) => {
                            self.set_status(msg, false);
                            self.refresh_github(&factory_name, repo_name.as_deref());
                        }
                        Err(e) => self.set_status(e, true),
                    }
                }
                BgEvent::PrCreated {
                    factory_name,
                    repo_name,
                    result,
                } => match result {
                    Ok(url) => {
                        self.new_pr_modal = None;
                        self.set_status(trf("Created PR/MR: {}", &[&url]), false);
                        self.refresh_github(&factory_name, repo_name.as_deref());
                    }
                    Err(e) => {
                        if let Some(d) = self.new_pr_modal.as_mut() {
                            d.submitting = false;
                        }
                        self.set_status(trf("Could not create PR/MR: {}", &[&e]), true);
                    }
                },
                BgEvent::IssueCreated {
                    factory_name,
                    repo_name,
                    launch_run,
                    result,
                } => match result {
                    Ok(issue) => {
                        self.new_issue_modal = None;
                        let msg = if issue.number > 0 {
                            trf("Created issue #{}: {}", &[&issue.number, &issue.title])
                        } else {
                            trf("Created issue: {}", &[&issue.title])
                        };
                        self.set_status(msg, false);
                        self.refresh_github(&factory_name, repo_name.as_deref());
                        if launch_run {
                            self.open_new_run_from_issue(
                                &factory_name,
                                repo_name.as_deref(),
                                &issue,
                            );
                        }
                    }
                    Err(e) => {
                        if let Some(d) = self.new_issue_modal.as_mut() {
                            d.submitting = false;
                        }
                        self.set_status(trf("Could not create issue: {}", &[&e]), true);
                    }
                },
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
                BgEvent::BenchProgress { factory, progress } => {
                    if let Some(live) = self.bench_live.get_mut(&factory) {
                        match progress {
                            bench::BenchProgress::TaskStarted {
                                side,
                                task_index,
                                task_total,
                                task,
                                branch,
                                base_sha,
                            } => {
                                live.current_side = side;
                                live.current_task_index = task_index;
                                live.current_task_total = task_total;
                                live.current_task = task;
                                live.current_branch = branch;
                                live.current_base_sha = base_sha;
                            }
                            bench::BenchProgress::TaskFinished { side, result, .. } => {
                                need_refresh = true;
                                live.done_runs += 1;
                                live.live_cost_usd += result.cost_usd;
                                match side {
                                    bench::BenchSide::A => {
                                        live.results_a.insert(result.task.clone(), result);
                                    }
                                    bench::BenchSide::B => {
                                        live.results_b.insert(result.task.clone(), result);
                                    }
                                }
                            }
                        }
                    }
                }
                BgEvent::BenchDone {
                    factory,
                    suite,
                    ref_a,
                    ref_b,
                    result,
                } => {
                    need_refresh = true;
                    self.bench_running.remove(&factory);
                    self.bench_live.remove(&factory);
                    if let Some(ra) = ref_a {
                        self.bench_compare_suite = suite;
                        self.bench_compare_ref_a = ra;
                        if let Some(rb) = ref_b {
                            self.bench_compare_ref_b = rb;
                        }
                    }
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

    pub fn open_archive_factory(&mut self, factory_name: &str) {
        self.archive_confirm_factory = Some(factory_name.to_string());
        self.archive_confirm_input.clear();
    }

    /// Ensure `target_dir` is free to scaffold a new project.
    /// If a `factory.yaml` already exists there because `slug` was previously archived, move the
    /// old folder aside into `<parent>/.archived/<slug>-<ts>` so no files are lost and the user
    /// can cleanly recreate a fresh project with the same name.
    fn prepare_new_project_dir(&self, slug: &str, target_dir: &Path) -> Result<(), String> {
        if !target_dir.join("factory.yaml").exists() {
            return Ok(());
        }
        let is_archived = Database::open(&self.db_path())
            .ok()
            .and_then(|db| db.get_factory_by_name(slug).ok().flatten())
            .is_some_and(|rec| rec.archived);
        if is_archived {
            let parent = target_dir.parent().unwrap_or(target_dir);
            let archive_root = parent.join(".archived");
            std::fs::create_dir_all(&archive_root)
                .map_err(|e| trf("Cannot archive previous folder: {}", &[&e]))?;
            let ts = chrono::Utc::now().format("%Y%m%d-%H%M%S");
            let mut dest = archive_root.join(format!("{slug}-{ts}"));
            let mut n = 1usize;
            while dest.exists() {
                dest = archive_root.join(format!("{slug}-{ts}-{n}"));
                n += 1;
            }
            std::fs::rename(target_dir, &dest)
                .map_err(|e| trf("Cannot archive previous folder: {}", &[&e]))?;
            return Ok(());
        }
        Err(trf(
            "A project already exists in {} (import it or choose another name)",
            &[&target_dir.display()],
        ))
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
        if self.archive_confirm_factory.as_deref() == Some(factory_name) {
            self.archive_confirm_factory = None;
            self.archive_confirm_input.clear();
        }
        self.loaded_factories.remove(factory_name);
        self.factory_mtimes.remove(factory_name);
        self.factory_errors.remove(factory_name);
        self.plan_by_factory.remove(factory_name);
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

        self.sync_new_run_repo_modes();
        let included_multi: Vec<(String, ofs::RepoAccessMode)> = self
            .new_run_repo_modes
            .iter()
            .filter(|(_, m)| **m != ofs::RepoAccessMode::Excluded)
            .map(|(n, m)| (n.clone(), *m))
            .collect();

        let (wt_info, agent_task) = if included_multi.len() > 1 {
            let subset: Vec<String> = included_multi.iter().map(|(n, _)| n.clone()).collect();
            let ordered = factory.topological_repo_order(&subset).unwrap_or(subset);
            let mode_lookup: HashMap<String, ofs::RepoAccessMode> =
                included_multi.into_iter().collect();
            let mut specs = Vec::new();
            for rname in ordered {
                let Ok((_, rpath)) = factory.resolve_repo_path(Some(&rname)) else {
                    continue;
                };
                let access = mode_lookup
                    .get(&rname)
                    .copied()
                    .unwrap_or(ofs::RepoAccessMode::ReadOnly);
                let base_ref = if repo_name.as_deref() == Some(rname.as_str())
                    && !self.new_run_base.trim().is_empty()
                {
                    Some(self.new_run_base.trim().to_string())
                } else {
                    factory
                        .repo_default_branch(Some(&rname))
                        .map(str::to_string)
                };
                let depends_on = factory
                    .repo_config(&rname)
                    .map(ofs::RepositoryConfig::depends_on)
                    .unwrap_or_default();
                specs.push(runner::RunRepoRequest {
                    name: rname,
                    repo_path: rpath,
                    access,
                    base_ref,
                    depends_on,
                });
            }
            let manifest = match runner::create_multi_repo_workspace(
                &worktree_dir,
                &run_id,
                &branch,
                &specs,
            ) {
                Ok(m) => m,
                Err(e) => {
                    self.set_status(
                        trf("Failed to create multi-repo workspace: {}", &[&e]),
                        true,
                    );
                    return;
                }
            };
            let ctx = runner::workspace_context_prompt(&manifest);
            let combined_task = format!("{ctx}\n\n## Task\n{task}");
            (
                runner::WorktreeInfo {
                    path: manifest.workspace_dir,
                    branch: manifest.branch,
                    base_sha: String::new(),
                },
                combined_task,
            )
        } else {
            let wt = match runner::create_worktree(
                &target_repo,
                &worktree_dir,
                &branch,
                base.as_deref(),
            ) {
                Ok(info) => info,
                Err(e) => {
                    self.set_status(trf("Failed to create worktree: {}", &[&e]), true);
                    return;
                }
            };
            (wt, task.clone())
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
                    &agent_task,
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
                        &agent_task,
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

    pub fn stop_benchmark(&mut self, factory_name: &str) {
        if let Some(live) = self.bench_live.get_mut(factory_name) {
            live.cancel.store(true, Ordering::Relaxed);
            live.stopping = true;
            self.set_status(tr("Stopping benchmark after current task..."), false);
        }
    }

    pub fn start_benchmark_v2(
        &mut self,
        factory_name: String,
        suite: String,
        ref_a: String,
        target_a: String,
        side_b: Option<(String, String)>,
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

        let task_count = self
            .loaded_factories
            .get(&factory_name)
            .and_then(|f| f.benchmarks.get(&suite))
            .map(|s| {
                if !s.task_order.is_empty() {
                    s.task_order.len()
                } else {
                    s.tasks.len()
                }
            })
            .unwrap_or(1)
            .max(1);
        let total_runs = task_count * if side_b.is_some() { 2 } else { 1 };

        let factory_profile = self
            .loaded_factories
            .get(&factory_name)
            .and_then(|f| f.default_profile())
            .map(str::to_string);

        struct ResolvedBenchTarget {
            ref_opt: Option<String>,
            config_name: Option<String>,
            profile_label: Option<String>,
            env: Vec<(String, String)>,
            model: Option<String>,
            label: String,
        }

        let resolve_target = |settings: &Settings,
                              raw_ref: &str,
                              raw_target: &str,
                              include_profile_label: bool|
         -> ResolvedBenchTarget {
            let trimmed_ref = raw_ref.trim();
            let ref_opt = (!trimmed_ref.is_empty()).then(|| trimmed_ref.to_string());
            let base_ref = if trimmed_ref.is_empty() {
                "working-tree"
            } else {
                trimmed_ref
            };
            if let Some(cfg_name) = raw_target.strip_prefix("config:") {
                let resolved = settings.resolve_profile(None, factory_profile.as_deref());
                let env = resolved.map(|p| p.env()).unwrap_or_default();
                let label = bench::format_bench_target_ref(base_ref, Some(cfg_name), None);
                return ResolvedBenchTarget {
                    ref_opt,
                    config_name: Some(cfg_name.to_string()),
                    profile_label: None,
                    env,
                    model: None,
                    label,
                };
            }
            let explicit_profile = raw_target.strip_prefix("profile:");
            let resolved = settings.resolve_profile(explicit_profile, factory_profile.as_deref());
            let env = resolved.map(|p| p.env()).unwrap_or_default();
            let model = resolved.and_then(|p| p.model());
            let prof_label = explicit_profile.map(|name| {
                if let Some(m) = model.as_deref().filter(|m| !m.is_empty()) {
                    format!("{name} · {m}")
                } else {
                    name.to_string()
                }
            });
            let effective_prof_label = if include_profile_label {
                prof_label.clone().or_else(|| {
                    resolved.map(|p| {
                        if !p.model.trim().is_empty() {
                            format!("{} · {}", p.name, p.model.trim())
                        } else {
                            p.name.clone()
                        }
                    })
                })
            } else {
                prof_label
            };
            let label =
                bench::format_bench_target_ref(base_ref, None, effective_prof_label.as_deref());
            ResolvedBenchTarget {
                ref_opt,
                config_name: None,
                profile_label: effective_prof_label,
                env,
                model,
                label,
            }
        };

        // Always disambiguate profile labels when A and B share the same git ref so SQLite keeps them distinct.
        let same_ref = side_b
            .as_ref()
            .is_some_and(|(rb, _)| rb.trim() == ref_a.trim());
        let resolved_a = resolve_target(&self.settings, &ref_a, &target_a, same_ref);
        let resolved_b = side_b
            .as_ref()
            .map(|(rb, tb)| resolve_target(&self.settings, rb, tb, same_ref));
        let label_a = resolved_a.label.clone();
        let label_b = resolved_b.as_ref().map(|r| r.label.clone());

        let cancel = Arc::new(AtomicBool::new(false));
        self.bench_running.insert(factory_name.clone());
        self.bench_live.insert(
            factory_name.clone(),
            BenchLiveState {
                suite: suite.clone(),
                label_a: label_a.clone(),
                label_b: label_b.clone(),
                started_at: Instant::now(),
                total_runs,
                done_runs: 0,
                current_side: bench::BenchSide::A,
                current_task_index: 0,
                current_task_total: task_count,
                current_task: String::new(),
                current_branch: String::new(),
                current_base_sha: None,
                live_cost_usd: 0.0,
                results_a: HashMap::new(),
                results_b: HashMap::new(),
                cancel: cancel.clone(),
                stopping: false,
            },
        );

        let socket_path = self.cfg.socket_path.clone();
        let data_dir = self.cfg.data_dir.clone();
        let db_path = self.db_path();
        let cache_root = default_cache_dir();
        let lfactory_bin = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("lfactory"));
        let tx = self.bg_tx.clone();

        std::thread::spawn(move || {
            let mut finished_ref_a: Option<String> = None;
            let mut finished_ref_b: Option<String> = None;
            let res: Result<String> = (|| {
                let factory_path = PathBuf::from(&frec.path);
                let tx_a = tx.clone();
                let fname_a = factory_name.clone();
                let sock_a = socket_path.clone();
                let db_a = db_path.clone();
                let suite_a = suite.clone();
                let res_a = bench::run_benchmark_suite_detailed(
                    &factory_path,
                    &suite,
                    resolved_a.ref_opt.as_deref(),
                    resolved_a.config_name.as_deref(),
                    resolved_a.profile_label.as_deref(),
                    &lfactory_bin,
                    &data_dir,
                    &cache_root,
                    &resolved_a.env,
                    resolved_a.model.as_deref(),
                    bench::BenchSide::A,
                    Some(&cancel),
                    |progress| {
                        if let bench::BenchProgress::TaskFinished { ref result, .. } = progress {
                            persist_bench_task(&sock_a, &db_a, &fname_a, &suite_a, result);
                        }
                        let _ = tx_a.send(BgEvent::BenchProgress {
                            factory: fname_a.clone(),
                            progress,
                        });
                    },
                )?;
                finished_ref_a = Some(res_a.factory_ref.clone());

                let mut summary = trf(
                    "Benchmark '{}' completed for {} ({} task(s))",
                    &[&suite, &res_a.factory_ref, &res_a.tasks.len()],
                );

                if let Some(rb) = resolved_b {
                    let tx_b = tx.clone();
                    let fname_b = factory_name.clone();
                    let sock_b = socket_path.clone();
                    let db_b = db_path.clone();
                    let suite_b = suite.clone();
                    let res_b = bench::run_benchmark_suite_detailed(
                        &factory_path,
                        &suite,
                        rb.ref_opt.as_deref(),
                        rb.config_name.as_deref(),
                        rb.profile_label.as_deref(),
                        &lfactory_bin,
                        &data_dir,
                        &cache_root,
                        &rb.env,
                        rb.model.as_deref(),
                        bench::BenchSide::B,
                        Some(&cancel),
                        |progress| {
                            if let bench::BenchProgress::TaskFinished { ref result, .. } = progress
                            {
                                persist_bench_task(&sock_b, &db_b, &fname_b, &suite_b, result);
                            }
                            let _ = tx_b.send(BgEvent::BenchProgress {
                                factory: fname_b.clone(),
                                progress,
                            });
                        },
                    )?;
                    finished_ref_b = Some(res_b.factory_ref.clone());
                    summary.push_str(&trf(" and {}", &[&res_b.factory_ref]));
                }
                Ok(summary)
            })();

            let _ = tx.send(BgEvent::BenchDone {
                factory: factory_name,
                suite,
                ref_a: finished_ref_a,
                ref_b: finished_ref_b,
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
        #[cfg(any(target_os = "macos", target_os = "linux"))]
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
    let payload = if let Some(mut manifest) = runner::load_workspace_manifest(worktree) {
        let settings = db_path.parent().map(Settings::load);
        match runner::finish_run_workspace(&mut manifest, task, policy, |wt| {
            if let Some(ref s) = settings {
                let host = runner::origin_remote_url(wt)
                    .and_then(|u| runner::parse_remote_host_and_path(&u))
                    .map(|(h, _)| h)
                    .unwrap_or_default();
                github::merge_forge_env(s.forge_connection_for_host(&host), env)
            } else {
                env.to_vec()
            }
        }) {
            Ok(done) => json!({ "done": done }),
            Err(e) => json!({ "error": e.to_string() }),
        }
    } else {
        let merged_env = if let Some(data_dir) = db_path.parent() {
            let settings = Settings::load(data_dir);
            let host = runner::origin_remote_url(worktree)
                .and_then(|u| runner::parse_remote_host_and_path(&u))
                .map(|(h, _)| h)
                .unwrap_or_default();
            github::merge_forge_env(settings.forge_connection_for_host(&host), env)
        } else {
            env.to_vec()
        };
        match runner::finish_run(worktree, branch, task, policy, &merged_env) {
            Ok(done) => json!({ "done": done }),
            Err(e) => json!({ "error": e.to_string() }),
        }
    };
    if let Ok(db) = Database::open(db_path) {
        let _ = db.add_stage_event(run_id, "end", "finish", &payload);
    }
}

/// Copies a template factory folder, except the files that belong to the new project.
const BASE_TEMPLATE: &[(&str, &str)] = &[
    (
        "factory.yaml",
        include_str!("../../templates/base/factory.yaml"),
    ),
    (
        ".gitignore",
        include_str!("../../templates/base/.gitignore"),
    ),
    (
        "stages/plan.md",
        include_str!("../../templates/base/stages/plan.md"),
    ),
    (
        "stages/implement.md",
        include_str!("../../templates/base/stages/implement.md"),
    ),
    (
        "stages/review.md",
        include_str!("../../templates/base/stages/review.md"),
    ),
    (
        "stages/verify.md",
        include_str!("../../templates/base/stages/verify.md"),
    ),
    (
        "workers/foreman/worker.md",
        include_str!("../../templates/base/workers/foreman/worker.md"),
    ),
    (
        "workers/implementer/worker.md",
        include_str!("../../templates/base/workers/implementer/worker.md"),
    ),
    (
        "workers/reviewer/worker.md",
        include_str!("../../templates/base/workers/reviewer/worker.md"),
    ),
    (
        "scorers/stage-discipline/scorer.md",
        include_str!("../../templates/base/scorers/stage-discipline/scorer.md"),
    ),
    (
        "scorers/task-quality/scorer.md",
        include_str!("../../templates/base/scorers/task-quality/scorer.md"),
    ),
    (
        "skills/house-rules/SKILL.md",
        include_str!("../../templates/base/skills/house-rules/SKILL.md"),
    ),
];

fn write_base_template(dst: &Path) -> Result<()> {
    for (rel, content) in &BASE_TEMPLATE[1..] {
        let path = dst.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, content)?;
    }
    Ok(())
}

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

fn persist_bench_task(
    socket_path: &Path,
    db_path: &Path,
    factory_name: &str,
    suite: &str,
    task: &bench::BenchTaskResult,
) {
    let scorers_val = serde_json::to_value(&task.scores).unwrap_or_else(|_| json!([]));
    let rpc_ok = protocol::call_daemon_blocking(
        socket_path,
        "bench.record",
        json!({
            "factory_name": factory_name,
            "suite": suite,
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
                factory_name,
                suite,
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

fn build_discovered_repo_entries(
    items: &[DiscoveredRepoDraft],
    auto_deps: bool,
) -> Vec<ofs::RepoEntryInput> {
    let selected_names: HashSet<String> = items
        .iter()
        .filter(|i| i.selected)
        .map(|i| i.repo.name.clone())
        .collect();
    items
        .iter()
        .filter(|i| i.selected)
        .map(|i| {
            let deps = if auto_deps {
                i.repo
                    .inferred_deps
                    .iter()
                    .map(|(d, _)| d.clone())
                    .filter(|d| selected_names.contains(d))
                    .collect()
            } else {
                Vec::new()
            };
            ofs::RepoEntryInput {
                name: i.repo.name.clone(),
                owner: i.repo.owner.clone(),
                code_forge: i.repo.forge.clone(),
                local_path: i.repo.path.clone(),
                default_branch: Some(i.repo.default_branch.clone()),
                depends_on: deps,
                default_access: i.access,
                description: None,
            }
        })
        .collect()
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
