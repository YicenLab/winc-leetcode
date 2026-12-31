use anyhow::{anyhow, Context, Result};
use reqwest::header::{HeaderMap, HeaderValue, CONTENT_TYPE, COOKIE, ORIGIN, REFERER, USER_AGENT};
use reqwest::Client;
use serde_json::{json, Value};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::models::{
    AccountFavorite, AccountFavoriteCatalog, CodeSnippet, DailyChallenge, Difficulty, DifficultyCounts, Endpoint, JudgeResult,
    ProblemDetail, ProblemStatus, ProblemSummary, SolutionArticle, SolutionSummary,
    StudyPlanDetail, StudyPlanSubGroup, StudyPlanSummary, TagCategoryGroup, TopicTag,
    TopicTagInfo, UserProgressCounts, UserSession,
};

const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Clone)]
pub struct LeetCodeApi {
    http: Client,
}

impl LeetCodeApi {
    pub fn new() -> Result<Self> {
        let http = Client::builder()
            .user_agent(BROWSER_UA)
            .timeout(Duration::from_secs(25))
            .connect_timeout(Duration::from_secs(12))
            .build()
            .context("failed to build HTTP client")?;
        Ok(Self { http })
    }

    fn build_headers(&self, endpoint: Endpoint, session: Option<&UserSession>, referer: Option<&str>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(USER_AGENT, HeaderValue::from_static(BROWSER_UA));
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        let ref_url = referer.unwrap_or(endpoint.base_url());
        if let Ok(v) = HeaderValue::from_str(ref_url) {
            headers.insert(REFERER, v);
        }
        if let Ok(v) = HeaderValue::from_str(endpoint.base_url()) {
            headers.insert(ORIGIN, v);
        }
        if let Some(sess) = session {
            if !sess.cookie_header.is_empty() {
                if let Ok(v) = HeaderValue::from_str(&sess.cookie_header) {
                    headers.insert(COOKIE, v);
                }
            }
            if !sess.csrf_token.is_empty() {
                if let Ok(v) = HeaderValue::from_str(&sess.csrf_token) {
                    headers.insert("x-csrftoken", v);
                }
            }
        }
        headers
    }

    async fn graphql(
        &self,
        endpoint: Endpoint,
        session: Option<&UserSession>,
        operation_name: Option<&str>,
        query: &str,
        variables: Value,
    ) -> Result<Value> {
        let mut body = serde_json::Map::new();
        if let Some(op) = operation_name {
            body.insert("operationName".to_string(), json!(op));
        }
        body.insert("query".to_string(), json!(query));
        body.insert("variables".to_string(), variables);

        let headers = self.build_headers(endpoint, session, Some(endpoint.base_url()));

        let mut last_err = None;
        for attempt in 0..3 {
            let resp = self
                .http
                .post(endpoint.graphql_url())
                .headers(headers.clone())
                .json(&Value::Object(body.clone()))
                .send()
                .await;

            match resp {
                Ok(r) => {
                    let status = r.status();
                    let text = r.text().await.unwrap_or_default();
                    if status.as_u16() == 429 && attempt < 2 {
                        tokio::time::sleep(Duration::from_millis(800 * (attempt as u64 + 1))).await;
                        continue;
                    }
                    if !status.is_success() {
                        let snippet: String = text.chars().take(300).collect();
                        return Err(anyhow!(
                            "LeetCode GraphQL HTTP {} on {}: {}",
                            status.as_u16(),
                            endpoint.short_label(),
                            snippet
                        ));
                    }
                    let parsed: Value = serde_json::from_str(&text)
                        .with_context(|| format!("invalid GraphQL JSON from {}", endpoint.short_label()))?;
                    if let Some(errors) = parsed.get("errors").and_then(|e| e.as_array()) {
                        if !errors.is_empty() && parsed.get("data").map(|d| d.is_null()).unwrap_or(true) {
                            let msg = errors[0]
                                .get("message")
                                .and_then(|m| m.as_str())
                                .unwrap_or("GraphQL error");
                            return Err(anyhow!("LeetCode GraphQL error: {msg}"));
                        }
                    }
                    return Ok(parsed);
                }
                Err(e) => {
                    last_err = Some(e);
                    if attempt < 2 {
                        tokio::time::sleep(Duration::from_millis(500 * (attempt as u64 + 1))).await;
                    }
                }
            }
        }

        Err(anyhow!(
            "Network request to {} failed: {}",
            endpoint.base_url(),
            last_err.unwrap()
        ))
    }

    /// Parse raw user cookie input (full Cookie header, key=value pairs, or bare LEETCODE_SESSION),
    /// fetch missing csrftoken if needed, and validate via GraphQL `userStatus`.
    pub async fn sign_in_with_cookie(
        &self,
        endpoint: Endpoint,
        raw_cookie: &str,
        zh: bool,
    ) -> Result<UserSession> {
        let (mut cookie_header, mut csrf_token) = parse_cookie_input(raw_cookie, zh)?;

        if csrf_token.is_empty() {
            if let Ok(fetched_csrf) = self.fetch_csrf_token(endpoint, &cookie_header).await {
                if !fetched_csrf.is_empty() {
                    csrf_token = fetched_csrf.clone();
                    if !cookie_header.contains("csrftoken=") {
                        cookie_header.push_str(&format!("; csrftoken={fetched_csrf}"));
                    }
                }
            }
        }

        let probe_session = UserSession {
            endpoint,
            username: String::new(),
            is_premium: false,
            cookie_header: cookie_header.clone(),
            csrf_token: csrf_token.clone(),
        };

        let (signed_in, username, is_premium) = self.check_user_status(endpoint, &probe_session).await?;
        if !signed_in || username.is_empty() {
            let site = endpoint.display_name_for(zh);
            return Err(anyhow!(if zh {
                format!("Cookie 无效或已过期，未能识别 {site} 登录态。请重新从浏览器开发者工具复制完整 Cookie（需包含 LEETCODE_SESSION）。")
            } else {
                format!("Invalid or expired Cookie for {site}. Please copy a fresh Cookie header containing LEETCODE_SESSION from browser DevTools.")
            }));
        }

        Ok(UserSession {
            endpoint,
            username,
            is_premium,
            cookie_header,
            csrf_token,
        })
    }

    async fn fetch_csrf_token(&self, endpoint: Endpoint, cookie_header: &str) -> Result<String> {
        let mut headers = HeaderMap::new();
        headers.insert(USER_AGENT, HeaderValue::from_static(BROWSER_UA));
        if let Ok(v) = HeaderValue::from_str(cookie_header) {
            headers.insert(COOKIE, v);
        }
        let resp = self
            .http
            .get(format!("{}/problemset/", endpoint.base_url()))
            .headers(headers)
            .send()
            .await?;

        for val in resp.headers().get_all(reqwest::header::SET_COOKIE) {
            if let Ok(s) = val.to_str() {
                if let Some(rest) = s.strip_prefix("csrftoken=") {
                    let token = rest.split(';').next().unwrap_or("").trim();
                    if !token.is_empty() {
                        return Ok(token.to_string());
                    }
                }
            }
        }
        Ok(String::new())
    }

    pub async fn check_user_status(
        &self,
        endpoint: Endpoint,
        session: &UserSession,
    ) -> Result<(bool, String, bool)> {
        let q = "query globalData { userStatus { isSignedIn username isPremium } }";
        let resp = self
            .graphql(endpoint, Some(session), Some("globalData"), q, json!({}))
            .await?;
        let status = &resp["data"]["userStatus"];
        let is_signed_in = status
            .get("isSignedIn")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let username = status
            .get("username")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let is_premium = status
            .get("isPremium")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        Ok((is_signed_in, username, is_premium))
    }

    pub async fn fetch_daily(
        &self,
        endpoint: Endpoint,
        session: Option<&UserSession>,
    ) -> Result<DailyChallenge> {
        match endpoint {
            Endpoint::Cn => {
                let q = r#"
query questionOfToday {
  todayRecord {
    date
    userStatus
    question {
      questionId
      questionFrontendId
      title
      translatedTitle
      titleSlug
      difficulty
    }
  }
}
"#;
                let resp = self
                    .graphql(endpoint, session, Some("questionOfToday"), q, json!({}))
                    .await?;
                let rec = resp["data"]["todayRecord"]
                    .as_array()
                    .and_then(|a| a.first())
                    .ok_or_else(|| anyhow!("Empty todayRecord from leetcode.cn"))?;
                let qn = &rec["question"];
                Ok(DailyChallenge {
                    date: rec["date"].as_str().unwrap_or("").to_string(),
                    user_status: rec["userStatus"].as_str().map(|s| s.to_string()),
                    question_id: qn["questionId"].as_str().unwrap_or("").to_string(),
                    frontend_id: qn["questionFrontendId"].as_str().unwrap_or("").to_string(),
                    title: qn["title"].as_str().unwrap_or("").to_string(),
                    translated_title: qn["translatedTitle"].as_str().map(|s| s.to_string()),
                    title_slug: qn["titleSlug"].as_str().unwrap_or("").to_string(),
                    difficulty: Difficulty::from_str_loose(qn["difficulty"].as_str().unwrap_or("Medium")),
                })
            }
            Endpoint::Com => {
                let q = r#"
query questionOfToday {
  activeDailyCodingChallengeQuestion {
    date
    userStatus
    question {
      questionId
      questionFrontendId
      title
      titleSlug
      difficulty
    }
  }
}
"#;
                let resp = self
                    .graphql(endpoint, session, Some("questionOfToday"), q, json!({}))
                    .await?;
                let rec = &resp["data"]["activeDailyCodingChallengeQuestion"];
                if rec.is_null() {
                    return Err(anyhow!("Empty activeDailyCodingChallengeQuestion from leetcode.com"));
                }
                let qn = &rec["question"];
                Ok(DailyChallenge {
                    date: rec["date"].as_str().unwrap_or("").to_string(),
                    user_status: rec["userStatus"].as_str().map(|s| s.to_string()),
                    question_id: qn["questionId"].as_str().unwrap_or("").to_string(),
                    frontend_id: qn["questionFrontendId"].as_str().unwrap_or("").to_string(),
                    title: qn["title"].as_str().unwrap_or("").to_string(),
                    translated_title: None,
                    title_slug: qn["titleSlug"].as_str().unwrap_or("").to_string(),
                    difficulty: Difficulty::from_str_loose(qn["difficulty"].as_str().unwrap_or("Medium")),
                })
            }
        }
    }

    /// Picks a random problem slug matching optional difficulty and unsolved-only filters.
    /// Uses LeetCode's server-side random query first, with a random-offset list fallback
    /// so non-premium users skip paid-only problems cleanly.
    pub async fn fetch_random_question(
        &self,
        endpoint: Endpoint,
        session: Option<&UserSession>,
        difficulty: Option<Difficulty>,
        unsolved_only: bool,
        exclude_slug: Option<&str>,
    ) -> Result<String> {
        let is_premium = session.map(|s| s.is_premium).unwrap_or(false);
        let status_filter = if unsolved_only && session.is_some() {
            Some(ProblemStatus::Todo)
        } else {
            None
        };

        let mut filters = serde_json::Map::new();
        if let Some(diff) = difficulty {
            let d = match diff {
                Difficulty::Easy => "EASY",
                Difficulty::Medium => "MEDIUM",
                Difficulty::Hard => "HARD",
            };
            filters.insert("difficulty".to_string(), json!(d));
        }
        if let Some(ProblemStatus::Todo) = status_filter {
            filters.insert("status".to_string(), json!("NOT_STARTED"));
        }

        let variables = json!({
            "categorySlug": "",
            "filters": Value::Object(filters)
        });

        for _ in 0..4 {
            match endpoint {
                Endpoint::Cn => {
                    let q = r#"
query problemsetRandomFilteredQuestion($categorySlug: String!, $filters: QuestionListFilterInput) {
  problemsetRandomFilteredQuestion(categorySlug: $categorySlug, filters: $filters)
}
"#;
                    if let Ok(resp) = self
                        .graphql(
                            endpoint,
                            session,
                            Some("problemsetRandomFilteredQuestion"),
                            q,
                            variables.clone(),
                        )
                        .await
                    {
                        if let Some(slug) = resp["data"]["problemsetRandomFilteredQuestion"]
                            .as_str()
                            .filter(|s| !s.trim().is_empty())
                        {
                            if exclude_slug != Some(slug) {
                                return Ok(slug.to_string());
                            }
                        }
                    }
                }
                Endpoint::Com => {
                    let q = r#"
query randomQuestion($categorySlug: String, $filters: QuestionListFilterInput) {
  randomQuestion(categorySlug: $categorySlug, filters: $filters) {
    titleSlug
    isPaidOnly
  }
}
"#;
                    if let Ok(resp) = self
                        .graphql(endpoint, session, Some("randomQuestion"), q, variables.clone())
                        .await
                    {
                        let node = &resp["data"]["randomQuestion"];
                        let slug = node["titleSlug"].as_str().unwrap_or("").trim();
                        let paid = node["isPaidOnly"].as_bool().unwrap_or(false);
                        if !slug.is_empty() && (is_premium || !paid) && exclude_slug != Some(slug) {
                            return Ok(slug.to_string());
                        }
                    }
                }
            }
        }

        // Fallback: sample a random window from the filtered problem list and pick a free problem.
        let (total, first_batch) = self
            .fetch_problem_list(endpoint, session, 0, 20, None, difficulty, status_filter, None)
            .await?;
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as usize)
            .unwrap_or(1);

        let candidates = if total > 20 {
            let max_skip = total.saturating_sub(20);
            let skip = seed % (max_skip + 1);
            self.fetch_problem_list(
                endpoint,
                session,
                skip,
                20,
                None,
                difficulty,
                status_filter,
                None,
            )
            .await
            .map(|(_, list)| list)
            .unwrap_or(first_batch)
        } else {
            first_batch
        };

        let eligible: Vec<&ProblemSummary> = candidates
            .iter()
            .filter(|p| {
                (is_premium || !p.paid_only)
                    && (!unsolved_only || p.status != ProblemStatus::Solved)
                    && exclude_slug != Some(p.title_slug.as_str())
            })
            .collect();
        if !eligible.is_empty() {
            return Ok(eligible[seed % eligible.len()].title_slug.clone());
        }
        if let Some(any) = candidates.iter().find(|p| is_premium || !p.paid_only) {
            return Ok(any.title_slug.clone());
        }
        Err(anyhow!("No matching random problem found"))
    }

    /// Fetches exact server-side Easy / Medium / Hard problem totals in one GraphQL call.
    pub async fn fetch_difficulty_counts(
        &self,
        endpoint: Endpoint,
        session: Option<&UserSession>,
    ) -> Result<DifficultyCounts> {
        let query = match endpoint {
            Endpoint::Cn => {
                r#"
query difficultyCounts {
  easy: problemsetQuestionList(categorySlug: "", limit: 1, skip: 0, filters: { difficulty: EASY }) { total }
  medium: problemsetQuestionList(categorySlug: "", limit: 1, skip: 0, filters: { difficulty: MEDIUM }) { total }
  hard: problemsetQuestionList(categorySlug: "", limit: 1, skip: 0, filters: { difficulty: HARD }) { total }
}
"#
            }
            Endpoint::Com => {
                r#"
query difficultyCounts {
  easy: questionList(categorySlug: "", limit: 1, skip: 0, filters: { difficulty: EASY }) { total: totalNum }
  medium: questionList(categorySlug: "", limit: 1, skip: 0, filters: { difficulty: MEDIUM }) { total: totalNum }
  hard: questionList(categorySlug: "", limit: 1, skip: 0, filters: { difficulty: HARD }) { total: totalNum }
}
"#
            }
        };

        let resp = self
            .graphql(endpoint, session, Some("difficultyCounts"), query, json!({}))
            .await?;
        let data = &resp["data"];
        Ok(DifficultyCounts {
            easy: data["easy"]["total"].as_u64().unwrap_or(0) as usize,
            medium: data["medium"]["total"].as_u64().unwrap_or(0) as usize,
            hard: data["hard"]["total"].as_u64().unwrap_or(0) as usize,
        })
    }

    /// Fetches exact server-side user progress (solved, tried, and solved by difficulty) in one call.
    pub async fn fetch_user_progress(
        &self,
        endpoint: Endpoint,
        session: &UserSession,
    ) -> Result<UserProgressCounts> {
        let query = match endpoint {
            Endpoint::Cn => {
                r#"
query userProgressCounts {
  ac: problemsetQuestionList(categorySlug: "", limit: 1, skip: 0, filters: { status: AC }) { total }
  tried: problemsetQuestionList(categorySlug: "", limit: 1, skip: 0, filters: { status: TRIED }) { total }
  easyAc: problemsetQuestionList(categorySlug: "", limit: 1, skip: 0, filters: { status: AC, difficulty: EASY }) { total }
  medAc: problemsetQuestionList(categorySlug: "", limit: 1, skip: 0, filters: { status: AC, difficulty: MEDIUM }) { total }
  hardAc: problemsetQuestionList(categorySlug: "", limit: 1, skip: 0, filters: { status: AC, difficulty: HARD }) { total }
}
"#
            }
            Endpoint::Com => {
                r#"
query userProgressCounts {
  ac: questionList(categorySlug: "", limit: 1, skip: 0, filters: { status: AC }) { total: totalNum }
  tried: questionList(categorySlug: "", limit: 1, skip: 0, filters: { status: TRIED }) { total: totalNum }
  easyAc: questionList(categorySlug: "", limit: 1, skip: 0, filters: { status: AC, difficulty: EASY }) { total: totalNum }
  medAc: questionList(categorySlug: "", limit: 1, skip: 0, filters: { status: AC, difficulty: MEDIUM }) { total: totalNum }
  hardAc: questionList(categorySlug: "", limit: 1, skip: 0, filters: { status: AC, difficulty: HARD }) { total: totalNum }
}
"#
            }
        };

        let resp = self
            .graphql(endpoint, Some(session), Some("userProgressCounts"), query, json!({}))
            .await?;
        let data = &resp["data"];
        Ok(UserProgressCounts {
            solved: data["ac"]["total"].as_u64().unwrap_or(0) as usize,
            tried: data["tried"]["total"].as_u64().unwrap_or(0) as usize,
            easy_solved: data["easyAc"]["total"].as_u64().unwrap_or(0) as usize,
            medium_solved: data["medAc"]["total"].as_u64().unwrap_or(0) as usize,
            hard_solved: data["hardAc"]["total"].as_u64().unwrap_or(0) as usize,
        })
    }

    /// Fetches official topic tag groups (CN: 7 groups / 71 tags with counts; COM: all official tags).
    pub async fn fetch_topic_tag_groups(
        &self,
        endpoint: Endpoint,
        session: Option<&UserSession>,
    ) -> Result<Vec<TagCategoryGroup>> {
        match endpoint {
            Endpoint::Cn => {
                let q = r#"
query questionTagTypeWithTags {
  questionTagTypeWithTags {
    name
    transName
    tagRelation {
      questionNum
      tag {
        name
        slug
        nameTranslated
      }
    }
  }
}
"#;
                let resp = self
                    .graphql(endpoint, session, Some("questionTagTypeWithTags"), q, json!({}))
                    .await?;
                let arr = resp["data"]["questionTagTypeWithTags"]
                    .as_array()
                    .ok_or_else(|| anyhow!("Empty questionTagTypeWithTags"))?;

                let mut groups = Vec::with_capacity(arr.len());
                for g in arr {
                    let name = g["name"].as_str().unwrap_or("").to_string();
                    let trans = g["transName"]
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| s.to_string());
                    let mut tags = Vec::new();
                    if let Some(rels) = g["tagRelation"].as_array() {
                        for r in rels {
                            let t = &r["tag"];
                            let slug = t["slug"].as_str().unwrap_or("").to_string();
                            if slug.is_empty() {
                                continue;
                            }
                            let qnum = r["questionNum"].as_u64().map(|n| n as usize);
                            tags.push(TopicTagInfo {
                                name: t["name"].as_str().unwrap_or(&slug).to_string(),
                                translated_name: t["nameTranslated"]
                                    .as_str()
                                    .filter(|s| !s.trim().is_empty())
                                    .map(|s| s.to_string()),
                                slug,
                                question_num: qnum,
                            });
                        }
                    }
                    tags.sort_by(|a, b| {
                        b.question_num
                            .unwrap_or(0)
                            .cmp(&a.question_num.unwrap_or(0))
                            .then_with(|| a.slug.cmp(&b.slug))
                    });
                    if !tags.is_empty() {
                        groups.push(TagCategoryGroup {
                            name,
                            translated_name: trans,
                            tags,
                        });
                    }
                }
                Ok(groups)
            }
            Endpoint::Com => {
                let q = r#"
query questionTopicTags {
  questionTopicTags {
    edges {
      node {
        name
        slug
      }
    }
  }
}
"#;
                let resp = self
                    .graphql(endpoint, session, Some("questionTopicTags"), q, json!({}))
                    .await?;
                let edges = resp["data"]["questionTopicTags"]["edges"]
                    .as_array()
                    .ok_or_else(|| anyhow!("Empty questionTopicTags"))?;

                let mut tags = Vec::with_capacity(edges.len());
                for e in edges {
                    let n = &e["node"];
                    let slug = n["slug"].as_str().unwrap_or("").to_string();
                    if slug.is_empty() {
                        continue;
                    }
                    tags.push(TopicTagInfo {
                        name: n["name"].as_str().unwrap_or(&slug).to_string(),
                        translated_name: None,
                        slug,
                        question_num: None,
                    });
                }
                Ok(vec![TagCategoryGroup {
                    name: "All Topics".to_string(),
                    translated_name: Some("全部标签".to_string()),
                    tags,
                }])
            }
        }
    }

    /// Fetches available official LeetCode study plans (filtering out VIP-only plans unless user is premium).
    pub async fn fetch_official_study_plans(
        &self,
        endpoint: Endpoint,
        session: Option<&UserSession>,
    ) -> Result<Vec<StudyPlanSummary>> {
        let q_cats = "query studyPlanV2Catalogs { studyPlanV2Catalogs { slug name } }";
        let resp = self
            .graphql(endpoint, session, Some("studyPlanV2Catalogs"), q_cats, json!({}))
            .await?;
        let cats = resp["data"]["studyPlanV2Catalogs"]
            .as_array()
            .cloned()
            .unwrap_or_default();

        let is_premium = session.map(|s| s.is_premium).unwrap_or(false);
        let q_plans = r#"
query studyPlansV2ByCatalog($catalogSlug: String!) {
  studyPlansV2ByCatalog(catalogSlug: $catalogSlug, offset: 0, limit: 50) {
    total
    studyPlans {
      slug
      name
      questionNum
      premiumOnly
    }
  }
}
"#;

        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for c in cats {
            let Some(cat_slug) = c["slug"].as_str() else {
                continue;
            };
            if let Ok(r) = self
                .graphql(
                    endpoint,
                    session,
                    Some("studyPlansV2ByCatalog"),
                    q_plans,
                    json!({ "catalogSlug": cat_slug }),
                )
                .await
            {
                if let Some(arr) = r["data"]["studyPlansV2ByCatalog"]["studyPlans"].as_array() {
                    for p in arr {
                        let slug = p["slug"].as_str().unwrap_or("").to_string();
                        let premium_only = p["premiumOnly"].as_bool().unwrap_or(false);
                        if slug.is_empty() || (premium_only && !is_premium) || !seen.insert(slug.clone()) {
                            continue;
                        }
                        out.push(StudyPlanSummary {
                            slug,
                            name: p["name"].as_str().unwrap_or("").to_string(),
                            question_num: p["questionNum"].as_u64().unwrap_or(0) as usize,
                            premium_only,
                        });
                    }
                }
            }
        }
        Ok(out)
    }

    /// Fetches a study plan's full subgroup structure and questions (e.g., Hot 100 / Top Interview 150).
    pub async fn fetch_study_plan_detail(
        &self,
        endpoint: Endpoint,
        session: Option<&UserSession>,
        plan_slug: &str,
        zh: bool,
    ) -> Result<StudyPlanDetail> {
        let query = match endpoint {
            Endpoint::Cn => {
                r#"
query studyPlanV2Detail($slug: String!) {
  studyPlanV2Detail(planSlug: $slug) {
    slug
    name
    questionNum
    premiumOnly
    planSubGroups {
      slug
      name
      questionNum
      questions {
        questionFrontendId
        title
        titleSlug
        translatedTitle
        difficulty
        paidOnly
        status
      }
    }
  }
}
"#
            }
            Endpoint::Com => {
                r#"
query studyPlanV2Detail($slug: String!) {
  studyPlanV2Detail(planSlug: $slug) {
    slug
    name
    questionNum
    premiumOnly
    planSubGroups {
      slug
      name
      questionNum
      questions {
        questionFrontendId
        title
        titleSlug
        difficulty
        paidOnly
        status
      }
    }
  }
}
"#
            }
        };

        let resp = self
            .graphql(
                endpoint,
                session,
                Some("studyPlanV2Detail"),
                query,
                json!({ "slug": plan_slug }),
            )
            .await?;
        let det = &resp["data"]["studyPlanV2Detail"];
        if det.is_null() {
            return Err(anyhow!(if zh {
                format!("未找到题单 '{plan_slug}'（请检查 slug 或站点是否正确）")
            } else {
                format!("Study plan '{plan_slug}' not found (check slug or active endpoint)")
            }));
        }

        let mut sub_groups = Vec::new();
        if let Some(sgs) = det["planSubGroups"].as_array() {
            for sg in sgs {
                let mut questions = Vec::new();
                if let Some(qs) = sg["questions"].as_array() {
                    for item in qs {
                        let slug = item["titleSlug"].as_str().unwrap_or("").to_string();
                        if slug.is_empty() {
                            continue;
                        }
                        questions.push(ProblemSummary {
                            frontend_id: item["questionFrontendId"].as_str().unwrap_or("").to_string(),
                            title: item["title"].as_str().unwrap_or("").to_string(),
                            title_cn: item["translatedTitle"]
                                .as_str()
                                .filter(|s| !s.trim().is_empty())
                                .map(|s| s.to_string()),
                            title_slug: slug,
                            difficulty: Difficulty::from_str_loose(
                                item["difficulty"].as_str().unwrap_or("Medium"),
                            ),
                            ac_rate: 0.0,
                            paid_only: item["paidOnly"].as_bool().unwrap_or(false),
                            status: ProblemStatus::from_api(item["status"].as_str()),
                            topic_tags: Vec::new(),
                        });
                    }
                }
                if !questions.is_empty() {
                    sub_groups.push(StudyPlanSubGroup {
                        slug: sg["slug"].as_str().unwrap_or("").to_string(),
                        name: sg["name"].as_str().unwrap_or("").to_string(),
                        questions,
                    });
                }
            }
        }

        let total_q = det["questionNum"]
            .as_u64()
            .map(|n| n as usize)
            .unwrap_or_else(|| sub_groups.iter().map(|g| g.questions.len()).sum());

        Ok(StudyPlanDetail {
            slug: det["slug"].as_str().unwrap_or(plan_slug).to_string(),
            name: det["name"].as_str().unwrap_or(plan_slug).to_string(),
            question_num: total_q,
            premium_only: det["premiumOnly"].as_bool().unwrap_or(false),
            sub_groups,
        })
    }

    /// Lists the signed-in user's saved problem lists, using the CN website's read-only catalog.
    pub async fn fetch_account_favorites(&self, session: &UserSession) -> Result<AccountFavoriteCatalog> {
        if session.endpoint != Endpoint::Cn {
            return Err(anyhow!("Account favorite lists are currently supported on LeetCode CN only"));
        }
        // The CN website's catalog query does not expose paging arguments
        // (unlike favoriteQuestionList). Do not send unsupported skip/limit.
        let query = r#"
query myFavoriteList {
  userStatus { isSignedIn }
  myCollectedFavoriteList { hasMore totalLength favorites { slug name questionNumber } }
  myCreatedFavoriteList { hasMore totalLength favorites { slug name questionNumber } }
}
"#;
        let response = self.graphql(Endpoint::Cn, Some(session), Some("myFavoriteList"), query, json!({})).await?;
        parse_account_favorites(&response)
    }

    /// Loads a shared problem list without modifying the account or source list.
    pub async fn fetch_shared_list_detail(
        &self,
        endpoint: Endpoint,
        session: Option<&UserSession>,
        slug: &str,
        zh: bool,
    ) -> Result<StudyPlanDetail> {
        const PAGE_SIZE: usize = 100;
        const MAX_QUESTIONS: usize = 10_000;
        const MAX_PAGES: usize = 200;
        let unavailable = || {
            anyhow!(if zh {
                "无法读取分享题单，请确认链接有效、题单可访问，并在需要时登录。"
            } else {
                "Cannot access shared list. Check the link and access permissions, and sign in if needed."
            })
        };
        let incomplete = || {
            anyhow!(if zh {
                "分享题单数据不完整或已发生变化，请刷新后重试。"
            } else {
                "Shared list data is incomplete or has changed. Refresh and try again."
            })
        };
        let detail_query = r#"
query favoriteDetailV2($favoriteSlug: String!) {
  favoriteDetailV2(favoriteSlug: $favoriteSlug) { name questionNumber }
}
"#;
        let detail = self
            .graphql(
                endpoint,
                session,
                Some("favoriteDetailV2"),
                detail_query,
                json!({"favoriteSlug": slug}),
            )
            .await
            .map_err(|_| unavailable())?;
        let (name, total) = parse_shared_list_detail(&detail).ok_or_else(unavailable)?;
        if total == 0 {
            return Err(anyhow!(if zh {
                "此分享题单为空。"
            } else {
                "This shared list is empty."
            }));
        }
        if total > MAX_QUESTIONS {
            return Err(anyhow!(if zh {
                "分享题单超过 10,000 道题，无法完整导入。"
            } else {
                "This shared list exceeds the 10,000-question import limit."
            }));
        }
        let translated = if endpoint == Endpoint::Cn {
            "translatedTitle"
        } else {
            ""
        };
        let query = format!(
            r#"
query favoriteQuestionList($favoriteSlug: String!, $skip: Int, $limit: Int) {{
  favoriteQuestionList(favoriteSlug: $favoriteSlug, skip: $skip, limit: $limit) {{
    totalLength
    questions {{ questionFrontendId title titleSlug {translated} difficulty paidOnly status }}
  }}
}}
"#
        );
        let mut pages = SharedListPages::new(total);
        for _ in 0..MAX_PAGES {
            if pages.questions.len() == total { break; }
            let resp = self.graphql(
                endpoint, session, Some("favoriteQuestionList"), &query,
                json!({"favoriteSlug": slug, "skip": pages.questions.len(), "limit": PAGE_SIZE}),
            ).await.map_err(|_| unavailable())?;
            pages.append(&resp).map_err(|_| incomplete())?;
        }
        if pages.questions.len() != total { return Err(incomplete()); }

        Ok(StudyPlanDetail {
            slug: format!("shared:{slug}"),
            name,
            question_num: total,
            premium_only: false,
            sub_groups: vec![StudyPlanSubGroup {
                slug: "questions".to_owned(),
                name: if zh {
                    "全部题目".to_owned()
                } else {
                    "All questions".to_owned()
                },
                questions: pages.questions,
            }],
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn fetch_problem_list(
        &self,
        endpoint: Endpoint,
        session: Option<&UserSession>,
        skip: usize,
        limit: usize,
        search_keywords: Option<&str>,
        difficulty_filter: Option<Difficulty>,
        status_filter: Option<ProblemStatus>,
        tag_filter: Option<&str>,
    ) -> Result<(usize, Vec<ProblemSummary>)> {
        let mut filters = serde_json::Map::new();
        if let Some(kw) = search_keywords {
            let trimmed = kw.trim();
            if !trimmed.is_empty() {
                filters.insert("searchKeywords".to_string(), json!(trimmed));
            }
        }
        if let Some(diff) = difficulty_filter {
            let d = match diff {
                Difficulty::Easy => "EASY",
                Difficulty::Medium => "MEDIUM",
                Difficulty::Hard => "HARD",
            };
            filters.insert("difficulty".to_string(), json!(d));
        }
        if let Some(st) = status_filter {
            let s = match st {
                ProblemStatus::Solved => "AC",
                ProblemStatus::Attempted => "TRIED",
                ProblemStatus::Todo => "NOT_STARTED",
            };
            filters.insert("status".to_string(), json!(s));
        }
        if let Some(tag) = tag_filter {
            let trimmed = tag.trim();
            if !trimmed.is_empty() {
                filters.insert("tags".to_string(), json!([trimmed]));
            }
        }

        let variables = json!({
            "categorySlug": "",
            "limit": limit,
            "skip": skip,
            "filters": Value::Object(filters)
        });

        let query = match endpoint {
            Endpoint::Cn => {
                r#"
query problemsetQuestionList($categorySlug: String, $limit: Int, $skip: Int, $filters: QuestionListFilterInput) {
  problemsetQuestionList(categorySlug: $categorySlug, limit: $limit, skip: $skip, filters: $filters) {
    total
    questions {
      frontendQuestionId
      title
      titleCn
      titleSlug
      difficulty
      acRate
      paidOnly
      status
      topicTags {
        name
        nameTranslated
        slug
      }
    }
  }
}
"#
            }
            Endpoint::Com => {
                r#"
query problemsetQuestionList($categorySlug: String, $limit: Int, $skip: Int, $filters: QuestionListFilterInput) {
  problemsetQuestionList: questionList(categorySlug: $categorySlug, limit: $limit, skip: $skip, filters: $filters) {
    total: totalNum
    questions: data {
      frontendQuestionId: questionFrontendId
      title
      titleSlug
      difficulty
      acRate
      paidOnly: isPaidOnly
      status
      topicTags {
        name
        slug
      }
    }
  }
}
"#
            }
        };

        let resp = self
            .graphql(endpoint, session, Some("problemsetQuestionList"), query, variables)
            .await?;
        let list = &resp["data"]["problemsetQuestionList"];
        let total = list["total"].as_u64().unwrap_or(0) as usize;
        let arr = list["questions"]
            .as_array()
            .ok_or_else(|| anyhow!("Missing questions array in problemsetQuestionList"))?;

        let mut problems = Vec::with_capacity(arr.len());
        for item in arr {
            let raw_ac = item["acRate"].as_f64().unwrap_or(0.0);
            let ac_rate = if endpoint == Endpoint::Cn && raw_ac <= 1.0 {
                raw_ac * 100.0
            } else {
                raw_ac
            };
            let tags = item["topicTags"]
                .as_array()
                .map(|ts| {
                    ts.iter()
                        .map(|t| TopicTag {
                            name: t["name"].as_str().unwrap_or("").to_string(),
                            translated_name: t["nameTranslated"]
                                .as_str()
                                .or_else(|| t["translatedName"].as_str())
                                .map(|s| s.to_string()),
                            slug: t["slug"].as_str().unwrap_or("").to_string(),
                        })
                        .collect()
                })
                .unwrap_or_default();

            problems.push(ProblemSummary {
                frontend_id: item["frontendQuestionId"]
                    .as_str()
                    .unwrap_or("")
                    .to_string(),
                title: item["title"].as_str().unwrap_or("").to_string(),
                title_cn: item["titleCn"].as_str().map(|s| s.to_string()),
                title_slug: item["titleSlug"].as_str().unwrap_or("").to_string(),
                difficulty: Difficulty::from_str_loose(
                    item["difficulty"].as_str().unwrap_or("Medium"),
                ),
                ac_rate,
                paid_only: item["paidOnly"].as_bool().unwrap_or(false),
                status: ProblemStatus::from_api(item["status"].as_str()),
                topic_tags: tags,
            });
        }

        Ok((total, problems))
    }

    pub async fn fetch_problem_detail(
        &self,
        endpoint: Endpoint,
        session: Option<&UserSession>,
        title_slug: &str,
        zh: bool,
    ) -> Result<ProblemDetail> {
        let query = match endpoint {
            Endpoint::Cn => {
                r#"
query questionData($titleSlug: String!) {
  question(titleSlug: $titleSlug) {
    questionId
    questionFrontendId
    title
    translatedTitle
    titleSlug
    difficulty
    content
    translatedContent
    sampleTestCase
    exampleTestcases
    codeSnippets {
      lang
      langSlug
      code
    }
    hints
    topicTags {
      name
      translatedName
      slug
    }
    stats
    likes
    dislikes
  }
}
"#
            }
            Endpoint::Com => {
                r#"
query questionData($titleSlug: String!) {
  question(titleSlug: $titleSlug) {
    questionId
    questionFrontendId
    title
    titleSlug
    difficulty
    content
    sampleTestCase
    exampleTestcases
    codeSnippets {
      lang
      langSlug
      code
    }
    hints
    topicTags {
      name
      slug
    }
    stats
    likes
    dislikes
  }
}
"#
            }
        };

        let resp = self
            .graphql(
                endpoint,
                session,
                Some("questionData"),
                query,
                json!({ "titleSlug": title_slug }),
            )
            .await?;

        let q = &resp["data"]["question"];
        if q.is_null() {
            return Err(anyhow!(if zh {
                format!("题目不存在或需要会员权限: {title_slug}")
            } else {
                format!("Problem not found or requires Premium: {title_slug}")
            }));
        }

        let stats_val: Value = q["stats"]
            .as_str()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or(Value::Null);

        let snippets = q["codeSnippets"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .map(|s| CodeSnippet {
                        lang: s["lang"].as_str().unwrap_or("").to_string(),
                        lang_slug: s["langSlug"].as_str().unwrap_or("").to_string(),
                        code: s["code"].as_str().unwrap_or("").to_string(),
                    })
                    .collect()
            })
            .unwrap_or_default();

        let hints = q["hints"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|h| h.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();

        let tags = q["topicTags"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .map(|t| TopicTag {
                        name: t["name"].as_str().unwrap_or("").to_string(),
                        translated_name: t["translatedName"].as_str().map(|s| s.to_string()),
                        slug: t["slug"].as_str().unwrap_or("").to_string(),
                    })
                    .collect()
            })
            .unwrap_or_default();

        Ok(ProblemDetail {
            question_id: q["questionId"].as_str().unwrap_or("").to_string(),
            frontend_id: q["questionFrontendId"].as_str().unwrap_or("").to_string(),
            title: q["title"].as_str().unwrap_or("").to_string(),
            translated_title: q["translatedTitle"].as_str().map(|s| s.to_string()),
            title_slug: q["titleSlug"].as_str().unwrap_or(title_slug).to_string(),
            difficulty: Difficulty::from_str_loose(q["difficulty"].as_str().unwrap_or("Medium")),
            content: q["content"].as_str().map(|s| s.to_string()),
            translated_content: q["translatedContent"].as_str().map(|s| s.to_string()),
            sample_test_case: q["sampleTestCase"].as_str().unwrap_or("").to_string(),
            example_testcases: q["exampleTestcases"].as_str().unwrap_or("").to_string(),
            code_snippets: snippets,
            hints,
            topic_tags: tags,
            likes: q["likes"].as_i64().unwrap_or(0),
            dislikes: q["dislikes"].as_i64().unwrap_or(0),
            ac_rate_text: stats_val["acRate"].as_str().unwrap_or("-").to_string(),
            total_accepted: stats_val["totalAccepted"].as_str().unwrap_or("-").to_string(),
            total_submission: stats_val["totalSubmission"].as_str().unwrap_or("-").to_string(),
            endpoint,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn fetch_solution_list(
        &self,
        endpoint: Endpoint,
        session: Option<&UserSession>,
        question_slug: &str,
        order_idx: usize,
        lang_tag: Option<&str>,
        user_input: Option<&str>,
        skip: usize,
        first: usize,
    ) -> Result<(usize, Vec<SolutionSummary>)> {
        let tag_slugs: Vec<String> = lang_tag
            .filter(|s| !s.trim().is_empty())
            .map(|s| vec![s.to_string()])
            .unwrap_or_default();
        let search_kw = user_input
            .map(str::trim)
            .filter(|s| !s.is_empty());

        match endpoint {
            Endpoint::Cn => {
                let order_by = match order_idx {
                    1 => "MOST_UPVOTE",
                    2 => "MOST_RECENT",
                    _ => "DEFAULT",
                };
                let query = r#"
query questionSolutionArticles($questionSlug: String!, $first: Int, $skip: Int, $orderBy: SolutionArticleOrderBy, $tagSlugs: [String!], $userInput: String) {
  questionSolutionArticles(questionSlug: $questionSlug, first: $first, skip: $skip, orderBy: $orderBy, tagSlugs: $tagSlugs, userInput: $userInput) {
    totalNum
    edges {
      node {
        slug
        title
        summary
        hitCount
        byLeetcode
        author {
          username
          profile { realName }
        }
        reactionsV2 {
          count
          reactionType
        }
        tags {
          name
          nameTranslated
          slug
        }
      }
    }
  }
}
"#;
                let resp = self
                    .graphql(
                        endpoint,
                        session,
                        Some("questionSolutionArticles"),
                        query,
                        json!({
                            "questionSlug": question_slug,
                            "first": first,
                            "skip": skip,
                            "orderBy": order_by,
                            "tagSlugs": tag_slugs,
                            "userInput": search_kw
                        }),
                    )
                    .await?;
                let container = &resp["data"]["questionSolutionArticles"];
                let total = container["totalNum"].as_u64().unwrap_or(0) as usize;
                let edges = container["edges"].as_array().cloned().unwrap_or_default();
                let mut list = Vec::with_capacity(edges.len());
                for e in edges {
                    let n = &e["node"];
                    let upvotes = n["reactionsV2"]
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .filter(|r| {
                                    r["reactionType"].as_str() == Some("UPVOTE")
                                        || r["reactionType"].as_str() == Some("AWESOME")
                                })
                                .filter_map(|r| r["count"].as_i64())
                                .sum()
                        })
                        .unwrap_or(0);
                    let author = n["author"]["profile"]["realName"]
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| n["author"]["username"].as_str())
                        .unwrap_or("LeetCode")
                        .to_string();
                    let tags = n["tags"]
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|t| {
                                    t["nameTranslated"]
                                        .as_str()
                                        .filter(|s| !s.trim().is_empty())
                                        .or_else(|| t["name"].as_str())
                                        .map(|s| s.to_string())
                                })
                                .take(5)
                                .collect()
                        })
                        .unwrap_or_default();
                    list.push(SolutionSummary {
                        slug: n["slug"].as_str().unwrap_or("").to_string(),
                        topic_id: None,
                        title: n["title"].as_str().unwrap_or("").to_string(),
                        summary: n["summary"].as_str().unwrap_or("").to_string(),
                        author,
                        by_leetcode: n["byLeetcode"].as_bool().unwrap_or(false),
                        upvotes,
                        hit_count: n["hitCount"].as_i64().unwrap_or(0),
                        tags,
                    });
                }
                Ok((total, list))
            }
            Endpoint::Com => {
                let order_by = match order_idx {
                    1 => "MOST_VOTES",
                    2 => "MOST_RECENT",
                    _ => "HOT",
                };
                let query = r#"
query ugcArticleSolutionArticles($questionSlug: String!, $orderBy: ArticleOrderByEnum, $first: Int, $skip: Int, $tagSlugs: [String!], $userInput: String) {
  ugcArticleSolutionArticles(questionSlug: $questionSlug, orderBy: $orderBy, first: $first, skip: $skip, tagSlugs: $tagSlugs, userInput: $userInput) {
    totalNum
    edges {
      node {
        topicId
        slug
        title
        summary
        hitCount
        isLeetcode
        reactions {
          count
          reactionType
        }
        author { userName }
        tags { name slug }
      }
    }
  }
}
"#;
                let resp = self
                    .graphql(
                        endpoint,
                        session,
                        Some("ugcArticleSolutionArticles"),
                        query,
                        json!({
                            "questionSlug": question_slug,
                            "orderBy": order_by,
                            "first": first,
                            "skip": skip,
                            "tagSlugs": tag_slugs,
                            "userInput": search_kw
                        }),
                    )
                    .await?;
                let container = &resp["data"]["ugcArticleSolutionArticles"];
                let total = container["totalNum"].as_u64().unwrap_or(0) as usize;
                let edges = container["edges"].as_array().cloned().unwrap_or_default();
                let mut list = Vec::with_capacity(edges.len());
                for e in edges {
                    let n = &e["node"];
                    let topic_id = n.get("topicId").and_then(|v| match v {
                        Value::Number(num) => Some(num.to_string()),
                        Value::String(s) => Some(s.clone()),
                        _ => None,
                    });
                    let upvotes = n["reactions"]
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .filter(|r| r["reactionType"].as_str() == Some("UPVOTE"))
                                .filter_map(|r| r["count"].as_i64())
                                .sum()
                        })
                        .unwrap_or(0);
                    let tags = n["tags"]
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|t| t["name"].as_str().map(|s| s.to_string()))
                                .take(5)
                                .collect()
                        })
                        .unwrap_or_default();
                    list.push(SolutionSummary {
                        slug: n["slug"].as_str().unwrap_or("").to_string(),
                        topic_id,
                        title: n["title"].as_str().unwrap_or("").to_string(),
                        summary: n["summary"].as_str().unwrap_or("").to_string(),
                        author: n["author"]["userName"]
                            .as_str()
                            .unwrap_or("LeetCode")
                            .to_string(),
                        by_leetcode: n["isLeetcode"].as_bool().unwrap_or(false),
                        upvotes,
                        hit_count: n["hitCount"].as_i64().unwrap_or(0),
                        tags,
                    });
                }
                Ok((total, list))
            }
        }
    }

    pub async fn fetch_solution_article(
        &self,
        endpoint: Endpoint,
        session: Option<&UserSession>,
        question_slug: &str,
        summary: &SolutionSummary,
        zh: bool,
    ) -> Result<SolutionArticle> {
        match endpoint {
            Endpoint::Cn => {
                let query = r#"
query solutionDetailArticle($slug: String!) {
  solutionArticle(slug: $slug) {
    slug
    title
    content
    byLeetcode
    author {
      username
      profile { realName }
    }
    reactionsV2 { count reactionType }
    tags { name nameTranslated slug }
  }
}
"#;
                let resp = self
                    .graphql(
                        endpoint,
                        session,
                        Some("solutionDetailArticle"),
                        query,
                        json!({ "slug": summary.slug }),
                    )
                    .await?;
                let art = &resp["data"]["solutionArticle"];
                if art.is_null() {
                    return Err(anyhow!(if zh {
                        "题解不存在或需要登录查看"
                    } else {
                        "Solution not found or requires sign-in"
                    }));
                }
                let content = art["content"].as_str().unwrap_or("").to_string();
                let author = art["author"]["profile"]["realName"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| art["author"]["username"].as_str())
                    .unwrap_or(&summary.author)
                    .to_string();
                Ok(SolutionArticle {
                    slug: summary.slug.clone(),
                    topic_id: None,
                    title: art["title"]
                        .as_str()
                        .unwrap_or(&summary.title)
                        .to_string(),
                    author,
                    by_leetcode: art["byLeetcode"]
                        .as_bool()
                        .unwrap_or(summary.by_leetcode),
                    upvotes: summary.upvotes,
                    tags: summary.tags.clone(),
                    content,
                    web_url: summary.web_url(endpoint, question_slug),
                })
            }
            Endpoint::Com => {
                let query = r#"
query ugcArticleSolutionArticle($slug: String, $topicId: ID) {
  ugcArticleSolutionArticle(slug: $slug, topicId: $topicId) {
    topicId
    slug
    title
    content
    author { userName }
  }
}
"#;
                let resp = self
                    .graphql(
                        endpoint,
                        session,
                        Some("ugcArticleSolutionArticle"),
                        query,
                        json!({
                            "slug": summary.slug,
                            "topicId": summary.topic_id
                        }),
                    )
                    .await?;
                let art = &resp["data"]["ugcArticleSolutionArticle"];
                if art.is_null() {
                    return Err(anyhow!("Solution article not found or requires Premium"));
                }
                let content = art["content"].as_str().unwrap_or("").to_string();
                Ok(SolutionArticle {
                    slug: summary.slug.clone(),
                    topic_id: summary.topic_id.clone(),
                    title: art["title"]
                        .as_str()
                        .unwrap_or(&summary.title)
                        .to_string(),
                    author: art["author"]["userName"]
                        .as_str()
                        .unwrap_or(&summary.author)
                        .to_string(),
                    by_leetcode: summary.by_leetcode,
                    upvotes: summary.upvotes,
                    tags: summary.tags.clone(),
                    content,
                    web_url: summary.web_url(endpoint, question_slug),
                })
            }
        }
    }

    pub async fn find_slug_by_frontend_id(
        &self,
        endpoint: Endpoint,
        session: Option<&UserSession>,
        frontend_id: &str,
    ) -> Result<Option<String>> {
        let (_, list) = self
            .fetch_problem_list(endpoint, session, 0, 20, Some(frontend_id), None, None, None)
            .await?;
        let target = frontend_id.trim();
        for p in &list {
            if p.frontend_id.eq_ignore_ascii_case(target) {
                return Ok(Some(p.title_slug.clone()));
            }
        }
        Ok(list.into_iter().next().map(|p| p.title_slug))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn run_test(
        &self,
        endpoint: Endpoint,
        session: &UserSession,
        detail: &ProblemDetail,
        lang: &str,
        typed_code: &str,
        data_input: &str,
        zh: bool,
    ) -> Result<JudgeResult> {
        let url = format!(
            "{}/problems/{}/interpret_solution/",
            endpoint.base_url(),
            detail.title_slug
        );
        let referer = format!("{}/problems/{}/", endpoint.base_url(), detail.title_slug);
        let mut headers = self.build_headers(endpoint, Some(session), Some(&referer));
        headers.insert("x-requested-with", HeaderValue::from_static("XMLHttpRequest"));

        let payload = json!({
            "lang": lang,
            "question_id": detail.question_id,
            "typed_code": typed_code,
            "data_input": data_input
        });

        let resp = self
            .http
            .post(&url)
            .headers(headers)
            .json(&payload)
            .send()
            .await
            .context("Failed to send interpret_solution request")?;

        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            let err_detail = extract_http_error(status, &text, zh);
            return Err(anyhow!(if zh {
                format!("运行测试失败 (HTTP {}): {}", status.as_u16(), err_detail)
            } else {
                format!("Test run failed (HTTP {}): {}", status.as_u16(), err_detail)
            }));
        }
        let body: Value = serde_json::from_str(&text).context("Invalid interpret_solution JSON")?;
        let interpret_id = body
            .get("interpret_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("Missing interpret_id in response: {text}"))?;

        self.poll_check(
            endpoint,
            session,
            interpret_id,
            false,
            detail,
            lang,
            Some(data_input),
            zh,
        )
        .await
    }

    pub async fn submit_solution(
        &self,
        endpoint: Endpoint,
        session: &UserSession,
        detail: &ProblemDetail,
        lang: &str,
        typed_code: &str,
        zh: bool,
    ) -> Result<JudgeResult> {
        let url = format!(
            "{}/problems/{}/submit/",
            endpoint.base_url(),
            detail.title_slug
        );
        let referer = format!("{}/problems/{}/", endpoint.base_url(), detail.title_slug);
        let mut headers = self.build_headers(endpoint, Some(session), Some(&referer));
        headers.insert("x-requested-with", HeaderValue::from_static("XMLHttpRequest"));

        let payload = json!({
            "lang": lang,
            "question_id": detail.question_id,
            "typed_code": typed_code
        });

        let resp = self
            .http
            .post(&url)
            .headers(headers)
            .json(&payload)
            .send()
            .await
            .context("Failed to send submit request")?;

        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            let err_detail = extract_http_error(status, &text, zh);
            return Err(anyhow!(if zh {
                format!("提交代码失败 (HTTP {}): {}", status.as_u16(), err_detail)
            } else {
                format!("Submission failed (HTTP {}): {}", status.as_u16(), err_detail)
            }));
        }
        let body: Value = serde_json::from_str(&text).context("Invalid submit JSON")?;
        let sub_id = match body.get("submission_id") {
            Some(Value::Number(n)) => n.to_string(),
            Some(Value::String(s)) => s.clone(),
            _ => return Err(anyhow!("Missing submission_id in response: {text}")),
        };

        self.poll_check(endpoint, session, &sub_id, true, detail, lang, None, zh)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn poll_check(
        &self,
        endpoint: Endpoint,
        session: &UserSession,
        check_id: &str,
        is_submit: bool,
        detail: &ProblemDetail,
        lang: &str,
        custom_input: Option<&str>,
        zh: bool,
    ) -> Result<JudgeResult> {
        let url = format!("{}/submissions/detail/{}/check/", endpoint.base_url(), check_id);
        let referer = format!("{}/problems/{}/", endpoint.base_url(), detail.title_slug);
        let headers = self.build_headers(endpoint, Some(session), Some(&referer));

        for attempt in 0..45 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(900)).await;
            }
            let resp = self.http.get(&url).headers(headers.clone()).send().await?;
            if !resp.status().is_success() {
                continue;
            }
            let val: Value = resp.json().await?;
            let state = val
                .get("state")
                .and_then(|v| v.as_str())
                .unwrap_or("PENDING")
                .to_string();
            if state == "PENDING" || state == "STARTED" {
                continue;
            }

            let status_code = val.get("status_code").and_then(|v| v.as_i64()).unwrap_or(-1);
            let status_msg = val
                .get("status_msg")
                .and_then(|v| v.as_str())
                .unwrap_or(&state)
                .to_string();
            let run_success = val
                .get("run_success")
                .and_then(|v| v.as_bool())
                .unwrap_or(status_code == 10);
            let correct_answer = val.get("correct_answer").and_then(|v| v.as_bool());

            let status_runtime = val
                .get("status_runtime")
                .and_then(|v| v.as_str())
                .unwrap_or("N/A")
                .to_string();
            let runtime_percentile = val.get("runtime_percentile").and_then(|v| v.as_f64());
            let status_memory = val
                .get("status_memory")
                .and_then(|v| v.as_str())
                .unwrap_or("N/A")
                .to_string();
            let memory_percentile = val.get("memory_percentile").and_then(|v| v.as_f64());

            let total_correct = val.get("total_correct").and_then(|v| v.as_i64());
            let total_testcases = val.get("total_testcases").and_then(|v| v.as_i64());

            let compile_error = val
                .get("compile_error")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            let full_compile_error = val
                .get("full_compile_error")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            let runtime_error = val
                .get("runtime_error")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            let full_runtime_error = val
                .get("full_runtime_error")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());

            let last_testcase = val
                .get("last_testcase")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .or_else(|| custom_input.map(|s| s.to_string()));
            let input_formatted = val
                .get("input_formatted")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());

            let code_output = extract_string_list(val.get("code_answer").or_else(|| val.get("code_output")));
            let expected_output = extract_string_list(
                val.get("expected_code_answer")
                    .or_else(|| val.get("expected_output")),
            );
            let std_output = extract_string_list(
                val.get("std_output_list")
                    .or_else(|| val.get("std_output")),
            );

            let submission_id = val
                .get("submission_id")
                .and_then(|v| match v {
                    Value::String(s) => Some(s.clone()),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                })
                .or_else(|| Some(check_id.to_string()));

            return Ok(JudgeResult {
                is_submit,
                problem_id: detail.frontend_id.clone(),
                problem_slug: detail.title_slug.clone(),
                problem_title: detail.display_title_for(zh).to_string(),
                lang: lang.to_string(),
                state,
                status_code,
                status_msg,
                run_success,
                correct_answer,
                status_runtime,
                runtime_percentile,
                status_memory,
                memory_percentile,
                total_correct,
                total_testcases,
                compile_error,
                full_compile_error,
                runtime_error,
                full_runtime_error,
                last_testcase,
                input_formatted,
                code_output,
                expected_output,
                std_output,
                submission_id,
                timestamp: current_time_label(),
            });
        }

        Err(anyhow!(if zh {
            "判题轮询超时，请稍后在力扣网页端查看提交记录"
        } else {
            "Judge polling timed out; please check your submission history on LeetCode"
        }))
    }

    /// Downloads a remote HTTPS image for Winc's `winc/putImage` native display.
    ///
    /// Security & privacy safeguards:
    /// - Enforces HTTPS on every hop (max 5 manual redirects).
    /// - Resolves DNS before connecting, rejects all non-public/local/private IPs, and pins
    ///   the verified public addresses to prevent SSRF and DNS rebinding.
    /// - Sends no cookies; sends `Referer` only to official LeetCode domains (omitted for
    ///   third-party image hosts referenced in community solutions).
    /// - Caps response size at 2.5 MiB so base64 JSON stays well within Winc's 4 MiB limit.
    pub async fn fetch_image_bytes(&self, url: &str) -> Result<(&'static str, Vec<u8>)> {
        const MAX_IMAGE_BYTES: usize = 2_500_000;
        let mut current = reqwest::Url::parse(url)
            .map_err(|e| anyhow!("Invalid image URL {url}: {e}"))?;

        for _hop in 0..=5 {
            if !is_safe_remote_image_parsed_url(&current) {
                return Err(anyhow!("Blocked unsafe image URL: {current}"));
            }
            let host = current
                .host_str()
                .ok_or_else(|| anyhow!("Missing image host: {current}"))?
                .to_string();
            let port = current.port_or_known_default().unwrap_or(443);

            let resolved: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
                .await
                .with_context(|| format!("DNS lookup failed for {host}"))?
                .collect();
            if resolved.is_empty()
                || resolved
                    .iter()
                    .any(|a| !is_allowed_resolved_image_ip(a.ip()))
            {
                return Err(anyhow!("Blocked non-public address for image host: {host}"));
            }

            let pinned_client = Client::builder()
                .user_agent(BROWSER_UA)
                .redirect(reqwest::redirect::Policy::none())
                .resolve_to_addrs(&host, &resolved)
                .timeout(Duration::from_secs(15))
                .connect_timeout(Duration::from_secs(10))
                .build()
                .context("failed to build pinned image HTTP client")?;

            let mut req = pinned_client.get(current.clone());
            if let Some(referer) = leetcode_image_referer(&host) {
                req = req.header(reqwest::header::REFERER, referer);
            }
            let mut resp = req.send().await?;

            if resp.status().is_redirection() {
                let loc = resp
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .ok_or_else(|| anyhow!("Redirect missing Location header for {current}"))?;
                current = current
                    .join(loc)
                    .map_err(|e| anyhow!("Invalid redirect URL {loc}: {e}"))?;
                continue;
            }

            if !resp.status().is_success() {
                return Err(anyhow!("HTTP {} fetching image {}", resp.status(), current));
            }
            if let Some(cl) = resp.content_length() {
                if cl as usize > MAX_IMAGE_BYTES {
                    return Err(anyhow!("Image exceeds 2.5 MiB limit"));
                }
            }

            let content_type = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_ascii_lowercase();

            let mut bytes = Vec::new();
            while let Some(chunk) = resp.chunk().await? {
                if bytes.len() + chunk.len() > MAX_IMAGE_BYTES {
                    return Err(anyhow!("Image exceeds 2.5 MiB limit"));
                }
                bytes.extend_from_slice(&chunk);
            }
            if bytes.is_empty() {
                return Err(anyhow!("Empty image body"));
            }

            let mime = detect_image_mime(&bytes, &content_type, current.as_str())
                .ok_or_else(|| anyhow!("Unsupported image format for {current}"))?;
            return Ok((mime, bytes));
        }

        Err(anyhow!("Too many redirects fetching image {url}"))
    }
}

fn detect_image_mime(bytes: &[u8], content_type: &str, url: &str) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    let head = std::str::from_utf8(&bytes[..bytes.len().min(256)]).unwrap_or("");
    if head.contains("<svg") || content_type.contains("image/svg") {
        return Some("image/svg+xml");
    }
    if content_type.contains("image/png") {
        return Some("image/png");
    }
    if content_type.contains("image/jpeg") || content_type.contains("image/jpg") {
        return Some("image/jpeg");
    }
    if content_type.contains("image/gif") {
        return Some("image/gif");
    }
    if content_type.contains("image/webp") {
        return Some("image/webp");
    }
    let lower = url.to_ascii_lowercase();
    if lower.contains(".png") {
        Some("image/png")
    } else if lower.contains(".jpg") || lower.contains(".jpeg") {
        Some("image/jpeg")
    } else if lower.contains(".gif") {
        Some("image/gif")
    } else if lower.contains(".webp") {
        Some("image/webp")
    } else if lower.contains(".svg") {
        Some("image/svg+xml")
    } else {
        None
    }
}

fn extract_string_list(val: Option<&Value>) -> Vec<String> {
    match val {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect(),
        Some(Value::String(s)) if !s.is_empty() => vec![s.clone()],
        _ => Vec::new(),
    }
}

fn extract_http_error(status: reqwest::StatusCode, body: &str, zh: bool) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        if let Some(err) = v.get("error").and_then(|e| e.as_str()).filter(|s| !s.trim().is_empty()) {
            return err.to_string();
        }
        if let Some(detail) = v
            .get("detail")
            .and_then(|e| e.as_str())
            .filter(|s| !s.trim().is_empty())
        {
            return detail.to_string();
        }
    }
    let trimmed = body.trim();
    if !trimmed.is_empty() && !trimmed.starts_with('<') {
        return trimmed.chars().take(240).collect();
    }
    match status.as_u16() {
        429 => {
            if zh {
                "请求过于频繁（力扣限流），请等待几秒后重试".to_string()
            } else {
                "Too many requests (rate-limited by LeetCode). Please wait a few seconds and retry"
                    .to_string()
            }
        }
        401 | 403 => {
            if zh {
                "登录状态已失效或 Cookie 已过期，请重新登录".to_string()
            } else {
                "Session expired or unauthorized. Please sign in again".to_string()
            }
        }
        500..=599 => {
            if zh {
                "力扣服务器暂时不可用，请稍后重试".to_string()
            } else {
                "LeetCode server temporarily unavailable. Please try again later".to_string()
            }
        }
        _ => {
            if zh {
                "请求失败，请稍后重试".to_string()
            } else {
                "Request failed; please try again later".to_string()
            }
        }
    }
}

pub fn parse_cookie_input(raw: &str, zh: bool) -> Result<(String, String)> {
    let mut cleaned = raw.trim().replace(['\r', '\n'], "; ");
    if let Some(rest) = cleaned
        .strip_prefix("Cookie:")
        .or_else(|| cleaned.strip_prefix("cookie:"))
    {
        cleaned = rest.trim().to_string();
    }

    if cleaned.is_empty() {
        return Err(anyhow!(if zh {
            "Cookie 不能为空"
        } else {
            "Cookie cannot be empty"
        }));
    }

    // If the user pasted only the bare LEETCODE_SESSION value without '='
    if !cleaned.contains('=') {
        return Ok((format!("LEETCODE_SESSION={cleaned}"), String::new()));
    }

    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut has_session = false;
    let mut csrf = String::new();

    for part in cleaned.split(';') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        if let Some((k, v)) = p.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("LEETCODE_SESSION") && !val.is_empty() {
                has_session = true;
                pairs.push(("LEETCODE_SESSION".to_string(), val.to_string()));
            } else if key.eq_ignore_ascii_case("csrftoken") && !val.is_empty() {
                csrf = val.to_string();
                pairs.push(("csrftoken".to_string(), val.to_string()));
            } else if !key.is_empty() {
                pairs.push((key.to_string(), val.to_string()));
            }
        }
    }

    if !has_session {
        return Err(anyhow!(if zh {
            "未在输入中找到 LEETCODE_SESSION。请从浏览器 F12 Network 的任意力扣请求头中复制完整 Cookie。"
        } else {
            "LEETCODE_SESSION not found. Please copy the full Cookie header from browser DevTools Network tab."
        }));
    }

    let cookie_header = pairs
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ");

    Ok((cookie_header, csrf))
}

pub fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Returns `true` for HTTPS image URLs that do not target local/private hosts or IP literals.
/// DNS resolution is additionally validated against [`is_public_ip`] before connecting.
pub fn is_safe_remote_image_url(url: &str) -> bool {
    reqwest::Url::parse(url)
        .map(|u| is_safe_remote_image_parsed_url(&u))
        .unwrap_or(false)
}

fn is_safe_remote_image_parsed_url(url: &reqwest::Url) -> bool {
    if url.scheme() != "https" {
        return false;
    }
    let Some(raw_host) = url.host_str() else {
        return false;
    };
    let h = raw_host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if h.is_empty()
        || h == "localhost"
        || h.ends_with(".localhost")
        || h.ends_with(".local")
        || h.ends_with(".internal")
    {
        return false;
    }
    if let Ok(ip) = h.parse::<std::net::IpAddr>() {
        return is_public_ip(ip);
    }
    true
}

fn is_public_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let o = v4.octets();
            let is_cgnat = o[0] == 100 && (o[1] & 0xC0) == 64;
            let is_benchmark = o[0] == 198 && (o[1] & 0xFE) == 18;
            let is_reserved = o[0] >= 240;
            let is_this_net = o[0] == 0;
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                || is_cgnat
                || is_benchmark
                || is_reserved
                || is_this_net)
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_ip(std::net::IpAddr::V4(v4));
            }
            let segs = v6.segments();
            let is_ula = (segs[0] & 0xFE00) == 0xFC00;
            let is_link_local = (segs[0] & 0xFFC0) == 0xFE80;
            let is_site_local = (segs[0] & 0xFFC0) == 0xFEC0;
            let is_doc = segs[0] == 0x2001 && segs[1] == 0x0DB8;
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || is_ula
                || is_link_local
                || is_site_local
                || is_doc)
        }
    }
}

/// Allows public IPs plus `198.18.0.0/15` (RFC 2544) when resolved from a real HTTPS hostname,
/// so users running local TUN Fake-IP proxies (e.g., Clash / Mihomo / Sing-box / Surge) can
/// still load remote images while all private, loopback, link-local, and CGNAT ranges stay blocked.
fn is_allowed_resolved_image_ip(ip: std::net::IpAddr) -> bool {
    if is_public_ip(ip) {
        return true;
    }
    match ip {
        std::net::IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 198 && (o[1] & 0xFE) == 18
        }
        std::net::IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map(|v4| {
                let o = v4.octets();
                o[0] == 198 && (o[1] & 0xFE) == 18
            })
            .unwrap_or(false),
    }
}

fn leetcode_image_referer(host: &str) -> Option<&'static str> {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    if h == "leetcode.cn"
        || h.ends_with(".leetcode.cn")
        || h == "leetcode-cn.com"
        || h.ends_with(".leetcode-cn.com")
    {
        Some("https://leetcode.cn/")
    } else if h == "leetcode.com" || h.ends_with(".leetcode.com") {
        Some("https://leetcode.com/")
    } else {
        None
    }
}

fn current_time_label() -> String {
    let secs = now_epoch_secs();
    // Simple UTC+8 HH:MM:SS display without pulling chrono crate
    let day_secs = (secs + 8 * 3600) % 86400;
    let h = day_secs / 3600;
    let m = (day_secs % 3600) / 60;
    let s = day_secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

fn parse_account_favorites(response: &Value) -> Result<AccountFavoriteCatalog> {
    if has_graphql_errors(response) {
        return Err(anyhow!("Incomplete account list catalog"));
    }
    if response["data"]["userStatus"]["isSignedIn"].as_bool() != Some(true) {
        return Err(anyhow!("Account session expired — please sign in again"));
    }
    let mut lists = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut partial = false;
    for (key, collected) in [("myCollectedFavoriteList", true), ("myCreatedFavoriteList", false)] {
        let group = &response["data"][key];
        let items = group["favorites"].as_array().ok_or_else(|| anyhow!("Favorite lists unavailable"))?;
        let total = group["totalLength"].as_u64().and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| anyhow!("Favorite list count unavailable"))?;
        let has_more = group["hasMore"].as_bool().ok_or_else(|| anyhow!("Missing pagination status"))?;
        if items.len() > total || has_more != (items.len() < total) {
            return Err(anyhow!("Inconsistent favorite list catalog"));
        }
        // A server-capped catalog is still useful, but must not be presented
        // as complete. The user can view missing lists on LeetCode's website
        // or import an accessible shared URL manually.
        partial |= has_more;
        let mut group_seen = std::collections::HashSet::new();
        for item in items {
            let slug = item["slug"].as_str().filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
                .ok_or_else(|| anyhow!("Invalid favorite list identifier"))?;
            let name = item["name"].as_str().filter(|s| !s.trim().is_empty()).ok_or_else(|| anyhow!("Missing favorite list name"))?;
            let question_num = item["questionNumber"].as_u64().and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| anyhow!("Missing favorite question count"))?;
            if !group_seen.insert(slug) { return Err(anyhow!("Duplicate account favorite list")); }
            if seen.insert(slug.to_owned()) {
                lists.push(AccountFavorite { slug: slug.to_owned(), name: name.to_owned(), question_num, collected });
            }
        }
    }
    Ok(AccountFavoriteCatalog { lists, partial })
}

fn has_graphql_errors(resp: &Value) -> bool {
    resp["errors"]
        .as_array()
        .is_some_and(|errors| !errors.is_empty())
}

fn parse_shared_list_detail(resp: &Value) -> Option<(String, usize)> {
    if has_graphql_errors(resp) {
        return None;
    }
    let detail = &resp["data"]["favoriteDetailV2"];
    let name = detail["name"].as_str()?.trim();
    let total = usize::try_from(detail["questionNumber"].as_u64()?).ok()?;
    if name.is_empty() {
        return None;
    }
    Some((name.to_owned(), total))
}

fn parse_shared_list_page(resp: &Value) -> Result<(usize, Vec<ProblemSummary>)> {
    if has_graphql_errors(resp) {
        return Err(anyhow!("Partial shared list response"));
    }
    let list = &resp["data"]["favoriteQuestionList"];
    let total = list["totalLength"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| anyhow!("Missing shared list total"))?;
    let items = list["questions"]
        .as_array()
        .ok_or_else(|| anyhow!("Missing shared list questions"))?;
    let questions = items
        .iter()
        .map(|item| {
            let required = |field: &str| {
                item[field]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| anyhow!("Missing shared list question field: {field}"))
            };
            Ok(ProblemSummary {
                frontend_id: required("questionFrontendId")?.to_owned(),
                title: required("title")?.to_owned(),
                title_cn: item["translatedTitle"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                title_slug: required("titleSlug")?.to_owned(),
                difficulty: Difficulty::from_str_loose(required("difficulty")?),
                ac_rate: 0.0,
                paid_only: item["paidOnly"].as_bool().unwrap_or(false),
                status: ProblemStatus::from_api(item["status"].as_str()),
                topic_tags: Vec::new(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((total, questions))
}

struct SharedListPages {
    total: usize,
    questions: Vec<ProblemSummary>,
    seen: std::collections::HashSet<String>,
}

impl SharedListPages {
    fn new(total: usize) -> Self {
        Self {
            total,
            questions: Vec::new(),
            seen: std::collections::HashSet::new(),
        }
    }

    fn append(&mut self, resp: &Value) -> Result<()> {
        let (total, page) = parse_shared_list_page(resp)?;
        if total != self.total
            || page.is_empty()
            || page.len() > total.saturating_sub(self.questions.len())
        {
            return Err(anyhow!("Invalid shared list pagination"));
        }
        for item in page {
            if !self.seen.insert(item.title_slug.clone()) {
                return Err(anyhow!("Duplicate shared list question"));
            }
            self.questions.push(item);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn favorite_group(total: usize, more: bool, slugs: &[&str]) -> Value {
        let favorites: Vec<_> = slugs.iter().map(|slug| json!({"slug":slug,"name":slug,"questionNumber":0})).collect();
        json!({"hasMore":more,"totalLength":total,"favorites":favorites})
    }

    fn favorite_catalog(collected: Value, created: Value) -> Value {
        json!({"data":{"userStatus":{"isSignedIn":true},"myCollectedFavoriteList":collected,"myCreatedFavoriteList":created}})
    }

    #[test]
    fn account_favorites_keep_order_deduplicate_and_keep_empty_lists() {
        let catalog = favorite_catalog(favorite_group(2, false, &["z", "a"]), favorite_group(2, false, &["mine", "z"]));
        let result = parse_account_favorites(&catalog).unwrap();
        assert!(!result.partial);
        assert_eq!(result.lists.iter().map(|item| item.slug.as_str()).collect::<Vec<_>>(), ["z", "a", "mine"]);
        assert!(result.lists[0].collected);
        assert!(!result.lists[2].collected);
        assert_eq!(result.lists[2].question_num, 0);
    }

    #[test]
    fn account_favorites_report_server_capped_catalog_without_discarding_available_lists() {
        let catalog = favorite_catalog(favorite_group(3, true, &["a", "b"]), favorite_group(1, false, &["mine"]));
        let result = parse_account_favorites(&catalog).unwrap();
        assert!(result.partial);
        assert_eq!(result.lists.iter().map(|item| item.slug.as_str()).collect::<Vec<_>>(), ["a", "b", "mine"]);
    }

    #[test]
    fn account_favorites_reject_inconsistent_duplicate_or_expired_catalogs() {
        for group in [favorite_group(1, false, &["a", "b"]), favorite_group(3, false, &["a"]),
            favorite_group(1, true, &["a"]), favorite_group(2, false, &["a", "a"])] {
            assert!(parse_account_favorites(&favorite_catalog(group, favorite_group(0, false, &[]))).is_err());
        }
        assert!(parse_account_favorites(&json!({"data":null})).is_err());
        let mut stale = favorite_catalog(favorite_group(0, false, &[]), favorite_group(0, false, &[]));
        stale["data"]["userStatus"]["isSignedIn"] = json!(false);
        assert!(parse_account_favorites(&stale).unwrap_err().to_string().contains("sign in"));
    }

    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    #[test]
    fn shared_list_page_parses_questions_and_rejects_incomplete_rows() {
        let payload = json!({"data":{"favoriteQuestionList":{"totalLength":2,"questions":[
            {"questionFrontendId":"42","title":"Trapping Rain Water","titleSlug":"trapping-rain-water","translatedTitle":"接雨水","difficulty":"Hard","paidOnly":false,"status":"AC"}
        ]}}});
        let (total, questions) = parse_shared_list_page(&payload).unwrap();
        assert_eq!(total, 2);
        assert_eq!(questions[0].frontend_id, "42");
        assert_eq!(questions[0].title_slug, "trapping-rain-water");
        let empty = json!({"data":{"favoriteQuestionList":{"totalLength":0,"questions":[]}}});
        assert_eq!(parse_shared_list_page(&empty).unwrap().0, 0);
        assert!(parse_shared_list_page(&json!({"data":null})).is_err());
        assert!(parse_shared_list_page(
            &json!({"data":{"favoriteQuestionList":{"totalLength":1,"questions":[{}]}}})
        )
        .is_err());
    }

    #[test]
    fn shared_list_page_rejects_partial_graphql_response() {
        let response = json!({
            "data": {"favoriteQuestionList": {"totalLength": 1, "questions": [
                {"questionFrontendId":"42","title":"Trapping Rain Water","titleSlug":"trapping-rain-water","difficulty":"Hard"}
            ]}},
            "errors": [{"message": "Partial response"}]
        });
        assert!(parse_shared_list_page(&response).is_err());
    }

    #[test]
    fn shared_list_metadata_requires_real_name_and_count() {
        let data =
            json!({"data":{"favoriteDetailV2":{"name":"Graph practice","questionNumber":150}}});
        assert_eq!(
            parse_shared_list_detail(&data),
            Some(("Graph practice".into(), 150))
        );
        for bad in [
            json!({"data":{"favoriteDetailV2":null}}),
            json!({"data":{"favoriteDetailV2":{"name":"","questionNumber":150}}}),
            json!({"data":{"favoriteDetailV2":{"name":"Graph practice"}}}),
            json!({"data":data["data"],"errors":[{"message":"Partial response"}]}),
        ] {
            assert!(parse_shared_list_detail(&bad).is_none());
        }
    }

    fn shared_list_test_page(total: usize, ids: &[&str]) -> Value {
        let questions: Vec<_> = ids
            .iter()
            .map(|id| {
                json!({
                    "questionFrontendId":id, "title":id, "titleSlug":id, "difficulty":"Easy",
                    "paidOnly":false, "status":"TO_DO"
                })
            })
            .collect();
        json!({"data":{"favoriteQuestionList":{"totalLength":total,"questions":questions}}})
    }

    #[test]
    fn shared_list_pagination_preserves_order_and_rejects_bad_pages() {
        let mut pages = SharedListPages::new(3);
        pages
            .append(&shared_list_test_page(3, &["9", "2"]))
            .unwrap();
        pages.append(&shared_list_test_page(3, &["1"])).unwrap();
        assert_eq!(
            pages
                .questions
                .iter()
                .map(|q| q.title_slug.as_str())
                .collect::<Vec<_>>(),
            ["9", "2", "1"]
        );

        for invalid in [
            shared_list_test_page(3, &[]),
            shared_list_test_page(3, &["9"]),
            shared_list_test_page(3, &["1", "2", "3"]),
            shared_list_test_page(2, &["1"]),
        ] {
            let mut pages = SharedListPages::new(3);
            pages
                .append(&shared_list_test_page(3, &["9", "2"]))
                .unwrap();
            assert!(pages.append(&invalid).is_err());
        }
    }

    #[test]
    fn allows_public_https_images_and_blocks_private_or_http() {
        assert!(is_safe_remote_image_url(
            "https://pic.leetcode.cn/1700000000-abc-demo.png"
        ));
        assert!(is_safe_remote_image_url(
            "https://assets.leetcode.com/uploads/2020/01/01/tree.jpg"
        ));
        assert!(is_safe_remote_image_url(
            "https://raw.githubusercontent.com/example/repo/main/diagram.png"
        ));
        assert!(!is_safe_remote_image_url(
            "http://pic.leetcode.cn/insecure.png"
        ));
        assert!(!is_safe_remote_image_url("https://localhost/secret.png"));
        assert!(!is_safe_remote_image_url("https://127.0.0.1/internal.png"));
        assert!(!is_safe_remote_image_url("https://10.0.0.5/intranet.png"));
        assert!(!is_safe_remote_image_url("https://192.168.1.1/router.png"));
        assert!(!is_safe_remote_image_url("https://169.254.169.254/latest"));
        assert!(!is_safe_remote_image_url("https://[::1]/loopback.png"));

        assert!(is_public_ip(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))));
        assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1))));
        assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::new(172, 16, 0, 1))));
        // Literal 198.18/15 URLs remain blocked, while DNS-resolved Fake-IP TUN addresses are allowed.
        assert!(!is_safe_remote_image_url("https://198.19.4.241/fake.png"));
        assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::new(198, 19, 4, 241))));
        assert!(is_allowed_resolved_image_ip(IpAddr::V4(Ipv4Addr::new(
            198, 19, 4, 241
        ))));
        assert!(!is_allowed_resolved_image_ip(IpAddr::V4(Ipv4Addr::new(
            192, 168, 1, 1
        ))));
        assert!(!is_allowed_resolved_image_ip(IpAddr::V4(Ipv4Addr::new(
            169, 254, 169, 254
        ))));
        assert!(!is_public_ip(IpAddr::V6(Ipv6Addr::LOCALHOST)));
        assert!(!is_public_ip(IpAddr::V6(
            "::ffff:127.0.0.1".parse().unwrap()
        )));
        assert!(!is_public_ip(IpAddr::V6("fe80::1".parse().unwrap())));
        assert!(!is_public_ip(IpAddr::V6("fc00::1".parse().unwrap())));

        assert_eq!(leetcode_image_referer("pic.leetcode.cn"), Some("https://leetcode.cn/"));
        assert_eq!(leetcode_image_referer("assets.leetcode.com"), Some("https://leetcode.com/"));
        assert_eq!(leetcode_image_referer("i.imgur.com"), None);
    }

    #[test]
    fn extracts_status_aware_http_errors() {
        let rate_zh = extract_http_error(reqwest::StatusCode::TOO_MANY_REQUESTS, "", true);
        assert!(rate_zh.contains("限流") && !rate_zh.contains("Cookie"));
        let rate_en = extract_http_error(reqwest::StatusCode::TOO_MANY_REQUESTS, "", false);
        assert!(rate_en.contains("rate-limited") && !rate_en.contains("sign in"));

        let auth_zh = extract_http_error(reqwest::StatusCode::FORBIDDEN, "", true);
        assert!(auth_zh.contains("Cookie") || auth_zh.contains("登录"));

        let json_err = extract_http_error(
            reqwest::StatusCode::BAD_REQUEST,
            r#"{"error":"Invalid test case"}"#,
            false,
        );
        assert_eq!(json_err, "Invalid test case");
    }
}
