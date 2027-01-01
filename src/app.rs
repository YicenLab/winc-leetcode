use anyhow::Result;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Semaphore};

use crate::browser_auth::{browser_interactive_sign_in, clear_browser_profile, BrowserSignInError};
use crate::codegen::{
    build_solution_path, ensure_lsp_subdir_files, ensure_lsp_workspace_files,
    extract_submission_code, find_existing_solution_file, find_existing_solution_file_any_lang,
    generate_solution_content, match_snippet_lang, normalize_lang_slug, parse_lc_file,
};
use crate::html2md::{
    encode_base64, extract_remote_image_urls, html_to_markdown, normalize_solution_markdown,
    parse_solution_segments, SolutionSegment,
};
use crate::leetcode::{is_safe_remote_image_url, now_epoch_secs, LeetCodeApi};
use crate::models::{
    default_study_plans, AccountFavoriteCatalog, AccountFavoritesState, CachedCatalog,
    CrossProblemJudgeNotice, DailyChallenge, Difficulty, DifficultyCounts, Endpoint, JudgeResult,
    LcFileMeta, PluginSettings, ProblemDetail, ProblemStatus, ProblemSummary, SavedPlanEntry,
    SolutionArticle, SolutionSummary, StoredSessions, StudyPlanDetail, StudyPlanSummary,
    TagCategoryGroup, TrackedDocument, UserPreferencesCache, UserProgressCounts, UserSession,
};
use crate::protocol::{IncomingMessage, WincClient};
use crate::storage::{
    default_solutions_dir, is_recognized_leetcode_workspace, load_catalog, load_preferences,
    load_sessions, mark_workspace_as_leetcode_dir, resolve_solutions_dir_path, save_catalog,
    save_preferences, save_sessions, workspace_has_root_lc_file,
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
        offer_cookie_fallback: bool,
    },
    BrowserFallbackChosen {
        endpoint: Endpoint,
        choice: usize,
    },
    ActiveEditorSynced {
        seq: u64,
        doc_id: Option<i64>,
        only_when_panel_empty: bool,
        result: Result<Option<(i64, String)>, String>,
    },
    CatalogBatchLoaded {
        endpoint: Endpoint,
        gen: u64,
        append: bool,
        bucket: Option<usize>,
        result: Result<(usize, Vec<ProblemSummary>), String>,
    },
    DifficultyCountsLoaded {
        endpoint: Endpoint,
        gen: u64,
        result: Result<DifficultyCounts, String>,
    },
    SpecialSeriesLoaded {
        endpoint: Endpoint,
        gen: u64,
        result: Result<(usize, Vec<ProblemSummary>), String>,
    },
    DiffBucketLoaded {
        endpoint: Endpoint,
        gen: u64,
        diff: Difficulty,
        page: usize,
        result: Result<(usize, Vec<ProblemSummary>), String>,
    },
    UserProgressLoaded {
        endpoint: Endpoint,
        gen: u64,
        result: Result<UserProgressCounts, String>,
    },
    StatusBucketLoaded {
        endpoint: Endpoint,
        gen: u64,
        status: ProblemStatus,
        page: usize,
        result: Result<(usize, Vec<ProblemSummary>), String>,
    },
    TagGroupsLoaded {
        endpoint: Endpoint,
        gen: u64,
        result: Result<Vec<TagCategoryGroup>, String>,
    },
    TagBucketLoaded {
        endpoint: Endpoint,
        gen: u64,
        slug: String,
        page: usize,
        result: Result<(usize, Vec<ProblemSummary>), String>,
    },
    AccountFavoritesLoaded {
        generation: u64,
        result: Result<AccountFavoriteCatalog, String>,
    },
    AccountFavoriteDetailLoaded {
        generation: u64,
        slug: String,
        result: Result<StudyPlanDetail, String>,
    },
    StudyPlanDetailLoaded {
        endpoint: Endpoint,
        gen: u64,
        slug: String,
        add_to_saved: bool,
        result: Result<StudyPlanDetail, String>,
    },
    CustomPlanResolved {
        endpoint: Endpoint,
        gen: u64,
        slug: String,
        items: Vec<ProblemSummary>,
    },
    OfficialPlansCatalogLoaded {
        endpoint: Endpoint,
        gen: u64,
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
        local: bool,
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
        gen: u64,
        bucket_idx: Option<usize>,
        loaded_count: usize,
        total: usize,
        batch: Vec<ProblemSummary>,
    },
    SyncAllFinished {
        endpoint: Endpoint,
        gen: u64,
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
        gen: u64,
        open_panel: bool,
        result: Result<DailyChallenge, String>,
    },
    DetailLoaded {
        endpoint: Endpoint,
        gen: u64,
        slug: String,
        then_code: bool,
        open_existing: bool,
        then_judge: Option<PendingJudge>,
        preferred_lang: Option<String>,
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
        gen: u64,
        frontend_id: String,
        then_judge: Option<PendingJudge>,
        preferred_lang: Option<String>,
        result: Result<Option<String>, String>,
    },
    JudgeFinished {
        seq: u64,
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
    WorkspaceChoiceMade {
        detail: ProblemDetail,
        workspace_path: std::path::PathBuf,
        choice: usize,
    },
    RandomPickChosen {
        endpoint: Endpoint,
        choice: usize,
    },
    RandomProblemLoaded {
        endpoint: Endpoint,
        gen: u64,
        difficulty: Option<Difficulty>,
        unsolved_only: bool,
        result: Result<String, String>,
    },
}

#[derive(Debug, Clone)]
struct PanelTestInput {
    endpoint: Endpoint,
    frontend_id: String,
    slug: String,
    input: String,
}

#[derive(Debug, Clone)]
enum EditorActionKind {
    Preview,
    Test {
        panel_input: Option<PanelTestInput>,
        require_matching_editor: bool,
    },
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
#[derive(Debug, Clone)]
struct JudgeTargetMeta {
    endpoint: Endpoint,
    title_slug: String,
    frontend_id: String,
    title: String,
    is_submit: bool,
}

pub struct App {
    winc: WincClient,
    api: LeetCodeApi,
    ev_tx: mpsc::UnboundedSender<InternalEvent>,
    ev_rx: mpsc::UnboundedReceiver<InternalEvent>,

    settings: PluginSettings,
    last_settings_endpoint: Endpoint,
    sessions: StoredSessions,
    prefs: UserPreferencesCache,
    workspace_path: Option<String>,

    open_pages: HashSet<String>,
    supported_requests: HashSet<String>,
    tracked_docs: HashMap<i64, TrackedDocument>,
    active_doc_id: Option<i64>,
    active_editor_meta: Option<(i64, LcFileMeta)>,
    editor_sync_seq: u64,
    plugin_activated: bool,
    secret_cookie_checked: bool,
    endpoint_gen: u64,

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
    account_favorites: AccountFavoritesState,
    plan_details: HashMap<String, StudyPlanDetail>,
    custom_plan_items: HashMap<String, Vec<ProblemSummary>>,
    loading_plan: Option<String>,
    pending_plan_imports: HashSet<String>,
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
    sol_code_tabs: HashMap<usize, usize>,
    sol_code_lang: Option<String>,
    sol_carousel_idx: HashMap<usize, usize>,
    pending_random_slug: Option<String>,
    active_random_slug: Option<String>,
    last_random_filter: (Option<Difficulty>, bool),
    pending_open_problem: Option<(Endpoint, String)>,

    // Native Winc image store cache (remote URL -> winc-image key)
    image_keys: HashMap<String, String>,
    loading_images: HashSet<String>,
    next_image_seq: u64,

    // Transient clipboard copy feedback ("problem" / "active_sol" / "sol:<idx>")
    copied_tag: Option<String>,
    copied_seq: u64,

    // Judge state (in-memory only; results/errors scoped per problem)
    judging: bool,
    judge_seq: u64,
    judge_status_text: Option<String>,
    judge_target: Option<(Endpoint, String)>,
    judge_target_meta: Option<JudgeTargetMeta>,
    cross_judge_notice: Option<CrossProblemJudgeNotice>,
    pending_result_tab_slug: Option<(Endpoint, String)>,
    judge_results: HashMap<(Endpoint, String), JudgeResult>,
    judge_errors: HashMap<(Endpoint, String), String>,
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
            last_settings_endpoint: Endpoint::Cn,
            sessions,
            prefs,
            workspace_path: None,
            open_pages: HashSet::new(),
            supported_requests: HashSet::new(),
            tracked_docs: HashMap::new(),
            active_doc_id: None,
            active_editor_meta: None,
            editor_sync_seq: 0,
            plugin_activated: false,
            secret_cookie_checked: false,
            endpoint_gen: 0,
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
            account_favorites: AccountFavoritesState::default(),
            plan_details: HashMap::new(),
            custom_plan_items: HashMap::new(),
            loading_plan: None,
            pending_plan_imports: HashSet::new(),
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
            sol_code_tabs: HashMap::new(),
            sol_code_lang: None,
            sol_carousel_idx: HashMap::new(),
            pending_random_slug: None,
            active_random_slug: None,
            last_random_filter: (None, true),
            pending_open_problem: None,
            image_keys: HashMap::new(),
            loading_images: HashSet::new(),
            next_image_seq: 0,
            copied_tag: None,
            copied_seq: 0,
            judging: false,
            judge_seq: 0,
            judge_status_text: None,
            judge_target: None,
            judge_target_meta: None,
            cross_judge_notice: None,
            pending_result_tab_slug: None,
            judge_results: HashMap::new(),
            judge_errors: HashMap::new(),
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
                // Pure read-only initialization: never create workspace files or send
                // network requests until a plugin page or command is actually used.
                self.load_cached_catalog_for_endpoint();
                self.update_explorer_badge();
            }
            "winc/settingsChanged" => {
                if let Some(s) = params.get("settings").and_then(|v| v.as_object()) {
                    let prev_ep = self.endpoint();
                    let prev_action = self.settings.browser_action.clone();
                    self.apply_settings(s, true);
                    if self.endpoint() != prev_ep {
                        self.on_endpoint_changed();
                    } else {
                        self.update_explorer_badge();
                        self.render_all_open_pages();
                    }

                    let new_action = self.settings.browser_action.clone();
                    if new_action != prev_action {
                        self.mark_activated();
                        match new_action.as_str() {
                            "login-cn" => self.start_browser_auto_login(Endpoint::Cn),
                            "login-com" => self.start_browser_auto_login(Endpoint::Com),
                            "logout" => self.sign_out_current_endpoint(),
                            _ => {}
                        }
                    }
                }
                if self.settings.login_method == "cookie" {
                    self.spawn_secret_cookie_check(true);
                }
            }
            "winc/workspaceChanged" => {
                self.workspace_path = params
                    .get("path")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
            }
            "winc/pageOpened" => {
                self.mark_activated();
                self.sessions = load_sessions();
                self.update_explorer_badge();
                if let Some(page) = params.get("page").and_then(|v| v.as_str()) {
                    self.open_pages.insert(page.to_string());
                    if page == PAGE_EXPLORER {
                        self.ensure_explorer_loaded();
                        self.render_explorer();
                    } else if page == PAGE_PROBLEM {
                        self.render_problem_panel();
                        if self.supported_requests.contains("winc/getEditor") {
                            self.spawn_sync_active_editor(true);
                        }
                    }
                }
            }
            "winc/pageClosed" => {
                if let Some(page) = params.get("page").and_then(|v| v.as_str()) {
                    self.open_pages.remove(page);
                }
            }
            "winc/click" => {
                self.mark_activated();
                self.handle_click(params);
            }
            "winc/input" => {
                self.mark_activated();
                self.handle_input(params);
            }
            "winc/submit" => {
                self.mark_activated();
                self.handle_submit(params);
            }
            "winc/change" => {
                self.mark_activated();
                self.handle_change(params);
            }
            "winc/action" => {
                if let Some(action) = params.get("action").and_then(|v| v.as_str()) {
                    self.mark_activated();
                    self.handle_action(action);
                }
            }
            "winc/documentOpened" => self.handle_document_opened(params),
            "winc/documentChanged" => self.handle_document_changed(params),
            "winc/documentClosed" => {
                if let Some(doc_id) = params.get("document").and_then(|v| v.as_i64()) {
                    self.tracked_docs.remove(&doc_id);
                    if self.active_editor_meta.as_ref().map(|(id, _)| *id) == Some(doc_id) {
                        self.active_editor_meta = None;
                    }
                    if self.active_doc_id == Some(doc_id) {
                        self.active_doc_id = None;
                        if self.open_pages.contains(PAGE_PROBLEM) {
                            self.render_problem_panel();
                        }
                    }
                }
            }
            "winc/activeEditorChanged" => {
                self.pending_open_problem = None;
                self.active_doc_id = params.get("document").and_then(|v| v.as_i64());
                let mut triggered_load = false;
                if let Some(doc_id) = self.active_doc_id {
                    if let Some(tracked) = self.tracked_docs.get(&doc_id) {
                        self.active_editor_meta = tracked
                            .lc_meta
                            .clone()
                            .map(|meta| (doc_id, meta));
                        if self.open_pages.contains(PAGE_PROBLEM) {
                            if let Some(meta) = tracked.lc_meta.clone() {
                                triggered_load = self.maybe_sync_panel_to_editor_meta(meta);
                            }
                        }
                    } else {
                        if self.active_editor_meta.as_ref().map(|(id, _)| *id) != Some(doc_id) {
                            self.active_editor_meta = None;
                        }
                        if self.open_pages.contains(PAGE_PROBLEM)
                            && self.supported_requests.contains("winc/getEditor")
                        {
                            self.spawn_sync_active_editor(false);
                        }
                    }
                } else {
                    self.active_editor_meta = None;
                }
                if !triggered_load && self.open_pages.contains(PAGE_PROBLEM) {
                    self.render_problem_panel();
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
        let raw_settings_ep = self.settings.endpoint;
        if user_changed {
            if raw_settings_ep != self.last_settings_endpoint {
                self.last_settings_endpoint = raw_settings_ep;
                self.prefs.endpoint_override = None;
                if !cfg!(test) {
                    let _ = save_preferences(&self.prefs);
                }
            } else if let Some(override_ep) = self.prefs.endpoint_override {
                // Keep quick-toggled site override when user edits unrelated settings (e.g. defaultLanguage).
                self.settings.endpoint = override_ep;
            }
            if self.settings.default_language != prev_lang {
                self.selected_lang = self
                    .current_detail
                    .as_ref()
                    .and_then(|d| match_snippet_lang(&d.code_snippets, &self.settings.default_language))
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| self.settings.default_language.clone());
            }
        } else {
            self.last_settings_endpoint = raw_settings_ep;
            if let Some(override_ep) = self.prefs.endpoint_override {
                self.settings.endpoint = override_ep;
            }
            self.selected_lang = self.settings.default_language.clone();
        }
    }

    fn mark_activated(&mut self) {
        self.plugin_activated = true;
        if !self.secret_cookie_checked {
            self.secret_cookie_checked = true;
            if self.settings.login_method == "cookie" {
                self.spawn_secret_cookie_check(false);
            }
        }
    }

    fn ensure_explorer_loaded(&mut self) {
        self.ensure_account_favorites_loaded();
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
        if self.official_plans_catalog.is_none() {
            self.spawn_fetch_official_plans_catalog(false);
        }
    }

    fn reset_endpoint_state(&mut self) {
        self.endpoint_gen = self.endpoint_gen.wrapping_add(1);
        self.problems.clear();
        self.total_problems = 0;
        self.difficulty_counts = None;
        self.daily = None;
        self.catalog_error = None;
        self.info_banner = None;
        self.loading_catalog = false;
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
        self.reset_account_favorites();
        self.plan_details.clear();
        self.custom_plan_items.clear();
        self.loading_plan = None;
        self.pending_plan_imports.clear();
        self.syncing_all = false;
        self.sync_progress = None;
        self.remote_search_results = None;
        self.searching_remote = false;
        self.search_seq += 1;
        self.current_detail = None;
        self.loading_slug = None;
        self.detail_error = None;
        self.selected_tree_id = None;
        self.solutions_for_slug = None;
        self.solutions.clear();
        self.total_solutions = 0;
        self.solutions_skip = 0;
        self.solutions_has_more = false;
        self.solutions_req_seq += 1;
        self.loading_solutions = false;
        self.loading_more_solutions = false;
        self.loading_solution_article = false;
        self.solutions_error = None;
        self.sol_search_query.clear();
        self.sol_search_seq += 1;
        self.active_solution = None;
        self.sol_code_tabs.clear();
        self.sol_code_lang = None;
        self.sol_carousel_idx.clear();
        self.pending_random_slug = None;
        self.active_random_slug = None;
        self.pending_open_problem = None;
        self.judging = false;
        self.judge_seq += 1;
        self.judge_status_text = None;
        self.judge_target = None;
        self.judge_target_meta = None;
        self.cross_judge_notice = None;
        self.pending_result_tab_slug = None;
        self.editor_sync_seq += 1;
        self.load_cached_catalog_for_endpoint();
        self.update_explorer_badge();
    }

    fn on_endpoint_changed(&mut self) {
        self.reset_endpoint_state();
        self.render_all_open_pages();
        if self.plugin_activated || !self.open_pages.is_empty() {
            if self.settings.login_method == "cookie" && self.current_session().is_none() {
                self.spawn_secret_cookie_check(false);
            }
            self.ensure_explorer_loaded();
            self.render_all_open_pages();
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
        if cfg!(test) {
            return;
        }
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
                    self.select_problem_by_slug(slug, false, true, None);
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
                } else if item_id == "action:random" {
                    self.prompt_random_pick();
                } else if item_id == "action:manage_plans" {
                    self.prompt_manage_plans();
                } else if item_id == "action:refresh_account_favorites" {
                    self.reset_account_favorites();
                    self.ensure_account_favorites_loaded();
                } else if let Some(slug) = item_id.strip_prefix("account_plan:") {
                    self.ensure_account_favorite_detail(slug);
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

        // Stepping backward/forward through an in-place solution image carousel
        if let Some(idx_str) = id.strip_prefix("btn_slide_prev:") {
            if let Ok(idx) = idx_str.parse::<usize>() {
                self.step_solution_carousel(idx, -1);
            }
            return;
        }
        if let Some(idx_str) = id.strip_prefix("btn_slide_next:") {
            if let Ok(idx) = idx_str.parse::<usize>() {
                self.step_solution_carousel(idx, 1);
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
                self.reload_expanded_shared_lists();
                self.reset_account_favorites();
                self.ensure_account_favorites_loaded();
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
                            offer_cookie_fallback: false,
                        });
                    });
                }
                self.render_explorer();
            }
            "btn_daily" => self.handle_action("daily"),
            "btn_random" => self.prompt_random_pick(),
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
            "btn_random_again" => {
                let (diff, unsolved_only) = self.last_random_filter;
                self.spawn_pick_random_problem(diff, unsolved_only);
            }
            "btn_back_to_editor" => {
                if let Some(meta) = self.active_editor_same_site_meta() {
                    self.load_problem_from_meta(meta, None);
                } else {
                    self.handle_action("preview");
                }
            }
            "btn_open_cross_judge" => {
                if let Some(notice) = self.cross_judge_notice.take() {
                    if notice.endpoint == self.endpoint() {
                        self.pending_result_tab_slug =
                            Some((notice.endpoint, notice.title_slug.clone()));
                        self.select_problem_by_slug(&notice.title_slug, false, false, None);
                    } else {
                        self.render_problem_panel();
                    }
                }
            }
            "btn_dismiss_cross_judge" => {
                self.cross_judge_notice = None;
                self.render_problem_panel();
            }
            "btn_code_now" => {
                if let Some(detail) = self.current_detail.clone() {
                    self.start_coding_solution(detail);
                }
            }
            "btn_run_test" => self.handle_action("test"),
            "btn_use_failed_testcase" => {
                if let Some(key) = self.active_problem_key() {
                    let failed_input = self.judge_results.get(&key).and_then(|res| {
                        res.last_testcase
                            .as_deref()
                            .or(res.input_formatted.as_deref())
                            .map(|s| s.to_string())
                    });
                    if let Some(tc) = failed_input.filter(|s| !s.trim().is_empty()) {
                        self.testcase_text = tc.clone();
                        self.prefs.custom_testcases.insert(key.1, tc.clone());
                        if !cfg!(test) {
                            let _ = save_preferences(&self.prefs);
                        }
                        self.active_problem_tab = 2;
                        self.render_problem_panel();
                        self.winc
                            .set_input(PAGE_PROBLEM, None, "testcase_input", &tc);
                    }
                }
            }
            "btn_run_test_custom" => {
                let custom = self.testcase_text.clone();
                if let Some(slug) = self.current_detail.as_ref().map(|d| d.title_slug.clone()) {
                    self.prefs.custom_testcases.insert(slug, custom.clone());
                    let _ = save_preferences(&self.prefs);
                }
                self.start_editor_action(EditorActionKind::Test {
                    panel_input: self.current_panel_test_input(),
                    require_matching_editor: true,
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
                self.sol_code_tabs.clear();
                self.sol_code_lang = None;
                self.sol_carousel_idx.clear();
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
                self.sol_code_tabs.clear();
                self.sol_code_lang = None;
                self.sol_carousel_idx.clear();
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
                panel_input: self.current_panel_test_input(),
                require_matching_editor: true,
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
                    } else if let Some(slug) = item_id.strip_prefix("account_plan:") {
                        self.ensure_account_favorite_detail(slug);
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
                self.sol_code_tabs.clear();
                self.sol_code_lang = None;
                self.sol_carousel_idx.clear();
                self.solutions_for_slug = None;
                self.spawn_fetch_solutions(false);
            }
        } else if id == "sel_sol_lang" && prop == "value" {
            if let Some(idx) = params.get("value").and_then(|v| v.as_u64()) {
                self.sol_lang_idx = (idx as usize).min(SOL_LANG_SLUGS.len().saturating_sub(1));
                self.active_solution = None;
                self.sol_code_tabs.clear();
                self.sol_code_lang = None;
                self.sol_carousel_idx.clear();
                self.solutions_for_slug = None;
                self.spawn_fetch_solutions(false);
            }
        } else if id == "problem_tabs" && prop == "selected" {
            if let Some(idx) = params.get("value").and_then(|v| v.as_u64()) {
                let new_tab = (idx as usize).min(4);
                let changed = self.active_problem_tab != new_tab;
                self.active_problem_tab = new_tab;
                if self.active_problem_tab == 1 {
                    let need_load = self
                        .current_detail
                        .as_ref()
                        .map(|d| self.solutions_for_slug.as_deref() != Some(d.title_slug.as_str()))
                        .unwrap_or(false);
                    if need_load && !self.loading_solutions {
                        self.spawn_fetch_solutions(false);
                    } else if changed {
                        self.render_problem_panel();
                    }
                } else if changed {
                    self.render_problem_panel();
                }
            }
        } else if let Some(grp_str) = id.strip_prefix("sol_code_tab:") {
            if prop == "selected" {
                if let (Ok(grp_idx), Some(tab_idx)) = (
                    grp_str.parse::<usize>(),
                    params.get("value").and_then(|v| v.as_u64()).map(|v| v as usize),
                ) {
                    if let Some(art) = &self.active_solution {
                        if let Some(lang) = solution_code_tab_lang(&art.content, grp_idx, tab_idx) {
                            self.sol_code_lang = Some(lang);
                            self.sol_code_tabs.clear();
                        }
                    }
                    self.sol_code_tabs.insert(grp_idx, tab_idx);
                    self.render_problem_panel();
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
        let gen = self.endpoint_gen;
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
                gen,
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
        let gen = self.endpoint_gen;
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
                gen,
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
        let gen = self.endpoint_gen;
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
                gen,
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
        let gen = self.endpoint_gen;
        let tx = self.ev_tx.clone();
        tokio::spawn(async move {
            let res = api
                .fetch_user_progress(ep, &sess)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::UserProgressLoaded {
                endpoint: ep,
                gen,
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
        let gen = self.endpoint_gen;
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();
        tokio::spawn(async move {
            let res = api
                .fetch_topic_tag_groups(ep, sess.as_ref())
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::TagGroupsLoaded {
                endpoint: ep,
                gen,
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
        let gen = self.endpoint_gen;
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
                gen,
                slug: slug_owned,
                page,
                result: res,
            });
        });
    }

    fn reset_account_favorites(&mut self) {
        self.account_favorites.reset();
        self.expanded_nodes.retain(|id| !id.starts_with("account_plan:") && !id.starts_with("list_range:account_plan:"));
    }

    fn ensure_account_favorites_loaded(&mut self) {
        if self.endpoint() != Endpoint::Cn || self.account_favorites.loading
            || self.account_favorites.lists.is_some() || self.account_favorites.error.is_some() {
            return;
        }
        let Some(session) = self.current_session().cloned() else { return; };
        self.account_favorites.loading = true;
        let generation = self.account_favorites.generation;
        let api = self.api.clone();
        let tx = self.ev_tx.clone();
        tokio::spawn(async move {
            let result = api.fetch_account_favorites(&session).await.map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::AccountFavoritesLoaded { generation, result });
        });
        self.render_explorer();
    }

    fn reveal_account_list(&mut self, slug: &str) -> bool {
        if self.endpoint() != Endpoint::Cn || self.current_session().is_none()
            || !self.account_favorites.contains(slug)
        {
            return false;
        }
        self.expanded_nodes.insert("group:plans".to_owned());
        self.expanded_nodes.insert("group:account_favorites".to_owned());
        self.expanded_nodes.insert(format!("account_plan:{slug}"));
        self.ensure_account_favorite_detail(slug);
        true
    }

    fn expand_saved_list_group(&mut self, slug: &str) {
        self.expanded_nodes.insert("group:plans".to_owned());
        let group = if slug.starts_with("shared:") || slug.starts_with("custom:") {
            "group:local_plans"
        } else {
            "group:official_plans"
        };
        self.expanded_nodes.insert(group.to_owned());
    }

    fn ensure_account_favorite_detail(&mut self, slug: &str) {
        if self.endpoint() != Endpoint::Cn || self.account_favorites.details.contains_key(slug)
            || self.account_favorites.loading_details.contains(slug) {
            return;
        }
        let Some(session) = self.current_session().cloned() else { return; };
        let Some(list) = self.account_favorites.lists.as_ref().and_then(|lists| lists.iter().find(|p| p.slug == slug)).cloned() else { return; };
        if list.question_num == 0 { return; }
        let generation = self.account_favorites.generation;
        self.account_favorites.loading_details.insert(slug.to_owned());
        self.render_explorer();
        let api = self.api.clone();
        let tx = self.ev_tx.clone();
        let zh = self.is_zh();
        tokio::spawn(async move {
            let result = api.fetch_shared_list_detail(Endpoint::Cn, Some(&session), &list.slug, zh).await
                .map(|mut detail| { detail.name = list.name; detail })
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::AccountFavoriteDetailLoaded { generation, slug: list.slug, result });
        });
    }

    fn spawn_fetch_official_plans_catalog(&self, open_picker: bool) {
        let api = self.api.clone();
        let ep = self.endpoint();
        let gen = self.endpoint_gen;
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();
        tokio::spawn(async move {
            let res = api
                .fetch_official_study_plans(ep, sess.as_ref())
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::OfficialPlansCatalogLoaded {
                endpoint: ep,
                gen,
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

    fn reload_expanded_shared_lists(&mut self) {
        for entry in self.prefs.plans_for(self.endpoint()) {
            if entry.slug.starts_with("shared:")
                && self
                    .expanded_nodes
                    .contains(&format!("plan:{}", entry.slug))
            {
                self.ensure_plan_loaded(&entry.slug);
            }
        }
    }

    fn spawn_fetch_study_plan_detail(&self, slug: &str, add_to_saved: bool) {
        let api = self.api.clone();
        let ep = self.endpoint();
        let gen = self.endpoint_gen;
        let zh = self.is_zh();
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();
        let slug_owned = slug.to_string();
        tokio::spawn(async move {
            let res = if let Some(shared_slug) = slug_owned.strip_prefix("shared:") {
                api.fetch_shared_list_detail(ep, sess.as_ref(), shared_slug, zh).await
            } else {
                api.fetch_study_plan_detail(ep, sess.as_ref(), &slug_owned, zh).await
            }
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::StudyPlanDetailLoaded {
                endpoint: ep,
                gen,
                slug: slug_owned,
                add_to_saved,
                result: res,
            });
        });
    }

    fn spawn_resolve_custom_plan(&self, entry: SavedPlanEntry) {
        let api = self.api.clone();
        let ep = self.endpoint();
        let gen = self.endpoint_gen;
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
                gen,
                slug: entry.slug,
                items: resolved,
            });
        });
    }

    fn sign_out_current_endpoint(&mut self) {
        let ep = self.endpoint();
        let zh = self.is_zh();
        self.reset_account_favorites();
        self.sessions.clear(ep);
        let _ = save_sessions(&self.sessions);
        clear_browser_profile(ep);
        self.diff_pages.clear();
        self.user_progress = None;
        self.status_pages.clear();
        self.tag_pages.clear();
        self.plan_details.clear();
        self.judge_results.retain(|(e, _), _| *e != ep);
        self.judge_errors.retain(|(e, _), _| *e != ep);
        self.info_banner = Some(if zh {
            format!("已退出 {} 登录并清除浏览器登录缓存", ep.short_label())
        } else {
            format!("Signed out of {} and cleared login browser profile", ep.short_label())
        });
        self.update_explorer_badge();
        self.render_all_open_pages();
        if self.open_pages.contains(PAGE_EXPLORER) {
            self.spawn_fetch_catalog_batch(0, false, Some(0));
        }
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
        let saved = self.prefs.plans_for(ep);
        let local_count = saved.iter().filter(|entry| entry.is_local()).count();
        let official_count = saved.len() - local_count;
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
                    format!("🗑️ 删除本地题单 ({local_count})"),
                    Some("只删除 Winc 本地记录，不删除代码或力扣账号题单".to_string()),
                ),
                (
                    format!("➖ 移除官方题单 ({official_count})"),
                    Some("从侧边栏隐藏官方题单".to_string()),
                ),
                (
                    "🔄 恢复默认官方题单".to_string(),
                    Some("热题 100 + 面试经典 150；保留本地题单".to_string()),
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
                    format!("🗑️ Delete Local List ({local_count})"),
                    Some("Remove only the Winc list, not source files or LeetCode account lists".to_string()),
                ),
                (
                    format!("➖ Remove Official Plan ({official_count})"),
                    Some("Remove an official plan from the sidebar".to_string()),
                ),
                (
                    "🔄 Restore Default Official Plans".to_string(),
                    Some("Top 100 + Interview 150; keep local lists".to_string()),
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

    fn prompt_remove_saved_plan(&mut self, local: bool) {
        let ep = self.endpoint();
        let cn = self.is_zh();
        let saved: Vec<_> = self.prefs.plans_for(ep).into_iter()
            .filter(|entry| entry.is_local() == local).collect();
        if saved.is_empty() {
            self.info_banner = Some(match (cn, local) {
                (true, true) => "没有可删除的本地题单。",
                (true, false) => "没有可移除的官方题单。",
                (false, true) => "No local lists to delete.",
                (false, false) => "No official plans to remove.",
            }.to_owned());
            self.render_explorer();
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
                } else if let Some(slug) = p.slug.strip_prefix("shared:") {
                    if cn { format!("分享题单 · {slug}") } else { format!("Shared list · {slug}") }
                } else if cn {
                    format!("官方题单 · {}", p.slug)
                } else {
                    format!("Official plan · {}", p.slug)
                };
                (p.name.clone(), Some(detail))
            })
            .collect();

        let title = match (cn, local) {
            (true, true) => "删除本地题单",
            (true, false) => "移除官方题单",
            (false, true) => "Delete Local List",
            (false, false) => "Remove Official Plan",
        };
        let placeholder = match (cn, local) {
            (true, true) => "选择要删除的本地题单（不会删除题解文件或账号收藏）",
            (true, false) => "选择要从侧边栏移除的官方题单",
            (false, true) => "Select a local list (solutions and account favorites are kept)",
            (false, false) => "Select an official plan to remove from the sidebar",
        };

        let winc = self.winc.clone();
        let tx = self.ev_tx.clone();
        tokio::spawn(async move {
            if let Ok(Some(idx)) = winc.show_pick(title, placeholder, pick_items, 0).await {
                if let Some(entry) = saved.get(idx) {
                    let _ = tx.send(InternalEvent::PlanRemoveChosen {
                        endpoint: ep,
                        slug: entry.slug.clone(),
                        local,
                    });
                }
            }
        });
    }

    fn spawn_fetch_difficulty_counts(&self) {
        let api = self.api.clone();
        let ep = self.endpoint();
        let gen = self.endpoint_gen;
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();
        tokio::spawn(async move {
            let res = api
                .fetch_difficulty_counts(ep, sess.as_ref())
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::DifficultyCountsLoaded {
                endpoint: ep,
                gen,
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
            self.sol_code_tabs.clear();
            self.sol_code_lang = None;
            self.sol_carousel_idx.clear();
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
            self.sol_code_tabs.clear();
            self.sol_code_lang = None;
            self.sol_carousel_idx.clear();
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
                self.request_show_page(PAGE_EXPLORER, false);
                let next = self.endpoint().toggled();
                self.settings.endpoint = next;
                self.prefs.endpoint_override = Some(next);
                let _ = save_preferences(&self.prefs);
                self.on_endpoint_changed();
            }
            "search" => {
                if self.problems.is_empty() {
                    self.request_show_page(PAGE_EXPLORER, false);
                    self.spawn_fetch_catalog_batch(0, false, Some(0));
                } else {
                    self.prompt_quick_search();
                }
            }
            "daily" => {
                self.request_show_problem_panel(false);
                if let Some(daily) = self.daily.clone() {
                    self.select_problem_by_slug(&daily.title_slug, false, true, None);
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
                self.start_editor_action(EditorActionKind::Test {
                    panel_input: self.current_panel_test_input(),
                    require_matching_editor: false,
                });
            }
            "submit" => {
                self.request_show_problem_panel(false);
                self.start_editor_action(EditorActionKind::Submit);
            }
            _ => {}
        }
    }

    fn current_panel_test_input(&self) -> Option<PanelTestInput> {
        let detail = self.current_detail.as_ref()?;
        if self.testcase_text.trim().is_empty() {
            return None;
        }
        Some(PanelTestInput {
            endpoint: detail.endpoint,
            frontend_id: detail.frontend_id.clone(),
            slug: detail.title_slug.clone(),
            input: self.testcase_text.clone(),
        })
    }

    fn handle_document_opened(&mut self, params: &Value) {
        let Some(doc_id) = params.get("document").and_then(|v| v.as_i64()) else {
            return;
        };
        let text = params
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let lc_meta = parse_lc_file(&text);

        // Purely read-only: opening a file never writes `.winc-lc` or LSP configs into a project.
        if self.active_doc_id == Some(doc_id) {
            self.active_editor_meta = lc_meta.clone().map(|m| (doc_id, m));
        }
        self.tracked_docs
            .insert(doc_id, TrackedDocument { text, lc_meta });
        if self.active_doc_id == Some(doc_id) && self.open_pages.contains(PAGE_PROBLEM) {
            self.render_problem_panel();
        }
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
            if self.active_doc_id == Some(doc_id) {
                self.active_editor_meta = doc.lc_meta.clone().map(|m| (doc_id, m));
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
            let (result, offer_cookie_fallback) =
                match browser_interactive_sign_in(&api, endpoint, custom_browser.as_deref(), zh)
                    .await
                {
                    Ok(sess) => (Ok(sess), false),
                    Err(BrowserSignInError::Cancelled(msg)) => (Err(msg), false),
                    Err(BrowserSignInError::CaptureFailed(msg)) => (Err(msg), true),
                };
            let _ = tx.send(InternalEvent::SessionVerified {
                endpoint,
                result,
                silent: false,
                offer_cookie_fallback,
            });
        });
    }

    fn prompt_browser_cookie_fallback(&self, endpoint: Endpoint, reason: &str) {
        let winc = self.winc.clone();
        let tx = self.ev_tx.clone();
        let zh = self.is_zh_for(endpoint);
        let title = if zh {
            "浏览器自动登录未完成"
        } else {
            "Browser Auto-Login Did Not Complete"
        };
        let placeholder = reason.to_string();
        let items = if zh {
            vec![
                (
                    "📋 改用手动粘贴 Cookie 登录".to_string(),
                    Some("直接粘贴浏览器中的 LEETCODE_SESSION / Cookie 完成登录".to_string()),
                ),
                ("关闭".to_string(), None),
            ]
        } else {
            vec![
                (
                    "📋 Switch to Manual Cookie Paste".to_string(),
                    Some("Paste LEETCODE_SESSION / Cookie directly to sign in".to_string()),
                ),
                ("Close".to_string(), None),
            ]
        };
        tokio::spawn(async move {
            if let Ok(Some(choice)) = winc.show_pick(title, &placeholder, items, 0).await {
                let _ = tx.send(InternalEvent::BrowserFallbackChosen { endpoint, choice });
            }
        });
    }

    fn spawn_sync_active_editor(&mut self, only_when_panel_empty: bool) {
        self.editor_sync_seq = self.editor_sync_seq.wrapping_add(1);
        let seq = self.editor_sync_seq;
        let expected_doc_id = self.active_doc_id;
        let winc = self.winc.clone();
        let tx = self.ev_tx.clone();
        tokio::spawn(async move {
            let res = winc.get_editor_snapshot().await.map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::ActiveEditorSynced {
                seq,
                doc_id: expected_doc_id,
                only_when_panel_empty,
                result: res,
            });
        });
    }

    fn maybe_sync_panel_to_editor_meta(&mut self, meta: LcFileMeta) -> bool {
        // Never silently switch sites when clicking a tab from another site.
        if meta.endpoint != self.endpoint() {
            return false;
        }
        let already_shown = self
            .current_detail
            .as_ref()
            .map(|d| {
                d.endpoint == meta.endpoint
                    && d.frontend_id
                        .trim()
                        .eq_ignore_ascii_case(meta.frontend_id.trim())
            })
            .unwrap_or(false);
        if !already_shown {
            self.load_problem_from_meta(meta, None);
            true
        } else {
            false
        }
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
                let msg = if self.is_zh() {
                    "请先登录力扣账号后再运行测试或提交代码".to_string()
                } else {
                    "Please sign in to LeetCode before running tests or submitting".to_string()
                };
                self.info_banner = Some(msg.clone());
                self.record_panel_judge_error(None, msg);
                self.render_all_open_pages();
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

    fn request_show_page(&self, page: &'static str, focus: bool) {
        if !self.supported_requests.contains("winc/showPage") {
            return;
        }
        let winc = self.winc.clone();
        tokio::spawn(async move {
            let _ = winc.show_page(page, focus).await;
        });
    }

    fn request_show_problem_panel(&self, focus: bool) {
        self.request_show_page(PAGE_PROBLEM, focus);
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
        open_existing: bool,
        then_judge: Option<PendingJudge>,
    ) {
        self.select_problem_by_slug_with_lang(slug, then_code, open_existing, then_judge, None);
    }

    fn select_problem_by_slug_with_lang(
        &mut self,
        slug: &str,
        then_code: bool,
        open_existing: bool,
        then_judge: Option<PendingJudge>,
        preferred_lang: Option<String>,
    ) {
        let ep = self.endpoint();
        self.detail_error = None;
        if self
            .pending_result_tab_slug
            .as_ref()
            .map(|(p_ep, p_slug)| *p_ep != ep || p_slug != slug)
            .unwrap_or(false)
        {
            self.pending_result_tab_slug = None;
        }

        self.prefs.recent_slugs.retain(|s| s != slug);
        self.prefs.recent_slugs.insert(0, slug.to_string());
        self.prefs.recent_slugs.truncate(20);
        if !cfg!(test) {
            let _ = save_preferences(&self.prefs);
        }

        if let Some(cached) = self.detail_cache.get(&(ep, slug.to_string())).cloned() {
            self.activate_problem_detail_with_lang(
                cached.clone(),
                then_judge.is_some(),
                preferred_lang.as_deref(),
            );
            if then_code {
                self.start_coding_solution(cached.clone());
            } else if open_existing && then_judge.is_none() {
                self.open_existing_solution_if_present(&cached);
            }
            if let Some(pj) = then_judge {
                self.spawn_judge(cached, pj);
            }
            return;
        }

        self.loading_slug = Some(slug.to_string());
        self.render_all_open_pages();

        let api = self.api.clone();
        let gen = self.endpoint_gen;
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
                gen,
                slug: slug_owned,
                then_code,
                open_existing,
                then_judge,
                preferred_lang,
                result: res,
            });
        });
    }

    #[cfg(test)]
    fn activate_problem_detail(&mut self, detail: ProblemDetail, for_judge: bool) {
        self.activate_problem_detail_with_lang(detail, for_judge, None);
    }

    fn activate_problem_detail_with_lang(
        &mut self,
        detail: ProblemDetail,
        for_judge: bool,
        lang_override: Option<&str>,
    ) {
        let slug = detail.title_slug.clone();
        let switched_problem = self
            .current_detail
            .as_ref()
            .map(|d| d.endpoint != detail.endpoint || d.title_slug != slug)
            .unwrap_or(true);
        if switched_problem {
            let from_random = self.pending_random_slug.as_deref() == Some(slug.as_str());
            self.pending_random_slug = None;
            self.active_random_slug = if from_random {
                Some(slug.clone())
            } else {
                None
            };
            if self.pending_open_problem.as_ref()
                != Some(&(detail.endpoint, detail.frontend_id.clone()))
            {
                self.pending_open_problem = None;
            }
            if self
                .cross_judge_notice
                .as_ref()
                .map(|n| n.endpoint == detail.endpoint && n.title_slug == slug)
                .unwrap_or(false)
            {
                self.cross_judge_notice = None;
            }
        }
        let changed_solutions = self.solutions_for_slug.as_deref() != Some(slug.as_str());
        if switched_problem || changed_solutions {
            self.active_solution = None;
            self.sol_code_tabs.clear();
            self.sol_code_lang = None;
            self.sol_carousel_idx.clear();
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
        let open_result_tab = self
            .pending_result_tab_slug
            .as_ref()
            .map(|(ep, s)| *ep == detail.endpoint && s == &slug)
            .unwrap_or(false);
        if open_result_tab {
            self.pending_result_tab_slug = None;
            self.active_problem_tab = 3;
        } else if switched_problem && !for_judge {
            self.active_problem_tab = 0;
        }

        // Resolve language strictly from:
        // 1. Explicit per-problem override (e.g. active `@lc` file language),
        // 2. Same problem's currently chosen dropdown language (when re-activating the same problem),
        // 3. User's configured `defaultLanguage` (always respected on every newly opened problem),
        // 4. First available snippet as a per-problem fallback (never mutating `default_language`).
        let preferred_lang = lang_override
            .and_then(|ov| match_snippet_lang(&detail.code_snippets, ov))
            .or_else(|| {
                if !switched_problem {
                    match_snippet_lang(&detail.code_snippets, &self.selected_lang)
                } else {
                    None
                }
            })
            .or_else(|| match_snippet_lang(&detail.code_snippets, &self.settings.default_language))
            .or_else(|| detail.code_snippets.first().map(|s| s.lang_slug.as_str()))
            .map(|s| s.to_string())
            .unwrap_or_else(|| self.settings.default_language.clone());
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
            if switched_problem || changed_solutions {
                self.winc
                    .set_input(PAGE_PROBLEM, None, "sol_search_input", "");
            }
            if self.active_problem_tab == 1 && (switched_problem || changed_solutions) {
                self.spawn_fetch_solutions(false);
            }
        }
    }

    fn ensure_markdown_images(&mut self, md: &str) {
        let urls = extract_remote_image_urls(md);
        for url in urls.into_iter().take(32) {
            if !is_safe_remote_image_url(&url) {
                continue;
            }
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

    fn open_existing_solution_if_present(&mut self, detail: &ProblemDetail) {
        let dir = resolve_solutions_dir_path(
            self.workspace_path.as_deref(),
            &self.settings.workspace_folder,
        );
        let Some(path) = find_existing_solution_file_any_lang(&dir, detail, &self.selected_lang) else {
            return;
        };
        if !path.is_file() {
            return;
        }
        let meta = fs::read_to_string(&path)
            .ok()
            .and_then(|s| parse_lc_file(&s));
        if let Some(ref m) = meta {
            if let Some(matched) = match_snippet_lang(&detail.code_snippets, &m.lang) {
                if !self.selected_lang.eq_ignore_ascii_case(matched) {
                    self.selected_lang = matched.to_string();
                    self.render_problem_panel();
                }
            }
        }
        let jump_line = meta.and_then(|m| m.code_start_line).map(|l| l + 1);
        let path_str = path.to_string_lossy().to_string();
        self.pending_open_problem = Some((detail.endpoint, detail.frontend_id.clone()));
        self.winc.open_file(&path_str, jump_line, Some(1));
        self.render_problem_panel();
    }

    fn needs_workspace_folder_guidance(&self) -> Option<std::path::PathBuf> {
        if !self.settings.workspace_folder.trim().is_empty() || self.prefs.default_dir_confirmed {
            return None;
        }
        let ws = self.workspace_path.as_deref()?.trim();
        if ws.is_empty() {
            return None;
        }
        let ws_path = std::path::PathBuf::from(ws);
        if !ws_path.is_dir() || is_recognized_leetcode_workspace(&ws_path) {
            return None;
        }
        Some(ws_path)
    }

    fn start_coding_solution(&mut self, detail: ProblemDetail) {
        if let Some(ws_path) = self.needs_workspace_folder_guidance() {
            let cn = self.is_zh();
            let has_lc_root = workspace_has_root_lc_file(&ws_path);
            let ws_name = ws_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("workspace");
            let title = if cn {
                "选择刷题代码保存目录"
            } else {
                "Choose Solutions Folder"
            };
            let placeholder = if has_lc_root {
                if cn {
                    "检测到当前目录含 @lc 文件，请先确认是否将此目录设为刷题目录（将写入 .winc-lc 与语言配置）"
                } else {
                    "Found an @lc file in this folder; confirm whether to use it as a solutions folder (writes .winc-lc/LSP config) or use ~/.winc-leetcode"
                }
            } else if cn {
                "首次开始答题，请选择解题文件保存位置（之后可在插件设置中修改）"
            } else {
                "First time coding: choose where to save solution files (changeable in settings)"
            };
            let items = if cn {
                vec![
                    (
                        "📁 使用默认刷题目录 (~/.winc-leetcode)（推荐）".to_string(),
                        Some("不修改当前项目，以后在普通项目窗口下默认保存到此目录".to_string()),
                    ),
                    (
                        format!("📂 在当前工作区创建 ({ws_name})"),
                        Some("仅在此目录生成 .winc-lc/ 标记，支持多个独立刷题仓库共存".to_string()),
                    ),
                    (
                        "⚙️ 先去插件设置自定义目录".to_string(),
                        Some("在 Winc「全局设置 / 项目设置」中指定「刷题工作目录」".to_string()),
                    ),
                ]
            } else {
                vec![
                    (
                        "📁 Use Default Folder (~/.winc-leetcode) (Recommended)".to_string(),
                        Some("Keeps this project clean; used by default outside LeetCode workspaces".to_string()),
                    ),
                    (
                        format!("📂 Use Current Workspace ({ws_name})"),
                        Some("Marks only this folder with .winc-lc/ (supports multiple repos)".to_string()),
                    ),
                    (
                        "⚙️ Configure Custom Folder in Settings".to_string(),
                        Some("Set Workspace Folder in Global or Project plugin settings".to_string()),
                    ),
                ]
            };
            let winc = self.winc.clone();
            let tx = self.ev_tx.clone();
            tokio::spawn(async move {
                if let Ok(Some(choice)) = winc.show_pick(title, placeholder, items, 0).await {
                    let _ = tx.send(InternalEvent::WorkspaceChoiceMade {
                        detail,
                        workspace_path: ws_path,
                        choice,
                    });
                }
            });
            return;
        }
        self.generate_and_open_solution(&detail);
    }

    fn prompt_random_pick(&self) {
        let ep = self.endpoint();
        let cn = self.is_zh();
        let title = if cn { "随机一题" } else { "Pick One" };
        let placeholder = if cn {
            "选择抽题范围"
        } else {
            "Choose random problem filter"
        };
        let items = if cn {
            vec![
                (
                    "🎲 任意未做题（推荐）".to_string(),
                    Some("从全部未通过的免费题中随机抽取".to_string()),
                ),
                (
                    "🟢 随机简单题".to_string(),
                    Some("未做过的简单难度题目".to_string()),
                ),
                (
                    "🟡 随机中等题".to_string(),
                    Some("未做过的中等难度题目".to_string()),
                ),
                (
                    "🔴 随机困难题".to_string(),
                    Some("未做过的困难难度题目".to_string()),
                ),
                (
                    "🎰 全部随机（含已做）".to_string(),
                    Some("不限状态随机抽一道题".to_string()),
                ),
            ]
        } else {
            vec![
                (
                    "🎲 Random Unsolved (Recommended)".to_string(),
                    Some("Any unsolved free problem".to_string()),
                ),
                (
                    "🟢 Random Easy".to_string(),
                    Some("Unsolved Easy problem".to_string()),
                ),
                (
                    "🟡 Random Medium".to_string(),
                    Some("Unsolved Medium problem".to_string()),
                ),
                (
                    "🔴 Random Hard".to_string(),
                    Some("Unsolved Hard problem".to_string()),
                ),
                (
                    "🎰 Any Problem (Including Solved)".to_string(),
                    Some("Pick randomly regardless of status".to_string()),
                ),
            ]
        };

        let winc = self.winc.clone();
        let tx = self.ev_tx.clone();
        tokio::spawn(async move {
            if let Ok(Some(choice)) = winc.show_pick(title, placeholder, items, 0).await {
                let _ = tx.send(InternalEvent::RandomPickChosen {
                    endpoint: ep,
                    choice,
                });
            }
        });
    }

    fn spawn_pick_random_problem(&mut self, difficulty: Option<Difficulty>, unsolved_only: bool) {
        let ep = self.endpoint();
        let gen = self.endpoint_gen;
        let api = self.api.clone();
        let sess = self.current_session().cloned();
        let exclude = self.current_detail.as_ref().map(|d| d.title_slug.clone());
        let tx = self.ev_tx.clone();
        self.info_banner = Some(if self.is_zh() {
            "正在随机抽题...".to_string()
        } else {
            "Picking a random problem...".to_string()
        });
        self.render_explorer();

        tokio::spawn(async move {
            let res = api
                .fetch_random_question(
                    ep,
                    sess.as_ref(),
                    difficulty,
                    unsolved_only,
                    exclude.as_deref(),
                )
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::RandomProblemLoaded {
                endpoint: ep,
                gen,
                difficulty,
                unsolved_only,
                result: res,
            });
        });
    }

    fn pick_random_cached_slug(
        &self,
        difficulty: Option<Difficulty>,
        unsolved_only: bool,
    ) -> Option<String> {
        let is_premium = self
            .current_session()
            .map(|s| s.is_premium)
            .unwrap_or(false);
        let exclude = self.current_detail.as_ref().map(|d| d.title_slug.as_str());
        let candidates: Vec<&ProblemSummary> = self
            .problems
            .iter()
            .filter(|p| {
                (is_premium || !p.paid_only)
                    && difficulty.map(|d| p.difficulty == d).unwrap_or(true)
                    && (!unsolved_only || p.status != ProblemStatus::Solved)
                    && exclude != Some(p.title_slug.as_str())
            })
            .collect();
        if candidates.is_empty() {
            return None;
        }
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as usize)
            .unwrap_or(1);
        Some(candidates[seed % candidates.len()].title_slug.clone())
    }

    fn generate_and_open_solution(&mut self, detail: &ProblemDetail) {
        self.active_random_slug = None;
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

        self.pending_open_problem = Some((detail.endpoint, detail.frontend_id.clone()));
        self.winc.open_file(&path_str, jump_line, Some(1));
        self.render_problem_panel();
    }

    fn load_problem_from_meta(
        &mut self,
        meta: LcFileMeta,
        then_judge: Option<PendingJudge>,
    ) {
        if meta.endpoint != self.endpoint() {
            let zh = self.is_zh();
            let msg = if zh {
                format!(
                    "当前文件属于 {}，与当前站点 {} 不一致，请先切换站点。",
                    meta.endpoint.display_name_for(true),
                    self.endpoint().display_name_for(true)
                )
            } else {
                format!(
                    "Active file belongs to {}, which differs from current site {}. Please switch endpoint first.",
                    meta.endpoint.display_name_for(false),
                    self.endpoint().display_name_for(false)
                )
            };
            self.report_editor_action_error(then_judge.is_some(), msg);
            return;
        }
        let meta_lang = Some(normalize_lang_slug(&meta.lang));

        if let Some(slug) = meta.slug {
            self.select_problem_by_slug_with_lang(&slug, false, false, then_judge, meta_lang);
            return;
        }
        if let Some(found) = self
            .problems
            .iter()
            .find(|p| p.frontend_id.eq_ignore_ascii_case(&meta.frontend_id))
            .map(|p| p.title_slug.clone())
        {
            self.select_problem_by_slug_with_lang(&found, false, false, then_judge, meta_lang);
            return;
        }

        let api = self.api.clone();
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();
        let ep = meta.endpoint;
        let gen = self.endpoint_gen;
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
                gen,
                frontend_id: fid,
                then_judge,
                preferred_lang: meta_lang,
                result: res,
            });
        });
    }

    fn spawn_judge(&mut self, detail: ProblemDetail, pj: PendingJudge) {
        let zh = self.is_zh();
        let key = (detail.endpoint, detail.title_slug.clone());
        let Some(sess) = self.current_session().cloned() else {
            let msg = if zh {
                "请先登录后再运行测试或提交".to_string()
            } else {
                "Please sign in before running tests or submitting".to_string()
            };
            self.info_banner = Some(msg.clone());
            self.record_panel_judge_error(Some(key), msg);
            self.render_all_open_pages();
            return;
        };

        self.judging = true;
        self.detail_error = None;
        self.cross_judge_notice = None;
        self.judge_seq = self.judge_seq.wrapping_add(1);
        let seq = self.judge_seq;
        self.judge_results.remove(&key);
        self.judge_errors.remove(&key);
        let prob_title = detail.display_title_for(zh).to_string();
        let same_as_panel = self.active_problem_key().as_ref() == Some(&key);
        self.judge_target_meta = Some(JudgeTargetMeta {
            endpoint: detail.endpoint,
            title_slug: detail.title_slug.clone(),
            frontend_id: detail.frontend_id.clone(),
            title: prob_title.clone(),
            is_submit: pj.is_submit,
        });
        self.judge_target = Some(key);
        if same_as_panel {
            self.active_problem_tab = 3; // Tab 3 = Judge Result
        }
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
            .or_else(|| {
                self.prefs
                    .custom_testcases
                    .get(&detail.title_slug)
                    .filter(|s| !s.trim().is_empty())
                    .cloned()
            })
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
            let _ = tx.send(InternalEvent::JudgeFinished { seq, result: res });
        });
    }

    fn cookie_secret_key(endpoint: Endpoint) -> &'static str {
        match endpoint {
            Endpoint::Cn => "cookieCn",
            Endpoint::Com => "cookieCom",
        }
    }

    fn spawn_secret_cookie_check(&self, from_settings_change: bool) {
        let winc = self.winc.clone();
        let tx = self.ev_tx.clone();
        let ep = self.endpoint();
        let secret_key = Self::cookie_secret_key(ep);
        tokio::spawn(async move {
            if let Ok(cookie) = winc.get_secret(secret_key).await {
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
        let gen = self.endpoint_gen;
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();
        tokio::spawn(async move {
            let res = api
                .fetch_daily(ep, sess.as_ref())
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::DailyLoaded {
                endpoint: ep,
                gen,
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
        let gen = self.endpoint_gen;
        let sess = self.current_session().cloned();
        let tx = self.ev_tx.clone();

        tokio::spawn(async move {
            let res = api
                .fetch_problem_list(ep, sess.as_ref(), skip, API_BATCH_SIZE, None, None, None, None)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(InternalEvent::CatalogBatchLoaded {
                endpoint: ep,
                gen,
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
        let gen = self.endpoint_gen;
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
                            gen,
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
                gen,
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
                                offer_cookie_fallback: false,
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
                        offer_cookie_fallback: false,
                    });
                });
            }
            InternalEvent::SessionVerified {
                endpoint,
                result,
                silent,
                offer_cookie_fallback,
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
                            self.reload_expanded_shared_lists();
                            self.reset_account_favorites();
                            self.ensure_account_favorites_loaded();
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
                            self.catalog_error = Some(err.clone());
                            if offer_cookie_fallback {
                                self.prompt_browser_cookie_fallback(endpoint, &err);
                            }
                        }
                        self.update_explorer_badge();
                        self.render_all_open_pages();
                    }
                }
            }
            InternalEvent::BrowserFallbackChosen { endpoint, choice } => {
                if choice == 0 && endpoint == self.endpoint() {
                    self.prompt_manual_cookie_input(endpoint);
                }
            }
            InternalEvent::ActiveEditorSynced {
                seq,
                doc_id,
                only_when_panel_empty,
                result,
            } => {
                if seq != self.editor_sync_seq {
                    return;
                }
                if doc_id.is_some() && self.active_doc_id != doc_id {
                    return;
                }
                let mut triggered_load = false;
                match result {
                    Ok(Some((fetched_doc_id, text))) => {
                        self.active_doc_id = Some(fetched_doc_id);
                        if let Some(meta) = parse_lc_file(&text) {
                            self.active_editor_meta = Some((fetched_doc_id, meta.clone()));
                            let should_load = !only_when_panel_empty
                                || (self.current_detail.is_none() && self.loading_slug.is_none());
                            if self.open_pages.contains(PAGE_PROBLEM) && should_load {
                                triggered_load = self.maybe_sync_panel_to_editor_meta(meta);
                            }
                        } else {
                            self.active_editor_meta = None;
                        }
                    }
                    Ok(None) => {
                        self.active_editor_meta = None;
                    }
                    Err(_) => {}
                }
                if !triggered_load && self.open_pages.contains(PAGE_PROBLEM) {
                    self.render_problem_panel();
                }
            }
            InternalEvent::CatalogBatchLoaded {
                endpoint,
                gen,
                append,
                bucket,
                result,
            } => {
                if gen != self.endpoint_gen || endpoint != self.endpoint() {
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
            InternalEvent::DifficultyCountsLoaded {
                endpoint,
                gen,
                result,
            } => {
                if gen != self.endpoint_gen || endpoint != self.endpoint() {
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
            InternalEvent::SpecialSeriesLoaded {
                endpoint,
                gen,
                result,
            } => {
                if gen != self.endpoint_gen || endpoint != self.endpoint() {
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
                gen,
                diff,
                page,
                result,
            } => {
                if gen != self.endpoint_gen || endpoint != self.endpoint() {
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
            InternalEvent::UserProgressLoaded {
                endpoint,
                gen,
                result,
            } => {
                if gen != self.endpoint_gen || endpoint != self.endpoint() {
                    return;
                }
                if let Ok(up) = result {
                    self.user_progress = Some(up);
                    self.render_explorer();
                }
            }
            InternalEvent::StatusBucketLoaded {
                endpoint,
                gen,
                status,
                page,
                result,
            } => {
                if gen != self.endpoint_gen || endpoint != self.endpoint() {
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
            InternalEvent::TagGroupsLoaded {
                endpoint,
                gen,
                result,
            } => {
                if gen != self.endpoint_gen || endpoint != self.endpoint() {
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
                gen,
                slug,
                page,
                result,
            } => {
                if gen != self.endpoint_gen || endpoint != self.endpoint() {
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
                gen,
                open_picker,
                result,
            } => {
                if gen != self.endpoint_gen || endpoint != self.endpoint() {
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
            InternalEvent::AccountFavoritesLoaded { generation, result } => {
                if generation != self.account_favorites.generation || self.endpoint() != Endpoint::Cn || self.current_session().is_none() {
                    return;
                }
                self.account_favorites.loading = false;
                match result {
                    Ok(catalog) => {
                        let lists = catalog.lists;
                        self.account_favorites.partial = catalog.partial;
                        let expanded_shared: Vec<_> = lists.iter()
                            .filter(|list| self.expanded_nodes.contains(&format!("plan:shared:{}", list.slug)))
                            .map(|list| list.slug.clone()).collect();
                        self.account_favorites.lists = Some(lists);
                        for slug in expanded_shared {
                            self.reveal_account_list(&slug);
                        }
                    }
                    Err(err) => self.account_favorites.error = Some(err),
                }
                self.render_explorer();
            }
            InternalEvent::AccountFavoriteDetailLoaded { generation, slug, result } => {
                if generation != self.account_favorites.generation || self.endpoint() != Endpoint::Cn || self.current_session().is_none() {
                    return;
                }
                self.account_favorites.loading_details.remove(&slug);
                match result {
                    Ok(detail) => { self.account_favorites.details.insert(slug, detail); }
                    Err(err) => self.catalog_error = Some(if self.is_zh() {
                        format!("加载收藏题单失败：{err}")
                    } else {
                        format!("Could not load saved problem list: {err}")
                    }),
                }
                self.render_explorer();
            }
            InternalEvent::StudyPlanDetailLoaded {
                endpoint,
                gen,
                slug,
                add_to_saved,
                result,
            } => {
                if gen != self.endpoint_gen || endpoint != self.endpoint() {
                    return;
                }
                if self.loading_plan.as_deref() == Some(slug.as_str()) {
                    self.loading_plan = None;
                }
                if add_to_saved {
                    if !self.pending_plan_imports.remove(&slug) {
                        return;
                    }
                } else if !self.prefs.plans_for(endpoint).iter().any(|p| p.slug == slug) {
                    return;
                }
                match result {
                    Ok(detail) => {
                        if add_to_saved || detail.slug.starts_with("shared:") {
                            let mut prefs = self.prefs.clone();
                            if update_saved_plan(&mut prefs, endpoint, &detail, add_to_saved) {
                                if save_preferences(&prefs).is_err() {
                                    self.info_banner = None;
                                    self.catalog_error = Some(if self.is_zh() {
                                        "无法保存题单配置，请检查本地文件权限。".to_string()
                                    } else {
                                        "Could not save list preferences. Check local file permissions.".to_string()
                                    });
                                    self.render_explorer();
                                    return;
                                }
                                self.prefs = prefs;
                            }
                        }
                        if add_to_saved {
                            self.info_banner = Some(if self.is_zh() {
                                format!("已添加题单「{}」", detail.name)
                            } else {
                                format!("Added study plan \"{}\"", detail.name)
                            });
                            self.expand_saved_list_group(&detail.slug);
                            self.expanded_nodes.insert(format!("plan:{}", detail.slug));
                            if let Some(shared_slug) = detail.slug.strip_prefix("shared:") {
                                self.reveal_account_list(shared_slug);
                            }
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
                gen,
                slug,
                items,
            } => {
                if gen != self.endpoint_gen || endpoint != self.endpoint() {
                    return;
                }
                if self.loading_plan.as_deref() == Some(slug.as_str()) {
                    self.loading_plan = None;
                }
                if self.prefs.plans_for(endpoint).iter().any(|p| p.slug == slug && p.is_custom) {
                    self.custom_plan_items.insert(slug, items);
                    self.render_explorer();
                }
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
                            "按 Slug 或链接添加题单"
                        } else {
                            "Add Study Plan or Shared List by URL"
                        };
                        let placeholder = if cn {
                            "例如 leetcode-75 或 https://leetcode.cn/problem-list/链接ID/"
                        } else {
                            "e.g. leetcode-75 or https://leetcode.com/problem-list/list-id/"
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
                    3 => self.prompt_remove_saved_plan(true),
                    4 => self.prompt_remove_saved_plan(false),
                    5 => {
                        let mut defaults = default_study_plans(endpoint);
                        defaults.extend(self.prefs.plans_for(endpoint).into_iter()
                            .filter(|entry| entry.is_local()));
                        self.prefs.set_plans_for(endpoint, defaults);
                        self.pending_plan_imports.retain(|slug| slug.starts_with("shared:"));
                        let _ = save_preferences(&self.prefs);
                        self.info_banner = Some(if cn {
                            "已恢复默认官方题单，保留本地题单。".to_string()
                        } else {
                            "Restored default official plans; local lists kept.".to_string()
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
                self.expand_saved_list_group(&summary.slug);
                self.loading_plan = Some(summary.slug.clone());
                self.render_explorer();
                self.spawn_fetch_study_plan_detail(&summary.slug, false);
            }
            InternalEvent::PlanRemoveChosen { endpoint, slug, local } => {
                if endpoint != self.endpoint() {
                    return;
                }
                let mut saved = self.prefs.plans_for(endpoint);
                let Some(index) = saved.iter().position(|p| p.slug == slug && p.is_local() == local) else {
                    return;
                };
                let removed = saved.remove(index);
                let mut prefs = self.prefs.clone();
                prefs.set_plans_for(endpoint, saved);
                if save_preferences(&prefs).is_err() {
                    self.catalog_error = Some(if self.is_zh() {
                        "无法保存题单配置，题单未删除。".to_string()
                    } else {
                        "Could not save list preferences; the list was not removed.".to_string()
                    });
                    self.render_explorer();
                    return;
                }
                self.prefs = prefs;
                self.expanded_nodes.remove(&format!("plan:{slug}"));
                self.expanded_nodes.retain(|id| !id.starts_with(&format!("plan_sg:{slug}:")) && !id.starts_with(&format!("list_range:plan:{slug}:")));
                self.custom_plan_items.remove(&slug);
                self.plan_details.remove(&slug);
                self.pending_plan_imports.remove(&slug);
                if self.loading_plan.as_deref() == Some(&slug) {
                    self.loading_plan = None;
                }
                self.catalog_error = None;
                self.info_banner = Some(match (self.is_zh(), local) {
                    (true, true) => format!("已删除本地题单「{}」，题解文件和账号收藏不受影响。", removed.name),
                    (true, false) => format!("已移除官方题单「{}」", removed.name),
                    (false, true) => format!(r#"Deleted local list "{}"; solutions and account favorites are kept."#, removed.name),
                    (false, false) => format!(r#"Removed official plan "{}""#, removed.name),
                });
                self.render_explorer();
            }
            InternalEvent::PlanSlugSubmitted { endpoint, raw } => {
                if endpoint != self.endpoint() {
                    return;
                }
                let slug = match shared_list_slug(&raw, endpoint) {
                    Ok(Some(slug)) => format!("shared:{slug}"),
                    Ok(None) => normalize_study_plan_slug(&raw),
                    Err(()) => {
                        self.catalog_error = Some(if self.is_zh() {
                            "分享题单链接无效，或与当前力扣站点不符。".to_string()
                        } else {
                            "Invalid shared list URL or it belongs to a different LeetCode site.".to_string()
                        });
                        self.render_explorer();
                        return;
                    }
                };
                if slug.is_empty() {
                    self.catalog_error = Some(if self.is_zh() {
                        "无效的题单 slug 或链接".to_string()
                    } else {
                        "Invalid study plan slug or URL".to_string()
                    });
                    self.render_explorer();
                    return;
                }
                if let Some(shared_slug) = slug.strip_prefix("shared:") {
                    if self.reveal_account_list(shared_slug) {
                        self.catalog_error = None;
                        self.info_banner = Some(if self.is_zh() {
                            "此题单已在「我的题单」中。".to_string()
                        } else {
                            "This list is already in My Problem Lists.".to_string()
                        });
                        self.render_explorer();
                        return;
                    }
                }
                self.expand_saved_list_group(&slug);
                if !self.pending_plan_imports.insert(slug.clone()) {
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
                self.expand_saved_list_group(&slug);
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
                gen,
                bucket_idx,
                loaded_count,
                total,
                batch,
            } => {
                if gen != self.endpoint_gen || endpoint != self.endpoint() {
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
            InternalEvent::SyncAllFinished {
                endpoint,
                gen,
                error,
            } => {
                if gen != self.endpoint_gen || endpoint != self.endpoint() {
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
                gen,
                open_panel,
                result,
            } => {
                if gen != self.endpoint_gen || endpoint != self.endpoint() {
                    return;
                }
                match result {
                    Ok(daily) => {
                        let slug = daily.title_slug.clone();
                        self.daily = Some(daily);
                        if open_panel {
                            self.select_problem_by_slug(&slug, false, true, None);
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
                gen,
                slug,
                then_code,
                open_existing,
                then_judge,
                preferred_lang,
                result,
            } => {
                if gen != self.endpoint_gen || endpoint != self.endpoint() {
                    return;
                }
                self.loading_slug = None;
                match result {
                    Ok(detail) => {
                        self.detail_cache.insert((endpoint, slug), detail.clone());
                        self.activate_problem_detail_with_lang(
                            detail.clone(),
                            then_judge.is_some(),
                            preferred_lang.as_deref(),
                        );
                        if then_code {
                            self.start_coding_solution(detail.clone());
                        } else if open_existing && then_judge.is_none() {
                            self.open_existing_solution_if_present(&detail);
                        }
                        if let Some(pj) = then_judge {
                            self.spawn_judge(detail, pj);
                        }
                    }
                    Err(err) => {
                        if then_judge.is_some() {
                            let msg = if self.is_zh() {
                                format!("加载题目 {slug} 失败，无法判题：{err}")
                            } else {
                                format!("Failed to load problem '{slug}' for judging: {err}")
                            };
                            self.record_panel_judge_error(Some((endpoint, slug)), msg);
                        } else {
                            self.detail_error = Some(err);
                        }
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
                        self.sol_code_tabs.clear();
                        self.sol_code_lang = None;
                        self.sol_carousel_idx.clear();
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
                gen,
                frontend_id,
                then_judge,
                preferred_lang,
                result,
            } => {
                if gen != self.endpoint_gen || endpoint != self.endpoint() {
                    return;
                }
                self.loading_slug = None;
                match result {
                    Ok(Some(slug)) => {
                        self.select_problem_by_slug_with_lang(
                            &slug,
                            false,
                            false,
                            then_judge,
                            preferred_lang,
                        );
                    }
                    Ok(None) => {
                        let msg = if self.is_zh() {
                            format!("未在力扣找到题号 #{frontend_id} 对应的题目")
                        } else {
                            format!("Problem #{frontend_id} not found on LeetCode")
                        };
                        let same_as_panel = self
                            .current_detail
                            .as_ref()
                            .map(|d| {
                                d.endpoint == endpoint
                                    && d.frontend_id.eq_ignore_ascii_case(&frontend_id)
                            })
                            .unwrap_or(false);
                        if then_judge.is_some() && same_as_panel {
                            self.record_panel_judge_error(None, msg);
                        } else {
                            self.detail_error = Some(msg);
                        }
                        self.render_problem_panel();
                    }
                    Err(err) => {
                        let msg = if then_judge.is_some() {
                            if self.is_zh() {
                                format!("加载题目 #{frontend_id} 失败，无法判题：{err}")
                            } else {
                                format!("Failed to load problem #{frontend_id} for judging: {err}")
                            }
                        } else {
                            err
                        };
                        let same_as_panel = self
                            .current_detail
                            .as_ref()
                            .map(|d| {
                                d.endpoint == endpoint
                                    && d.frontend_id.eq_ignore_ascii_case(&frontend_id)
                            })
                            .unwrap_or(false);
                        if then_judge.is_some() && same_as_panel {
                            self.record_panel_judge_error(None, msg);
                        } else {
                            self.detail_error = Some(msg);
                        }
                        self.render_problem_panel();
                    }
                }
            }
            InternalEvent::QuickSearchChosen { slug, open_code } => {
                self.request_show_problem_panel(false);
                self.select_problem_by_slug(&slug, open_code, !open_code, None);
            }
            InternalEvent::EditorFetchedForAction {
                action,
                editor_text,
            } => {
                let zh = self.is_zh();
                let is_judge_action = matches!(
                    action,
                    EditorActionKind::Test { .. } | EditorActionKind::Submit
                );
                let text = match editor_text {
                    Ok(Some(t)) => t,
                    Ok(None) => {
                        let msg = if zh {
                            "当前没有打开的力扣代码文件".to_string()
                        } else {
                            "No active LeetCode solution file is open".to_string()
                        };
                        self.report_editor_action_error(is_judge_action, msg);
                        return;
                    }
                    Err(err) => {
                        let msg = if zh {
                            format!("读取当前编辑器失败：{err}")
                        } else {
                            format!("Failed to read active editor: {err}")
                        };
                        self.report_editor_action_error(is_judge_action, msg);
                        return;
                    }
                };
                let Some(meta) = parse_lc_file(&text) else {
                    let msg = if zh {
                        "当前文件缺少 @lc 标记（如 @lc app=leetcode.cn id=1 lang=cpp）".to_string()
                    } else {
                        "Missing @lc header in current file (e.g. @lc app=leetcode id=1 lang=cpp)"
                            .to_string()
                    };
                    self.report_editor_action_error(is_judge_action, msg);
                    return;
                };

                match action {
                    EditorActionKind::Preview => {
                        self.active_problem_tab = 0;
                        self.load_problem_from_meta(meta, None);
                    }
                    EditorActionKind::Test {
                        panel_input,
                        require_matching_editor,
                    } => {
                        let custom_input = match panel_input {
                            Some(panel) if meta_matches_panel_input(&meta, &panel) => {
                                Some(panel.input)
                            }
                            Some(panel) if require_matching_editor => {
                                let msg = if zh {
                                    format!(
                                        "当前活动编辑器为题目 #{}，与右侧自定义用例所属题目 #{} 不一致，请先切换到 #{} 的代码文件。",
                                        meta.frontend_id, panel.frontend_id, panel.frontend_id
                                    )
                                } else {
                                    format!(
                                        "Active editor is problem #{}, which does not match panel testcase problem #{}. Switch to problem #{} first.",
                                        meta.frontend_id, panel.frontend_id, panel.frontend_id
                                    )
                                };
                                self.report_editor_action_error(true, msg);
                                return;
                            }
                            _ => None,
                        };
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
            InternalEvent::JudgeFinished { seq, result } => {
                if seq != self.judge_seq {
                    return;
                }
                self.judging = false;
                self.judge_status_text = None;
                let target = self.judge_target.take();
                let target_meta = self.judge_target_meta.take();
                match result {
                    Ok(res) => {
                        let ep = target
                            .as_ref()
                            .map(|(e, _)| *e)
                            .unwrap_or_else(|| self.endpoint());
                        let accepted = res.is_accepted();
                        if res.is_submit {
                            if accepted && ep == self.endpoint() {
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
                            if ep == self.endpoint() {
                                self.status_pages.clear();
                                self.spawn_fetch_user_progress();
                            }
                        }

                        let key = (ep, res.problem_slug.clone());
                        let is_same_panel = self.active_problem_key().as_ref() == Some(&key);
                        let zh = self.is_zh();
                        let summary = if accepted {
                            if zh {
                                format!("通过 ({})", res.status_msg)
                            } else {
                                res.status_msg.clone()
                            }
                        } else if zh {
                            format!("未通过 ({})", res.status_msg)
                        } else {
                            format!("Failed ({})", res.status_msg)
                        };
                        let (fid, title) = target_meta
                            .as_ref()
                            .map(|m| (m.frontend_id.clone(), m.title.clone()))
                            .unwrap_or_else(|| (res.problem_id.clone(), res.problem_title.clone()));
                        let is_submit = res.is_submit;
                        let slug = res.problem_slug.clone();

                        self.judge_errors.remove(&key);
                        self.judge_results.insert(key, res);

                        if is_same_panel {
                            self.cross_judge_notice = None;
                            self.detail_error = None;
                            self.active_problem_tab = 3; // Tab 3 = Judge Result
                        } else if ep == self.endpoint() {
                            // Never switch another problem's panel to Tab 3 (which would show
                            // that other problem's old Accepted result as if it were this result).
                            self.cross_judge_notice = Some(CrossProblemJudgeNotice {
                                endpoint: ep,
                                title_slug: slug,
                                frontend_id: fid,
                                title,
                                is_submit,
                                accepted,
                                is_error: false,
                                summary,
                            });
                        }
                    }
                    Err(err) => {
                        let msg = if self.is_zh() {
                            format!("判题失败：{err}")
                        } else {
                            format!("Judge failed: {err}")
                        };
                        self.record_panel_judge_error_with_meta(target, target_meta, msg);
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
            InternalEvent::WorkspaceChoiceMade {
                detail,
                workspace_path,
                choice,
            } => match choice {
                0 => {
                    self.prefs.default_dir_confirmed = true;
                    if !cfg!(test) {
                        let _ = save_preferences(&self.prefs);
                    }
                    self.info_banner = None;
                    self.generate_and_open_solution(&detail);
                }
                1 => {
                    if let Err(e) = mark_workspace_as_leetcode_dir(&workspace_path) {
                        self.catalog_error = Some(if self.is_zh() {
                            format!("初始化当前刷题目录失败: {e}")
                        } else {
                            format!("Failed to initialize workspace folder: {e}")
                        });
                        self.render_explorer();
                    } else {
                        self.info_banner = None;
                        self.generate_and_open_solution(&detail);
                    }
                }
                _ => {
                    self.info_banner = Some(if self.is_zh() {
                        "请前往「设置 → 插件 → LeetCode 力扣 → 刷题工作目录」选择自定义目录后再开始答题。".to_string()
                    } else {
                        "Configure Workspace Folder under Settings → Plugins → LeetCode, then click Code Now again.".to_string()
                    });
                    self.render_explorer();
                }
            },
            InternalEvent::RandomPickChosen { endpoint, choice } => {
                if endpoint != self.endpoint() {
                    return;
                }
                let (diff, unsolved_only) = match choice {
                    0 => (None, true),
                    1 => (Some(Difficulty::Easy), true),
                    2 => (Some(Difficulty::Medium), true),
                    3 => (Some(Difficulty::Hard), true),
                    _ => (None, false),
                };
                self.last_random_filter = (diff, unsolved_only);
                self.spawn_pick_random_problem(diff, unsolved_only);
            }
            InternalEvent::RandomProblemLoaded {
                endpoint,
                gen,
                difficulty,
                unsolved_only,
                result,
            } => {
                if gen != self.endpoint_gen || endpoint != self.endpoint() {
                    return;
                }
                self.info_banner = None;
                let current_slug = self
                    .current_detail
                    .as_ref()
                    .map(|d| d.title_slug.as_str());
                let picked = match result {
                    Ok(slug)
                        if !slug.trim().is_empty() && current_slug != Some(slug.as_str()) =>
                    {
                        Some(slug)
                    }
                    Ok(slug) if !slug.trim().is_empty() => self
                        .pick_random_cached_slug(difficulty, unsolved_only)
                        .or(Some(slug)),
                    _ => self.pick_random_cached_slug(difficulty, unsolved_only),
                };
                if let Some(slug) = picked {
                    self.pending_random_slug = Some(slug.clone());
                    self.request_show_problem_panel(false);
                    self.select_problem_by_slug(&slug, false, true, None);
                } else {
                    self.catalog_error = Some(if self.is_zh() {
                        "未能抽到符合条件的题目，请稍后重试或放宽筛选条件。".to_string()
                    } else {
                        "No matching random problem found; try again or broaden the filter.".to_string()
                    });
                    self.render_explorer();
                }
            }
        }
    }

    fn step_solution_carousel(&mut self, carousel_idx: usize, delta: isize) {
        let Some(art) = &self.active_solution else {
            return;
        };
        let Some(total) = solution_carousel_len(&art.content, carousel_idx) else {
            return;
        };
        if total == 0 {
            return;
        }
        let cur = self.sol_carousel_idx.get(&carousel_idx).copied().unwrap_or(0);
        let next = (cur as isize + delta).clamp(0, (total - 1) as isize) as usize;
        if next != cur {
            self.sol_carousel_idx.insert(carousel_idx, next);
            self.render_problem_panel();
        }
    }

    fn active_editor_same_site_meta(&self) -> Option<LcFileMeta> {
        if let Some((meta_doc_id, meta)) = &self.active_editor_meta {
            if self.active_doc_id.is_none() || self.active_doc_id == Some(*meta_doc_id) {
                return (meta.endpoint == self.endpoint()).then_some(meta.clone());
            }
        }
        let doc_id = self.active_doc_id?;
        let meta = self.tracked_docs.get(&doc_id)?.lc_meta.clone()?;
        (meta.endpoint == self.endpoint()).then_some(meta)
    }

    fn active_editor_other_problem_id(&self) -> Option<String> {
        if let (Some((p_ep, p_fid)), Some(cur)) =
            (&self.pending_open_problem, &self.current_detail)
        {
            if *p_ep == cur.endpoint
                && p_fid.trim().eq_ignore_ascii_case(cur.frontend_id.trim())
            {
                return None;
            }
        }
        let meta = self.active_editor_same_site_meta()?;
        let same_as_panel = self
            .current_detail
            .as_ref()
            .map(|d| {
                d.endpoint == meta.endpoint
                    && d.frontend_id
                        .trim()
                        .eq_ignore_ascii_case(meta.frontend_id.trim())
            })
            .unwrap_or(false);
        if same_as_panel {
            None
        } else {
            Some(meta.frontend_id)
        }
    }

    fn active_problem_key(&self) -> Option<(Endpoint, String)> {
        self.current_detail
            .as_ref()
            .map(|d| (d.endpoint, d.title_slug.clone()))
    }

    fn record_panel_judge_error(&mut self, target: Option<(Endpoint, String)>, msg: String) {
        self.record_panel_judge_error_with_meta(target, None, msg);
    }

    fn record_panel_judge_error_with_meta(
        &mut self,
        target: Option<(Endpoint, String)>,
        target_meta: Option<JudgeTargetMeta>,
        msg: String,
    ) {
        let active_key = self.active_problem_key();
        if let Some(key) = target {
            self.judge_results.remove(&key);
            self.judge_errors.insert(key.clone(), msg.clone());
            if active_key.as_ref() == Some(&key) {
                self.cross_judge_notice = None;
                self.detail_error = None;
                self.active_problem_tab = 3;
            } else if self.current_detail.is_some() {
                // Target problem B failed while the panel is displaying problem A:
                // NEVER switch A's panel to Tab 3 (which may still show A's Accepted).
                if let Some(meta) = target_meta {
                    if meta.endpoint == self.endpoint() {
                        self.cross_judge_notice = Some(CrossProblemJudgeNotice {
                            endpoint: meta.endpoint,
                            title_slug: meta.title_slug,
                            frontend_id: meta.frontend_id,
                            title: meta.title,
                            is_submit: meta.is_submit,
                            accepted: false,
                            is_error: true,
                            summary: msg,
                        });
                    }
                } else if key.0 == self.endpoint() {
                    self.detail_error = Some(msg);
                }
            } else if key.0 == self.endpoint() {
                self.detail_error = Some(msg);
            }
        } else if let Some(key) = active_key {
            self.judge_results.remove(&key);
            self.judge_errors.insert(key, msg);
            self.cross_judge_notice = None;
            self.detail_error = None;
            self.active_problem_tab = 3;
        } else {
            self.detail_error = Some(msg);
        }
    }

    fn report_editor_action_error(&mut self, is_judge_action: bool, msg: String) {
        if is_judge_action && self.current_detail.is_some() {
            self.record_panel_judge_error(None, msg);
        } else {
            self.detail_error = Some(msg);
        }
        self.render_problem_panel();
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
            account_favorites: &self.account_favorites,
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

        let key = self.active_problem_key();
        let last_result = key.as_ref().and_then(|k| self.judge_results.get(k));
        let judge_error = key
            .as_ref()
            .and_then(|k| self.judge_errors.get(k))
            .map(|s| s.as_str());

        let active_editor_fid = self.active_editor_other_problem_id();
        let is_random_picked = self
            .current_detail
            .as_ref()
            .map(|d| self.active_random_slug.as_deref() == Some(d.title_slug.as_str()))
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
            judge_error,
            last_result,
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
            sol_code_tabs: &self.sol_code_tabs,
            sol_code_lang: self.sol_code_lang.as_deref(),
            sol_carousel_idx: &self.sol_carousel_idx,
            is_random_picked,
            active_editor_problem_id: active_editor_fid.as_deref(),
            cross_judge_notice: self.cross_judge_notice.as_ref(),
            image_keys: &self.image_keys,
            copied_tag: self.copied_tag.as_deref(),
        };
        let nodes = build_problem_panel_nodes(&ctx);
        self.winc.render_page(PAGE_PROBLEM, None, true, nodes);
    }
}

fn solution_carousel_len(raw: &str, carousel_idx: usize) -> Option<usize> {
    let mut cur = 0usize;
    for seg in parse_solution_segments(raw) {
        if let SolutionSegment::ImageCarousel(slides) = seg {
            if cur == carousel_idx {
                return Some(slides.len());
            }
            cur += 1;
        }
    }
    None
}

fn solution_code_tab_lang(raw: &str, group_idx: usize, tab_idx: usize) -> Option<String> {
    let mut cur = 0usize;
    for seg in parse_solution_segments(raw) {
        if let SolutionSegment::CodeTabs(tabs) = seg {
            if cur == group_idx {
                return tabs.get(tab_idx).map(|t| t.lang.clone());
            }
            cur += 1;
        }
    }
    None
}

fn meta_matches_panel_input(meta: &LcFileMeta, panel: &PanelTestInput) -> bool {
    if meta.endpoint != panel.endpoint {
        return false;
    }
    if let Some(slug) = meta.slug.as_deref() {
        if slug.eq_ignore_ascii_case(&panel.slug) {
            return true;
        }
    }
    meta.frontend_id
        .trim()
        .eq_ignore_ascii_case(panel.frontend_id.trim())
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
    set.insert("group:official_plans".to_string());
    set.insert("group:account_favorites".to_string());
    set.insert("group:local_plans".to_string());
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

/// Adds a newly loaded plan, or updates the title of an existing shared list.
fn update_saved_plan(
    prefs: &mut UserPreferencesCache,
    endpoint: Endpoint,
    detail: &StudyPlanDetail,
    add_to_saved: bool,
) -> bool {
    let mut saved = prefs.plans_for(endpoint);
    if let Some(entry) = saved.iter_mut().find(|p| p.slug == detail.slug) {
        if !detail.slug.starts_with("shared:") || entry.name == detail.name {
            return false;
        }
        entry.name = detail.name.clone();
    } else if add_to_saved {
        saved.push(SavedPlanEntry {
            slug: detail.slug.clone(),
            name: detail.name.clone(),
            is_custom: false,
            problem_ids: Vec::new(),
        });
    } else {
        return false;
    }
    prefs.set_plans_for(endpoint, saved);
    true
}

/// A shared problem-list URL is distinct from an official study plan slug.
fn shared_list_slug(raw: &str, endpoint: Endpoint) -> std::result::Result<Option<String>, ()> {
    let raw = raw.trim();
    if !raw.contains("/problem-list") {
        return Ok(None);
    }
    let url = reqwest::Url::parse(raw).map_err(|_| ())?;
    if !url.path().starts_with("/problem-list") {
        return Ok(None);
    }
    let expected_host = match endpoint {
        Endpoint::Cn => "leetcode.cn",
        Endpoint::Com => "leetcode.com",
    };
    let www_host = format!("www.{expected_host}");
    // Check the original authority too: URL parsing normalizes the default
    // HTTPS port away, but shared-list links must not include explicit ports.
    let authority = raw.split_once("://").ok_or(())?.1.split(['/', '?', '#']).next().ok_or(())?;
    if url.scheme() != "https"
        || !matches!(url.host_str(), Some(host) if host == expected_host || host == www_host)
        || !(authority.eq_ignore_ascii_case(expected_host) || authority.eq_ignore_ascii_case(&www_host))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return Err(());
    }
    let slug = url
        .path()
        .strip_prefix("/problem-list/")
        .ok_or(())?
        .trim_end_matches('/');
    if slug.is_empty()
        || !slug
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(());
    }
    Ok(Some(slug.to_owned()))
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

#[cfg(test)]
mod tests {
    use crate::models::AccountFavorite;
    use super::*;
    #[test]
    fn shared_list_link_is_parsed_without_changing_case_or_site() {
        assert_eq!(shared_list_slug("https://leetcode.cn/problem-list/AbC123/?foo=bar", Endpoint::Cn).unwrap(), Some("AbC123".to_owned()));
        assert_eq!(shared_list_slug("https://leetcode.com/problem-list/my-list/", Endpoint::Com).unwrap(), Some("my-list".to_owned()));
        assert_eq!(shared_list_slug("https://www.leetcode.cn/problem-list/AbC123/", Endpoint::Cn).unwrap(), Some("AbC123".to_owned()));
        assert_eq!(shared_list_slug("https://www.leetcode.com/problem-list/my-list/", Endpoint::Com).unwrap(), Some("my-list".to_owned()));
        for raw in ["http://www.leetcode.cn/problem-list/abc/", "https://www.leetcode.com/problem-list/abc/", "https://www.leetcode.cn:443/problem-list/abc/", "https://www.leetcode.cn:444/problem-list/abc/", "https://user@www.leetcode.cn/problem-list/abc/", "https://www.leetcode.cn.example.com/problem-list/abc/"] {
            assert!(shared_list_slug(raw, Endpoint::Cn).is_err());
        }
        assert_eq!(shared_list_slug("leetcode-75", Endpoint::Cn).unwrap(), None);
        assert_eq!(shared_list_slug("https://leetcode.cn/studyplan/top-100-liked/", Endpoint::Cn).unwrap(), None);
        assert!(shared_list_slug("https://leetcode.com/problem-list/AbC123/", Endpoint::Cn).is_err());
        assert!(shared_list_slug("https://example.com/problem-list/AbC123/", Endpoint::Cn).is_err());
        assert!(shared_list_slug("https://leetcode.cn/problem-list/", Endpoint::Cn).is_err());
        assert!(shared_list_slug("https://leetcode.cn/problem-list/AbC123/extra", Endpoint::Cn).is_err());
    }


    #[test]
    fn shared_list_saved_preferences_round_trip_and_site_isolation() {
        let mut prefs = UserPreferencesCache::default();
        let mut detail = StudyPlanDetail {
            slug: "shared:AbC123".into(),
            name: "Graph practice".into(),
            question_num: 1,
            premium_only: false,
            sub_groups: Vec::new(),
        };
        assert!(update_saved_plan(&mut prefs, Endpoint::Cn, &detail, true));
        assert!(!update_saved_plan(&mut prefs, Endpoint::Cn, &detail, true));
        let json = serde_json::to_string(&prefs).unwrap();
        let mut restored: UserPreferencesCache = serde_json::from_str(&json).unwrap();
        let saved = restored.plans_for(Endpoint::Cn);
        let entry = saved.iter().find(|p| p.slug == detail.slug).unwrap();
        assert_eq!(entry.name, "Graph practice");
        assert!(!entry.is_custom);
        assert!(entry.problem_ids.is_empty());
        assert!(!restored
            .plans_for(Endpoint::Com)
            .iter()
            .any(|p| p.slug == detail.slug));

        detail.name = "Updated graph practice".into();
        assert!(update_saved_plan(
            &mut restored,
            Endpoint::Cn,
            &detail,
            false
        ));
        assert_eq!(
            restored
                .plans_for(Endpoint::Cn)
                .iter()
                .find(|p| p.slug == detail.slug)
                .unwrap()
                .name,
            detail.name
        );

        let mut saved = restored.plans_for(Endpoint::Cn);
        saved.retain(|p| p.slug != detail.slug);
        restored.set_plans_for(Endpoint::Cn, saved);
        assert!(!update_saved_plan(
            &mut restored,
            Endpoint::Cn,
            &detail,
            false
        ));
        assert!(!restored
            .plans_for(Endpoint::Cn)
            .iter()
            .any(|p| p.slug == detail.slug));
    }

    #[test]
    fn panel_test_input_only_matches_same_problem_and_endpoint() {
        let panel = PanelTestInput {
            endpoint: Endpoint::Cn,
            frontend_id: "1".to_string(),
            slug: "two-sum".to_string(),
            input: "[2,7,11,15]\n9".to_string(),
        };

        let same_by_id = LcFileMeta {
            endpoint: Endpoint::Cn,
            frontend_id: "1".to_string(),
            slug: None,
            lang: "cpp".to_string(),
            code_start_line: Some(5),
        };
        assert!(meta_matches_panel_input(&same_by_id, &panel));

        let same_by_slug = LcFileMeta {
            endpoint: Endpoint::Cn,
            frontend_id: "1".to_string(),
            slug: Some("two-sum".to_string()),
            lang: "python3".to_string(),
            code_start_line: Some(5),
        };
        assert!(meta_matches_panel_input(&same_by_slug, &panel));

        let other_problem = LcFileMeta {
            endpoint: Endpoint::Cn,
            frontend_id: "49".to_string(),
            slug: Some("group-anagrams".to_string()),
            lang: "cpp".to_string(),
            code_start_line: Some(5),
        };
        assert!(!meta_matches_panel_input(&other_problem, &panel));

        let other_site = LcFileMeta {
            endpoint: Endpoint::Com,
            frontend_id: "1".to_string(),
            slug: Some("two-sum".to_string()),
            lang: "cpp".to_string(),
            code_start_line: Some(5),
        };
        assert!(!meta_matches_panel_input(&other_site, &panel));
    }

    #[tokio::test]
    async fn initialize_is_read_only_and_does_not_pollute_other_projects() {
        let (client, _rx) = WincClient::new_test();
        let mut app = App::new(client).unwrap();
        let ws = std::env::temp_dir().join(format!("winc_lc_init_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&ws);
        fs::create_dir_all(&ws).unwrap();

        app.handle_winc_message(IncomingMessage {
            id: None,
            method: "winc/initialize".to_string(),
            params: serde_json::json!({
                "workspace": { "path": ws.to_string_lossy() },
                "settings": { "endpoint": "leetcode-cn", "lspFriendly": true }
            }),
        });

        assert!(!app.plugin_activated);
        assert!(!app.loading_catalog);
        assert!(!ws.join("leetcode").exists());
        assert!(!ws.join(".clangd").exists());
        assert!(!ws.join(".winc-leetcode").exists());

        // Opening an @lc Python file in an unrelated project with pyproject.toml must write nothing
        let other_proj = ws.join("other_py_app");
        fs::create_dir_all(&other_proj).unwrap();
        fs::write(other_proj.join("pyproject.toml"), "[tool.ruff]\n").unwrap();
        let py_file = other_proj.join("1.two-sum.py");
        app.handle_winc_message(IncomingMessage {
            id: None,
            method: "winc/documentOpened".to_string(),
            params: serde_json::json!({
                "document": 1,
                "path": py_file.to_string_lossy(),
                "text": "# @lc app=leetcode.cn id=1 lang=python3\nclass Solution:\n    pass\n"
            }),
        });
        assert!(!other_proj.join("pyrightconfig.json").exists());
        assert!(!other_proj.join("ruff.toml").exists());
        assert!(!other_proj.join(".winc-lc").exists());

        let _ = fs::remove_dir_all(&ws);
    }

    #[tokio::test]
    async fn account_catalog_renders_and_discards_stale_replies() {
        let (client, mut rx) = WincClient::new_test();
        let mut app = App::new(client).unwrap();
        app.settings.endpoint = Endpoint::Cn;
        app.sessions.set(UserSession {
            endpoint: Endpoint::Cn, username: "test".to_owned(),
            is_premium: false, cookie_header: String::new(), csrf_token: String::new(),
        });
        let generation = app.account_favorites.generation;
        app.account_favorites.loading = true;
        let favorite = AccountFavorite {
            slug: "list123".to_owned(), name: "Fixture favorite".to_owned(),
            question_num: 12, collected: true,
        };
        app.handle_internal_event(InternalEvent::AccountFavoritesLoaded {
            generation, result: Ok(AccountFavoriteCatalog { lists: vec![favorite.clone()], partial: true }),
        });
        assert!(!app.account_favorites.loading);
        assert!(app.account_favorites.partial);
        let mut renders = Vec::new();
        while let Ok(message) = rx.try_recv() { renders.push(message); }
        assert!(renders.iter().any(|m| m.contains("account_plan:list123") && m.contains("Fixture favorite")));
        assert!(renders.iter().any(|m| m.contains("Partial") || m.contains("部分同步")));
        assert!(!app.prefs.plans_for(Endpoint::Cn).iter().any(|p| p.slug == "list123"));

        // Refresh/sign-out/site switch invalidate earlier responses even for the same endpoint.
        app.expanded_nodes.insert("account_plan:list123".to_owned());
        app.reset_account_favorites();
        assert!(!app.expanded_nodes.contains("account_plan:list123"));
        assert!(app.account_favorites.lists.is_none());
        app.handle_internal_event(InternalEvent::AccountFavoritesLoaded {
            generation, result: Ok(AccountFavoriteCatalog { lists: vec![favorite], partial: false }),
        });
        assert!(app.account_favorites.lists.is_none());
    }

    #[tokio::test]
    async fn unified_plan_tree_groups_sources_and_hides_only_matching_shared_lists() {
        fn find<'a>(value: &'a Value, id: &str) -> Option<&'a Value> {
            if value.get("id").and_then(Value::as_str) == Some(id) {
                return Some(value);
            }
            match value {
                Value::Array(items) => items.iter().find_map(|item| find(item, id)),
                Value::Object(fields) => fields.values().find_map(|item| find(item, id)),
                _ => None,
            }
        }
        let (client, mut rx) = WincClient::new_test();
        let mut app = App::new(client).unwrap();
        app.prefs = UserPreferencesCache::default();
        app.settings.endpoint = Endpoint::Cn;
        app.sessions = StoredSessions::default();
        app.sessions.set(UserSession {
            endpoint: Endpoint::Cn, username: "test".into(), is_premium: false,
            cookie_header: String::new(), csrf_token: String::new(),
        });
        let mut saved = app.prefs.plans_for(Endpoint::Cn);
        for (slug, name, custom) in [
            ("shared:matching", "Local copy", false),
            ("shared:other", "Other shared", false),
            ("custom:matching", "Custom", true),
            ("shared:Matching", "Case-sensitive different list", false),
        ] {
            saved.push(SavedPlanEntry { slug: slug.into(), name: name.into(), is_custom: custom,
                problem_ids: if custom { vec!["1".into()] } else { Vec::new() } });
        }
        app.prefs.set_plans_for(Endpoint::Cn, saved);
        app.account_favorites.lists = Some(vec![AccountFavorite { slug: "matching".into(),
            name: "Account copy".into(), question_num: 0, collected: true }]);
        app.render_explorer();
        let msg: Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
        let root = find(&msg, "group:plans").unwrap();
        let official = find(root, "group:official_plans").unwrap();
        let account = find(root, "group:account_favorites").unwrap();
        let local = find(root, "group:local_plans").unwrap();
        assert!(find(official, "plan:top-100-liked").is_some());
        assert!(find(account, "account_plan:matching").is_some());
        assert!(find(local, "plan:shared:matching").is_none());
        assert!(find(local, "plan:shared:other").is_some());
        assert!(find(local, "plan:shared:Matching").is_some());
        assert!(find(local, "plan:custom:matching").is_some());
        assert!(find(root, "action:manage_plans").is_some());
        assert!(app.prefs.plans_for(Endpoint::Cn).iter().any(|p| p.slug == "shared:matching"));

        let saved_count = app.prefs.plans_for(Endpoint::Cn).len();
        app.handle_internal_event(InternalEvent::PlanSlugSubmitted {
            endpoint: Endpoint::Cn,
            raw: "https://leetcode.cn/problem-list/matching/".into(),
        });
        assert!(app.expanded_nodes.contains("account_plan:matching"));
        assert!(app.loading_plan.is_none());
        assert_eq!(app.prefs.plans_for(Endpoint::Cn).len(), saved_count);
        while rx.try_recv().is_ok() {}
        app.reset_account_favorites();
        app.sessions = StoredSessions::default();
        app.render_explorer();
        let msg: Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
        let local = find(&msg, "group:local_plans").unwrap();
        assert!(find(local, "plan:shared:matching").is_some());
        assert!(find(&msg, "account_plan:matching").is_none());
        assert_eq!(find(&msg, "group:account_favorites").unwrap()["expanded"], false);
        app.prefs = UserPreferencesCache::default();
        app.render_explorer();
        let msg: Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
        assert_eq!(find(&msg, "group:local_plans").unwrap()["expanded"], false);
    }

    #[tokio::test]
    async fn removed_list_ignores_stale_results_and_wrong_category() {
        let (client, _rx) = WincClient::new_test();
        let mut app = App::new(client).unwrap();
        app.prefs = UserPreferencesCache::default();
        app.settings.endpoint = Endpoint::Cn;
        let gen = app.endpoint_gen;
        // A stale event for an official list cannot be used by the local deletion picker.
        app.handle_internal_event(InternalEvent::PlanRemoveChosen {
            endpoint: Endpoint::Cn, slug: "top-100-liked".into(), local: true,
        });
        assert!(app.prefs.plans_for(Endpoint::Cn).iter().any(|p| p.slug == "top-100-liked"));
        // Neither a load nor an import reply may resurrect a removed local list.
        let slug = "shared:removed".to_owned();
        for add_to_saved in [false, true] {
            app.handle_internal_event(InternalEvent::StudyPlanDetailLoaded {
                endpoint: Endpoint::Cn, gen, slug: slug.clone(), add_to_saved,
                result: Ok(StudyPlanDetail { slug: slug.clone(), name: "Removed".into(),
                    question_num: 0, premium_only: false, sub_groups: Vec::new() }),
            });
            assert!(!app.plan_details.contains_key(&slug));
            assert!(!app.prefs.plans_for(Endpoint::Cn).iter().any(|p| p.slug == slug));
        }
        app.handle_internal_event(InternalEvent::CustomPlanResolved {
            endpoint: Endpoint::Cn, gen, slug: "custom:removed".into(), items: Vec::new(),
        });
        assert!(!app.custom_plan_items.contains_key("custom:removed"));
    }

    #[tokio::test]
    async fn endpoint_switch_resets_loading_catalog_and_ignores_stale_reply() {
        let (client, _rx) = WincClient::new_test();
        let mut app = App::new(client).unwrap();
        app.settings.endpoint = Endpoint::Cn;
        app.loading_catalog = true;
        let old_gen = app.endpoint_gen;

        // Switch site while CN catalog load is still in flight
        app.settings.endpoint = Endpoint::Com;
        app.reset_endpoint_state();
        assert!(!app.loading_catalog);
        assert_ne!(app.endpoint_gen, old_gen);

        // Start a new COM fetch; late CN reply must be ignored without clearing COM's loading flag
        app.loading_catalog = true;
        app.handle_internal_event(InternalEvent::CatalogBatchLoaded {
            endpoint: Endpoint::Cn,
            gen: old_gen,
            append: false,
            bucket: Some(0),
            result: Ok((100, Vec::new())),
        });
        assert!(app.loading_catalog);

        // Matching COM reply clears loading_catalog cleanly
        app.handle_internal_event(InternalEvent::CatalogBatchLoaded {
            endpoint: Endpoint::Com,
            gen: app.endpoint_gen,
            append: false,
            bucket: Some(0),
            result: Ok((0, Vec::new())),
        });
        assert!(!app.loading_catalog);
    }

    #[tokio::test]
    async fn failed_judge_clears_previous_accepted_result_and_sets_panel_error() {
        let (client, _rx) = WincClient::new_test();
        let mut app = App::new(client).unwrap();
        let key = (Endpoint::Cn, "two-sum".to_string());
        app.current_detail = Some(ProblemDetail {
            question_id: "1".into(),
            frontend_id: "1".into(),
            title: "Two Sum".into(),
            translated_title: Some("两数之和".into()),
            title_slug: "two-sum".into(),
            difficulty: Difficulty::Easy,
            content: None,
            translated_content: None,
            sample_test_case: String::new(),
            example_testcases: String::new(),
            code_snippets: vec![],
            hints: vec![],
            topic_tags: vec![],
            likes: 0,
            dislikes: 0,
            ac_rate_text: "50.0%".into(),
            total_accepted: String::new(),
            total_submission: String::new(),
            endpoint: Endpoint::Cn,
        });
        app.judge_results.insert(
            key.clone(),
            JudgeResult {
                is_submit: true,
                problem_id: "1".to_string(),
                problem_slug: "two-sum".to_string(),
                problem_title: "Two Sum".to_string(),
                lang: "cpp".to_string(),
                state: "SUCCESS".to_string(),
                status_code: 10,
                status_msg: "Accepted".to_string(),
                run_success: true,
                correct_answer: Some(true),
                status_runtime: "0 ms".to_string(),
                runtime_percentile: Some(100.0),
                status_memory: "10 MB".to_string(),
                memory_percentile: Some(90.0),
                total_correct: Some(10),
                total_testcases: Some(10),
                compile_error: None,
                full_compile_error: None,
                runtime_error: None,
                full_runtime_error: None,
                last_testcase: None,
                input_formatted: None,
                code_output: Vec::new(),
                expected_output: Vec::new(),
                std_output: Vec::new(),
                submission_id: Some("123".to_string()),
                timestamp: "12:00:00".to_string(),
            },
        );
        app.judging = true;
        app.judge_seq = 7;
        app.judge_target = Some(key.clone());

        app.handle_internal_event(InternalEvent::JudgeFinished {
            seq: 7,
            result: Err("network timeout".to_string()),
        });

        assert!(!app.judging);
        assert!(!app.judge_results.contains_key(&key));
        assert_eq!(app.active_problem_tab, 3);
        assert!(app
            .judge_errors
            .get(&key)
            .map(String::as_str)
            .unwrap_or("")
            .contains("network timeout"));
    }

    #[tokio::test]
    async fn isolates_results_per_problem_and_blocks_silent_site_hop() {
        let (client, _rx) = WincClient::new_test();
        let mut app = App::new(client).unwrap();
        let make_detail = |ep: Endpoint, fid: &str, slug: &str| ProblemDetail {
            question_id: fid.into(),
            frontend_id: fid.into(),
            title: slug.into(),
            translated_title: None,
            title_slug: slug.into(),
            difficulty: Difficulty::Medium,
            content: None,
            translated_content: None,
            sample_test_case: String::new(),
            example_testcases: String::new(),
            code_snippets: vec![],
            hints: vec![],
            topic_tags: vec![],
            likes: 0,
            dislikes: 0,
            ac_rate_text: String::new(),
            total_accepted: String::new(),
            total_submission: String::new(),
            endpoint: ep,
        };

        // Run judge on CN #49 -> recorded under CN #49
        app.settings.endpoint = Endpoint::Cn;
        let d49 = make_detail(Endpoint::Cn, "49", "group-anagrams");
        app.activate_problem_detail(d49, false);
        app.active_problem_tab = 3;
        app.judge_seq = 1;
        app.judge_target = Some((Endpoint::Cn, "group-anagrams".to_string()));
        app.handle_internal_event(InternalEvent::JudgeFinished {
            seq: 1,
            result: Ok(JudgeResult {
                is_submit: false,
                problem_id: "49".to_string(),
                problem_slug: "group-anagrams".to_string(),
                problem_title: "Group Anagrams".to_string(),
                lang: "cpp".to_string(),
                state: "SUCCESS".to_string(),
                status_code: 10,
                status_msg: "Accepted".to_string(),
                run_success: true,
                correct_answer: Some(true),
                status_runtime: "0 ms".to_string(),
                runtime_percentile: None,
                status_memory: "8 MB".to_string(),
                memory_percentile: None,
                total_correct: Some(3),
                total_testcases: Some(3),
                compile_error: None,
                full_compile_error: None,
                runtime_error: None,
                full_runtime_error: None,
                last_testcase: None,
                input_formatted: None,
                code_output: Vec::new(),
                expected_output: Vec::new(),
                std_output: Vec::new(),
                submission_id: None,
                timestamp: "20:00:00".to_string(),
            }),
        });
        assert!(app
            .judge_results
            .contains_key(&(Endpoint::Cn, "group-anagrams".to_string())));

        // Switch to #56 -> resets to Tab 0 (Description) and does NOT expose #49's result
        let d56 = make_detail(Endpoint::Cn, "56", "merge-intervals");
        app.activate_problem_detail(d56, false);
        assert_eq!(app.active_problem_tab, 0);
        let k56 = app.active_problem_key().unwrap();
        assert!(!app.judge_results.contains_key(&k56));

        // Switch to US -> clicking a CN editor tab while on US must NOT silently switch endpoint back to CN
        app.settings.endpoint = Endpoint::Com;
        app.reset_endpoint_state();
        app.open_pages.insert(PAGE_PROBLEM.to_string());
        app.tracked_docs.insert(
            42,
            TrackedDocument {
                text: "// @lc app=leetcode.cn id=49 lang=cpp\n".to_string(),
                lc_meta: Some(LcFileMeta {
                    endpoint: Endpoint::Cn,
                    frontend_id: "49".to_string(),
                    slug: Some("group-anagrams".to_string()),
                    lang: "cpp".to_string(),
                    code_start_line: Some(1),
                }),
            },
        );
        app.handle_winc_message(IncomingMessage {
            id: None,
            method: "winc/activeEditorChanged".to_string(),
            params: serde_json::json!({ "document": 42 }),
        });
        assert_eq!(app.endpoint(), Endpoint::Com);
    }

    #[tokio::test]
    async fn site_scoped_cookie_keys_and_cross_problem_detail_error_visibility() {
        assert_eq!(App::cookie_secret_key(Endpoint::Cn), "cookieCn");
        assert_eq!(App::cookie_secret_key(Endpoint::Com), "cookieCom");
        assert_ne!(
            App::cookie_secret_key(Endpoint::Cn),
            App::cookie_secret_key(Endpoint::Com)
        );

        let (winc, _rx) = WincClient::new_test();
        let mut app = App::new(winc).unwrap();
        app.settings.endpoint = Endpoint::Cn;

        let make_detail = |ep: Endpoint, fid: &str, slug: &str| ProblemDetail {
            question_id: fid.to_string(),
            frontend_id: fid.to_string(),
            title: slug.to_string(),
            translated_title: None,
            title_slug: slug.to_string(),
            difficulty: Difficulty::Easy,
            content: Some("<p>desc</p>".to_string()),
            translated_content: None,
            sample_test_case: "1".to_string(),
            example_testcases: "1".to_string(),
            code_snippets: vec![],
            hints: vec![],
            topic_tags: vec![],
            likes: 0,
            dislikes: 0,
            ac_rate_text: String::new(),
            total_accepted: String::new(),
            total_submission: String::new(),
            endpoint: ep,
        };

        // Panel displays problem A with an Accepted result.
        app.activate_problem_detail(make_detail(Endpoint::Cn, "1", "two-sum"), false);
        app.judge_seq = 1;
        app.judge_target = Some((Endpoint::Cn, "two-sum".to_string()));
        app.handle_internal_event(InternalEvent::JudgeFinished {
            seq: 1,
            result: Ok(JudgeResult {
                is_submit: true,
                problem_id: "1".to_string(),
                problem_slug: "two-sum".to_string(),
                problem_title: "Two Sum".to_string(),
                lang: "cpp".to_string(),
                state: "SUCCESS".to_string(),
                status_code: 10,
                status_msg: "Accepted".to_string(),
                run_success: true,
                correct_answer: Some(true),
                status_runtime: "0 ms".to_string(),
                runtime_percentile: None,
                status_memory: "8 MB".to_string(),
                memory_percentile: None,
                total_correct: Some(10),
                total_testcases: Some(10),
                compile_error: None,
                full_compile_error: None,
                runtime_error: None,
                full_runtime_error: None,
                last_testcase: None,
                input_formatted: None,
                code_output: Vec::new(),
                expected_output: Vec::new(),
                std_output: Vec::new(),
                submission_id: Some("100".to_string()),
                timestamp: "10:00:00".to_string(),
            }),
        });
        assert!(app.detail_error.is_none());

        // Editor holds problem B and loading B's details for submission fails.
        app.handle_internal_event(InternalEvent::DetailLoaded {
            endpoint: Endpoint::Cn,
            gen: app.endpoint_gen,
            slug: "add-two-numbers".to_string(),
            then_code: false,
            open_existing: false,
            then_judge: Some(PendingJudge {
                is_submit: true,
                lang: "cpp".to_string(),
                code: "class Solution {};".to_string(),
                custom_input: None,
            }),
            preferred_lang: None,
            result: Err("network timeout".to_string()),
        });
        // Error MUST be surfaced visibly via detail_error (never hidden behind A's Accepted).
        let err = app.detail_error.as_deref().unwrap_or("");
        assert!(err.contains("add-two-numbers"));
        assert!(err.contains("network timeout"));
        assert!(app
            .judge_errors
            .contains_key(&(Endpoint::Cn, "add-two-numbers".to_string())));

        // Failed testcase one-click button copies last_testcase into Tab 2 (Testcase).
        app.detail_error = None;
        app.judge_results.insert(
            (Endpoint::Cn, "two-sum".to_string()),
            JudgeResult {
                is_submit: true,
                problem_id: "1".to_string(),
                problem_slug: "two-sum".to_string(),
                problem_title: "Two Sum".to_string(),
                lang: "cpp".to_string(),
                state: "SUCCESS".to_string(),
                status_code: 11,
                status_msg: "Wrong Answer".to_string(),
                run_success: true,
                correct_answer: Some(false),
                status_runtime: "0 ms".to_string(),
                runtime_percentile: None,
                status_memory: "8 MB".to_string(),
                memory_percentile: None,
                total_correct: Some(5),
                total_testcases: Some(10),
                compile_error: None,
                full_compile_error: None,
                runtime_error: None,
                full_runtime_error: None,
                last_testcase: Some("[3,2,4]\n6".to_string()),
                input_formatted: None,
                code_output: vec!["[0,0]".to_string()],
                expected_output: vec!["[1,2]".to_string()],
                std_output: Vec::new(),
                submission_id: Some("101".to_string()),
                timestamp: "10:01:00".to_string(),
            },
        );
        app.handle_click(&serde_json::json!({ "id": "btn_use_failed_testcase" }));
        assert_eq!(app.active_problem_tab, 2);
        assert_eq!(app.testcase_text, "[3,2,4]\n6");
    }

    #[tokio::test]
    async fn workspace_guidance_triggers_only_for_unrecognized_ordinary_projects() {
        let dir = std::env::temp_dir().join(format!("winc_lc_guide_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let ordinary = dir.join("backend_service");
        let marked = dir.join("algo_repo");
        fs::create_dir_all(&ordinary).unwrap();
        fs::create_dir_all(&marked).unwrap();
        mark_workspace_as_leetcode_dir(&marked).unwrap();

        let (winc, _rx) = WincClient::new_test();
        let mut app = App::new(winc).unwrap();
        app.prefs.default_dir_confirmed = false;
        app.settings.workspace_folder.clear();

        // Ordinary workspace prompts once.
        app.workspace_path = Some(ordinary.to_string_lossy().to_string());
        assert_eq!(app.needs_workspace_folder_guidance(), Some(ordinary.clone()));

        // Marking a workspace with `.winc-lc/` suppresses prompting for that repo while keeping others independent.
        app.workspace_path = Some(marked.to_string_lossy().to_string());
        assert_eq!(app.needs_workspace_folder_guidance(), None);

        // Once user confirms default `~/.winc-leetcode`, ordinary projects no longer prompt.
        app.workspace_path = Some(ordinary.to_string_lossy().to_string());
        app.prefs.default_dir_confirmed = true;
        assert_eq!(app.needs_workspace_folder_guidance(), None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn active_editor_return_and_random_context_clear_cleanly() {
        let (winc, mut rx) = WincClient::new_test();
        let mut app = App::new(winc).unwrap();
        app.settings.endpoint = Endpoint::Cn;

        let make_detail = |fid: &str, slug: &str| ProblemDetail {
            question_id: fid.to_string(),
            frontend_id: fid.to_string(),
            title: slug.to_string(),
            translated_title: None,
            title_slug: slug.to_string(),
            difficulty: Difficulty::Medium,
            content: Some("<p>desc</p>".to_string()),
            translated_content: None,
            sample_test_case: String::new(),
            example_testcases: String::new(),
            code_snippets: vec![],
            hints: vec![],
            topic_tags: vec![],
            likes: 0,
            dislikes: 0,
            ac_rate_text: String::new(),
            total_accepted: String::new(),
            total_submission: String::new(),
            endpoint: Endpoint::Cn,
        };

        let d98 = make_detail("98", "validate-binary-search-tree");
        let d2530 = make_detail("2530", "maximal-score-after-applying-k-operations");
        app.detail_cache
            .insert((Endpoint::Cn, d98.title_slug.clone()), d98.clone());
        app.detail_cache
            .insert((Endpoint::Cn, d2530.title_slug.clone()), d2530.clone());

        // Editor holds #98 and panel shows #98 -> contextual bar stays hidden
        app.active_doc_id = Some(1);
        app.tracked_docs.insert(
            1,
            TrackedDocument {
                text: "// @lc app=leetcode.cn id=98 lang=cpp\n".to_string(),
                lc_meta: Some(LcFileMeta {
                    endpoint: Endpoint::Cn,
                    frontend_id: "98".to_string(),
                    slug: Some("validate-binary-search-tree".to_string()),
                    lang: "cpp".to_string(),
                    code_start_line: Some(1),
                }),
            },
        );
        app.activate_problem_detail(d98.clone(), false);
        assert_eq!(app.active_editor_other_problem_id(), None);
        assert_eq!(app.active_random_slug, None);

        // Pick One jumps to #2530 -> shows return to #98 and "Another" action
        app.pending_random_slug = Some(d2530.title_slug.clone());
        app.activate_problem_detail(d2530.clone(), false);
        assert_eq!(app.active_editor_other_problem_id().as_deref(), Some("98"));
        assert_eq!(
            app.active_random_slug.as_deref(),
            Some("maximal-score-after-applying-k-operations")
        );

        // Returning to active editor problem #98 clears both contextual controls
        app.activate_problem_detail(d98.clone(), false);
        assert_eq!(app.active_editor_other_problem_id(), None);
        assert_eq!(app.active_random_slug, None);

        // Panel previews #2530, then #2530 file opens in editor -> activeEditorChanged re-renders
        // even though #2530 is already shown in the panel, hiding the stale "Back #98" button.
        app.open_pages.insert(PAGE_PROBLEM.to_string());
        app.activate_problem_detail(d2530.clone(), false);
        assert_eq!(app.active_editor_other_problem_id().as_deref(), Some("98"));
        while rx.try_recv().is_ok() {}
        app.handle_document_opened(&serde_json::json!({
            "document": 2,
            "text": "// @lc app=leetcode.cn id=2530 lang=cpp\n"
        }));
        app.handle_winc_message(IncomingMessage {
            id: None,
            method: "winc/activeEditorChanged".to_string(),
            params: serde_json::json!({ "document": 2 }),
        });
        assert_eq!(app.active_editor_other_problem_id(), None);
        let mut saw_clean_render = false;
        while let Ok(raw) = rx.try_recv() {
            if raw.contains("\"winc/render\"") && raw.contains(PAGE_PROBLEM) {
                assert!(!raw.contains("btn_back_to_editor"));
                saw_clean_render = true;
            }
        }
        assert!(saw_clean_render);
    }

    #[tokio::test]
    async fn default_language_is_normalized_preserved_across_problems_and_resets_when_omitted() {
        let (winc, _rx) = WincClient::new_test();
        let mut app = App::new(winc).unwrap();

        // Initialize with alias "Go" -> normalized to "golang"
        app.handle_winc_message(IncomingMessage {
            id: None,
            method: "winc/initialize".to_string(),
            params: serde_json::json!({
                "settings": { "defaultLanguage": "Go" }
            }),
        });
        assert_eq!(app.settings.default_language, "golang");
        assert_eq!(app.selected_lang, "golang");

        let make_detail = |fid: &str, slug: &str, langs: &[(&str, &str)]| ProblemDetail {
            question_id: fid.to_string(),
            frontend_id: fid.to_string(),
            title: slug.to_string(),
            translated_title: None,
            title_slug: slug.to_string(),
            difficulty: Difficulty::Easy,
            content: Some("<p>desc</p>".to_string()),
            translated_content: None,
            sample_test_case: String::new(),
            example_testcases: String::new(),
            code_snippets: langs
                .iter()
                .map(|(l, s)| crate::models::CodeSnippet {
                    lang: (*l).to_string(),
                    lang_slug: (*s).to_string(),
                    code: String::new(),
                })
                .collect(),
            hints: vec![],
            topic_tags: vec![],
            likes: 0,
            dislikes: 0,
            ac_rate_text: String::new(),
            total_accepted: String::new(),
            total_submission: String::new(),
            endpoint: Endpoint::Cn,
        };

        let algo_langs = &[("C++", "cpp"), ("Python3", "python3"), ("Go", "golang")];
        let sql_langs = &[("MySQL", "mysql")];

        // 1. First algorithm problem selects Go ("golang"), NOT Python3 or C++
        app.activate_problem_detail(make_detail("1", "two-sum", algo_langs), false);
        assert_eq!(app.selected_lang, "golang");

        // 2. Opening a SQL-only problem falls back temporarily to MySQL without polluting defaultLanguage
        app.activate_problem_detail(make_detail("175", "combine-two-tables", sql_langs), false);
        assert_eq!(app.selected_lang, "mysql");

        // 3. Next algorithm problem cleanly restores Go ("golang")
        app.activate_problem_detail(make_detail("2", "add-two-numbers", algo_langs), false);
        assert_eq!(app.selected_lang, "golang");

        // 4. Opening a problem via an existing `@lc lang=python3` file overrides only that problem
        app.activate_problem_detail_with_lang(
            make_detail("3", "longest-substring", algo_langs),
            false,
            Some("python3"),
        );
        assert_eq!(app.selected_lang, "python3");
        app.activate_problem_detail(make_detail("4", "median-arrays", algo_langs), false);
        assert_eq!(app.selected_lang, "golang");

        // 5. Omitting defaultLanguage in settingsChanged resets cleanly back to default "cpp"
        //    AND changing unrelated settings must preserve sidebar quick-toggled endpoint_override.
        app.settings.endpoint = Endpoint::Com;
        app.prefs.endpoint_override = Some(Endpoint::Com);
        app.handle_winc_message(IncomingMessage {
            id: None,
            method: "winc/settingsChanged".to_string(),
            params: serde_json::json!({ "settings": {} }),
        });
        assert_eq!(app.settings.default_language, "cpp");
        assert_eq!(app.selected_lang, "cpp");
        assert_eq!(app.endpoint(), Endpoint::Com);

        // Explicitly changing endpoint in Settings overrides the quick-toggle cleanly.
        app.handle_winc_message(IncomingMessage {
            id: None,
            method: "winc/settingsChanged".to_string(),
            params: serde_json::json!({ "settings": { "endpoint": "leetcode" } }),
        });
        assert_eq!(app.endpoint(), Endpoint::Com);
        assert!(app.prefs.endpoint_override.is_none());
    }

    #[tokio::test]
    async fn cross_problem_judge_failure_does_not_switch_other_problem_to_accepted_tab() {
        let (winc, mut rx) = WincClient::new_test();
        let mut app = App::new(winc).unwrap();
        app.settings.endpoint = Endpoint::Cn;
        app.open_pages.insert(PAGE_PROBLEM.to_string());

        let make_detail = |fid: &str, slug: &str| ProblemDetail {
            question_id: fid.to_string(),
            frontend_id: fid.to_string(),
            title: slug.to_string(),
            translated_title: None,
            title_slug: slug.to_string(),
            difficulty: Difficulty::Medium,
            content: Some("<p>desc</p>".to_string()),
            translated_content: None,
            sample_test_case: String::new(),
            example_testcases: String::new(),
            code_snippets: vec![],
            hints: vec![],
            topic_tags: vec![],
            likes: 0,
            dislikes: 0,
            ac_rate_text: String::new(),
            total_accepted: String::new(),
            total_submission: String::new(),
            endpoint: Endpoint::Cn,
        };

        let detail_a = make_detail("1", "two-sum");
        let detail_b = make_detail("2", "add-two-numbers");
        app.detail_cache
            .insert((Endpoint::Cn, detail_a.title_slug.clone()), detail_a.clone());
        app.detail_cache
            .insert((Endpoint::Cn, detail_b.title_slug.clone()), detail_b.clone());

        // Problem A has an old Accepted result, and user is currently reading A's Tab 0 (Description).
        app.activate_problem_detail(detail_a.clone(), false);
        app.judge_results.insert(
            (Endpoint::Cn, "two-sum".to_string()),
            JudgeResult {
                is_submit: true,
                problem_id: "1".to_string(),
                problem_slug: "two-sum".to_string(),
                problem_title: "two-sum".to_string(),
                lang: "golang".to_string(),
                state: "SUCCESS".to_string(),
                status_code: 10,
                status_msg: "Accepted".to_string(),
                run_success: true,
                correct_answer: Some(true),
                status_runtime: "0 ms".to_string(),
                runtime_percentile: None,
                status_memory: "4 MB".to_string(),
                memory_percentile: None,
                total_correct: Some(10),
                total_testcases: Some(10),
                compile_error: None,
                full_compile_error: None,
                runtime_error: None,
                full_runtime_error: None,
                last_testcase: None,
                input_formatted: None,
                code_output: Vec::new(),
                expected_output: Vec::new(),
                std_output: Vec::new(),
                submission_id: Some("100".to_string()),
                timestamp: "10:00:00".to_string(),
            },
        );
        app.active_problem_tab = 0;

        // Problem B finishes with Wrong Answer while A is open in the panel.
        app.judge_seq = 5;
        app.judge_target = Some((Endpoint::Cn, "add-two-numbers".to_string()));
        app.judge_target_meta = Some(JudgeTargetMeta {
            endpoint: Endpoint::Cn,
            title_slug: "add-two-numbers".to_string(),
            frontend_id: "2".to_string(),
            title: "两数相加".to_string(),
            is_submit: true,
        });
        while rx.try_recv().is_ok() {}
        app.handle_internal_event(InternalEvent::JudgeFinished {
            seq: 5,
            result: Ok(JudgeResult {
                is_submit: true,
                problem_id: "2".to_string(),
                problem_slug: "add-two-numbers".to_string(),
                problem_title: "两数相加".to_string(),
                lang: "golang".to_string(),
                state: "SUCCESS".to_string(),
                status_code: 11,
                status_msg: "Wrong Answer".to_string(),
                run_success: true,
                correct_answer: Some(false),
                status_runtime: "0 ms".to_string(),
                runtime_percentile: None,
                status_memory: "4 MB".to_string(),
                memory_percentile: None,
                total_correct: Some(3),
                total_testcases: Some(10),
                compile_error: None,
                full_compile_error: None,
                runtime_error: None,
                full_runtime_error: None,
                last_testcase: Some("[1]\n[2]".to_string()),
                input_formatted: None,
                code_output: Vec::new(),
                expected_output: Vec::new(),
                std_output: Vec::new(),
                submission_id: Some("101".to_string()),
                timestamp: "10:01:00".to_string(),
            }),
        });

        // Must NOT switch A's panel to Tab 3 (where A's old Accepted lives).
        assert_eq!(app.active_problem_tab, 0);
        assert_eq!(
            app.current_detail.as_ref().map(|d| d.title_slug.as_str()),
            Some("two-sum")
        );
        let notice = app.cross_judge_notice.as_ref().expect("cross-problem notice");
        assert_eq!(notice.title_slug, "add-two-numbers");
        assert!(!notice.accepted);
        let mut saw_notice_button = false;
        while let Ok(raw) = rx.try_recv() {
            if raw.contains("\"winc/render\"") && raw.contains("btn_open_cross_judge") {
                saw_notice_button = true;
            }
        }
        assert!(saw_notice_button);

        // Clicking "View #2 Result" switches to B and opens Tab 3 (B's Wrong Answer).
        app.handle_click(&serde_json::json!({ "id": "btn_open_cross_judge" }));
        assert_eq!(
            app.current_detail.as_ref().map(|d| d.title_slug.as_str()),
            Some("add-two-numbers")
        );
        assert_eq!(app.active_problem_tab, 3);
        assert!(app.cross_judge_notice.is_none());

        // Switch back to A (Tab 0) and simulate a network error while judging B.
        app.activate_problem_detail(detail_a.clone(), false);
        assert_eq!(app.active_problem_tab, 0);
        app.judge_seq = 6;
        app.judge_target = Some((Endpoint::Cn, "add-two-numbers".to_string()));
        app.judge_target_meta = Some(JudgeTargetMeta {
            endpoint: Endpoint::Cn,
            title_slug: "add-two-numbers".to_string(),
            frontend_id: "2".to_string(),
            title: "两数相加".to_string(),
            is_submit: false,
        });
        app.handle_internal_event(InternalEvent::JudgeFinished {
            seq: 6,
            result: Err("HTTP 500".to_string()),
        });
        assert_eq!(app.active_problem_tab, 0);
        assert!(app
            .cross_judge_notice
            .as_ref()
            .is_some_and(|n| n.is_error && !n.is_submit));

        // Even if B is NOT cached, clicking "View #2 Result" must NOT flip A to Tab 3
        // while B loads, and must land on Tab 3 once B's DetailLoaded arrives.
        app.detail_cache
            .remove(&(Endpoint::Cn, "add-two-numbers".to_string()));
        app.handle_click(&serde_json::json!({ "id": "btn_open_cross_judge" }));
        assert_eq!(app.active_problem_tab, 0);
        assert_eq!(
            app.current_detail.as_ref().map(|d| d.title_slug.as_str()),
            Some("two-sum")
        );
        app.handle_internal_event(InternalEvent::DetailLoaded {
            endpoint: Endpoint::Cn,
            gen: app.endpoint_gen,
            slug: "add-two-numbers".to_string(),
            then_code: false,
            open_existing: false,
            then_judge: None,
            preferred_lang: None,
            result: Ok(detail_b),
        });
        assert_eq!(
            app.current_detail.as_ref().map(|d| d.title_slug.as_str()),
            Some("add-two-numbers")
        );
        assert_eq!(app.active_problem_tab, 3);
    }

    #[tokio::test]
    async fn opening_lc_file_in_ordinary_project_writes_nothing_and_requires_confirmation() {
        let dir = std::env::temp_dir().join(format!("winc_lc_no_silent_write_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let lc_file = dir.join("1.two-sum.go");
        fs::write(
            &lc_file,
            "// @lc app=leetcode.cn id=1 lang=go\npackage leetcode\n",
        )
        .unwrap();

        let (winc, mut rx) = WincClient::new_test();
        let mut app = App::new(winc).unwrap();
        app.workspace_path = Some(dir.to_string_lossy().to_string());
        app.prefs.default_dir_confirmed = false;
        app.settings.workspace_folder.clear();

        // Opening the `@lc` file must NEVER create `.winc-lc`, `go.mod`, `.clangd`, or `tsconfig.json`.
        app.handle_winc_message(IncomingMessage {
            id: None,
            method: "winc/documentOpened".to_string(),
            params: serde_json::json!({
                "document": 7,
                "path": lc_file.to_string_lossy().to_string(),
                "text": "// @lc app=leetcode.cn id=1 lang=go\npackage leetcode\n"
            }),
        });
        assert!(!dir.join(".winc-lc").exists());
        assert!(!dir.join("go.mod").exists());
        assert!(!dir.join(".clangd").exists());
        assert!(!dir.join("tsconfig.json").exists());

        // Clicking Code Now in a folder recognized only by a root `@lc` file MUST still ask first.
        assert_eq!(app.needs_workspace_folder_guidance(), Some(dir.clone()));

        // On-demand `winc/getEditor` sync updates active_editor_meta with normalized lang,
        // and `only_when_panel_empty = true` (from pageOpened) never hijacks an already-selected problem.
        app.open_pages.insert(PAGE_PROBLEM.to_string());
        app.current_detail = Some(ProblemDetail {
            question_id: "1".into(),
            frontend_id: "1".into(),
            title: "Two Sum".into(),
            translated_title: None,
            title_slug: "two-sum".into(),
            difficulty: Difficulty::Easy,
            content: None,
            translated_content: None,
            sample_test_case: String::new(),
            example_testcases: String::new(),
            code_snippets: vec![],
            hints: vec![],
            topic_tags: vec![],
            likes: 0,
            dislikes: 0,
            ac_rate_text: String::new(),
            total_accepted: String::new(),
            total_submission: String::new(),
            endpoint: Endpoint::Cn,
        });
        app.active_doc_id = Some(9);
        app.editor_sync_seq = 1;
        app.handle_internal_event(InternalEvent::ActiveEditorSynced {
            seq: 1,
            doc_id: Some(9),
            only_when_panel_empty: true,
            result: Ok(Some((
                9,
                "// @lc app=leetcode.cn id=98 lang=Go\npackage leetcode\n".to_string(),
            ))),
        });
        let meta = app.active_editor_same_site_meta().expect("synced meta");
        assert_eq!(meta.frontend_id, "98");
        assert_eq!(meta.lang, "golang");
        assert_eq!(
            app.current_detail.as_ref().map(|d| d.title_slug.as_str()),
            Some("two-sum")
        );
        assert!(app.loading_slug.is_none());

        // Browser capture failure offers a 1-click manual Cookie fallback picker; cancel does not.
        while rx.try_recv().is_ok() {}
        app.handle_internal_event(InternalEvent::SessionVerified {
            endpoint: Endpoint::Cn,
            result: Err("cancelled".to_string()),
            silent: false,
            offer_cookie_fallback: false,
        });
        tokio::task::yield_now().await;
        let mut saw_pick = false;
        while let Ok(raw) = rx.try_recv() {
            if raw.contains("winc/showPick") {
                saw_pick = true;
            }
        }
        assert!(!saw_pick);

        app.handle_internal_event(InternalEvent::SessionVerified {
            endpoint: Endpoint::Cn,
            result: Err("CDP timeout".to_string()),
            silent: false,
            offer_cookie_fallback: true,
        });
        tokio::task::yield_now().await;
        while let Ok(raw) = rx.try_recv() {
            if raw.contains("winc/showPick") {
                saw_pick = true;
            }
        }
        assert!(saw_pick);

        let _ = fs::remove_dir_all(&dir);
    }
}
