use anyhow::Result;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Semaphore};

use crate::browser_auth::browser_interactive_sign_in;
use crate::codegen::{
    build_solution_path, ensure_lsp_subdir_files, ensure_lsp_workspace_files,
    extract_submission_code, find_existing_solution_file, generate_solution_content,
    parse_lc_file, resolve_lsp_workspace_root,
};
use crate::html2md::{
    encode_base64, extract_remote_image_urls, html_to_markdown, normalize_solution_markdown,
};
use crate::leetcode::{now_epoch_secs, LeetCodeApi};
use crate::models::{
    default_study_plans, CachedCatalog, DailyChallenge, Difficulty, DifficultyCounts, Endpoint,
    JudgeResult, PluginSettings, ProblemDetail, ProblemStatus, ProblemSummary, SavedPlanEntry,
    SolutionArticle, SolutionSummary, StoredSessions, StudyPlanDetail, StudyPlanSummary,
    TagCategoryGroup, TrackedDocument, UserPreferencesCache, UserProgressCounts, UserSession,
};
use crate::protocol::{IncomingMessage, WincClient};
use crate::storage::{
    default_solutions_dir, load_catalog, load_preferences, load_sessions,
    resolve_solutions_dir_path, save_catalog, save_preferences, save_sessions,
};
use crate::ui::{
    build_explorer_nodes, build_problem_panel_nodes, sort_problems_naturally, ExplorerRenderCtx,
    ProblemPanelCtx, MAX_LOADED_SOLUTIONS, SOL_LANG_SLUGS, SOL_PAGE_SIZE,
};

pub const PAGE_EXPLORER: &str = "explorer";
pub const PAGE_PROBLEM: &str = "problem";
const API_BATCH_SIZE: usize = 100;

enum InternalEvent {
    SessionVerified {
        endpoint: Endpoint,
        result: Result<UserSession, String>,
        silent: bool,
    },
    CatalogBatchLoaded {
        endpoint: Endpoint,
        append: bool,
        bucket: Option<usize>,
        result: Result<(usize, Vec<ProblemSummary>), String>,
    },
    DifficultyCountsLoaded {
        endpoint: Endpoint,
        result: Result<DifficultyCounts, String>,
    },
    SpecialSeriesLoaded {
        endpoint: Endpoint,
        result: Result<(usize, Vec<ProblemSummary>), String>,
    },
    DiffBucketLoaded {
        endpoint: Endpoint,
        diff: Difficulty,
        page: usize,
        result: Result<(usize, Vec<ProblemSummary>), String>,
    },
    UserProgressLoaded {
        endpoint: Endpoint,
        result: Result<UserProgressCounts, String>,
    },
    StatusBucketLoaded {
        endpoint: Endpoint,
        status: ProblemStatus,
        page: usize,
        result: Result<(usize, Vec<ProblemSummary>), String>,
    },
    TagGroupsLoaded {
        endpoint: Endpoint,
        result: Result<Vec<TagCategoryGroup>, String>,
    },
    TagBucketLoaded {
        endpoint: Endpoint,
        slug: String,
        page: usize,
        result: Result<(usize, Vec<ProblemSummary>), String>,
    },
    StudyPlanDetailLoaded {
        endpoint: Endpoint,
        slug: String,
        add_to_saved: bool,
        result: Result<StudyPlanDetail, String>,
    },
    CustomPlanResolved {
        endpoint: Endpoint,
        slug: String,
        items: Vec<ProblemSummary>,
    },
    OfficialPlansCatalogLoaded {
        endpoint: Endpoint,
        open_picker: bool,
        result: Result<Vec<StudyPlanSummary>, String>,
    },
    PlanManagerActionChosen {
        endpoint: Endpoint,
        choice: usize,
    },
    AccountMenuChosen {
        endpoint: Endpoint,
        choice: usize,
    },
    OfficialPlanAddChosen {
        endpoint: Endpoint,
        summary: StudyPlanSummary,
    },
    PlanRemoveChosen {
        endpoint: Endpoint,
        slug: String,
    },
    PlanSlugSubmitted {
        endpoint: Endpoint,
        raw: String,
    },
    CustomListSubmitted {
        endpoint: Endpoint,
        raw: String,
    },
    SyncAllProgress {
        endpoint: Endpoint,
        bucket_idx: Option<usize>,
        loaded_count: usize,
        total: usize,
        batch: Vec<ProblemSummary>,
    },
    SyncAllFinished {
        endpoint: Endpoint,
        error: Option<String>,
    },
    RemoteSearchCompleted {
        endpoint: Endpoint,
        seq: u64,
        result: Result<Vec<ProblemSummary>, String>,
    },
    DebouncedSearchTrigger {
        seq: u64,
    },
    DailyLoaded {
        endpoint: Endpoint,
        open_panel: bool,
        result: Result<DailyChallenge, String>,
    },
    DetailLoaded {
        endpoint: Endpoint,
        slug: String,
        then_code: bool,
        then_judge: Option<PendingJudge>,
        result: Result<ProblemDetail, String>,
    },
    SolutionsLoaded {
        endpoint: Endpoint,
        slug: String,
        seq: u64,
        append: bool,
        requested: usize,
        result: Result<(usize, Vec<SolutionSummary>), String>,
    },
    DebouncedSolSearchTrigger {
        seq: u64,
    },
    SolutionArticleLoaded {
        endpoint: Endpoint,
        problem_slug: String,
        sol_slug: String,
        result: Result<SolutionArticle, String>,
    },
    ImageLoaded {
        url: String,
        result: Result<(&'static str, Vec<u8>), String>,
    },
    SlugResolved {
        endpoint: Endpoint,
        frontend_id: String,
        then_judge: Option<PendingJudge>,
        result: Result<Option<String>, String>,
    },
    JudgeFinished {
        result: Result<JudgeResult, String>,
    },
    SecretCookieLoaded {
        endpoint: Endpoint,
        cookie: Option<String>,
        from_settings_change: bool,
    },
    QuickSearchChosen {
        slug: String,
        open_code: bool,
    },
    SignInMethodChosen {
        endpoint: Endpoint,
        choice: usize,
    },
    SignInCookieSubmitted {
        endpoint: Endpoint,
        raw_cookie: String,
    },
    EditorFetchedForAction {
        action: EditorActionKind,
        editor_text: Result<Option<String>, String>,
    },
    ClearCopiedTag {
        seq: u64,
    },
}

#[derive(Debug, Clone)]
enum EditorActionKind {
    Preview,
    Test { custom_input: Option<String> },
    Submit,
}

#[derive(Debug, Clone)]
struct PendingJudge {
    is_submit: bool,
    lang: String,
    code: String,
    custom_input: Option<String>,
}

/// Single-threaded event-loop state for the Winc LeetCode plugin.
///
/// Receives JSON-RPC notifications from Winc on stdin and async completion events
/// via `ev_rx`. Monotonic `*_seq` counters guard debounced searches, solution queries,
/// and transient UI copy feedback against stale out-of-order async replies.
pub struct App {
    winc: WincClient,
    api: LeetCodeApi,
    ev_tx: mpsc::UnboundedSender<InternalEvent>,
    ev_rx: mpsc::UnboundedReceiver<InternalEvent>,

    settings: PluginSettings,
    sessions: StoredSessions,
    prefs: UserPreferencesCache,
    workspace_path: Option<String>,

    open_pages: HashSet<String>,
    supported_requests: HashSet<String>,
    tracked_docs: HashMap<i64, TrackedDocument>,
    active_doc_id: Option<i64>,

    // Explorer state
    problems: Vec<ProblemSummary>,
    total_problems: usize,
    difficulty_counts: Option<DifficultyCounts>,
    daily: Option<DailyChallenge>,
    loading_catalog: bool,
    loading_bucket: Option<usize>,
    fetched_buckets: HashSet<usize>,
    fetched_special: bool,
    loading_special: bool,
    expanded_nodes: HashSet<String>,
    diff_pages: HashMap<(Difficulty, usize), Vec<ProblemSummary>>,
    loading_diff_bucket: Option<(Difficulty, usize)>,
    user_progress: Option<UserProgressCounts>,
    status_pages: HashMap<(ProblemStatus, usize), Vec<ProblemSummary>>,
    loading_status_bucket: Option<(ProblemStatus, usize)>,
    tag_groups: Vec<TagCategoryGroup>,
    loading_tags: bool,
    tag_pages: HashMap<(String, usize), Vec<ProblemSummary>>,
    tag_totals: HashMap<String, usize>,
    loading_tag_bucket: Option<(String, usize)>,
    official_plans_catalog: Option<Vec<StudyPlanSummary>>,
    plan_details: HashMap<String, StudyPlanDetail>,
    custom_plan_items: HashMap<String, Vec<ProblemSummary>>,
    loading_plan: Option<String>,
    syncing_all: bool,
    sync_progress: Option<(usize, usize)>,
    catalog_error: Option<String>,
    info_banner: Option<String>,
    signing_in: bool,

    // Separate search state
    search_query: String,
    search_seq: u64,
    searching_remote: bool,
    remote_search_results: Option<Vec<ProblemSummary>>,

    selected_tree_id: Option<String>,

    // Problem panel state
    detail_cache: HashMap<(Endpoint, String), ProblemDetail>,
    current_detail: Option<ProblemDetail>,
    loading_slug: Option<String>,
    detail_error: Option<String>,
    selected_lang: String,
    active_problem_tab: usize, // 0=Desc, 1=Solutions, 2=Testcase, 3=Result, 4=Hints
    testcase_text: String,

    // Community solutions state
    solutions_for_slug: Option<String>,
    solutions: Vec<SolutionSummary>,
    total_solutions: usize,
    solutions_skip: usize,
    solutions_has_more: bool,
    solutions_req_seq: u64,
    loading_solutions: bool,
    loading_more_solutions: bool,
    solutions_error: Option<String>,
    sol_sort_idx: usize,
    sol_lang_idx: usize,
    sol_search_query: String,
    sol_search_seq: u64,
    active_solution: Option<SolutionArticle>,
    loading_solution_article: bool,
    solution_article_cache: HashMap<(Endpoint, String), SolutionArticle>,

    // Native Winc image store cache (remote URL -> winc-image key)
    image_keys: HashMap<String, String>,
    loading_images: HashSet<String>,
    next_image_seq: u64,

    // Transient clipboard copy feedback ("problem" / "active_sol" / "sol:<idx>")
    copied_tag: Option<String>,
    copied_seq: u64,

    // Judge state
    judging: bool,
    judge_status_text: Option<String>,
    last_result: Option<JudgeResult>,
    history: Vec<JudgeResult>,
}

impl App {
    pub fn new(winc: WincClient) -> Result<Self> {
        let api = LeetCodeApi::new()?;
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let sessions = load_sessions();
        let prefs = load_preferences();
        let mut settings = PluginSettings::default();
        if let Some(ep) = prefs.endpoint_override {
            settings.endpoint = ep;
        }
        let selected_lang = settings.default_language.clone();

        Ok(Self {
            winc,
            api,
            ev_tx,
            ev_rx,
            settings,
            sessions,
            prefs,
            workspace_path: None,
            open_pages: HashSet::new(),
            supported_requests: HashSet::new(),
            tracked_docs: HashMap::new(),
            active_doc_id: None,
            problems: Vec::new(),
            total_problems: 0,
            difficulty_counts: None,
            daily: None,
            loading_catalog: false,
            loading_bucket: None,
            fetched_buckets: HashSet::new(),
            fetched_special: false,
            loading_special: false,
            expanded_nodes: default_expanded_nodes(),
            diff_pages: HashMap::new(),
            loading_diff_bucket: None,
            user_progress: None,
            status_pages: HashMap::new(),
            loading_status_bucket: None,
            tag_groups: Vec::new(),
            loading_tags: false,
            tag_pages: HashMap::new(),
            tag_totals: HashMap::new(),
            loading_tag_bucket: None,
            official_plans_catalog: None,
            plan_details: HashMap::new(),
            custom_plan_items: HashMap::new(),
            loading_plan: None,
            syncing_all: false,
            sync_progress: None,
            catalog_error: None,
            info_banner: None,
            signing_in: false,
            search_query: String::new(),
            search_seq: 0,
            searching_remote: false,
            remote_search_results: None,
            selected_tree_id: None,
            detail_cache: HashMap::new(),
            current_detail: None,
            loading_slug: None,
            detail_error: None,
            selected_lang,
            active_problem_tab: 0,
            testcase_text: String::new(),
            solutions_for_slug: None,
            solutions: Vec::new(),
            total_solutions: 0,
            solutions_skip: 0,
            solutions_has_more: false,
            solutions_req_seq: 0,
            loading_solutions: false,
            loading_more_solutions: false,
            solutions_error: None,
            sol_sort_idx: 0,
            sol_lang_idx: 0,
            sol_search_query: String::new(),
            sol_search_seq: 0,
            active_solution: None,
            loading_solution_article: false,
            solution_article_cache: HashMap::new(),
            image_keys: HashMap::new(),
            loading_images: HashSet::new(),
            next_image_seq: 0,
            copied_tag: None,
            copied_seq: 0,
            judging: false,
            judge_status_text: None,
            last_result: None,
            history: Vec::new(),
        })
    }

    fn endpoint(&self) -> Endpoint {
        self.settings.endpoint
    }

    fn is_zh(&self) -> bool {
        self.settings.ui_language.is_zh(self.endpoint())
    }

    fn is_zh_for(&self, endpoint: Endpoint) -> bool {
        self.settings.ui_language.is_zh(endpoint)
    }

    fn current_session(&self) -> Option<&UserSession> {
        self.sessions.get(self.endpoint())
    }

    pub async fn run(mut self, mut incoming_rx: mpsc::UnboundedReceiver<IncomingMessage>) {
        loop {
            tokio::select! {
                maybe_msg = incoming_rx.recv() => {
                    match maybe_msg {
                        Some(msg) => {
                            if self.handle_winc_message(msg) {
                                break;
                            }
                        }
                        None => break,
                    }
                }
                maybe_ev = self.ev_rx.recv() => {
                    if let Some(ev) = maybe_ev {
                        self.handle_internal_event(ev);
                    }
                }
            }
        }
    }

    fn handle_winc_message(&mut self, msg: IncomingMessage) -> bool {
        if let Some(req_id) = msg.id {
            self.winc
                .reply_error(req_id, -32601, &format!("Unsupported request: {}", msg.method));
            return false;
        }

        let params = &msg.params;
        match msg.method.as_str() {
            "winc/initialize" => {
                if let Some(reqs) = params
                    .get("capabilities")
                    .and_then(|c| c.get("requests"))
                    .and_then(|r| r.as_array())
                {
                    for r in reqs {
                        if let Some(s) = r.as_str() {
                            self.supported_requests.insert(s.to_string());
                        }
                    }
                }
                if let Some(ws) = params.get("workspace") {
                    self.workspace_path = ws
                        .get("path")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string());
                }
                if let Some(s) = params.get("settings").and_then(|v| v.as_object()) {
                    self.apply_settings(s, false);
                }
                self.maybe_ensure_lsp_workspace(&self.settings.default_language.clone());
                self.load_cached_catalog_for_endpoint();
                self.update_explorer_badge();
                self.spawn_secret_cookie_check(false);
                self.spawn_fetch_daily(false);
                self.spawn_fetch_difficulty_counts();
                self.spawn_fetch_user_progress();
                if self.tag_groups.is_empty() {
                    self.spawn_fetch_tag_groups();
                }
                self.spawn_fetch_official_plans_catalog(false);
                if self.problems.is_empty() {
                    self.spawn_fetch_catalog_batch(0, false, Some(0));
                }
            }
            "winc/settingsChanged" => {
                if let Some(s) = params.get("settings").and_then(|v| v.as_object()) {
                    let prev_ep = self.endpoint();
                    let prev_action = self.settings.browser_action.clone();
                    self.apply_settings(s, true);
                    self.maybe_ensure_lsp_workspace(&self.settings.default_language.clone());
                    if self.endpoint() != prev_ep {
                        self.on_endpoint_changed();
                    } else {
                        self.update_explorer_badge();
                        self.render_all_open_pages();
                    }

                    let new_action = self.settings.browser_action.clone();
                    if new_action != prev_action {
                        match new_action.as_str() {
                            "login-cn" => self.start_browser_auto_login(Endpoint::Cn),
                            "login-com" => self.start_browser_auto_login(Endpoint::Com),
                            "logout" => self.sign_out_current_endpoint(),
                            _ => {}
                        }
                    }
                }
                self.spawn_secret_cookie_check(true);
            }
            "winc/workspaceChanged" => {
                self.workspace_path = params
                    .get("path")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
            }
            "winc/pageOpened" => {
                self.sessions = load_sessions();
                self.update_explorer_badge();
                if let Some(page) = params.get("page").and_then(|v| v.as_str()) {
                    self.open_pages.insert(page.to_string());
                    if page == PAGE_EXPLORER {
                        if self.problems.is_empty() && !self.loading_catalog {
                            self.spawn_fetch_catalog_batch(0, false, Some(0));
                        }
                        if self.daily.is_none() {
                            self.spawn_fetch_daily(false);
                        }
                        if self.difficulty_counts.is_none() {
                            self.spawn_fetch_difficulty_counts();
                        }
                        if self.current_session().is_some() && self.user_progress.is_none() {
                            self.spawn_fetch_user_progress();
                        }
                        if self.tag_groups.is_empty() && !self.loading_tags {
                            self.spawn_fetch_tag_groups();
                        }
                        self.render_explorer();
                    } else if page == PAGE_PROBLEM {
                        self.render_problem_panel();
                    }
                }
            }
            "winc/pageClosed" => {
                if let Some(page) = params.get("page").and_then(|v| v.as_str()) {
                    self.open_pages.remove(page);
                }
            }
            "winc/click" => self.handle_click(params),
            "winc/input" => self.handle_input(params),
            "winc/submit" => self.handle_submit(params),
            "winc/change" => self.handle_change(params),
            "winc/action" => {
                if let Some(action) = params.get("action").and_then(|v| v.as_str()) {
                    self.handle_action(action);
                }
            }
            "winc/documentOpened" => self.handle_document_opened(params),
            "winc/documentChanged" => self.handle_document_changed(params),
            "winc/documentClosed" => {
                if let Some(doc_id) = params.get("document").and_then(|v| v.as_i64()) {
                    self.tracked_docs.remove(&doc_id);
                    if self.active_doc_id == Some(doc_id) {
                        self.active_doc_id = None;
                    }
                }
            }
            "winc/activeEditorChanged" => {
                self.active_doc_id = params.get("document").and_then(|v| v.as_i64());
                if let Some(doc_id) = self.active_doc_id {
                    if self.open_pages.contains(PAGE_PROBLEM) {
                        if let Some(meta) = self
                            .tracked_docs
                            .get(&doc_id)
                            .and_then(|d| d.lc_meta.clone())
                        {
                            let already_shown = self
                                .current_detail
                                .as_ref()
                                .map(|d| d.frontend_id == meta.frontend_id)
                                .unwrap_or(false);
                            if !already_shown {
                                self.load_problem_from_meta(meta, None);
                            }
                        }
                    }
                }
            }
            "winc/exit" => return true,
            _ => {}
        }

        false
    }

    fn apply_settings(&mut self, map: &serde_json::Map<String, Value>, user_changed: bool) {
        let prev_lang = self.settings.default_language.clone();
        self.settings.update_from_json(map);
        if user_changed {
            self.prefs.endpoint_override = None;
            let _ = save_preferences(&self.prefs);
            if self.settings.default_language != prev_lang {
                self.selected_lang = self.settings.default_language.clone();
            }
        } else {
            if let Some(override_ep) = self.prefs.endpoint_override {
                self.settings.endpoint = override_ep;
            }
            self.selected_lang = self.settings.default_language.clone();
        }
    }

    fn on_endpoint_changed(&mut self) {
        self.problems.clear();
        self.total_problems = 0;
        self.difficulty_counts = None;
        self.daily = None;
        self.catalog_error = None;
        self.info_banner = None;
        self.loading_bucket = None;
        self.fetched_buckets.clear();
        self.fetched_special = false;
        self.loading_special = false;
        self.expanded_nodes = default_expanded_nodes();
        self.diff_pages.clear();
        self.loading_diff_bucket = None;
        self.user_progress = None;
        self.status_pages.clear();
        self.loading_status_bucket = None;
        self.tag_groups.clear();
        self.loading_tags = false;
        self.tag_pages.clear();
        self.tag_totals.clear();
        self.loading_tag_bucket = None;
        self.official_plans_catalog = None;
        self.plan_details.clear();
        self.custom_plan_items.clear();
        self.loading_plan = None;
        self.syncing_all = false;
        self.sync_progress = None;
        self.remote_search_results = None;
        self.searching_remote = false;
        self.current_detail = None;
        self.selected_tree_id = None;
        self.solutions_for_slug = None;
        self.solutions.clear();
        self.total_solutions = 0;
        self.solutions_skip = 0;
        self.solutions_has_more = false;
        self.solutions_req_seq += 1;
        self.loading_solutions = false;
        self.loading_more_solutions = false;
        self.sol_search_query.clear();
        self.sol_search_seq += 1;
        self.active_solution = None;
        self.load_cached_catalog_for_endpoint();
        self.update_explorer_badge();
        self.render_all_open_pages();
        self.spawn_fetch_daily(false);
        self.spawn_fetch_difficulty_counts();
        self.spawn_fetch_user_progress();
        if self.tag_groups.is_empty() {
            self.spawn_fetch_tag_groups();
        }
        self.spawn_fetch_official_plans_catalog(false);
        if self.problems.is_empty() {
            self.spawn_fetch_catalog_batch(0, false, Some(0));
        }
    }

    fn load_cached_catalog_for_endpoint(&mut self) {
        if let Some(mut cache) = load_catalog(self.endpoint()) {
            sort_problems_naturally(&mut cache.problems);
            self.problems = cache.problems;
            self.total_problems = cache.total;
            self.difficulty_counts = cache.difficulty_counts;
            self.tag_groups = cache.tag_groups;
            self.fetched_buckets = cache.fetched_buckets.into_iter().collect();
            self.fetched_special = cache.fetched_special;
            // Backfill any bucket that already has a full 100 items
            let mut bucket_counts: HashMap<usize, usize> = HashMap::new();
            for p in &self.problems {
                if let Ok(num) = p.frontend_id.trim().parse::<usize>() {
                    if num > 0 {
                        *bucket_counts.entry((num - 1) / 100).or_insert(0) += 1;
                    }
                }
            }
            for (b, cnt) in bucket_counts {
                if cnt >= 100 {
                    self.fetched_buckets.insert(b);
                }
            }
            if self.total_problems > 0 && self.problems.len() >= self.total_problems {
                self.fetched_special = true;
            }
        }
    }

    fn save_current_catalog(&self) {
        let mut fb: Vec<usize> = self.fetched_buckets.iter().copied().collect();
        fb.sort_unstable();
        let _ = save_catalog(&CachedCatalog {
            endpoint: self.endpoint(),
            total: self.total_problems,
            difficulty_counts: self.difficulty_counts,
            tag_groups: self.tag_groups.clone(),
            fetched_buckets: fb,
            fetched_special: self.fetched_special,
            problems: self.problems.clone(),
            updated_at_epoch_secs: now_epoch_secs(),
        });
    }

    fn update_explorer_badge(&self) {
        let ep = self.endpoint();
        let zh = self.is_zh();
        let tip = match self.current_session() {
            Some(sess) => format!("LeetCode {} · {}", ep.short_label(), sess.username),
            None => format!(
                "LeetCode {} · {}",
                ep.short_label(),
                if zh { "未登录" } else { "Not signed in" }
            ),
        };
        self.winc
            .set_badge(PAGE_EXPLORER, Value::Null, Some(&tip));
    }

    fn handle_click(&mut self, params: &Value) {
        let id = params.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let item = params.get("item").and_then(|v| v.as_str());

        if id == "problem_tree" {
            if let Some(item_id) = item {
                if let Some(slug) = extract_slug_from_tree_item(item_id) {
                    self.selected_tree_id = Some(item_id.to_string());
                    self.info_banner = None;
                    self.request_show_problem_panel(false);
                    self.select_problem_by_slug(slug, false, None);
                } else if let Some(b_idx) = extract_bucket_index(item_id) {
                    self.ensure_bucket_loaded(b_idx);
                } else if item_id == "group:special" {
                    self.ensure_special_loaded();
                } else if let Some((diff, page)) = extract_diff_bucket(item_id) {
                    self.ensure_diff_bucket_loaded(diff, page);
                } else if item_id == "group:status:solved" {
                    let solved_tot = self.user_progress.map(|p| p.solved).unwrap_or(0);
                    if solved_tot <= 100 {
                        self.ensure_status_bucket_loaded(ProblemStatus::Solved, 0);
                    }
                } else if item_id == "group:status:tried" {
                    let tried_tot = self.user_progress.map(|p| p.tried).unwrap_or(0);
                    if tried_tot <= 100 {
                        self.ensure_status_bucket_loaded(ProblemStatus::Attempted, 0);
                    }
                } else if let Some((st, page)) = extract_status_bucket(item_id) {
                    self.ensure_status_bucket_loaded(st, page);
                } else if item_id == "action:manage_plans" {
                    self.prompt_manage_plans();
                } else if let Some(plan_slug) = item_id.strip_prefix("plan:") {
                    self.ensure_plan_loaded(plan_slug);
                } else if item_id == "group:tags" {
                    if self.tag_groups.is_empty() && !self.loading_tags {
                        self.spawn_fetch_tag_groups();
                    }
                } else if let Some(tag_slug) = item_id.strip_prefix("tag_item:") {
                    if self.tag_known_total(tag_slug).map(|n| n <= 100).unwrap_or(true) {
                        self.ensure_tag_bucket_loaded(tag_slug, 0);
                    }
                } else if let Some((tag_slug, page)) = extract_tag_bucket(item_id) {
                    self.ensure_tag_bucket_loaded(tag_slug, page);
                }
            }
            return;
        }

        // Clicking a copy-link button inside a solution card
        if let Some(idx_str) = id.strip_prefix("btn_copy_sol:") {
            if let Ok(idx) = idx_str.parse::<usize>() {
                if let (Some(detail), Some(sol)) = (&self.current_detail, self.solutions.get(idx)) {
                    let url = sol.web_url(detail.endpoint, &detail.title_slug);
                    self.copy_url_with_feedback(&format!("sol:{idx}"), &url);
                }
            }
            return;
        }

        // Clicking a solution card in the Solutions tab
        if let Some(idx_str) = id.strip_prefix("sol_card:") {
            if let Ok(idx) = idx_str.parse::<usize>() {
                self.open_solution_at_index(idx);
            }
            return;
        }

        match id {
            "btn_signin" => self.trigger_configured_sign_in(),
            "btn_account_menu" => self.prompt_account_menu(),
            "btn_switch_endpoint" => self.handle_action("switch_endpoint"),
            "btn_refresh" => {
                self.catalog_error = None;
                self.info_banner = None;
                self.diff_pages.clear();
                self.status_pages.clear();
                self.tag_pages.clear();
                self.plan_details.clear();
                self.custom_plan_items.clear();
                self.spawn_fetch_daily(false);
                self.spawn_fetch_difficulty_counts();
                self.spawn_fetch_user_progress();
                self.spawn_fetch_tag_groups();
                self.spawn_fetch_official_plans_catalog(false);
                self.spawn_fetch_catalog_batch(0, false, Some(0));
                if let Some(sess) = self.current_session().cloned() {
                    let api = self.api.clone();
                    let tx = self.ev_tx.clone();
                    let ep = self.endpoint();
                    let zh = self.is_zh();
                    tokio::spawn(async move {
                        let res = api
                            .sign_in_with_cookie(ep, &sess.cookie_header, zh)
                            .await
                            .map_err(|e| format!("{e:#}"));
                        let _ = tx.send(InternalEvent::SessionVerified {
                            endpoint: ep,
                            result: res,
                            silent: true,
                        });
                    });
                }
                self.render_explorer();
            }
            "btn_daily" => self.handle_action("daily"),
            "btn_clear_search" => {
                self.search_query.clear();
                self.remote_search_results = None;
                self.searching_remote = false;
                self.search_seq += 1;
                self.winc.set_input(PAGE_EXPLORER, None, "search_input", "");
                self.render_explorer();
            }
            "btn_sync_all" => {
                self.spawn_sync_all_catalog();
                self.render_explorer();
            }
            "btn_quick_search" => self.prompt_quick_search(),
            "btn_load_from_editor" => self.handle_action("preview"),
            "btn_code_now" => {
                if let Some(detail) = self.current_detail.clone() {
                    self.generate_and_open_solution(&detail);
                }
            }
            "btn_run_test" => self.handle_action("test"),
            "btn_run_test_custom" => {
                let custom = self.testcase_text.clone();
                if let Some(slug) = self.current_detail.as_ref().map(|d| d.title_slug.clone()) {
                    self.prefs.custom_testcases.insert(slug, custom.clone());
                    let _ = save_preferences(&self.prefs);
                }
                self.start_editor_action(EditorActionKind::Test {
                    custom_input: Some(custom),
                });
            }
            "btn_reset_testcase" => {
                if let Some(detail) = &self.current_detail {
                    let default_tc = detail.default_testcase().to_string();
                    self.testcase_text = default_tc.clone();
                    self.prefs.custom_testcases.remove(&detail.title_slug);
                    let _ = save_preferences(&self.prefs);
                    self.winc
                        .set_input(PAGE_PROBLEM, None, "testcase_input", &default_tc);
                }
            }
            "btn_submit_code" => self.handle_action("submit"),
            "btn_toggle_fav" => {
                if let Some(detail) = &self.current_detail {
                    let slug = detail.title_slug.clone();
                    if let Some(pos) = self.prefs.favorites.iter().position(|s| s == &slug) {
                        self.prefs.favorites.remove(pos);
                    } else {
                        self.prefs.favorites.insert(0, slug);
                    }
                    let _ = save_preferences(&self.prefs);
                    self.render_all_open_pages();
                }
            }
            "btn_refresh_solutions" => {
                self.active_solution = None;
                self.solutions_for_slug = None;
                self.spawn_fetch_solutions(false);
            }
            "btn_clear_sol_search" => {
                self.sol_search_query.clear();
                self.sol_search_seq += 1;
                self.winc
                    .set_input(PAGE_PROBLEM, None, "sol_search_input", "");
                self.spawn_fetch_solutions(false);
            }
            "btn_load_more_solutions" => {
                self.spawn_fetch_solutions(true);
            }
            "btn_sol_back" => {
                self.active_solution = None;
                self.loading_solution_article = false;
                self.render_problem_panel();
            }
            "btn_copy_active_sol" => {
                if let Some(url) = self.active_solution.as_ref().map(|a| a.web_url.clone()) {
                    self.copy_url_with_feedback("active_sol", &url);
                }
            }
            "btn_copy_problem_url" => {
                if let Some(url) = self.current_detail.as_ref().map(|d| d.web_url()) {
                    self.copy_url_with_feedback("problem", &url);
                }
            }
            _ => {}
        }
    }

    fn handle_input(&mut self, params: &Value) {
        let id = params.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let value = params.get("value").and_then(|v| v.as_str()).unwrap_or("");
        match id {
            "search_input" => {
                self.search_query = value.to_string();
                self.search_seq += 1;
                if self.search_query.trim().is_empty() {
                    self.remote_search_results = None;
                    self.searching_remote = false;
                } else {
                    let seq = self.search_seq;
                    let tx = self.ev_tx.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(350)).await;
                        let _ = tx.send(InternalEvent::DebouncedSearchTrigger { seq });
                    });
                }
                self.render_explorer();
            }
            "testcase_input" => {
                self.testcase_text = value.to_string();
            }
            "sol_search_input" => {
                let prev_trimmed = self.sol_search_query.trim().to_string();
                let was_non_empty = !prev_trimmed.is_empty();
                self.sol_search_query = value.to_string();
                let new_trimmed = self.sol_search_query.trim().to_string();
                let is_non_empty = !new_trimmed.is_empty();
                if new_trimmed != prev_trimmed {
                    self.sol_search_seq += 1;
                    let seq = self.sol_search_seq;
                    let tx = self.ev_tx.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(400)).await;
                        let _ = tx.send(InternalEvent::DebouncedSolSearchTrigger { seq });
                    });
                }
                if was_non_empty != is_non_empty {
                    self.render_problem_panel();
                }
            }
            _ => {}
        }
    }

    fn handle_submit(&mut self, params: &Value) {
        let id = params.get("id").and_then(|v| v.as_str()).unwrap_or("");
        if id == "search_input" {
            if let Some(v) = params.get("value").and_then(|v| v.as_str()) {
                self.search_query = v.to_string();
            }
            self.trigger_remote_search();
            self.render_explorer();
        } else if id == "sol_search_input" {
            if let Some(v) = params.get("value").and_then(|v| v.as_str()) {
                self.sol_search_query = v.to_string();
            }
            self.sol_search_seq += 1;
            self.spawn_fetch_solutions(false);
        } else if id == "testcase_input" {
            if let Some(v) = params.get("value").and_then(|v| v.as_str()) {
                self.testcase_text = v.to_string();
            }
            self.start_editor_action(EditorActionKind::Test {
                custom_input: Some(self.testcase_text.clone()),
            });
        }
    }

    fn handle_change(&mut self, params: &Value) {
        let id = params.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let prop = params.get("property").and_then(|v| v.as_str()).unwrap_or("");

        // Track expanded/collapsed tree nodes + lazy-load uncached buckets on expand!
        if id == "problem_tree" && prop == "expanded" {
            let is_exp = params.get("value").and_then(|v| v.as_bool()).unwrap_or(false);
            if let Some(item_id) = params.get("item").and_then(|v| v.as_str()) {
                if is_exp {
                    self.expanded_nodes.insert(item_id.to_string());
                    if let Some(b_idx) = extract_bucket_index(item_id) {
                        self.ensure_bucket_loaded(b_idx);
                    } else if item_id == "group:special" {
                        self.ensure_special_loaded();
                    } else if let Some((diff, page)) = extract_diff_bucket(item_id) {
                        self.ensure_diff_bucket_loaded(diff, page);
                    } else if item_id == "group:status:solved" {
                        let solved_tot = self.user_progress.map(|p| p.solved).unwrap_or(0);
                        if solved_tot <= 100 {
                            self.ensure_status_bucket_loaded(ProblemStatus::Solved, 0);
                        }
                    } else if item_id == "group:status:tried" {
                        let tried_tot = self.user_progress.map(|p| p.tried).unwrap_or(0);
                        if tried_tot <= 100 {
                            self.ensure_status_bucket_loaded(ProblemStatus::Attempted, 0);
                        }
                    } else if let Some((st, page)) = extract_status_bucket(item_id) {
                        self.ensure_status_bucket_loaded(st, page);
                    } else if let Some(plan_slug) = item_id.strip_prefix("plan:") {
                        self.ensure_plan_loaded(plan_slug);
                    } else if item_id == "group:tags" {
                        if self.tag_groups.is_empty() && !self.loading_tags {
                            self.spawn_fetch_tag_groups();
                        }
                    } else if let Some(tag_slug) = item_id.strip_prefix("tag_item:") {
                        if self.tag_known_total(tag_slug).map(|n| n <= 100).unwrap_or(true) {
                            self.ensure_tag_bucket_loaded(tag_slug, 0);
                        }
                    } else if let Some((tag_slug, page)) = extract_tag_bucket(item_id) {
                        self.ensure_tag_bucket_loaded(tag_slug, page);
                    }
                } else {
                    self.expanded_nodes.remove(item_id);
                }
                self.render_explorer();
            }
            return;
        }

        if id == "sel_lang" && prop == "value" {
            if let Some(idx) = params.get("value").and_then(|v| v.as_u64()) {
                if let Some(detail) = &self.current_detail {
                    if let Some(snip) = detail.code_snippets.get(idx as usize) {
                        self.selected_lang = snip.lang_slug.clone();
                        self.render_problem_panel();
                    }
                }
            }
        } else if id == "sel_sol_sort" && prop == "value" {
            if let Some(idx) = params.get("value").and_then(|v| v.as_u64()) {
                self.sol_sort_idx = idx as usize;
                self.active_solution = None;
                self.solutions_for_slug = None;
                self.spawn_fetch_solutions(false);
            }
        } else if id == "sel_sol_lang" && prop == "value" {
            if let Some(idx) = params.get("value").and_then(|v| v.as_u64()) {
                self.sol_lang_idx = (idx as usize).min(SOL_LANG_SLUGS.len().saturating_sub(1));
                self.active_solution = None;
                self.solutions_for_slug = None;
                self.spawn_fetch_solutions(false);
            }
        } else if id == "problem_tabs" && prop == "selected" {
            if let Some(idx) = params.get("value").and_then(|v| v.as_u64()) {
                self.active_problem_tab = idx as usize;
                if self.active_problem_tab == 1 {
                    let need_load = self
                        .current_detail
                        .as_ref()
                        .map(|d| self.solutions_for_slug.as_deref() != Some(d.title_slug.as_str()))
                        .unwrap_or(false);
                    if need_load && !self.loading_solutions {
                        self.spawn_fetch_solutions(false);
                    }
                }
            }
        }
    }

    fn ensure_bucket_loaded(&mut self, bucket_idx: usize) {
        let all_synced = self.total_problems > 0 && self.problems.len() >= self.total_problems;
        let start = bucket_idx * 100 + 1;
        let end = (bucket_idx + 1) * 100;
        let existing_in_bucket = self
            .problems
            .iter()
            .filter(|p| {
                p.frontend_id
                    .trim()
                    .parse::<usize>()
                    .map(|n| n >= start && n <= end)
                    .unwrap_or(false)
            })
            .count();

        if all_synced || existing_in_bucket >= 100 || self.fetched_buckets.contains(&bucket_idx) {
            return;
        }
        if self.loading_catalog {
            return;
        }
        self.loading_bucket = Some(bucket_idx);
        self.spawn_fetch_catalog_batch(bucket_idx * API_BATCH_SIZE, true, Some(bucket_idx));
        self.render_explorer();
    }

    fn ensure_special_loaded(&mut self) {
        let all_synced = self.total_problems > 0 && self.problems.len() >= self.total_problems;
        if all_synced || self.fetched_special || self.loading_special {
            return;
        }
        let total = self.total_problems;
        if total == 0 {
            return;
        }
        self.loading_special = true;
        self.render_explorer();

        let api = self.api.clone();
        let ep = self.endpoint();
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();

        tokio::spawn(async move {
            // Special series on CN sit in the tail ~500 problems of problemsetQuestionList
            let start_skip = (total.saturating_sub(500) / API_BATCH_SIZE) * API_BATCH_SIZE;
            let mut all_fetched: Vec<ProblemSummary> = Vec::new();
            let mut latest_total = total;
            let mut skip = start_skip;
            let mut err_msg: Option<String> = None;

            while skip < latest_total {
                match api
                    .fetch_problem_list(ep, sess.as_ref(), skip, API_BATCH_SIZE, None, None, None, None)
                    .await
                {
                    Ok((tot, batch)) => {
                        latest_total = tot.max(latest_total);
                        if batch.is_empty() {
                            break;
                        }
                        all_fetched.extend(batch);
                        skip += API_BATCH_SIZE;
                        tokio::time::sleep(Duration::from_millis(120)).await;
                    }
                    Err(e) => {
                        err_msg = Some(format!("{e:#}"));
                        break;
                    }
                }
            }

            let res = if let Some(err) = err_msg {
                if all_fetched.is_empty() {
                    Err(err)
                } else {
                    Ok((latest_total, all_fetched))
                }
            } else {
                Ok((latest_total, all_fetched))
            };
            let _ = tx.send(InternalEvent::SpecialSeriesLoaded {
                endpoint: ep,
                result: res,
            });
        });
    }

    fn ensure_diff_bucket_loaded(&mut self, diff: Difficulty, page: usize) {
        let all_synced = self.total_problems > 0 && self.problems.len() >= self.total_problems;
        if all_synced || self.diff_pages.contains_key(&(diff, page)) || self.loading_diff_bucket.is_some() {
            return;
        }
        self.loading_diff_bucket = Some((diff, page));
        self.render_explorer();

        let api = self.api.clone();
        let ep = self.endpoint();
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();

        tokio::spawn(async move {
            let res = api
                .fetch_problem_list(
                    ep,
                    sess.as_ref(),
                    page * API_BATCH_SIZE,
                    API_BATCH_SIZE,
                    None,
                    Some(diff),
                    None,
                    None,
                )
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::DiffBucketLoaded {
                endpoint: ep,
                diff,
                page,
                result: res,
            });
        });
    }

    fn ensure_status_bucket_loaded(&mut self, status: ProblemStatus, page: usize) {
        let all_synced = self.total_problems > 0 && self.problems.len() >= self.total_problems;
        if all_synced
            || self.status_pages.contains_key(&(status, page))
            || self.loading_status_bucket.is_some()
        {
            return;
        }
        let Some(sess) = self.current_session().cloned() else {
            return;
        };
        self.loading_status_bucket = Some((status, page));
        self.render_explorer();

        let api = self.api.clone();
        let ep = self.endpoint();
        let tx = self.ev_tx.clone();

        tokio::spawn(async move {
            let res = api
                .fetch_problem_list(
                    ep,
                    Some(&sess),
                    page * API_BATCH_SIZE,
                    API_BATCH_SIZE,
                    None,
                    None,
                    Some(status),
                    None,
                )
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::StatusBucketLoaded {
                endpoint: ep,
                status,
                page,
                result: res,
            });
        });
    }

    fn spawn_fetch_user_progress(&self) {
        let Some(sess) = self.current_session().cloned() else {
            return;
        };
        let api = self.api.clone();
        let ep = self.endpoint();
        let tx = self.ev_tx.clone();
        tokio::spawn(async move {
            let res = api
                .fetch_user_progress(ep, &sess)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::UserProgressLoaded {
                endpoint: ep,
                result: res,
            });
        });
    }

    fn tag_known_total(&self, slug: &str) -> Option<usize> {
        if let Some(&tot) = self.tag_totals.get(slug) {
            return Some(tot);
        }
        for grp in &self.tag_groups {
            for t in &grp.tags {
                if t.slug == slug {
                    return t.question_num;
                }
            }
        }
        None
    }

    fn spawn_fetch_tag_groups(&mut self) {
        if self.loading_tags {
            return;
        }
        self.loading_tags = true;
        let api = self.api.clone();
        let ep = self.endpoint();
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();
        tokio::spawn(async move {
            let res = api
                .fetch_topic_tag_groups(ep, sess.as_ref())
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::TagGroupsLoaded {
                endpoint: ep,
                result: res,
            });
        });
    }

    fn ensure_tag_bucket_loaded(&mut self, tag_slug: &str, page: usize) {
        let key = (tag_slug.to_string(), page);
        if self.tag_pages.contains_key(&key) || self.loading_tag_bucket.is_some() {
            return;
        }
        self.loading_tag_bucket = Some(key);
        self.render_explorer();

        let api = self.api.clone();
        let ep = self.endpoint();
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();
        let slug_owned = tag_slug.to_string();

        tokio::spawn(async move {
            let res = api
                .fetch_problem_list(
                    ep,
                    sess.as_ref(),
                    page * API_BATCH_SIZE,
                    API_BATCH_SIZE,
                    None,
                    None,
                    None,
                    Some(&slug_owned),
                )
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::TagBucketLoaded {
                endpoint: ep,
                slug: slug_owned,
                page,
                result: res,
            });
        });
    }

    fn spawn_fetch_official_plans_catalog(&self, open_picker: bool) {
        let api = self.api.clone();
        let ep = self.endpoint();
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();
        tokio::spawn(async move {
            let res = api
                .fetch_official_study_plans(ep, sess.as_ref())
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::OfficialPlansCatalogLoaded {
                endpoint: ep,
                open_picker,
                result: res,
            });
        });
    }

    fn ensure_plan_loaded(&mut self, slug: &str) {
        let plans = self.prefs.plans_for(self.endpoint());
        let Some(entry) = plans.into_iter().find(|p| p.slug == slug) else {
            return;
        };
        if entry.is_custom {
            if self.custom_plan_items.contains_key(slug) || self.loading_plan.as_deref() == Some(slug) {
                return;
            }
            self.loading_plan = Some(slug.to_string());
            self.render_explorer();
            self.spawn_resolve_custom_plan(entry);
            return;
        }
        if self.plan_details.contains_key(slug) || self.loading_plan.as_deref() == Some(slug) {
            return;
        }
        self.loading_plan = Some(slug.to_string());
        self.render_explorer();
        self.spawn_fetch_study_plan_detail(slug, false);
    }

    fn spawn_fetch_study_plan_detail(&self, slug: &str, add_to_saved: bool) {
        let api = self.api.clone();
        let ep = self.endpoint();
        let zh = self.is_zh();
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();
        let slug_owned = slug.to_string();
        tokio::spawn(async move {
            let res = api
                .fetch_study_plan_detail(ep, sess.as_ref(), &slug_owned, zh)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::StudyPlanDetailLoaded {
                endpoint: ep,
                slug: slug_owned,
                add_to_saved,
                result: res,
            });
        });
    }

    fn spawn_resolve_custom_plan(&self, entry: SavedPlanEntry) {
        let api = self.api.clone();
        let ep = self.endpoint();
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();
        let local_snapshot = self.problems.clone();

        tokio::spawn(async move {
            let mut resolved = Vec::new();
            let mut seen = HashSet::new();
            for raw_id in &entry.problem_ids {
                let q = raw_id.trim();
                if q.is_empty() {
                    continue;
                }
                let local_hit = local_snapshot
                    .iter()
                    .find(|p| {
                        p.frontend_id.eq_ignore_ascii_case(q)
                            || p.title_slug.eq_ignore_ascii_case(q)
                    })
                    .cloned();
                if let Some(hit) = local_hit {
                    if seen.insert(hit.title_slug.clone()) {
                        resolved.push(hit);
                    }
                    continue;
                }
                if let Ok((_, list)) = api
                    .fetch_problem_list(ep, sess.as_ref(), 0, 20, Some(q), None, None, None)
                    .await
                {
                    let exact = list
                        .iter()
                        .find(|p| {
                            p.frontend_id.eq_ignore_ascii_case(q)
                                || p.title_slug.eq_ignore_ascii_case(q)
                        })
                        .or_else(|| list.first())
                        .cloned();
                    if let Some(hit) = exact {
                        if seen.insert(hit.title_slug.clone()) {
                            resolved.push(hit);
                        }
                    }
                }
            }
            let _ = tx.send(InternalEvent::CustomPlanResolved {
                endpoint: ep,
                slug: entry.slug,
                items: resolved,
            });
        });
    }

    fn sign_out_current_endpoint(&mut self) {
        let ep = self.endpoint();
        let zh = self.is_zh();
        self.sessions.clear(ep);
        let _ = save_sessions(&self.sessions);
        self.diff_pages.clear();
        self.user_progress = None;
        self.status_pages.clear();
        self.tag_pages.clear();
        self.plan_details.clear();
        self.info_banner = Some(if zh {
            format!("已退出 {} 登录", ep.short_label())
        } else {
            format!("Signed out of {}", ep.short_label())
        });
        self.update_explorer_badge();
        self.render_all_open_pages();
        self.spawn_fetch_catalog_batch(0, false, Some(0));
    }

    fn prompt_account_menu(&self) {
        let ep = self.endpoint();
        let cn = self.is_zh();
        let next = ep.toggled();
        let username = self
            .current_session()
            .map(|s| s.username.as_str())
            .unwrap_or("");
        let title = if cn { "账号与站点" } else { "Account & Site" };
        let placeholder = if cn { "选择操作" } else { "Choose an action" };
        let items = if cn {
            vec![
                (
                    format!(
                        "🌐 切换至{}",
                        if next == Endpoint::Com { "国际站 (US)" } else { "中国站 (CN)" }
                    ),
                    Some(next.base_url().trim_start_matches("https://").to_string()),
                ),
                (
                    "📋 管理精选题单".to_string(),
                    Some("添加或删除题单".to_string()),
                ),
                (format!("🚪 退出登录 ({username})"), None),
            ]
        } else {
            vec![
                (
                    format!("🌐 Switch to {}", next.short_label()),
                    Some(next.base_url().trim_start_matches("https://").to_string()),
                ),
                (
                    "📋 Manage Study Plans".to_string(),
                    Some("Add or remove lists".to_string()),
                ),
                (format!("🚪 Sign Out ({username})"), None),
            ]
        };

        let winc = self.winc.clone();
        let tx = self.ev_tx.clone();
        tokio::spawn(async move {
            if let Ok(Some(choice)) = winc.show_pick(title, placeholder, items, 0).await {
                let _ = tx.send(InternalEvent::AccountMenuChosen {
                    endpoint: ep,
                    choice,
                });
            }
        });
    }

    fn prompt_manage_plans(&self) {
        let ep = self.endpoint();
        let cn = self.is_zh();
        let saved_cnt = self.prefs.plans_for(ep).len();
        let title = if cn { "管理题单" } else { "Manage Lists" };
        let placeholder = if cn { "选择操作" } else { "Choose an action" };
        let items = if cn {
            vec![
                (
                    "➕ 添加官方题单".to_string(),
                    Some("Hot 100、LeetCode 75 等".to_string()),
                ),
                (
                    "🔗 按链接 / Slug 添加".to_string(),
                    Some("输入 slug 或题单网址".to_string()),
                ),
                (
                    "📝 新建自定义题单".to_string(),
                    Some("格式：名称: 1, 3, 15".to_string()),
                ),
                (
                    format!("🗑️ 删除题单 ({saved_cnt})"),
                    Some("移除已保存的题单".to_string()),
                ),
                (
                    "🔄 恢复默认题单".to_string(),
                    Some("热题 100 + 面试经典 150".to_string()),
                ),
            ]
        } else {
            vec![
                (
                    "➕ Add Official Plan".to_string(),
                    Some("Top 100, LeetCode 75, etc.".to_string()),
                ),
                (
                    "🔗 Add by Slug / URL".to_string(),
                    Some("Enter plan slug or URL".to_string()),
                ),
                (
                    "📝 New Custom List".to_string(),
                    Some("Format: Name: 1, 3, 15".to_string()),
                ),
                (
                    format!("🗑️ Remove Plan ({saved_cnt})"),
                    Some("Remove a saved list".to_string()),
                ),
                (
                    "🔄 Restore Defaults".to_string(),
                    Some("Top 100 + Interview 150".to_string()),
                ),
            ]
        };

        let winc = self.winc.clone();
        let tx = self.ev_tx.clone();
        tokio::spawn(async move {
            if let Ok(Some(choice)) = winc.show_pick(title, placeholder, items, 0).await {
                let _ = tx.send(InternalEvent::PlanManagerActionChosen {
                    endpoint: ep,
                    choice,
                });
            }
        });
    }

    fn prompt_pick_official_plan_to_add(&self) {
        let ep = self.endpoint();
        let cn = self.is_zh();
        let Some(ref catalog) = self.official_plans_catalog else {
            self.spawn_fetch_official_plans_catalog(true);
            return;
        };
        let existing_slugs: HashSet<String> = self
            .prefs
            .plans_for(ep)
            .into_iter()
            .map(|p| p.slug)
            .collect();
        let available: Vec<StudyPlanSummary> = catalog
            .iter()
            .filter(|p| !existing_slugs.contains(&p.slug))
            .cloned()
            .collect();

        if available.is_empty() {
            return;
        }
        let pick_items: Vec<(String, Option<String>)> = available
            .iter()
            .map(|p| {
                let detail = if cn {
                    format!("{} 题 · {}", p.question_num, p.slug)
                } else {
                    format!("{} questions · {}", p.question_num, p.slug)
                };
                (p.name.clone(), Some(detail))
            })
            .collect();

        let title = if cn {
            "添加力扣官方免费题单"
        } else {
            "Add Official Free Study Plan"
        };
        let placeholder = if cn {
            "搜索或选择要添加到侧边栏的官方题单..."
        } else {
            "Search or pick an official study plan to add..."
        };

        let winc = self.winc.clone();
        let tx = self.ev_tx.clone();
        tokio::spawn(async move {
            if let Ok(Some(idx)) = winc.show_pick(title, placeholder, pick_items, 0).await {
                if let Some(summary) = available.get(idx).cloned() {
                    let _ = tx.send(InternalEvent::OfficialPlanAddChosen {
                        endpoint: ep,
                        summary,
                    });
                }
            }
        });
    }

    fn prompt_remove_saved_plan(&self) {
        let ep = self.endpoint();
        let cn = self.is_zh();
        let saved = self.prefs.plans_for(ep);
        if saved.is_empty() {
            return;
        }
        let pick_items: Vec<(String, Option<String>)> = saved
            .iter()
            .map(|p| {
                let detail = if p.is_custom {
                    if cn {
                        format!("自定义题单 · {} 题", p.problem_ids.len())
                    } else {
                        format!("Custom list · {} problems", p.problem_ids.len())
                    }
                } else if cn {
                    format!("官方题单 · {}", p.slug)
                } else {
                    format!("Official plan · {}", p.slug)
                };
                (p.name.clone(), Some(detail))
            })
            .collect();

        let title = if cn { "删除题单" } else { "Remove Study Plan" };
        let placeholder = if cn {
            "选择要从侧边栏移除的题单..."
        } else {
            "Pick a study plan to remove..."
        };

        let winc = self.winc.clone();
        let tx = self.ev_tx.clone();
        tokio::spawn(async move {
            if let Ok(Some(idx)) = winc.show_pick(title, placeholder, pick_items, 0).await {
                if let Some(entry) = saved.get(idx) {
                    let _ = tx.send(InternalEvent::PlanRemoveChosen {
                        endpoint: ep,
                        slug: entry.slug.clone(),
                    });
                }
            }
        });
    }

    fn spawn_fetch_difficulty_counts(&self) {
        let api = self.api.clone();
        let ep = self.endpoint();
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();
        tokio::spawn(async move {
            let res = api
                .fetch_difficulty_counts(ep, sess.as_ref())
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::DifficultyCountsLoaded {
                endpoint: ep,
                result: res,
            });
        });
    }

    fn spawn_fetch_solutions(&mut self, append: bool) {
        let Some(detail) = &self.current_detail else {
            return;
        };
        if append
            && (self.loading_solutions
                || self.loading_more_solutions
                || !self.solutions_has_more
                || self.solutions.len() >= MAX_LOADED_SOLUTIONS)
        {
            return;
        }

        let slug = detail.title_slug.clone();
        let ep = detail.endpoint;
        let sort_idx = self.sol_sort_idx;
        let lang_tag = SOL_LANG_SLUGS
            .get(self.sol_lang_idx)
            .map(|(s, _)| *s)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        let search_kw = {
            let trimmed = self.sol_search_query.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        };

        self.solutions_req_seq += 1;
        let req_seq = self.solutions_req_seq;
        let (skip, fetch_count) = if append {
            let remaining = MAX_LOADED_SOLUTIONS.saturating_sub(self.solutions.len());
            let count = SOL_PAGE_SIZE.min(remaining);
            if count == 0 {
                self.solutions_has_more = false;
                self.render_problem_panel();
                return;
            }
            self.loading_more_solutions = true;
            (self.solutions_skip, count)
        } else {
            self.solutions_skip = 0;
            self.solutions_has_more = false;
            self.loading_solutions = true;
            self.loading_more_solutions = false;
            self.active_solution = None;
            (0, SOL_PAGE_SIZE)
        };
        self.solutions_error = None;
        self.render_problem_panel();

        let api = self.api.clone();
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();

        tokio::spawn(async move {
            let res = api
                .fetch_solution_list(
                    ep,
                    sess.as_ref(),
                    &slug,
                    sort_idx,
                    lang_tag.as_deref(),
                    search_kw.as_deref(),
                    skip,
                    fetch_count,
                )
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::SolutionsLoaded {
                endpoint: ep,
                slug,
                seq: req_seq,
                append,
                requested: fetch_count,
                result: res,
            });
        });
    }

    fn open_solution_at_index(&mut self, idx: usize) {
        let Some(detail) = &self.current_detail else {
            return;
        };
        let Some(summary) = self.solutions.get(idx).cloned() else {
            return;
        };
        let ep = detail.endpoint;
        let prob_slug = detail.title_slug.clone();
        let cache_key = (ep, summary.slug.clone());

        if let Some(cached) = self.solution_article_cache.get(&cache_key).cloned() {
            let md = normalize_solution_markdown(&cached.content);
            self.active_solution = Some(cached);
            self.loading_solution_article = false;
            self.ensure_markdown_images(&md);
            self.render_problem_panel();
            return;
        }

        self.loading_solution_article = true;
        self.solutions_error = None;
        self.render_problem_panel();

        let api = self.api.clone();
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();
        let sol_slug = summary.slug.clone();
        let zh = self.is_zh();

        tokio::spawn(async move {
            let res = api
                .fetch_solution_article(ep, sess.as_ref(), &prob_slug, &summary, zh)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::SolutionArticleLoaded {
                endpoint: ep,
                problem_slug: prob_slug,
                sol_slug,
                result: res,
            });
        });
    }

    fn handle_action(&mut self, action: &str) {
        match action {
            "sign_in" => self.prompt_sign_in_choice(),
            "switch_endpoint" => {
                self.request_show_problem_panel(false);
                let next = self.endpoint().toggled();
                self.settings.endpoint = next;
                self.prefs.endpoint_override = Some(next);
                let _ = save_preferences(&self.prefs);
                self.on_endpoint_changed();
            }
            "search" => {
                if self.problems.is_empty() {
                    self.request_show_problem_panel(false);
                    self.spawn_fetch_catalog_batch(0, false, Some(0));
                } else {
                    self.prompt_quick_search();
                }
            }
            "daily" => {
                self.request_show_problem_panel(false);
                if let Some(daily) = self.daily.clone() {
                    self.select_problem_by_slug(&daily.title_slug, false, None);
                } else {
                    self.spawn_fetch_daily(true);
                }
            }
            "preview" => {
                self.request_show_problem_panel(false);
                self.start_editor_action(EditorActionKind::Preview);
            }
            "test" => {
                self.request_show_problem_panel(false);
                let custom = if !self.testcase_text.trim().is_empty() {
                    Some(self.testcase_text.clone())
                } else {
                    None
                };
                self.start_editor_action(EditorActionKind::Test {
                    custom_input: custom,
                });
            }
            "submit" => {
                self.request_show_problem_panel(false);
                self.start_editor_action(EditorActionKind::Submit);
            }
            _ => {}
        }
    }

    fn handle_document_opened(&mut self, params: &Value) {
        let Some(doc_id) = params.get("document").and_then(|v| v.as_i64()) else {
            return;
        };
        let path = params
            .get("path")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let text = params
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let lc_meta = parse_lc_file(&text);

        if self.settings.lsp_friendly {
            if let (Some(ref p), Some(ref meta)) = (&path, &lc_meta) {
                let file_path = std::path::Path::new(p);
                let configured_dir = resolve_solutions_dir_path(
                    self.workspace_path.as_deref(),
                    &self.settings.workspace_folder,
                );
                let root_dir = resolve_lsp_workspace_root(file_path, &configured_dir);
                ensure_lsp_workspace_files(&root_dir, &meta.lang);
                if let Some(parent) = file_path.parent() {
                    ensure_lsp_subdir_files(&root_dir, parent, &meta.lang, &text);
                }
            }
        }

        self.tracked_docs
            .insert(doc_id, TrackedDocument { text, lc_meta });
    }

    fn handle_document_changed(&mut self, params: &Value) {
        let Some(doc_id) = params.get("document").and_then(|v| v.as_i64()) else {
            return;
        };
        if let Some(doc) = self.tracked_docs.get_mut(&doc_id) {
            if let Some(full_text) = params.get("text").and_then(|v| v.as_str()) {
                doc.text = full_text.to_string();
                doc.lc_meta = parse_lc_file(&doc.text);
            } else if let Some(changes) = params.get("changes").and_then(|v| v.as_array()) {
                for ch in changes {
                    apply_incremental_change(&mut doc.text, ch);
                }
                doc.lc_meta = parse_lc_file(&doc.text);
            }
        }
    }

    fn trigger_configured_sign_in(&mut self) {
        let ep = self.endpoint();
        if self.settings.login_method == "cookie" {
            self.prompt_manual_cookie_input(ep);
        } else {
            self.start_browser_auto_login(ep);
        }
    }

    fn prompt_sign_in_choice(&self) {
        if self.signing_in {
            return;
        }
        let winc = self.winc.clone();
        let tx = self.ev_tx.clone();
        let ep = self.endpoint();
        let cn = self.is_zh();
        let title = if cn {
            format!("登录 {} — 选择方式", ep.short_label())
        } else {
            format!("Sign In ({})", ep.short_label())
        };
        let placeholder = if cn {
            "选择登录方式（推荐浏览器一键登录，免手动复制 Cookie）"
        } else {
            "Choose sign-in method (Browser auto-login recommended)"
        };
        let items = if cn {
            vec![
                (
                    "🌐 浏览器一键登录（推荐）".to_string(),
                    Some("自动打开默认浏览器进入力扣登录页，登录后自动获取 Cookie 并关闭窗口".to_string()),
                ),
                (
                    "📋 手动粘贴 Cookie".to_string(),
                    Some("直接粘贴浏览器请求头中的 LEETCODE_SESSION / Cookie".to_string()),
                ),
            ]
        } else {
            vec![
                (
                    "🌐 Browser Auto-Login (Recommended)".to_string(),
                    Some("Opens your default browser to sign in, auto-captures Cookie and closes".to_string()),
                ),
                (
                    "📋 Paste Cookie Manually".to_string(),
                    Some("Paste LEETCODE_SESSION / Cookie header".to_string()),
                ),
            ]
        };

        tokio::spawn(async move {
            if let Ok(Some(idx)) = winc.show_pick(&title, placeholder, items, 0).await {
                let _ = tx.send(InternalEvent::SignInMethodChosen {
                    endpoint: ep,
                    choice: idx,
                });
            }
        });
    }

    fn start_browser_auto_login(&mut self, endpoint: Endpoint) {
        if self.signing_in {
            return;
        }
        let zh = self.is_zh_for(endpoint);
        self.signing_in = true;
        self.catalog_error = None;
        self.info_banner = Some(if zh {
            "🌐 已打开浏览器窗口，请完成登录（登录后自动保存并关闭窗口）".to_string()
        } else {
            "🌐 Browser opened. Complete sign-in to auto-capture Cookie.".to_string()
        });
        self.update_explorer_badge();
        self.render_explorer();

        let api = self.api.clone();
        let tx = self.ev_tx.clone();
        let custom_browser = if self.settings.browser_path.trim().is_empty() {
            None
        } else {
            Some(self.settings.browser_path.clone())
        };
        tokio::spawn(async move {
            let res = browser_interactive_sign_in(&api, endpoint, custom_browser.as_deref(), zh)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::SessionVerified {
                endpoint,
                result: res,
                silent: false,
            });
        });
    }

    fn prompt_manual_cookie_input(&self, endpoint: Endpoint) {
        let winc = self.winc.clone();
        let tx = self.ev_tx.clone();
        let zh = self.is_zh_for(endpoint);
        tokio::spawn(async move {
            let title = if zh {
                format!("登录 {} (手动粘贴 Cookie)", endpoint.short_label())
            } else {
                format!("Sign In ({}) — Paste Cookie", endpoint.short_label())
            };
            let placeholder = if zh {
                "粘贴浏览器 Cookie (含 LEETCODE_SESSION=...; csrftoken=...)"
            } else {
                "Paste browser Cookie (containing LEETCODE_SESSION=...; csrftoken=...)"
            };
            if let Ok(Some(raw)) = winc.show_input(&title, "", placeholder, true).await {
                if !raw.trim().is_empty() {
                    let _ = tx.send(InternalEvent::SignInCookieSubmitted {
                        endpoint,
                        raw_cookie: raw,
                    });
                }
            }
        });
    }

    fn prompt_quick_search(&self) {
        if self.problems.is_empty() {
            return;
        }
        let cn = self.is_zh();
        let snapshot: Vec<(String, String, Option<String>)> = self
            .problems
            .iter()
            .take(1000)
            .map(|p| {
                let label = format!(
                    "{}#{} {}",
                    p.status.badge(),
                    p.frontend_id,
                    p.display_title(cn)
                );
                let detail = format!(
                    "{} · {:.1}% · {}",
                    p.difficulty.label(cn),
                    p.ac_rate,
                    p.title_slug
                );
                (p.title_slug.clone(), label, Some(detail))
            })
            .collect();

        let pick_items: Vec<(String, Option<String>)> = snapshot
            .iter()
            .map(|(_, l, d)| (l.clone(), d.clone()))
            .collect();

        let winc = self.winc.clone();
        let tx = self.ev_tx.clone();
        let title = if cn {
            "力扣：搜索题目（选择后直接生成代码并预览）"
        } else {
            "LeetCode: Pick a Problem"
        };
        let placeholder = if cn {
            "输入题号、中文标题、英文标题或 slug..."
        } else {
            "Type problem id, title, or slug..."
        };

        tokio::spawn(async move {
            if let Ok(Some(idx)) = winc.show_pick(title, placeholder, pick_items, 0).await {
                if let Some((slug, _, _)) = snapshot.get(idx) {
                    let _ = tx.send(InternalEvent::QuickSearchChosen {
                        slug: slug.clone(),
                        open_code: true,
                    });
                }
            }
        });
    }

    fn start_editor_action(&mut self, action: EditorActionKind) {
        if matches!(action, EditorActionKind::Test { .. } | EditorActionKind::Submit) {
            if self.current_session().is_none() {
                self.info_banner = Some(if self.is_zh() {
                    "请先登录力扣账号后再运行测试或提交代码".to_string()
                } else {
                    "Please sign in to LeetCode before running tests or submitting".to_string()
                });
                self.render_explorer();
                self.trigger_configured_sign_in();
                return;
            }
            if self.judging {
                return;
            }
        }

        let winc = self.winc.clone();
        let tx = self.ev_tx.clone();
        tokio::spawn(async move {
            let res = winc.get_editor_text().await.map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::EditorFetchedForAction {
                action,
                editor_text: res,
            });
        });
    }

    fn request_show_problem_panel(&self, focus: bool) {
        if !self.supported_requests.contains("winc/showPage") {
            return;
        }
        let winc = self.winc.clone();
        tokio::spawn(async move {
            let _ = winc.show_page(PAGE_PROBLEM, focus).await;
        });
    }

    fn copy_url_with_feedback(&mut self, tag: &str, url: &str) {
        if crate::clipboard::copy_text_to_clipboard(url).is_ok() {
            self.copied_seq += 1;
            let seq = self.copied_seq;
            self.copied_tag = Some(tag.to_string());
            self.render_problem_panel();
            let tx = self.ev_tx.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(2)).await;
                let _ = tx.send(InternalEvent::ClearCopiedTag { seq });
            });
        }
    }

    fn select_problem_by_slug(
        &mut self,
        slug: &str,
        then_code: bool,
        then_judge: Option<PendingJudge>,
    ) {
        let ep = self.endpoint();
        self.detail_error = None;

        self.prefs.recent_slugs.retain(|s| s != slug);
        self.prefs.recent_slugs.insert(0, slug.to_string());
        self.prefs.recent_slugs.truncate(20);
        let _ = save_preferences(&self.prefs);

        if let Some(cached) = self.detail_cache.get(&(ep, slug.to_string())).cloned() {
            self.activate_problem_detail(cached.clone());
            if then_code {
                self.generate_and_open_solution(&cached);
            }
            if let Some(pj) = then_judge {
                self.spawn_judge(cached, pj);
            }
            return;
        }

        self.loading_slug = Some(slug.to_string());
        self.render_all_open_pages();

        let api = self.api.clone();
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();
        let slug_owned = slug.to_string();
        let zh = self.is_zh();

        tokio::spawn(async move {
            let res = api
                .fetch_problem_detail(ep, sess.as_ref(), &slug_owned, zh)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::DetailLoaded {
                endpoint: ep,
                slug: slug_owned,
                then_code,
                then_judge,
                result: res,
            });
        });
    }

    fn activate_problem_detail(&mut self, detail: ProblemDetail) {
        let slug = detail.title_slug.clone();
        let changed_problem = self.solutions_for_slug.as_deref() != Some(slug.as_str());
        if changed_problem {
            self.active_solution = None;
            self.loading_solution_article = false;
            self.solutions.clear();
            self.total_solutions = 0;
            self.solutions_skip = 0;
            self.solutions_has_more = false;
            self.solutions_req_seq += 1;
            self.loading_solutions = false;
            self.loading_more_solutions = false;
            self.sol_search_query.clear();
            self.sol_search_seq += 1;
            self.solutions_error = None;
            self.solutions_for_slug = None;
        }

        let preferred_lang = if detail
            .code_snippets
            .iter()
            .any(|s| s.lang_slug.eq_ignore_ascii_case(&self.selected_lang))
        {
            self.selected_lang.clone()
        } else if detail
            .code_snippets
            .iter()
            .any(|s| s.lang_slug.eq_ignore_ascii_case(&self.settings.default_language))
        {
            self.settings.default_language.clone()
        } else {
            detail
                .code_snippets
                .first()
                .map(|s| s.lang_slug.clone())
                .unwrap_or_else(|| self.settings.default_language.clone())
        };
        self.selected_lang = preferred_lang;

        let tc = self
            .prefs
            .custom_testcases
            .get(&slug)
            .cloned()
            .unwrap_or_else(|| detail.default_testcase().to_string());
        self.testcase_text = tc.clone();

        let desc_md = html_to_markdown(detail.display_html_for(self.is_zh()));
        self.loading_slug = None;
        self.detail_error = None;
        self.current_detail = Some(detail);
        self.ensure_markdown_images(&desc_md);
        self.render_all_open_pages();

        if self.open_pages.contains(PAGE_PROBLEM) {
            self.winc
                .set_input(PAGE_PROBLEM, None, "testcase_input", &tc);
            if changed_problem {
                self.winc
                    .set_input(PAGE_PROBLEM, None, "sol_search_input", "");
            }
            if self.active_problem_tab == 1 && changed_problem {
                self.spawn_fetch_solutions(false);
            }
        }
    }

    fn ensure_markdown_images(&mut self, md: &str) {
        let urls = extract_remote_image_urls(md);
        for url in urls.into_iter().take(16) {
            if self.image_keys.contains_key(&url) || !self.loading_images.insert(url.clone()) {
                continue;
            }
            let api = self.api.clone();
            let tx = self.ev_tx.clone();
            tokio::spawn(async move {
                let res = api
                    .fetch_image_bytes(&url)
                    .await
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(InternalEvent::ImageLoaded { url, result: res });
            });
        }
    }

    fn maybe_ensure_lsp_workspace(&self, lang_slug: &str) {
        if !self.settings.lsp_friendly {
            return;
        }
        let dir = default_solutions_dir(
            self.workspace_path.as_deref(),
            &self.settings.workspace_folder,
        );
        ensure_lsp_workspace_files(&dir, lang_slug);
    }

    fn generate_and_open_solution(&mut self, detail: &ProblemDetail) {
        let dir = default_solutions_dir(
            self.workspace_path.as_deref(),
            &self.settings.workspace_folder,
        );
        if self.settings.lsp_friendly {
            ensure_lsp_workspace_files(&dir, &self.selected_lang);
        }
        let target_path = build_solution_path(
            &dir,
            detail,
            &self.selected_lang,
            &self.settings.file_name_format,
            &self.settings.file_folder_mode,
        );

        let path = if target_path.exists() {
            if self.settings.lsp_friendly {
                if let Some(parent) = target_path.parent() {
                    let hint = fs::read_to_string(&target_path).unwrap_or_default();
                    ensure_lsp_subdir_files(&dir, parent, &self.selected_lang, &hint);
                }
            }
            target_path
        } else if let Some(existing) =
            find_existing_solution_file(&dir, detail, &self.selected_lang)
        {
            if self.settings.lsp_friendly {
                if let Some(parent) = existing.parent() {
                    let hint = fs::read_to_string(&existing).unwrap_or_default();
                    ensure_lsp_subdir_files(&dir, parent, &self.selected_lang, &hint);
                }
            }
            existing
        } else {
            if let Some(parent) = target_path.parent() {
                if let Err(e) = fs::create_dir_all(parent) {
                    self.catalog_error = Some(if self.is_zh() {
                        format!("创建题解子目录失败: {e}")
                    } else {
                        format!("Failed to create solution subfolder: {e}")
                    });
                    self.render_all_open_pages();
                    return;
                }
            }
            let content = generate_solution_content(
                detail,
                &self.selected_lang,
                self.settings.show_comment_description,
                self.settings.lsp_friendly,
            );
            if let Err(e) = fs::write(&target_path, &content) {
                self.catalog_error = Some(if self.is_zh() {
                    format!("写入解题文件失败: {e}")
                } else {
                    format!("Failed to write solution file: {e}")
                });
                self.render_all_open_pages();
                return;
            }
            // Refresh workspace manifests that index files in `dir` (e.g. Rust's rust-project.json)
            // and per-directory Go/Java helpers AFTER writing the new file.
            if self.settings.lsp_friendly {
                ensure_lsp_workspace_files(&dir, &self.selected_lang);
                if let Some(parent) = target_path.parent() {
                    ensure_lsp_subdir_files(&dir, parent, &self.selected_lang, &content);
                }
            }
            target_path
        };

        let path_str = path.to_string_lossy().to_string();
        let jump_line = fs::read_to_string(&path)
            .ok()
            .and_then(|s| parse_lc_file(&s).and_then(|m| m.code_start_line))
            .map(|l| l + 1);

        self.winc.open_file(&path_str, jump_line, Some(1));
    }

    fn load_problem_from_meta(
        &mut self,
        meta: crate::models::LcFileMeta,
        then_judge: Option<PendingJudge>,
    ) {
        if meta.endpoint != self.endpoint() {
            self.settings.endpoint = meta.endpoint;
            self.update_explorer_badge();
        }
        self.selected_lang = meta.lang.clone();

        if let Some(slug) = meta.slug {
            self.select_problem_by_slug(&slug, false, then_judge);
            return;
        }
        if let Some(found) = self
            .problems
            .iter()
            .find(|p| p.frontend_id.eq_ignore_ascii_case(&meta.frontend_id))
            .map(|p| p.title_slug.clone())
        {
            self.select_problem_by_slug(&found, false, then_judge);
            return;
        }

        let api = self.api.clone();
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();
        let ep = meta.endpoint;
        let fid = meta.frontend_id.clone();
        self.loading_slug = Some(format!("#{fid}"));
        self.render_problem_panel();

        tokio::spawn(async move {
            let res = api
                .find_slug_by_frontend_id(ep, sess.as_ref(), &fid)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::SlugResolved {
                endpoint: ep,
                frontend_id: fid,
                then_judge,
                result: res,
            });
        });
    }

    fn spawn_judge(&mut self, detail: ProblemDetail, pj: PendingJudge) {
        let zh = self.is_zh();
        let Some(sess) = self.current_session().cloned() else {
            self.info_banner = Some(if zh {
                "请先登录后再运行测试或提交".to_string()
            } else {
                "Please sign in before running tests or submitting".to_string()
            });
            self.render_explorer();
            return;
        };

        self.judging = true;
        self.active_problem_tab = 3; // Tab 3 = Judge Result
        let prob_title = detail.display_title_for(zh);
        self.judge_status_text = Some(if pj.is_submit {
            if zh {
                format!(
                    "⏳ 正在提交 #{} {} ({}) 到力扣判题...",
                    detail.frontend_id, prob_title, pj.lang
                )
            } else {
                format!(
                    "⏳ Submitting #{} {} ({}) to LeetCode...",
                    detail.frontend_id, prob_title, pj.lang
                )
            }
        } else if zh {
            format!(
                "⏳ 正在运行 #{} {} ({}) 测试样例...",
                detail.frontend_id, prob_title, pj.lang
            )
        } else {
            format!(
                "⏳ Running test cases for #{} {} ({})...",
                detail.frontend_id, prob_title, pj.lang
            )
        });
        self.update_explorer_badge();
        self.render_all_open_pages();

        let api = self.api.clone();
        let ep = detail.endpoint;
        let tx = self.ev_tx.clone();
        let data_input = pj
            .custom_input
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| detail.default_testcase().to_string());

        tokio::spawn(async move {
            let res = if pj.is_submit {
                api.submit_solution(ep, &sess, &detail, &pj.lang, &pj.code, zh)
                    .await
                    .map_err(|e| format!("{e:#}"))
            } else {
                api.run_test(ep, &sess, &detail, &pj.lang, &pj.code, &data_input, zh)
                    .await
                    .map_err(|e| format!("{e:#}"))
            };
            let _ = tx.send(InternalEvent::JudgeFinished { result: res });
        });
    }

    fn spawn_secret_cookie_check(&self, from_settings_change: bool) {
        let winc = self.winc.clone();
        let tx = self.ev_tx.clone();
        let ep = self.endpoint();
        tokio::spawn(async move {
            if let Ok(cookie) = winc.get_secret("cookie").await {
                let _ = tx.send(InternalEvent::SecretCookieLoaded {
                    endpoint: ep,
                    cookie,
                    from_settings_change,
                });
            }
        });
    }

    fn spawn_fetch_daily(&self, open_panel: bool) {
        let api = self.api.clone();
        let ep = self.endpoint();
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();
        tokio::spawn(async move {
            let res = api
                .fetch_daily(ep, sess.as_ref())
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::DailyLoaded {
                endpoint: ep,
                open_panel,
                result: res,
            });
        });
    }

    fn spawn_fetch_catalog_batch(&mut self, skip: usize, append: bool, bucket: Option<usize>) {
        if self.loading_catalog {
            return;
        }
        self.loading_catalog = true;
        self.catalog_error = None;

        let api = self.api.clone();
        let ep = self.endpoint();
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();

        tokio::spawn(async move {
            let res = api
                .fetch_problem_list(ep, sess.as_ref(), skip, API_BATCH_SIZE, None, None, None, None)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::CatalogBatchLoaded {
                endpoint: ep,
                append,
                bucket,
                result: res,
            });
        });
    }

    fn trigger_remote_search(&mut self) {
        let kw = self.search_query.trim().to_string();
        if kw.is_empty() {
            self.remote_search_results = None;
            self.searching_remote = false;
            return;
        }
        self.searching_remote = true;
        self.search_seq += 1;
        let seq = self.search_seq;

        let api = self.api.clone();
        let ep = self.endpoint();
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();

        tokio::spawn(async move {
            let res = api
                .fetch_problem_list(ep, sess.as_ref(), 0, API_BATCH_SIZE, Some(&kw), None, None, None)
                .await
                .map(|(_, list)| list)
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::RemoteSearchCompleted {
                endpoint: ep,
                seq,
                result: res,
            });
        });
    }

    fn spawn_sync_all_catalog(&mut self) {
        if self.syncing_all {
            return;
        }
        let total = self.total_problems;
        if total == 0 || self.problems.len() >= total {
            return;
        }

        // Skip numbered 100-buckets that already have all 100 problems cached
        let mut bucket_counts: HashMap<usize, usize> = HashMap::new();
        for p in &self.problems {
            if let Ok(num) = p.frontend_id.trim().parse::<usize>() {
                if num > 0 {
                    *bucket_counts.entry((num - 1) / 100).or_insert(0) += 1;
                }
            }
        }
        let mut skips = Vec::new();
        let mut s = 0usize;
        while s < total {
            let b = s / API_BATCH_SIZE;
            if bucket_counts.get(&b).copied().unwrap_or(0) < 100 {
                skips.push(s);
            }
            s += API_BATCH_SIZE;
        }
        if skips.is_empty() {
            return;
        }

        self.syncing_all = true;
        self.catalog_error = None;
        self.sync_progress = Some((self.problems.len(), total));

        let initial_cached = self.problems.len();
        let api = self.api.clone();
        let ep = self.endpoint();
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();

        tokio::spawn(async move {
            // Low concurrency (2) + gentle pacing prevents LeetCode HTTP 429 rate-limits
            let sem = Arc::new(Semaphore::new(2));
            let mut handles = Vec::with_capacity(skips.len());
            for skip in skips {
                let permit = match sem.clone().acquire_owned().await {
                    Ok(p) => p,
                    Err(_) => break,
                };
                let api_c = api.clone();
                let sess_c = sess.clone();
                handles.push(tokio::spawn(async move {
                    let _p = permit;
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    let res = api_c
                        .fetch_problem_list(
                            ep,
                            sess_c.as_ref(),
                            skip,
                            API_BATCH_SIZE,
                            None,
                            None,
                            None,
                            None,
                        )
                        .await;
                    (skip, res)
                }));
            }

            let mut fetched_so_far = initial_cached;
            let mut first_err: Option<String> = None;

            for h in handles {
                match h.await {
                    Ok((skip, Ok((tot, batch)))) => {
                        fetched_so_far = (fetched_so_far + batch.len()).min(tot.max(total));
                        let _ = tx.send(InternalEvent::SyncAllProgress {
                            endpoint: ep,
                            bucket_idx: Some(skip / API_BATCH_SIZE),
                            loaded_count: fetched_so_far,
                            total: tot.max(total),
                            batch,
                        });
                    }
                    Ok((_skip, Err(e))) => {
                        if first_err.is_none() {
                            first_err = Some(format!("{e:#}"));
                        }
                    }
                    Err(e) => {
                        if first_err.is_none() {
                            first_err = Some(format!("{e}"));
                        }
                    }
                }
            }

            let _ = tx.send(InternalEvent::SyncAllFinished {
                endpoint: ep,
                error: first_err,
            });
        });
    }

    fn handle_internal_event(&mut self, ev: InternalEvent) {
        match ev {
            InternalEvent::SignInMethodChosen { endpoint, choice } => {
                if endpoint != self.endpoint() {
                    return;
                }
                if choice == 0 {
                    self.start_browser_auto_login(endpoint);
                } else {
                    self.prompt_manual_cookie_input(endpoint);
                }
            }
            InternalEvent::SecretCookieLoaded {
                endpoint,
                cookie,
                from_settings_change,
            } => {
                if endpoint != self.endpoint() {
                    return;
                }
                if let Some(raw) = cookie {
                    let already_same = self
                        .current_session()
                        .map(|s| s.cookie_header == raw)
                        .unwrap_or(false);
                    if !already_same && (from_settings_change || self.current_session().is_none()) {
                        let api = self.api.clone();
                        let tx = self.ev_tx.clone();
                        let zh = self.is_zh_for(endpoint);
                        tokio::spawn(async move {
                            let res = api
                                .sign_in_with_cookie(endpoint, &raw, zh)
                                .await
                                .map_err(|e| format!("{e:#}"));
                            let _ = tx.send(InternalEvent::SessionVerified {
                                endpoint,
                                result: res,
                                silent: !from_settings_change,
                            });
                        });
                    }
                }
            }
            InternalEvent::SignInCookieSubmitted {
                endpoint,
                raw_cookie,
            } => {
                let zh = self.is_zh_for(endpoint);
                self.signing_in = true;
                self.info_banner = Some(if zh {
                    "正在验证 Cookie 登录态...".to_string()
                } else {
                    "Verifying Cookie session...".to_string()
                });
                self.update_explorer_badge();
                self.render_explorer();

                let api = self.api.clone();
                let tx = self.ev_tx.clone();
                tokio::spawn(async move {
                    let res = api
                        .sign_in_with_cookie(endpoint, &raw_cookie, zh)
                        .await
                        .map_err(|e| format!("{e:#}"));
                    let _ = tx.send(InternalEvent::SessionVerified {
                        endpoint,
                        result: res,
                        silent: false,
                    });
                });
            }
            InternalEvent::SessionVerified {
                endpoint,
                result,
                silent,
            } => {
                self.signing_in = false;
                match result {
                    Ok(sess) => {
                        self.sessions.set(sess);
                        let _ = save_sessions(&self.sessions);
                        self.catalog_error = None;
                        self.info_banner = None;
                        if endpoint == self.endpoint() {
                            self.diff_pages.clear();
                            self.status_pages.clear();
                            self.tag_pages.clear();
                            self.plan_details.clear();
                            self.update_explorer_badge();
                            self.render_all_open_pages();
                            self.spawn_fetch_catalog_batch(0, false, Some(0));
                            self.spawn_fetch_daily(false);
                            self.spawn_fetch_difficulty_counts();
                            self.spawn_fetch_user_progress();
                            self.spawn_fetch_official_plans_catalog(false);
                        }
                    }
                    Err(err) => {
                        self.info_banner = None;
                        if !silent && endpoint == self.endpoint() {
                            self.catalog_error = Some(err);
                        }
                        self.update_explorer_badge();
                        self.render_all_open_pages();
                    }
                }
            }
            InternalEvent::CatalogBatchLoaded {
                endpoint,
                append,
                bucket,
                result,
            } => {
                if endpoint != self.endpoint() {
                    return;
                }
                self.loading_catalog = false;
                if self.loading_bucket == bucket {
                    self.loading_bucket = None;
                }
                match result {
                    Ok((total, list)) => {
                        self.total_problems = total;
                        if let Some(b) = bucket {
                            if !list.is_empty() {
                                self.fetched_buckets.insert(b);
                            }
                        }
                        if append || self.problems.len() > list.len() {
                            merge_problems(&mut self.problems, list);
                        } else {
                            self.problems = list;
                        }
                        sort_problems_naturally(&mut self.problems);
                        self.save_current_catalog();
                        self.catalog_error = None;
                    }
                    Err(err) => {
                        self.catalog_error = Some(err);
                    }
                }
                self.render_explorer();
            }
            InternalEvent::DifficultyCountsLoaded { endpoint, result } => {
                if endpoint != self.endpoint() {
                    return;
                }
                if let Ok(dc) = result {
                    if dc.total() > 0 {
                        self.difficulty_counts = Some(dc);
                        if self.total_problems < dc.total() {
                            self.total_problems = dc.total();
                        }
                        self.save_current_catalog();
                        self.render_explorer();
                    }
                }
            }
            InternalEvent::SpecialSeriesLoaded { endpoint, result } => {
                if endpoint != self.endpoint() {
                    return;
                }
                self.loading_special = false;
                match result {
                    Ok((total, list)) => {
                        self.total_problems = self.total_problems.max(total);
                        if !list.is_empty() {
                            merge_problems(&mut self.problems, list);
                            sort_problems_naturally(&mut self.problems);
                            self.fetched_special = true;
                            self.save_current_catalog();
                        }
                        self.catalog_error = None;
                    }
                    Err(err) => {
                        self.catalog_error = Some(if self.is_zh() {
                            format!("加载专项题集失败：{err}")
                        } else {
                            format!("Failed to load special series: {err}")
                        });
                    }
                }
                self.render_explorer();
            }
            InternalEvent::DiffBucketLoaded {
                endpoint,
                diff,
                page,
                result,
            } => {
                if endpoint != self.endpoint() {
                    return;
                }
                if self.loading_diff_bucket == Some((diff, page)) {
                    self.loading_diff_bucket = None;
                }
                match result {
                    Ok((diff_total, list)) => {
                        if let Some(ref mut dc) = self.difficulty_counts {
                            match diff {
                                Difficulty::Easy => dc.easy = diff_total,
                                Difficulty::Medium => dc.medium = diff_total,
                                Difficulty::Hard => dc.hard = diff_total,
                            }
                        }
                        self.diff_pages.insert((diff, page), list.clone());
                        if !list.is_empty() {
                            merge_problems(&mut self.problems, list);
                            sort_problems_naturally(&mut self.problems);
                            self.save_current_catalog();
                        }
                        self.catalog_error = None;
                    }
                    Err(err) => {
                        self.catalog_error = Some(if self.is_zh() {
                            format!("加载难度题目失败：{err}")
                        } else {
                            format!("Failed to load difficulty problems: {err}")
                        });
                    }
                }
                self.render_explorer();
            }
            InternalEvent::UserProgressLoaded { endpoint, result } => {
                if endpoint != self.endpoint() {
                    return;
                }
                if let Ok(up) = result {
                    self.user_progress = Some(up);
                    self.render_explorer();
                }
            }
            InternalEvent::StatusBucketLoaded {
                endpoint,
                status,
                page,
                result,
            } => {
                if endpoint != self.endpoint() {
                    return;
                }
                if self.loading_status_bucket == Some((status, page)) {
                    self.loading_status_bucket = None;
                }
                match result {
                    Ok((st_total, list)) => {
                        if let Some(ref mut up) = self.user_progress {
                            match status {
                                ProblemStatus::Solved => up.solved = st_total,
                                ProblemStatus::Attempted => up.tried = st_total,
                                ProblemStatus::Todo => {}
                            }
                        }
                        self.status_pages.insert((status, page), list.clone());
                        if !list.is_empty() {
                            merge_problems(&mut self.problems, list);
                            sort_problems_naturally(&mut self.problems);
                            self.save_current_catalog();
                        }
                        self.catalog_error = None;
                    }
                    Err(err) => {
                        self.catalog_error = Some(if self.is_zh() {
                            format!("加载刷题进度失败：{err}")
                        } else {
                            format!("Failed to load progress list: {err}")
                        });
                    }
                }
                self.render_explorer();
            }
            InternalEvent::TagGroupsLoaded { endpoint, result } => {
                if endpoint != self.endpoint() {
                    return;
                }
                self.loading_tags = false;
                match result {
                    Ok(groups) => {
                        if !groups.is_empty() {
                            self.tag_groups = groups;
                            self.save_current_catalog();
                        }
                    }
                    Err(err) => {
                        self.catalog_error = Some(if self.is_zh() {
                            format!("加载标签列表失败：{err}")
                        } else {
                            format!("Failed to load topic tags: {err}")
                        });
                    }
                }
                self.render_explorer();
            }
            InternalEvent::TagBucketLoaded {
                endpoint,
                slug,
                page,
                result,
            } => {
                if endpoint != self.endpoint() {
                    return;
                }
                if self.loading_tag_bucket.as_ref() == Some(&(slug.clone(), page)) {
                    self.loading_tag_bucket = None;
                }
                match result {
                    Ok((tag_total, list)) => {
                        self.tag_totals.insert(slug.clone(), tag_total);
                        self.tag_pages.insert((slug, page), list.clone());
                        if !list.is_empty() {
                            merge_problems(&mut self.problems, list);
                            sort_problems_naturally(&mut self.problems);
                            self.save_current_catalog();
                        }
                        self.catalog_error = None;
                    }
                    Err(err) => {
                        self.catalog_error = Some(if self.is_zh() {
                            format!("加载标签题目失败：{err}")
                        } else {
                            format!("Failed to load tag problems: {err}")
                        });
                    }
                }
                self.render_explorer();
            }
            InternalEvent::OfficialPlansCatalogLoaded {
                endpoint,
                open_picker,
                result,
            } => {
                if endpoint != self.endpoint() {
                    return;
                }
                match result {
                    Ok(plans) => {
                        self.official_plans_catalog = Some(plans);
                        if open_picker {
                            self.prompt_pick_official_plan_to_add();
                        }
                    }
                    Err(err) => {
                        if open_picker {
                            self.catalog_error = Some(if self.is_zh() {
                                format!("获取官方题单列表失败：{err}")
                            } else {
                                format!("Failed to fetch official study plans: {err}")
                            });
                            self.render_explorer();
                        }
                    }
                }
            }
            InternalEvent::StudyPlanDetailLoaded {
                endpoint,
                slug,
                add_to_saved,
                result,
            } => {
                if endpoint != self.endpoint() {
                    return;
                }
                if self.loading_plan.as_deref() == Some(slug.as_str()) {
                    self.loading_plan = None;
                }
                match result {
                    Ok(detail) => {
                        if add_to_saved {
                            let mut saved = self.prefs.plans_for(endpoint);
                            if !saved.iter().any(|p| p.slug == detail.slug) {
                                saved.push(SavedPlanEntry {
                                    slug: detail.slug.clone(),
                                    name: detail.name.clone(),
                                    is_custom: false,
                                    problem_ids: Vec::new(),
                                });
                                self.prefs.set_plans_for(endpoint, saved);
                                let _ = save_preferences(&self.prefs);
                            }
                            self.info_banner = Some(if self.is_zh() {
                                format!("已添加题单「{}」", detail.name)
                            } else {
                                format!("Added study plan \"{}\"", detail.name)
                            });
                            self.expanded_nodes.insert(format!("plan:{}", detail.slug));
                        }
                        self.plan_details.insert(detail.slug.clone(), detail);
                        self.catalog_error = None;
                    }
                    Err(err) => {
                        self.catalog_error = Some(if self.is_zh() {
                            format!("加载题单失败：{err}")
                        } else {
                            format!("Failed to load study plan: {err}")
                        });
                    }
                }
                self.render_explorer();
            }
            InternalEvent::CustomPlanResolved {
                endpoint,
                slug,
                items,
            } => {
                if endpoint != self.endpoint() {
                    return;
                }
                if self.loading_plan.as_deref() == Some(slug.as_str()) {
                    self.loading_plan = None;
                }
                self.custom_plan_items.insert(slug, items);
                self.render_explorer();
            }
            InternalEvent::AccountMenuChosen { endpoint, choice } => {
                if endpoint != self.endpoint() {
                    return;
                }
                match choice {
                    0 => self.handle_action("switch_endpoint"),
                    1 => self.prompt_manage_plans(),
                    2 => self.sign_out_current_endpoint(),
                    _ => {}
                }
            }
            InternalEvent::PlanManagerActionChosen { endpoint, choice } => {
                if endpoint != self.endpoint() {
                    return;
                }
                let cn = self.is_zh_for(endpoint);
                match choice {
                    0 => self.prompt_pick_official_plan_to_add(),
                    1 => {
                        let winc = self.winc.clone();
                        let tx = self.ev_tx.clone();
                        let title = if cn {
                            "按 Slug 或链接添加官方题单"
                        } else {
                            "Add Official Study Plan by Slug or URL"
                        };
                        let placeholder = if cn {
                            "例如 leetcode-75 或 https://leetcode.cn/studyplan/top-100-liked/"
                        } else {
                            "e.g. leetcode-75 or https://leetcode.com/studyplan/top-100-liked/"
                        };
                        tokio::spawn(async move {
                            if let Ok(Some(raw)) = winc.show_input(title, "", placeholder, false).await {
                                if !raw.trim().is_empty() {
                                    let _ = tx.send(InternalEvent::PlanSlugSubmitted {
                                        endpoint,
                                        raw,
                                    });
                                }
                            }
                        });
                    }
                    2 => {
                        let winc = self.winc.clone();
                        let tx = self.ev_tx.clone();
                        let title = if cn { "新建自定义题单" } else { "Create Custom List" };
                        let placeholder = if cn {
                            "格式：题单名: 1, 3, 15, 42, 146, 215"
                        } else {
                            "Format: My List: 1, 3, 15, 42, 146, 215"
                        };
                        tokio::spawn(async move {
                            if let Ok(Some(raw)) = winc.show_input(title, "", placeholder, false).await {
                                if !raw.trim().is_empty() {
                                    let _ = tx.send(InternalEvent::CustomListSubmitted {
                                        endpoint,
                                        raw,
                                    });
                                }
                            }
                        });
                    }
                    3 => self.prompt_remove_saved_plan(),
                    4 => {
                        let defaults = default_study_plans(endpoint);
                        self.prefs.set_plans_for(endpoint, defaults);
                        let _ = save_preferences(&self.prefs);
                        self.info_banner = Some(if cn {
                            "已恢复默认推荐题单（Hot 100 + 面试经典 150）".to_string()
                        } else {
                            "Restored default study plans".to_string()
                        });
                        self.render_explorer();
                    }
                    _ => {}
                }
            }
            InternalEvent::OfficialPlanAddChosen { endpoint, summary } => {
                if endpoint != self.endpoint() {
                    return;
                }
                let mut saved = self.prefs.plans_for(endpoint);
                if !saved.iter().any(|p| p.slug == summary.slug) {
                    saved.push(SavedPlanEntry {
                        slug: summary.slug.clone(),
                        name: summary.name.clone(),
                        is_custom: false,
                        problem_ids: Vec::new(),
                    });
                    self.prefs.set_plans_for(endpoint, saved);
                    let _ = save_preferences(&self.prefs);
                }
                self.info_banner = Some(if self.is_zh() {
                    format!("已添加题单「{}」", summary.name)
                } else {
                    format!("Added study plan \"{}\"", summary.name)
                });
                self.loading_plan = Some(summary.slug.clone());
                self.render_explorer();
                self.spawn_fetch_study_plan_detail(&summary.slug, false);
            }
            InternalEvent::PlanRemoveChosen { endpoint, slug } => {
                if endpoint != self.endpoint() {
                    return;
                }
                let mut saved = self.prefs.plans_for(endpoint);
                let removed_name = saved
                    .iter()
                    .find(|p| p.slug == slug)
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| slug.clone());
                saved.retain(|p| p.slug != slug);
                self.prefs.set_plans_for(endpoint, saved);
                let _ = save_preferences(&self.prefs);
                self.expanded_nodes.remove(&format!("plan:{slug}"));
                self.custom_plan_items.remove(&slug);
                self.info_banner = Some(if self.is_zh() {
                    format!("已删除题单「{removed_name}」")
                } else {
                    format!("Removed study plan \"{removed_name}\"")
                });
                self.render_explorer();
            }
            InternalEvent::PlanSlugSubmitted { endpoint, raw } => {
                if endpoint != self.endpoint() {
                    return;
                }
                let slug = normalize_study_plan_slug(&raw);
                if slug.is_empty() {
                    self.catalog_error = Some(if self.is_zh() {
                        "无效的题单 slug 或链接".to_string()
                    } else {
                        "Invalid study plan slug or URL".to_string()
                    });
                    self.render_explorer();
                    return;
                }
                self.loading_plan = Some(slug.clone());
                self.catalog_error = None;
                self.render_explorer();
                self.spawn_fetch_study_plan_detail(&slug, true);
            }
            InternalEvent::CustomListSubmitted { endpoint, raw } => {
                if endpoint != self.endpoint() {
                    return;
                }
                let zh = self.is_zh();
                let Some((name, ids)) = parse_custom_plan_input(&raw, zh) else {
                    self.catalog_error = Some(if zh {
                        "格式请使用：题单名: 1, 3, 15, 42（至少包含 1 道题号或 slug）".to_string()
                    } else {
                        "Use format: List Name: 1, 3, 15, 42 (at least one ID or slug)".to_string()
                    });
                    self.render_explorer();
                    return;
                };
                let slug = format!("custom:{}", now_epoch_secs());
                let entry = SavedPlanEntry {
                    slug: slug.clone(),
                    name: name.clone(),
                    is_custom: true,
                    problem_ids: ids,
                };
                let mut saved = self.prefs.plans_for(endpoint);
                saved.push(entry.clone());
                self.prefs.set_plans_for(endpoint, saved);
                let _ = save_preferences(&self.prefs);
                self.expanded_nodes.insert(format!("plan:{slug}"));
                self.loading_plan = Some(slug);
                self.info_banner = Some(if zh {
                    format!("已创建自定义题单「{name}」")
                } else {
                    format!("Created custom list \"{name}\"")
                });
                self.render_explorer();
                self.spawn_resolve_custom_plan(entry);
            }
            InternalEvent::SyncAllProgress {
                endpoint,
                bucket_idx,
                loaded_count,
                total,
                batch,
            } => {
                if endpoint != self.endpoint() {
                    return;
                }
                self.total_problems = total;
                if let Some(b) = bucket_idx {
                    if !batch.is_empty() {
                        self.fetched_buckets.insert(b);
                    }
                }
                merge_problems(&mut self.problems, batch);
                sort_problems_naturally(&mut self.problems);
                self.sync_progress = Some((loaded_count.max(self.problems.len()), total));
                self.render_explorer();
            }
            InternalEvent::SyncAllFinished { endpoint, error } => {
                if endpoint != self.endpoint() {
                    return;
                }
                self.syncing_all = false;
                self.sync_progress = None;
                sort_problems_naturally(&mut self.problems);
                if error.is_none() || (self.total_problems > 0 && self.problems.len() >= self.total_problems) {
                    self.fetched_special = true;
                }
                self.save_current_catalog();
                if let Some(err) = error {
                    self.catalog_error = Some(if self.is_zh() {
                        format!("部分批次同步失败：{err}")
                    } else {
                        format!("Some catalog batches failed to sync: {err}")
                    });
                }
                self.render_explorer();
            }
            InternalEvent::DebouncedSearchTrigger { seq } => {
                if seq == self.search_seq && !self.search_query.trim().is_empty() {
                    self.trigger_remote_search();
                    self.render_explorer();
                }
            }
            InternalEvent::RemoteSearchCompleted {
                endpoint,
                seq,
                result,
            } => {
                if endpoint != self.endpoint() || seq != self.search_seq {
                    return;
                }
                self.searching_remote = false;
                if let Ok(list) = result {
                    self.remote_search_results = Some(list);
                }
                self.render_explorer();
            }
            InternalEvent::DailyLoaded {
                endpoint,
                open_panel,
                result,
            } => {
                if endpoint != self.endpoint() {
                    return;
                }
                match result {
                    Ok(daily) => {
                        let slug = daily.title_slug.clone();
                        self.daily = Some(daily);
                        if open_panel {
                            self.select_problem_by_slug(&slug, false, None);
                        } else {
                            self.render_explorer();
                        }
                    }
                    Err(err) => {
                        if open_panel {
                            self.detail_error = Some(if self.is_zh() {
                                format!("获取每日一题失败：{err}")
                            } else {
                                format!("Failed to fetch Daily Challenge: {err}")
                            });
                            self.render_problem_panel();
                        }
                    }
                }
            }
            InternalEvent::DetailLoaded {
                endpoint,
                slug,
                then_code,
                then_judge,
                result,
            } => {
                if endpoint != self.endpoint() {
                    return;
                }
                self.loading_slug = None;
                match result {
                    Ok(detail) => {
                        self.detail_cache.insert((endpoint, slug), detail.clone());
                        self.activate_problem_detail(detail.clone());
                        if then_code {
                            self.generate_and_open_solution(&detail);
                        }
                        if let Some(pj) = then_judge {
                            self.spawn_judge(detail, pj);
                        }
                    }
                    Err(err) => {
                        self.detail_error = Some(err);
                        self.render_all_open_pages();
                    }
                }
            }
            InternalEvent::DebouncedSolSearchTrigger { seq } => {
                if seq == self.sol_search_seq && self.current_detail.is_some() {
                    self.spawn_fetch_solutions(false);
                }
            }
            InternalEvent::SolutionsLoaded {
                endpoint,
                slug,
                seq,
                append,
                requested,
                result,
            } => {
                let is_current = seq == self.solutions_req_seq
                    && self
                        .current_detail
                        .as_ref()
                        .map(|d| d.endpoint == endpoint && d.title_slug == slug)
                        .unwrap_or(false);
                if !is_current {
                    return;
                }
                self.loading_solutions = false;
                self.loading_more_solutions = false;
                match result {
                    Ok((total, list)) => {
                        let raw_len = list.len();
                        self.total_solutions = total;
                        let added = if append {
                            let existing_keys: HashSet<(String, Option<String>)> = self
                                .solutions
                                .iter()
                                .map(|s| (s.slug.clone(), s.topic_id.clone()))
                                .collect();
                            let mut seen = existing_keys;
                            let mut added_cnt = 0usize;
                            for item in list {
                                if self.solutions.len() >= MAX_LOADED_SOLUTIONS {
                                    break;
                                }
                                let key = (item.slug.clone(), item.topic_id.clone());
                                if seen.insert(key) {
                                    self.solutions.push(item);
                                    added_cnt += 1;
                                }
                            }
                            self.solutions_skip += raw_len;
                            added_cnt
                        } else {
                            let mut seen = HashSet::new();
                            let mut deduped = Vec::with_capacity(raw_len.min(MAX_LOADED_SOLUTIONS));
                            for item in list {
                                if deduped.len() >= MAX_LOADED_SOLUTIONS {
                                    break;
                                }
                                let key = (item.slug.clone(), item.topic_id.clone());
                                if seen.insert(key) {
                                    deduped.push(item);
                                }
                            }
                            let count = deduped.len();
                            self.solutions = deduped;
                            self.solutions_skip = raw_len;
                            count
                        };

                        self.solutions_has_more = raw_len >= requested
                            && raw_len > 0
                            && (!append || added > 0)
                            && self.solutions_skip < total
                            && self.solutions.len() < MAX_LOADED_SOLUTIONS;
                        self.solutions_for_slug = Some(slug);
                        self.solutions_error = None;
                    }
                    Err(err) => {
                        self.solutions_error = Some(if self.is_zh() {
                            format!("加载题解列表失败：{err}")
                        } else {
                            format!("Failed to load solutions: {err}")
                        });
                    }
                }
                self.render_problem_panel();
            }
            InternalEvent::SolutionArticleLoaded {
                endpoint,
                problem_slug,
                sol_slug,
                result,
            } => {
                let is_current = self
                    .current_detail
                    .as_ref()
                    .map(|d| d.endpoint == endpoint && d.title_slug == problem_slug)
                    .unwrap_or(false);
                if !is_current {
                    return;
                }
                self.loading_solution_article = false;
                match result {
                    Ok(article) => {
                        let md = normalize_solution_markdown(&article.content);
                        self.solution_article_cache
                            .insert((endpoint, sol_slug), article.clone());
                        self.active_solution = Some(article);
                        self.solutions_error = None;
                        self.ensure_markdown_images(&md);
                    }
                    Err(err) => {
                        self.solutions_error = Some(if self.is_zh() {
                            format!("加载题解正文失败：{err}")
                        } else {
                            format!("Failed to load solution article: {err}")
                        });
                    }
                }
                self.render_problem_panel();
            }
            InternalEvent::ImageLoaded { url, result } => {
                self.loading_images.remove(&url);
                if let Ok((mime, bytes)) = result {
                    self.next_image_seq += 1;
                    let key = format!("lc-img-{}", self.next_image_seq);
                    let b64 = encode_base64(&bytes);
                    self.winc.put_image(&key, mime, &b64);
                    self.image_keys.insert(url, key);
                    if self.open_pages.contains(PAGE_PROBLEM) {
                        self.render_problem_panel();
                    }
                }
            }
            InternalEvent::SlugResolved {
                endpoint,
                frontend_id,
                then_judge,
                result,
            } => {
                self.loading_slug = None;
                match result {
                    Ok(Some(slug)) => {
                        if endpoint == self.endpoint() {
                            self.select_problem_by_slug(&slug, false, then_judge);
                        }
                    }
                    Ok(None) => {
                        self.detail_error = Some(if self.is_zh() {
                            format!("未在力扣找到题号 #{frontend_id} 对应的题目")
                        } else {
                            format!("Problem #{frontend_id} not found on LeetCode")
                        });
                        self.render_problem_panel();
                    }
                    Err(err) => {
                        self.detail_error = Some(err);
                        self.render_problem_panel();
                    }
                }
            }
            InternalEvent::QuickSearchChosen { slug, open_code } => {
                self.request_show_problem_panel(false);
                self.select_problem_by_slug(&slug, open_code, None);
            }
            InternalEvent::EditorFetchedForAction {
                action,
                editor_text,
            } => {
                let zh = self.is_zh();
                let text = match editor_text {
                    Ok(Some(t)) => t,
                    Ok(None) => {
                        self.detail_error = Some(if zh {
                            "当前没有打开的力扣代码文件".to_string()
                        } else {
                            "No active LeetCode solution file is open".to_string()
                        });
                        self.render_problem_panel();
                        return;
                    }
                    Err(err) => {
                        self.detail_error = Some(if zh {
                            format!("读取当前编辑器失败：{err}")
                        } else {
                            format!("Failed to read active editor: {err}")
                        });
                        self.render_problem_panel();
                        return;
                    }
                };
                let Some(meta) = parse_lc_file(&text) else {
                    self.detail_error = Some(if zh {
                        "当前文件缺少 @lc 标记（如 @lc app=leetcode.cn id=1 lang=cpp）".to_string()
                    } else {
                        "Missing @lc header in current file (e.g. @lc app=leetcode id=1 lang=cpp)"
                            .to_string()
                    });
                    self.render_problem_panel();
                    return;
                };

                match action {
                    EditorActionKind::Preview => {
                        self.active_problem_tab = 0;
                        self.load_problem_from_meta(meta, None);
                    }
                    EditorActionKind::Test { custom_input } => {
                        let code = extract_submission_code(&text);
                        let pj = PendingJudge {
                            is_submit: false,
                            lang: meta.lang.clone(),
                            code,
                            custom_input,
                        };
                        self.load_problem_from_meta(meta, Some(pj));
                    }
                    EditorActionKind::Submit => {
                        let code = extract_submission_code(&text);
                        let pj = PendingJudge {
                            is_submit: true,
                            lang: meta.lang.clone(),
                            code,
                            custom_input: None,
                        };
                        self.load_problem_from_meta(meta, Some(pj));
                    }
                }
            }
            InternalEvent::JudgeFinished { result } => {
                self.judging = false;
                self.judge_status_text = None;
                match result {
                    Ok(res) => {
                        let accepted = res.is_accepted();
                        if res.is_submit {
                            if accepted {
                                if let Some(p) = self
                                    .problems
                                    .iter_mut()
                                    .find(|p| p.title_slug == res.problem_slug)
                                {
                                    p.status = ProblemStatus::Solved;
                                }
                                for det in self.plan_details.values_mut() {
                                    for sg in &mut det.sub_groups {
                                        for q in &mut sg.questions {
                                            if q.title_slug == res.problem_slug {
                                                q.status = ProblemStatus::Solved;
                                            }
                                        }
                                    }
                                }
                            }
                            self.status_pages.clear();
                            self.spawn_fetch_user_progress();
                        }

                        self.history.push(res.clone());
                        if self.history.len() > 50 {
                            self.history.remove(0);
                        }
                        self.last_result = Some(res);
                        self.active_problem_tab = 3; // Tab 3 = Judge Result
                    }
                    Err(err) => {
                        self.catalog_error = Some(if self.is_zh() {
                            format!("判题失败：{err}")
                        } else {
                            format!("Judge failed: {err}")
                        });
                    }
                }
                self.update_explorer_badge();
                self.render_all_open_pages();
            }
            InternalEvent::ClearCopiedTag { seq } => {
                if self.copied_seq == seq {
                    self.copied_tag = None;
                    if self.open_pages.contains(PAGE_PROBLEM) {
                        self.render_problem_panel();
                    }
                }
            }
        }
    }

    fn render_all_open_pages(&self) {
        if self.open_pages.contains(PAGE_EXPLORER) {
            self.render_explorer();
        }
        if self.open_pages.contains(PAGE_PROBLEM) {
            self.render_problem_panel();
        }
    }

    fn render_explorer(&self) {
        let saved_plans = self.prefs.plans_for(self.endpoint());
        let ctx = ExplorerRenderCtx {
            endpoint: self.endpoint(),
            zh: self.is_zh(),
            session: self.current_session(),
            daily: self.daily.as_ref(),
            problems: &self.problems,
            total_problems: self.total_problems,
            loading_catalog: self.loading_catalog,
            loading_bucket: self.loading_bucket,
            fetched_buckets: &self.fetched_buckets,
            fetched_special: self.fetched_special,
            loading_special: self.loading_special,
            expanded_nodes: &self.expanded_nodes,
            difficulty_counts: self.difficulty_counts,
            diff_pages: &self.diff_pages,
            loading_diff_bucket: self.loading_diff_bucket,
            user_progress: self.user_progress,
            status_pages: &self.status_pages,
            loading_status_bucket: self.loading_status_bucket,
            tag_groups: &self.tag_groups,
            loading_tags: self.loading_tags,
            tag_pages: &self.tag_pages,
            tag_totals: &self.tag_totals,
            loading_tag_bucket: self.loading_tag_bucket.as_ref(),
            saved_plans: &saved_plans,
            plan_details: &self.plan_details,
            custom_plan_items: &self.custom_plan_items,
            loading_plan: self.loading_plan.as_deref(),
            syncing_all: self.syncing_all,
            sync_progress: self.sync_progress,
            catalog_error: self.catalog_error.as_deref(),
            info_banner: self.info_banner.as_deref(),
            search_query: &self.search_query,
            remote_search_results: self.remote_search_results.as_deref(),
            searching_remote: self.searching_remote,
            selected_tree_id: self.selected_tree_id.as_deref(),
            favorites: &self.prefs.favorites,
            recents: &self.prefs.recent_slugs,
            signing_in: self.signing_in,
        };
        let nodes = build_explorer_nodes(&ctx);
        self.winc.render_page(PAGE_EXPLORER, None, false, nodes);
    }

    fn render_problem_panel(&self) {
        let is_fav = self
            .current_detail
            .as_ref()
            .map(|d| self.prefs.favorites.iter().any(|s| s == &d.title_slug))
            .unwrap_or(false);

        let ctx = ProblemPanelCtx {
            endpoint: self.endpoint(),
            zh: self.is_zh(),
            session: self.current_session(),
            detail: self.current_detail.as_ref(),
            loading_slug: self.loading_slug.as_deref(),
            detail_error: self.detail_error.as_deref(),
            selected_lang: &self.selected_lang,
            active_tab: self.active_problem_tab,
            testcase_text: &self.testcase_text,
            judging: self.judging,
            judge_status_text: self.judge_status_text.as_deref(),
            last_result: self.last_result.as_ref(),
            history: &self.history,
            is_favorite: is_fav,
            solutions: &self.solutions,
            total_solutions: self.total_solutions,
            loading_solutions: self.loading_solutions,
            loading_more_solutions: self.loading_more_solutions,
            solutions_has_more: self.solutions_has_more,
            solutions_error: self.solutions_error.as_deref(),
            sol_sort_idx: self.sol_sort_idx,
            sol_lang_idx: self.sol_lang_idx,
            sol_search_query: &self.sol_search_query,
            active_solution: self.active_solution.as_ref(),
            loading_solution_article: self.loading_solution_article,
            image_keys: &self.image_keys,
            copied_tag: self.copied_tag.as_deref(),
        };
        let nodes = build_problem_panel_nodes(&ctx);
        self.winc.render_page(PAGE_PROBLEM, None, true, nodes);
    }
}

fn merge_problems(existing: &mut Vec<ProblemSummary>, incoming: Vec<ProblemSummary>) {
    let mut index_by_slug: HashMap<String, usize> = existing
        .iter()
        .enumerate()
        .map(|(i, p)| (p.title_slug.clone(), i))
        .collect();
    for item in incoming {
        if let Some(&idx) = index_by_slug.get(&item.title_slug) {
            existing[idx] = item;
        } else {
            let idx = existing.len();
            index_by_slug.insert(item.title_slug.clone(), idx);
            existing.push(item);
        }
    }
}

fn extract_slug_from_tree_item(item_id: &str) -> Option<&str> {
    let rest = item_id.strip_prefix("prob:")?;
    let (_, slug) = rest.split_once(':')?;
    if slug.is_empty() {
        None
    } else {
        Some(slug)
    }
}

fn default_expanded_nodes() -> HashSet<String> {
    let mut set = HashSet::new();
    set.insert("group:plans".to_string());
    set.insert("bucket:0".to_string());
    set
}

fn extract_bucket_index(item_id: &str) -> Option<usize> {
    item_id.strip_prefix("bucket:")?.parse::<usize>().ok()
}

fn extract_diff_bucket(item_id: &str) -> Option<(Difficulty, usize)> {
    let rest = item_id.strip_prefix("diff_bucket:")?;
    let (d_str, p_str) = rest.split_once(':')?;
    let diff = Difficulty::from_key(d_str)?;
    let page = p_str.parse::<usize>().ok()?;
    Some((diff, page))
}

fn extract_status_bucket(item_id: &str) -> Option<(ProblemStatus, usize)> {
    let rest = item_id.strip_prefix("status_bucket:")?;
    let (s_str, p_str) = rest.split_once(':')?;
    let status = ProblemStatus::from_key(s_str)?;
    let page = p_str.parse::<usize>().ok()?;
    Some((status, page))
}

fn extract_tag_bucket(item_id: &str) -> Option<(&str, usize)> {
    let rest = item_id.strip_prefix("tag_bucket:")?;
    let (slug, p_str) = rest.rsplit_once(':')?;
    if slug.is_empty() {
        return None;
    }
    let page = p_str.parse::<usize>().ok()?;
    Some((slug, page))
}

fn normalize_study_plan_slug(raw: &str) -> String {
    let s = raw.trim().trim_end_matches('/');
    if let Some(idx) = s.find("/studyplan/") {
        let after = &s[idx + "/studyplan/".len()..];
        return after
            .split(['/', '?', '#'])
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
    }
    s.split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim()
        .to_string()
}

fn parse_custom_plan_input(raw: &str, zh: bool) -> Option<(String, Vec<String>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let default_name = if zh { "自定义题单" } else { "Custom List" };
    let (name_raw, ids_raw) = if let Some((l, r)) = trimmed.split_once('：') {
        (l.trim(), r.trim())
    } else if let Some((l, r)) = trimmed.split_once(':') {
        (l.trim(), r.trim())
    } else {
        (default_name, trimmed)
    };
    let name = if name_raw.is_empty() {
        default_name.to_string()
    } else {
        name_raw.to_string()
    };
    let ids: Vec<String> = ids_raw
        .split([',', '，', ';', '；', ' ', '\t', '\n'])
        .map(|s| s.trim().trim_start_matches('#').to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if ids.is_empty() {
        None
    } else {
        Some((name, ids))
    }
}

fn apply_incremental_change(doc: &mut String, change: &Value) {
    let Some(start) = change.get("start") else {
        return;
    };
    let Some(end) = change.get("end") else {
        return;
    };
    let Some(new_text) = change.get("text").and_then(|v| v.as_str()) else {
        return;
    };

    let s_line = start.get("line").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
    let s_col = start.get("column").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
    let e_line = end.get("line").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
    let e_col = end.get("column").and_then(|v| v.as_u64()).unwrap_or(1) as usize;

    let start_byte = line_col_to_byte(doc, s_line, s_col);
    let end_byte = line_col_to_byte(doc, e_line, e_col);
    if start_byte <= end_byte && end_byte <= doc.len() {
        doc.replace_range(start_byte..end_byte, new_text);
    }
}

fn line_col_to_byte(text: &str, target_line: usize, target_col: usize) -> usize {
    let mut line = 1usize;
    let mut col = 1usize;
    for (byte_idx, ch) in text.char_indices() {
        if line == target_line && col == target_col {
            return byte_idx;
        }
        if ch == '\n' {
            if line == target_line {
                return byte_idx;
            }
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    text.len()
}
