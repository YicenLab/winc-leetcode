use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Endpoint {
    #[serde(rename = "leetcode-cn")]
    #[default]
    Cn,
    #[serde(rename = "leetcode")]
    Com,
}

impl Endpoint {
    pub fn from_str_loose(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "leetcode" | "us" | "com" | "global" | "leetcode.com" => Endpoint::Com,
            _ => Endpoint::Cn,
        }
    }

    pub fn app_tag(&self) -> &'static str {
        match self {
            Endpoint::Cn => "leetcode.cn",
            Endpoint::Com => "leetcode",
        }
    }

    pub fn base_url(&self) -> &'static str {
        match self {
            Endpoint::Cn => "https://leetcode.cn",
            Endpoint::Com => "https://leetcode.com",
        }
    }

    pub fn graphql_url(&self) -> &'static str {
        match self {
            Endpoint::Cn => "https://leetcode.cn/graphql/",
            Endpoint::Com => "https://leetcode.com/graphql/",
        }
    }

    pub fn short_label(&self) -> &'static str {
        match self {
            Endpoint::Cn => "CN",
            Endpoint::Com => "US",
        }
    }

    pub fn display_name(&self) -> &'static str {
        self.display_name_for(*self == Endpoint::Cn)
    }

    pub fn display_name_for(&self, zh: bool) -> &'static str {
        match (self, zh) {
            (Endpoint::Cn, true) => "力扣中国站 (leetcode.cn)",
            (Endpoint::Cn, false) => "LeetCode China (leetcode.cn)",
            (Endpoint::Com, true) => "力扣国际站 (leetcode.com)",
            (Endpoint::Com, false) => "LeetCode Global (leetcode.com)",
        }
    }

    pub fn toggled(&self) -> Self {
        match self {
            Endpoint::Cn => Endpoint::Com,
            Endpoint::Com => Endpoint::Cn,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum UiLanguage {
    #[serde(rename = "auto")]
    #[default]
    Auto,
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en-US")]
    EnUs,
}

impl UiLanguage {
    pub fn from_str_loose(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "zh" | "zh-cn" | "zh_cn" | "cn" => UiLanguage::ZhCn,
            "en" | "en-us" | "en_us" | "us" => UiLanguage::EnUs,
            _ => UiLanguage::Auto,
        }
    }

    pub fn is_zh(self, endpoint: Endpoint) -> bool {
        match self {
            UiLanguage::Auto => endpoint == Endpoint::Cn,
            UiLanguage::ZhCn => true,
            UiLanguage::EnUs => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Difficulty {
    Easy,
    Medium,
    Hard,
}

impl Difficulty {
    pub fn from_str_loose(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "easy" | "1" => Difficulty::Easy,
            "hard" | "3" => Difficulty::Hard,
            _ => Difficulty::Medium,
        }
    }

    pub fn key(&self) -> &'static str {
        match self {
            Difficulty::Easy => "easy",
            Difficulty::Medium => "medium",
            Difficulty::Hard => "hard",
        }
    }

    pub fn from_key(s: &str) -> Option<Self> {
        match s {
            "easy" => Some(Difficulty::Easy),
            "medium" => Some(Difficulty::Medium),
            "hard" => Some(Difficulty::Hard),
            _ => None,
        }
    }

    pub fn label(&self, cn: bool) -> &'static str {
        match (self, cn) {
            (Difficulty::Easy, true) => "简单",
            (Difficulty::Medium, true) => "中等",
            (Difficulty::Hard, true) => "困难",
            (Difficulty::Easy, false) => "Easy",
            (Difficulty::Medium, false) => "Medium",
            (Difficulty::Hard, false) => "Hard",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ProblemStatus {
    Solved,
    Attempted,
    Todo,
}

impl ProblemStatus {
    pub fn from_api(s: Option<&str>) -> Self {
        match s.unwrap_or("").trim().to_ascii_lowercase().as_str() {
            "ac" | "finish" | "solved" | "past_solved" => ProblemStatus::Solved,
            "notac" | "tried" | "attempted" => ProblemStatus::Attempted,
            _ => ProblemStatus::Todo,
        }
    }

    pub fn key(&self) -> &'static str {
        match self {
            ProblemStatus::Solved => "ac",
            ProblemStatus::Attempted => "tried",
            ProblemStatus::Todo => "todo",
        }
    }

    pub fn from_key(s: &str) -> Option<Self> {
        match s {
            "ac" => Some(ProblemStatus::Solved),
            "tried" => Some(ProblemStatus::Attempted),
            "todo" => Some(ProblemStatus::Todo),
            _ => None,
        }
    }

    pub fn badge(&self) -> &'static str {
        match self {
            ProblemStatus::Solved => "✓ ",
            ProblemStatus::Attempted => "~ ",
            ProblemStatus::Todo => "",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopicTag {
    pub name: String,
    pub translated_name: Option<String>,
    pub slug: String,
}

impl TopicTag {
    pub fn display(&self, cn: bool) -> &str {
        if cn {
            if let Some(ref t) = self.translated_name {
                if !t.trim().is_empty() {
                    return t.as_str();
                }
            }
        }
        &self.name
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProblemSummary {
    pub frontend_id: String,
    pub title: String,
    pub title_cn: Option<String>,
    pub title_slug: String,
    pub difficulty: Difficulty,
    /// Percentage in range 0.0..=100.0
    pub ac_rate: f64,
    pub paid_only: bool,
    pub status: ProblemStatus,
    pub topic_tags: Vec<TopicTag>,
}

impl ProblemSummary {
    pub fn display_title(&self, cn: bool) -> &str {
        if cn {
            if let Some(ref t) = self.title_cn {
                if !t.trim().is_empty() {
                    return t.as_str();
                }
            }
        }
        &self.title
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyChallenge {
    pub date: String,
    pub user_status: Option<String>,
    pub question_id: String,
    pub frontend_id: String,
    pub title: String,
    pub translated_title: Option<String>,
    pub title_slug: String,
    pub difficulty: Difficulty,
}

impl DailyChallenge {
    pub fn display_title(&self, cn: bool) -> &str {
        if cn {
            if let Some(ref t) = self.translated_title {
                if !t.trim().is_empty() {
                    return t.as_str();
                }
            }
        }
        &self.title
    }
}

#[derive(Debug, Clone)]
pub struct CrossProblemJudgeNotice {
    pub endpoint: Endpoint,
    pub title_slug: String,
    pub frontend_id: String,
    pub title: String,
    pub is_submit: bool,
    pub accepted: bool,
    pub is_error: bool,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeSnippet {
    pub lang: String,
    pub lang_slug: String,
    pub code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProblemDetail {
    pub question_id: String,
    pub frontend_id: String,
    pub title: String,
    pub translated_title: Option<String>,
    pub title_slug: String,
    pub difficulty: Difficulty,
    pub content: Option<String>,
    pub translated_content: Option<String>,
    pub sample_test_case: String,
    pub example_testcases: String,
    pub code_snippets: Vec<CodeSnippet>,
    pub hints: Vec<String>,
    pub topic_tags: Vec<TopicTag>,
    pub likes: i64,
    pub dislikes: i64,
    pub ac_rate_text: String,
    pub total_accepted: String,
    pub total_submission: String,
    pub endpoint: Endpoint,
}

impl ProblemDetail {
    pub fn display_title(&self) -> &str {
        self.display_title_for(self.endpoint == Endpoint::Cn)
    }

    pub fn display_title_for(&self, zh: bool) -> &str {
        if zh {
            if let Some(ref t) = self.translated_title {
                if !t.trim().is_empty() {
                    return t.as_str();
                }
            }
        }
        if !self.title.trim().is_empty() {
            &self.title
        } else {
            self.translated_title.as_deref().unwrap_or("")
        }
    }

    pub fn display_html(&self) -> &str {
        self.display_html_for(self.endpoint == Endpoint::Cn)
    }

    pub fn display_html_for(&self, zh: bool) -> &str {
        if zh {
            if let Some(ref c) = self.translated_content {
                if !c.trim().is_empty() {
                    return c.as_str();
                }
            }
            self.content.as_deref().unwrap_or("")
        } else {
            if let Some(ref c) = self.content {
                if !c.trim().is_empty() {
                    return c.as_str();
                }
            }
            self.translated_content.as_deref().unwrap_or("")
        }
    }

    pub fn default_testcase(&self) -> &str {
        if !self.example_testcases.trim().is_empty() {
            &self.example_testcases
        } else {
            &self.sample_test_case
        }
    }

    pub fn web_url(&self) -> String {
        format!(
            "{}/problems/{}/description/",
            self.endpoint.base_url(),
            self.title_slug
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SolutionSummary {
    pub slug: String,
    pub topic_id: Option<String>,
    pub title: String,
    pub summary: String,
    pub author: String,
    pub by_leetcode: bool,
    pub upvotes: i64,
    pub hit_count: i64,
    pub tags: Vec<String>,
}

impl SolutionSummary {
    pub fn web_url(&self, endpoint: Endpoint, question_slug: &str) -> String {
        match endpoint {
            Endpoint::Cn => format!(
                "{}/problems/{}/solutions/{}/",
                endpoint.base_url(),
                question_slug,
                self.slug
            ),
            Endpoint::Com => {
                let tid = self.topic_id.as_deref().unwrap_or("");
                if tid.is_empty() {
                    format!(
                        "{}/problems/{}/solutions/{}/",
                        endpoint.base_url(),
                        question_slug,
                        self.slug
                    )
                } else {
                    format!(
                        "{}/problems/{}/solutions/{}/{}/",
                        endpoint.base_url(),
                        question_slug,
                        tid,
                        self.slug
                    )
                }
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SolutionArticle {
    pub slug: String,
    pub topic_id: Option<String>,
    pub title: String,
    pub author: String,
    pub by_leetcode: bool,
    pub upvotes: i64,
    pub tags: Vec<String>,
    pub content: String,
    pub web_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserSession {
    pub endpoint: Endpoint,
    pub username: String,
    pub is_premium: bool,
    pub cookie_header: String,
    pub csrf_token: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StoredSessions {
    pub cn: Option<UserSession>,
    pub com: Option<UserSession>,
}

impl StoredSessions {
    pub fn get(&self, endpoint: Endpoint) -> Option<&UserSession> {
        match endpoint {
            Endpoint::Cn => self.cn.as_ref(),
            Endpoint::Com => self.com.as_ref(),
        }
    }

    pub fn set(&mut self, session: UserSession) {
        match session.endpoint {
            Endpoint::Cn => self.cn = Some(session),
            Endpoint::Com => self.com = Some(session),
        }
    }

    pub fn clear(&mut self, endpoint: Endpoint) {
        match endpoint {
            Endpoint::Cn => self.cn = None,
            Endpoint::Com => self.com = None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JudgeResult {
    pub is_submit: bool,
    pub problem_id: String,
    pub problem_slug: String,
    pub problem_title: String,
    pub lang: String,
    pub state: String,
    pub status_code: i64,
    pub status_msg: String,
    pub run_success: bool,
    pub correct_answer: Option<bool>,
    pub status_runtime: String,
    pub runtime_percentile: Option<f64>,
    pub status_memory: String,
    pub memory_percentile: Option<f64>,
    pub total_correct: Option<i64>,
    pub total_testcases: Option<i64>,
    pub compile_error: Option<String>,
    pub full_compile_error: Option<String>,
    pub runtime_error: Option<String>,
    pub full_runtime_error: Option<String>,
    pub last_testcase: Option<String>,
    pub input_formatted: Option<String>,
    pub code_output: Vec<String>,
    pub expected_output: Vec<String>,
    pub std_output: Vec<String>,
    pub submission_id: Option<String>,
    pub timestamp: String,
}

impl JudgeResult {
    pub fn is_accepted(&self) -> bool {
        if self.is_submit {
            self.status_code == 10 || self.status_msg.eq_ignore_ascii_case("Accepted")
        } else {
            self.run_success && self.correct_answer.unwrap_or(self.status_code == 10)
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct DifficultyCounts {
    pub easy: usize,
    pub medium: usize,
    pub hard: usize,
}

impl DifficultyCounts {
    pub fn total(&self) -> usize {
        self.easy + self.medium + self.hard
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct UserProgressCounts {
    pub solved: usize,
    pub tried: usize,
    pub easy_solved: usize,
    pub medium_solved: usize,
    pub hard_solved: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopicTagInfo {
    pub name: String,
    pub translated_name: Option<String>,
    pub slug: String,
    pub question_num: Option<usize>,
}

impl TopicTagInfo {
    pub fn display(&self, cn: bool) -> &str {
        if cn {
            if let Some(ref t) = self.translated_name {
                if !t.trim().is_empty() {
                    return t.as_str();
                }
            }
        }
        &self.name
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TagCategoryGroup {
    pub name: String,
    pub translated_name: Option<String>,
    pub tags: Vec<TopicTagInfo>,
}

impl TagCategoryGroup {
    pub fn display(&self, cn: bool) -> &str {
        if cn {
            if let Some(ref t) = self.translated_name {
                if !t.trim().is_empty() {
                    return t.as_str();
                }
            }
        }
        &self.name
    }
}

#[derive(Debug, Clone)]
pub struct AccountFavorite {
    pub slug: String,
    pub name: String,
    pub question_num: usize,
    pub collected: bool,
}

#[derive(Debug, Clone)]
pub struct AccountFavoriteCatalog {
    pub lists: Vec<AccountFavorite>,
    pub partial: bool,
}

#[derive(Debug, Default)]
pub struct AccountFavoritesState {
    pub generation: u64,
    pub lists: Option<Vec<AccountFavorite>>,
    pub partial: bool,
    pub loading: bool,
    pub error: Option<String>,
    pub details: HashMap<String, StudyPlanDetail>,
    pub loading_details: HashSet<String>,
}

impl AccountFavoritesState {
    pub fn contains(&self, slug: &str) -> bool {
        self.lists.as_ref().is_some_and(|lists| lists.iter().any(|entry| entry.slug == slug))
    }

    pub fn reset(&mut self) {
        let generation = self.generation.wrapping_add(1);
        *self = Self { generation, ..Self::default() };
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudyPlanSummary {
    pub slug: String,
    pub name: String,
    pub question_num: usize,
    pub premium_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudyPlanSubGroup {
    pub slug: String,
    pub name: String,
    pub questions: Vec<ProblemSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudyPlanDetail {
    pub slug: String,
    pub name: String,
    pub question_num: usize,
    pub premium_only: bool,
    pub sub_groups: Vec<StudyPlanSubGroup>,
}

/// Persisted user study list (either an official LeetCode study plan or a user custom list).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedPlanEntry {
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub is_custom: bool,
    /// Only used when `is_custom == true`: frontend IDs or slugs added by the user.
    #[serde(default)]
    pub problem_ids: Vec<String>,
}

impl SavedPlanEntry {
    pub fn is_local(&self) -> bool {
        self.is_custom || self.slug.starts_with("shared:")
    }
}

pub fn default_study_plans(endpoint: Endpoint) -> Vec<SavedPlanEntry> {
    match endpoint {
        Endpoint::Cn => vec![
            SavedPlanEntry {
                slug: "top-100-liked".to_string(),
                name: "LeetCode 热题 100".to_string(),
                is_custom: false,
                problem_ids: Vec::new(),
            },
            SavedPlanEntry {
                slug: "top-interview-150".to_string(),
                name: "面试经典 150 题".to_string(),
                is_custom: false,
                problem_ids: Vec::new(),
            },
        ],
        Endpoint::Com => vec![
            SavedPlanEntry {
                slug: "top-100-liked".to_string(),
                name: "Top 100 Liked".to_string(),
                is_custom: false,
                problem_ids: Vec::new(),
            },
            SavedPlanEntry {
                slug: "top-interview-150".to_string(),
                name: "Top Interview 150".to_string(),
                is_custom: false,
                problem_ids: Vec::new(),
            },
        ],
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginSettings {
    pub endpoint: Endpoint,
    pub ui_language: UiLanguage,
    pub default_language: String,
    pub workspace_folder: String,
    pub file_name_format: String,
    pub file_folder_mode: String,
    pub show_comment_description: bool,
    pub lsp_friendly: bool,
    pub login_method: String,
    pub browser_action: String,
    pub browser_path: String,
}

impl Default for PluginSettings {
    fn default() -> Self {
        Self {
            endpoint: Endpoint::Cn,
            ui_language: UiLanguage::Auto,
            default_language: "cpp".to_string(),
            workspace_folder: String::new(),
            file_name_format: "id-title".to_string(),
            file_folder_mode: "none".to_string(),
            show_comment_description: true,
            lsp_friendly: true,
            login_method: "browser".to_string(),
            browser_action: String::new(),
            browser_path: String::new(),
        }
    }
}

impl PluginSettings {
    pub fn update_from_json(&mut self, map: &serde_json::Map<String, serde_json::Value>) {
        // Reconstruct from defaults so omitted default-valued keys reset cleanly
        // (e.g. changing defaultLanguage back to `cpp` or endpoint back to `leetcode-cn`).
        *self = Self::default();
        if let Some(v) = map.get("endpoint").and_then(|v| v.as_str()) {
            self.endpoint = Endpoint::from_str_loose(v);
        }
        if let Some(v) = map.get("uiLanguage").and_then(|v| v.as_str()) {
            self.ui_language = UiLanguage::from_str_loose(v);
        }
        if let Some(v) = map.get("defaultLanguage").and_then(|v| v.as_str()) {
            let norm = crate::codegen::normalize_lang_slug(v);
            if !norm.is_empty() {
                self.default_language = norm;
            }
        }
        if let Some(v) = map.get("workspaceFolder").and_then(|v| v.as_str()) {
            self.workspace_folder = v.trim().to_string();
        }
        if let Some(v) = map.get("fileNameFormat").and_then(|v| v.as_str()) {
            if !v.trim().is_empty() {
                self.file_name_format = v.trim().to_string();
            }
        }
        if let Some(v) = map.get("fileFolderMode").and_then(|v| v.as_str()) {
            let norm = v.trim().to_ascii_lowercase();
            self.file_folder_mode = match norm.as_str() {
                "bucket100" | "difficulty" | "language" | "none" => norm,
                _ => "none".to_string(),
            };
        }
        if let Some(v) = map.get("showCommentDescription").and_then(|v| v.as_bool()) {
            self.show_comment_description = v;
        }
        if let Some(v) = map.get("lspFriendly").and_then(|v| v.as_bool()) {
            self.lsp_friendly = v;
        }
        if let Some(v) = map.get("loginMethod").and_then(|v| v.as_str()) {
            if !v.trim().is_empty() {
                self.login_method = v.trim().to_string();
            }
        }
        if let Some(v) = map.get("browserAction").and_then(|v| v.as_str()) {
            self.browser_action = v.trim().to_string();
        }
        if let Some(v) = map.get("browserPath").and_then(|v| v.as_str()) {
            self.browser_path = v.trim().to_string();
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedCatalog {
    pub endpoint: Endpoint,
    pub total: usize,
    #[serde(default)]
    pub difficulty_counts: Option<DifficultyCounts>,
    #[serde(default)]
    pub tag_groups: Vec<TagCategoryGroup>,
    #[serde(default)]
    pub fetched_buckets: Vec<usize>,
    #[serde(default)]
    pub fetched_special: bool,
    pub problems: Vec<ProblemSummary>,
    pub updated_at_epoch_secs: u64,
}

#[derive(Debug, Clone)]
pub struct TrackedDocument {
    pub text: String,
    pub lc_meta: Option<LcFileMeta>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LcFileMeta {
    pub endpoint: Endpoint,
    pub frontend_id: String,
    pub lang: String,
    pub slug: Option<String>,
    pub code_start_line: Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserPreferencesCache {
    pub endpoint_override: Option<Endpoint>,
    #[serde(default)]
    pub default_dir_confirmed: bool,
    pub recent_slugs: Vec<String>,
    pub favorites: Vec<String>,
    pub custom_testcases: HashMap<String, String>,
    #[serde(default)]
    pub saved_plans_cn: Option<Vec<SavedPlanEntry>>,
    #[serde(default)]
    pub saved_plans_com: Option<Vec<SavedPlanEntry>>,
}

impl UserPreferencesCache {
    pub fn plans_for(&self, endpoint: Endpoint) -> Vec<SavedPlanEntry> {
        let opt = match endpoint {
            Endpoint::Cn => &self.saved_plans_cn,
            Endpoint::Com => &self.saved_plans_com,
        };
        match opt {
            Some(list) => list.clone(),
            None => default_study_plans(endpoint),
        }
    }

    pub fn set_plans_for(&mut self, endpoint: Endpoint, plans: Vec<SavedPlanEntry>) {
        match endpoint {
            Endpoint::Cn => self.saved_plans_cn = Some(plans),
            Endpoint::Com => self.saved_plans_com = Some(plans),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_preferences_without_shared_lists_are_compatible() {
        let raw = r#"{
            "endpoint_override":"leetcode-cn", "recent_slugs":["two-sum"],
            "favorites":["two-sum"], "custom_testcases":{"two-sum":"[2,7]"},
            "saved_plans_cn":[{"slug":"top-100-liked","name":"Hot 100"},
                {"slug":"custom:practice","name":"Practice","is_custom":true,"problem_ids":["1","2"]}]
        }"#;
        let prefs: UserPreferencesCache = serde_json::from_str(raw).unwrap();
        let plans = prefs.plans_for(Endpoint::Cn);
        assert_eq!(plans.len(), 2);
        assert!(!plans[0].is_local());
        assert!(plans[1].is_local());
        assert_eq!(plans[1].problem_ids, ["1", "2"]);
        assert_eq!(prefs.recent_slugs, ["two-sum"]);
        assert!(!prefs.plans_for(Endpoint::Com).is_empty());
        assert!(!prefs.default_dir_confirmed);
    }

    #[test]
    fn builds_solution_urls_for_cn_and_com() {
        let cn_sol = SolutionSummary {
            slug: "sheng-zui-duo-shui-de-rong-qi-by-leetcode-solution".into(),
            topic_id: None,
            title: String::new(),
            summary: String::new(),
            author: String::new(),
            by_leetcode: true,
            upvotes: 0,
            hit_count: 0,
            tags: vec![],
        };
        assert_eq!(
            cn_sol.web_url(Endpoint::Cn, "container-with-most-water"),
            "https://leetcode.cn/problems/container-with-most-water/solutions/sheng-zui-duo-shui-de-rong-qi-by-leetcode-solution/"
        );

        let com_sol = SolutionSummary {
            slug: "simple-two-pointer".into(),
            topic_id: Some("123456".into()),
            title: String::new(),
            summary: String::new(),
            author: String::new(),
            by_leetcode: false,
            upvotes: 0,
            hit_count: 0,
            tags: vec![],
        };
        assert_eq!(
            com_sol.web_url(Endpoint::Com, "container-with-most-water"),
            "https://leetcode.com/problems/container-with-most-water/solutions/123456/simple-two-pointer/"
        );
    }

    #[test]
    fn resolves_ui_language_for_auto_zh_and_en() {
        assert_eq!(UiLanguage::from_str_loose("auto"), UiLanguage::Auto);
        assert_eq!(UiLanguage::from_str_loose("zh-CN"), UiLanguage::ZhCn);
        assert_eq!(UiLanguage::from_str_loose("en-US"), UiLanguage::EnUs);
        assert_eq!(UiLanguage::from_str_loose("unknown"), UiLanguage::Auto);

        assert!(UiLanguage::Auto.is_zh(Endpoint::Cn));
        assert!(!UiLanguage::Auto.is_zh(Endpoint::Com));
        assert!(UiLanguage::ZhCn.is_zh(Endpoint::Cn));
        assert!(UiLanguage::ZhCn.is_zh(Endpoint::Com));
        assert!(!UiLanguage::EnUs.is_zh(Endpoint::Cn));
        assert!(!UiLanguage::EnUs.is_zh(Endpoint::Com));
    }
}
