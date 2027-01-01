use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

use crate::codegen::match_snippet_lang;
use crate::html2md::{
    html_to_markdown, parse_solution_segments, rewrite_markdown_images, solution_lang_matches,
    SolutionSegment,
};
use crate::models::{
    AccountFavoritesState, CrossProblemJudgeNotice, DailyChallenge, Difficulty, DifficultyCounts,
    Endpoint, JudgeResult, ProblemDetail, ProblemStatus, ProblemSummary, SavedPlanEntry,
    SolutionArticle, SolutionSummary, StudyPlanDetail, TagCategoryGroup, TopicTagInfo,
    UserProgressCounts, UserSession,
};
use crate::protocol::{
    node_button, node_clickable_card, node_code, node_column, node_heading, node_input, node_link,
    node_markdown, node_rich_text, node_row, node_select, node_separator, node_table, node_tabs,
    node_text, node_text_tone, node_tree, tree_item,
};

/// Natural sort key for LeetCode `frontend_id`:
/// - Standard numeric IDs ("1", "2", ..., "222", ..., "3530") come first in exact numeric order.
/// - Special series ("LCP 01", "LCR 001", "面试题 01.01", etc.) come after, sorted by prefix + numbers.
pub fn frontend_id_sort_key(id: &str) -> (u8, u32, String, u32, u32) {
    let trimmed = id.trim();
    if let Ok(num) = trimmed.parse::<u32>() {
        return (0, num, String::new(), 0, 0);
    }
    let mut prefix = String::new();
    let mut nums: Vec<u32> = Vec::new();
    let mut cur_num = String::new();
    for ch in trimmed.chars() {
        if ch.is_ascii_digit() {
            cur_num.push(ch);
        } else {
            if !cur_num.is_empty() {
                if let Ok(n) = cur_num.parse::<u32>() {
                    nums.push(n);
                }
                cur_num.clear();
            }
            if nums.is_empty() && !ch.is_whitespace() {
                prefix.push(ch);
            }
        }
    }
    if !cur_num.is_empty() {
        if let Ok(n) = cur_num.parse::<u32>() {
            nums.push(n);
        }
    }
    let n1 = nums.first().copied().unwrap_or(0);
    let n2 = nums.get(1).copied().unwrap_or(0);
    (1, 0, prefix, n1, n2)
}

pub fn sort_problems_naturally(problems: &mut [ProblemSummary]) {
    problems.sort_by(|a, b| {
        frontend_id_sort_key(&a.frontend_id)
            .cmp(&frontend_id_sort_key(&b.frontend_id))
            .then_with(|| a.title_slug.cmp(&b.title_slug))
    });
}

pub struct ExplorerRenderCtx<'a> {
    pub endpoint: Endpoint,
    pub zh: bool,
    pub session: Option<&'a UserSession>,
    pub daily: Option<&'a DailyChallenge>,
    pub problems: &'a [ProblemSummary],
    pub total_problems: usize,
    pub loading_catalog: bool,
    pub loading_bucket: Option<usize>,
    pub fetched_buckets: &'a HashSet<usize>,
    pub fetched_special: bool,
    pub loading_special: bool,
    pub expanded_nodes: &'a HashSet<String>,
    pub difficulty_counts: Option<DifficultyCounts>,
    pub diff_pages: &'a HashMap<(Difficulty, usize), Vec<ProblemSummary>>,
    pub loading_diff_bucket: Option<(Difficulty, usize)>,
    pub user_progress: Option<UserProgressCounts>,
    pub status_pages: &'a HashMap<(ProblemStatus, usize), Vec<ProblemSummary>>,
    pub loading_status_bucket: Option<(ProblemStatus, usize)>,
    pub tag_groups: &'a [TagCategoryGroup],
    pub loading_tags: bool,
    pub tag_pages: &'a HashMap<(String, usize), Vec<ProblemSummary>>,
    pub tag_totals: &'a HashMap<String, usize>,
    pub loading_tag_bucket: Option<&'a (String, usize)>,
    pub saved_plans: &'a [SavedPlanEntry],
    pub account_favorites: &'a AccountFavoritesState,
    pub plan_details: &'a HashMap<String, StudyPlanDetail>,
    pub custom_plan_items: &'a HashMap<String, Vec<ProblemSummary>>,
    pub loading_plan: Option<&'a str>,
    pub syncing_all: bool,
    pub sync_progress: Option<(usize, usize)>,
    pub catalog_error: Option<&'a str>,
    pub info_banner: Option<&'a str>,
    pub search_query: &'a str,
    pub remote_search_results: Option<&'a [ProblemSummary]>,
    pub searching_remote: bool,
    pub selected_tree_id: Option<&'a str>,
    pub favorites: &'a [String],
    pub recents: &'a [String],
    pub signing_in: bool,
}

pub fn build_explorer_nodes(ctx: &ExplorerRenderCtx<'_>) -> Vec<Value> {
    let cn = ctx.zh;
    let mut top_nodes: Vec<Value> = Vec::new();

    // Header row: Endpoint + user status + compact actions
    let account_span = if ctx.signing_in {
        json!({
            "text": if cn {
                format!("{} · 登录中...", ctx.endpoint.short_label())
            } else {
                format!("{} · Signing in...", ctx.endpoint.short_label())
            },
            "bold": true,
            "fg": "ansi:cyan"
        })
    } else {
        match ctx.session {
            Some(sess) => {
                let vip = if sess.is_premium { " ★" } else { "" };
                json!({
                    "text": format!("{} · {}{}", ctx.endpoint.short_label(), sess.username, vip),
                    "bold": true,
                    "fg": "ansi:green"
                })
            }
            None => json!({
                "text": if cn {
                    format!("{} · 未登录", ctx.endpoint.short_label())
                } else {
                    format!("{} · Guest", ctx.endpoint.short_label())
                },
                "bold": true,
                "fg": "ansi:yellow"
            }),
        }
    };

    let mut header_btns = vec![node_rich_text(vec![account_span])];

    if ctx.session.is_some() {
        header_btns.push(node_button(
            "btn_refresh",
            if cn { "刷新" } else { "Refresh" },
            false,
            Some("winc:refresh"),
            true,
            Some(if cn {
                "刷新题库与刷题进度"
            } else {
                "Refresh problems & progress"
            }),
            ctx.loading_catalog,
        ));
        header_btns.push(node_button(
            "btn_account_menu",
            if cn { "菜单" } else { "Menu" },
            false,
            Some("winc:settings"),
            true,
            Some(if cn {
                "账号与站点操作（切换站点 / 管理题单 / 退出登录）"
            } else {
                "Account & site actions (switch site / manage lists / sign out)"
            }),
            false,
        ));
    } else {
        header_btns.push(node_button(
            "btn_signin",
            if cn { "登录" } else { "Sign In" },
            true,
            Some("winc:key"),
            false,
            Some(if cn {
                "使用系统默认浏览器一键登录（自动获取 Cookie）"
            } else {
                "Browser auto-login (captures Cookie)"
            }),
            ctx.signing_in,
        ));
        header_btns.push(node_button(
            "btn_switch_endpoint",
            ctx.endpoint.short_label(),
            false,
            Some("winc:globe"),
            true,
            Some(if cn {
                "切换站点 (leetcode.cn ↔ leetcode.com)"
            } else {
                "Switch endpoint (leetcode.com ↔ leetcode.cn)"
            }),
            false,
        ));
        header_btns.push(node_button(
            "btn_refresh",
            if cn { "刷新" } else { "Refresh" },
            false,
            Some("winc:refresh"),
            true,
            Some(if cn {
                "刷新题库"
            } else {
                "Refresh problem list"
            }),
            ctx.loading_catalog,
        ));
    }
    top_nodes.push(node_row(4, header_btns));

    // Full-width search row (auto online search + Enter; Clear button only when typing)
    let is_searching = !ctx.search_query.trim().is_empty();
    let mut search_row = vec![node_input(
        "search_input",
        ctx.search_query,
        if cn {
            "搜题号 / 标题 / 关键词"
        } else {
            "Search ID / title / keyword"
        },
        None,
        false,
    )];
    if is_searching {
        search_row.push(node_button(
            "btn_clear_search",
            if cn { "清空" } else { "Clear" },
            false,
            Some("winc:clean"),
            true,
            Some(if cn { "清空搜索条件" } else { "Clear search" }),
            false,
        ));
    }
    top_nodes.push(node_row(4, search_row));

    if let Some(info) = ctx.info_banner {
        top_nodes.push(node_text_tone(info, "info"));
    }

    if let Some(err) = ctx.catalog_error {
        top_nodes.push(node_text_tone(err, "error"));
    }

    top_nodes.push(node_separator());

    let mut scroll_children: Vec<Value> = Vec::new();
    let footer_node: Option<Value> = if is_searching {
        let mut seen = HashSet::new();
        let mut matches: Vec<&ProblemSummary> = Vec::new();

        if let Some(remote) = ctx.remote_search_results {
            for p in remote {
                if seen.insert(p.title_slug.as_str()) {
                    matches.push(p);
                }
            }
        }
        for p in ctx.problems {
            if matches_query(p, ctx.search_query) && seen.insert(p.title_slug.as_str()) {
                matches.push(p);
            }
        }

        let q_trim = ctx.search_query.trim();
        matches.sort_by(|a, b| {
            let rank = |p: &ProblemSummary| {
                if p.frontend_id.eq_ignore_ascii_case(q_trim) {
                    0u8
                } else if p.frontend_id.starts_with(q_trim) {
                    1u8
                } else {
                    2u8
                }
            };
            rank(a)
                .cmp(&rank(b))
                .then_with(|| frontend_id_sort_key(&a.frontend_id).cmp(&frontend_id_sort_key(&b.frontend_id)))
        });

        if matches.is_empty() {
            let empty_msg = if ctx.searching_remote {
                if cn { "正在全站搜索..." } else { "Searching LeetCode..." }
            } else if cn {
                "未找到匹配题目，可更换关键字或按回车重试。"
            } else {
                "No matching problems found."
            };
            scroll_children.push(node_text(empty_msg, true));
        } else {
            let items: Vec<Value> = matches
                .iter()
                .take(200)
                .map(|p| problem_leaf_item("srch", p, cn))
                .collect();
            scroll_children.push(node_tree(
                "problem_tree",
                vec![tree_item(
                    "group:search",
                    if cn { "搜索结果" } else { "Search Results" },
                    if ctx.searching_remote {
                        Some(if cn { "全站检索中..." } else { "searching..." })
                    } else {
                        None
                    },
                    Some("winc:search"),
                    None,
                    Some(matches.len()),
                    None,
                    Some(true),
                    None,
                    Some(items),
                )],
                ctx.selected_tree_id,
            ));
        }

        let footer_label = if ctx.searching_remote {
            if cn { "全站搜索中...".to_string() } else { "Searching...".to_string() }
        } else if cn {
            format!("匹配 {} 题", matches.len())
        } else {
            format!("{} matches", matches.len())
        };
        Some(node_row(
            6,
            vec![
                node_text(&footer_label, true),
                node_button(
                    "btn_clear_search",
                    if cn { "返回全部" } else { "Back" },
                    false,
                    Some("winc:clean"),
                    false,
                    None,
                    false,
                ),
            ],
        ))
    } else if ctx.loading_catalog && ctx.problems.is_empty() {
        scroll_children.push(node_text(
            if cn {
                "正在从力扣拉取题库..."
            } else {
                "Loading problems from LeetCode..."
            },
            true,
        ));
        None
    } else {
        // Unified Tree Browse Mode
        let total_overall = ctx.total_problems.max(ctx.problems.len());
        let tree_items = build_browse_tree_items(ctx, total_overall, cn);

        scroll_children.push(node_tree(
            "problem_tree",
            tree_items,
            ctx.selected_tree_id,
        ));

        // Single-line compact pinned bottom footer
        let loaded = ctx.problems.len();
        let total_all = ctx.total_problems.max(loaded);
        let all_synced = total_all > 0 && loaded >= total_all;

        let mut footer_controls: Vec<Value> = Vec::new();

        let status_label = if let Some((done, tot)) = ctx.sync_progress {
            if cn { format!("同步 {done}/{tot}") } else { format!("Sync {done}/{tot}") }
        } else if let Some(plan_slug) = ctx.loading_plan {
            if cn { format!("加载题单 {plan_slug}...") } else { format!("Loading {plan_slug}...") }
        } else if ctx.loading_tags {
            if cn { "加载标签列表...".to_string() } else { "Loading tags...".to_string() }
        } else if let Some((slug, page)) = ctx.loading_tag_bucket {
            let s = page * 100 + 1;
            let e = (page + 1) * 100;
            if cn { format!("加载标签 {slug} {s}-{e}...") } else { format!("Loading {slug} {s}-{e}...") }
        } else if let Some(b) = ctx.loading_bucket {
            let s = b * 100 + 1;
            let e = (b + 1) * 100;
            if cn { format!("加载 {s}-{e}...") } else { format!("Loading {s}-{e}...") }
        } else if ctx.loading_special {
            if cn { "加载专项题集...".to_string() } else { "Loading special...".to_string() }
        } else if let Some((diff, page)) = ctx.loading_diff_bucket {
            let s = page * 100 + 1;
            let e = (page + 1) * 100;
            if cn {
                format!("加载{} {s}-{e}...", diff.label(true))
            } else {
                format!("Loading {} {s}-{e}...", diff.label(false))
            }
        } else if let Some((st, page)) = ctx.loading_status_bucket {
            let s = page * 100 + 1;
            let e = (page + 1) * 100;
            let st_lbl = match (st, cn) {
                (ProblemStatus::Solved, true) => "已通过",
                (ProblemStatus::Attempted, true) => "尝试过",
                (ProblemStatus::Todo, true) => "未开始",
                (ProblemStatus::Solved, false) => "Solved",
                (ProblemStatus::Attempted, false) => "Tried",
                (ProblemStatus::Todo, false) => "Todo",
            };
            if cn {
                format!("加载{st_lbl} {s}-{e}...")
            } else {
                format!("Loading {st_lbl} {s}-{e}...")
            }
        } else if all_synced {
            if cn {
                format!("已同步全部 {total_all} 题")
            } else {
                format!("All {total_all} synced")
            }
        } else if cn {
            format!("已缓存 {loaded}/{total_all} 题")
        } else {
            format!("Cached {loaded}/{total_all}")
        };
        footer_controls.push(node_text(&status_label, true));

        if !all_synced {
            footer_controls.push(node_button(
                "btn_sync_all",
                if cn { "同步全库" } else { "Sync All" },
                false,
                Some("winc:sync"),
                false,
                Some(&if cn {
                    format!("后台按序同步全部 {} 题到本地缓存", total_all)
                } else {
                    format!("Sync all {} problems to local cache", total_all)
                }),
                ctx.syncing_all,
            ));
        }

        Some(node_row(4, footer_controls))
    };

    top_nodes.push(node_column(
        Some("explorer_scroll"),
        6,
        true,
        false,
        scroll_children,
    ));

    if let Some(footer) = footer_node {
        top_nodes.push(node_separator());
        top_nodes.push(footer);
    }

    top_nodes
}

fn matches_query(p: &ProblemSummary, query: &str) -> bool {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return true;
    }
    if p.frontend_id.to_ascii_lowercase().contains(&q)
        || p.title.to_ascii_lowercase().contains(&q)
        || p.title_slug.to_ascii_lowercase().contains(&q)
    {
        return true;
    }
    if let Some(ref cn_t) = p.title_cn {
        if cn_t.to_lowercase().contains(&q) {
            return true;
        }
    }
    p.topic_tags.iter().any(|t| {
        t.name.to_ascii_lowercase().contains(&q)
            || t.slug.to_ascii_lowercase().contains(&q)
            || t.translated_name
                .as_deref()
                .map(|s| s.to_lowercase().contains(&q))
                .unwrap_or(false)
    })
}

fn problem_leaf_item(prefix: &str, p: &ProblemSummary, cn: bool) -> Value {
    let lock = if p.paid_only { "🔒 " } else { "" };
    let text = format!(
        "{}{}#{} {}",
        p.status.badge(),
        lock,
        p.frontend_id,
        p.display_title(cn)
    );
    let detail = if p.ac_rate > 0.0 {
        format!("{} · {:.1}%", p.difficulty.label(cn), p.ac_rate)
    } else {
        p.difficulty.label(cn).to_string()
    };
    let mark = match p.status {
        ProblemStatus::Solved => Some("added"),
        ProblemStatus::Attempted => Some("modified"),
        ProblemStatus::Todo if p.paid_only => Some("ignored"),
        ProblemStatus::Todo => None,
    };
    let tags_str: String = p
        .topic_tags
        .iter()
        .take(4)
        .map(|t| t.display(cn))
        .collect::<Vec<_>>()
        .join(", ");
    let tooltip = if tags_str.is_empty() {
        format!("#{} {} ({})", p.frontend_id, p.display_title(cn), p.title_slug)
    } else {
        format!(
            "#{} {} — {} [{}]",
            p.frontend_id,
            p.display_title(cn),
            detail,
            tags_str
        )
    };
    tree_item(
        &format!("prob:{prefix}:{}", p.title_slug),
        &text,
        Some(&detail),
        Some("winc:file-code"),
        mark,
        None,
        Some(&tooltip),
        None,
        None,
        None,
    )
}

/// Builds ordered 100-problem buckets (`1 - 100`, `101 - 200`, ..., plus special series)
/// with Winc native `expandable: true` lazy loading.
///
/// A numbered bucket is treated as loaded only when it contains all 100 items, was explicitly
/// fetched, or the full catalog is synced; partial search hits stay marked as expandable until
/// the complete block is loaded. Collapsed buckets omit children to keep renders lightweight.
fn build_ordered_range_buckets(ctx: &ExplorerRenderCtx<'_>, cn: bool) -> Vec<Value> {
    let mut numeric_buckets: BTreeMap<usize, Vec<&ProblemSummary>> = BTreeMap::new();
    let mut special_items: Vec<&ProblemSummary> = Vec::new();
    let mut max_num: usize = 0;

    for p in ctx.problems {
        if let Ok(num) = p.frontend_id.trim().parse::<usize>() {
            if num > 0 {
                max_num = max_num.max(num);
                let b = (num - 1) / 100;
                numeric_buckets.entry(b).or_default().push(p);
                continue;
            }
        }
        special_items.push(p);
    }

    let all_synced = ctx.total_problems > 0 && ctx.problems.len() >= ctx.total_problems;

    // Estimate upper numbered problem ID dynamically (works as LeetCode grows past #4156+).
    // On CN, ~380 problems are non-numeric (LCP / LCR / 面试题); on COM all problems are numeric.
    let estimated_max_num = if all_synced {
        max_num
    } else if ctx.endpoint == Endpoint::Com {
        max_num.max(ctx.total_problems)
    } else {
        max_num.max(ctx.total_problems.saturating_sub(380))
    };
    let bucket_count = estimated_max_num.div_ceil(100).clamp(1, 60);

    let mut nodes: Vec<Value> = Vec::with_capacity(bucket_count + 1);
    for b in 0..bucket_count {
        let start = b * 100 + 1;
        let end = (b + 1) * 100;
        let label = format!("{start} - {end}");
        let bucket_id = format!("bucket:{b}");
        let is_loading = ctx.loading_bucket == Some(b);

        let items_opt = numeric_buckets.get(&b);
        let item_count = items_opt.map(|v| v.len()).unwrap_or(0);
        let is_complete = item_count >= 100 || ctx.fetched_buckets.contains(&b) || all_synced;

        if is_complete {
            // Skip trailing empty buckets if our upper estimate slightly exceeded actual max ID
            if b > 0 && item_count == 0 {
                continue;
            }
            let detail = if is_loading {
                Some(if cn { "加载中..." } else { "loading..." })
            } else {
                None
            };
            let is_expanded = ctx.expanded_nodes.contains(&bucket_id);
            let default_expanded = if b == 0 { Some(true) } else { None };
            if is_expanded {
                let children: Vec<Value> = items_opt
                    .map(|items| {
                        items
                            .iter()
                            .map(|p| problem_leaf_item(&format!("b{b}"), p, cn))
                            .collect()
                    })
                    .unwrap_or_default();
                nodes.push(tree_item(
                    &bucket_id,
                    &label,
                    detail,
                    Some("winc:folder"),
                    None,
                    Some(item_count),
                    None,
                    default_expanded,
                    None,
                    Some(children),
                ));
            } else {
                nodes.push(tree_item(
                    &bucket_id,
                    &label,
                    detail,
                    Some("winc:folder"),
                    None,
                    Some(item_count),
                    None,
                    default_expanded,
                    Some(true),
                    None,
                ));
            }
        } else {
            // Incomplete / uncached range -> draw native expand arrow (`expandable: true`);
            // expanding fetches the complete 100-problem block!
            let detail = if is_loading {
                if cn { "加载中..." } else { "loading..." }
            } else if cn {
                "展开加载"
            } else {
                "expand to load"
            };
            nodes.push(tree_item(
                &bucket_id,
                &label,
                Some(detail),
                Some("winc:folder"),
                None,
                None,
                Some(&if cn {
                    format!("点击箭头加载第 {start}-{end} 题")
                } else {
                    format!("Expand to load problems {start}-{end}")
                }),
                None,
                Some(true),
                None,
            ));
        }
    }

    // Special series (LCR / LCP / 面试题) on CN (or whenever present)
    if ctx.endpoint == Endpoint::Cn || !special_items.is_empty() {
        let special_complete = all_synced || ctx.fetched_special;
        if special_complete && !special_items.is_empty() {
            let is_expanded = ctx.expanded_nodes.contains("group:special");
            if is_expanded {
                let children: Vec<Value> = special_items
                    .iter()
                    .map(|p| problem_leaf_item("sp", p, cn))
                    .collect();
                nodes.push(tree_item(
                    "group:special",
                    if cn { "专项题集 (LCR / LCP / 面试题)" } else { "Special Series" },
                    None,
                    Some("winc:folder"),
                    None,
                    Some(special_items.len()),
                    None,
                    None,
                    None,
                    Some(children),
                ));
            } else {
                nodes.push(tree_item(
                    "group:special",
                    if cn { "专项题集 (LCR / LCP / 面试题)" } else { "Special Series" },
                    None,
                    Some("winc:folder"),
                    None,
                    Some(special_items.len()),
                    None,
                    None,
                    Some(true),
                    None,
                ));
            }
        } else if !special_complete {
            let detail = if ctx.loading_special {
                if cn { "加载中..." } else { "loading..." }
            } else if cn {
                "展开加载"
            } else {
                "expand to load"
            };
            nodes.push(tree_item(
                "group:special",
                if cn { "专项题集 (LCR / LCP / 面试题)" } else { "Special Series" },
                Some(detail),
                Some("winc:folder"),
                None,
                None,
                Some(if cn {
                    "点击箭头加载剑指 Offer (LCR) / 力扣杯 (LCP) / 程序员面试金典等专项题目"
                } else {
                    "Expand to load special series problems"
                }),
                None,
                Some(true),
                None,
            ));
        }
    }

    nodes
}

fn build_difficulty_folder(
    ctx: &ExplorerRenderCtx<'_>,
    diff: Difficulty,
    cached_for_diff: &[&ProblemSummary],
    server_total: usize,
    all_synced: bool,
    cn: bool,
) -> Value {
    let folder_id = format!("group:diff:{}", diff.key());
    let title = match (diff, cn) {
        (Difficulty::Easy, true) => "🟢 简单",
        (Difficulty::Medium, true) => "🟡 中等",
        (Difficulty::Hard, true) => "🔴 困难",
        (Difficulty::Easy, false) => "🟢 Easy",
        (Difficulty::Medium, false) => "🟡 Medium",
        (Difficulty::Hard, false) => "🔴 Hard",
    };

    let detail_owned = if !all_synced && cached_for_diff.len() < server_total && !cached_for_diff.is_empty() {
        Some(if cn {
            format!("已缓存 {}", cached_for_diff.len())
        } else {
            format!("cached {}", cached_for_diff.len())
        })
    } else {
        None
    };

    if !ctx.expanded_nodes.contains(&folder_id) {
        return tree_item(
            &folder_id,
            title,
            detail_owned.as_deref(),
            None,
            None,
            Some(server_total),
            None,
            None,
            Some(true),
            None,
        );
    }

    let page_count = server_total.div_ceil(100).max(1);
    let mut sub_nodes: Vec<Value> = Vec::with_capacity(page_count);
    let d_key = diff.key();

    for page in 0..page_count {
        let p_start = page * 100 + 1;
        let p_end = ((page + 1) * 100).min(server_total.max(p_start));
        let sub_id = format!("diff_bucket:{d_key}:{page}");
        let sub_label = format!("{p_start} - {p_end}");
        let is_loading = ctx.loading_diff_bucket == Some((diff, page));

        if all_synced {
            let lo = page * 100;
            let hi = ((page + 1) * 100).min(cached_for_diff.len());
            if lo >= hi {
                continue;
            }
            let slice = &cached_for_diff[lo..hi];
            if ctx.expanded_nodes.contains(&sub_id) {
                let children: Vec<Value> = slice
                    .iter()
                    .map(|p| problem_leaf_item(&format!("d{d_key}{page}"), p, cn))
                    .collect();
                sub_nodes.push(tree_item(
                    &sub_id,
                    &sub_label,
                    None,
                    Some("winc:folder"),
                    None,
                    Some(slice.len()),
                    None,
                    None,
                    None,
                    Some(children),
                ));
            } else {
                sub_nodes.push(tree_item(
                    &sub_id,
                    &sub_label,
                    None,
                    Some("winc:folder"),
                    None,
                    Some(slice.len()),
                    None,
                    None,
                    Some(true),
                    None,
                ));
            }
        } else if let Some(page_items) = ctx.diff_pages.get(&(diff, page)) {
            if ctx.expanded_nodes.contains(&sub_id) {
                let children: Vec<Value> = page_items
                    .iter()
                    .map(|p| problem_leaf_item(&format!("d{d_key}{page}"), p, cn))
                    .collect();
                sub_nodes.push(tree_item(
                    &sub_id,
                    &sub_label,
                    None,
                    Some("winc:folder"),
                    None,
                    Some(page_items.len()),
                    None,
                    None,
                    None,
                    Some(children),
                ));
            } else {
                sub_nodes.push(tree_item(
                    &sub_id,
                    &sub_label,
                    None,
                    Some("winc:folder"),
                    None,
                    Some(page_items.len()),
                    None,
                    None,
                    Some(true),
                    None,
                ));
            }
        } else {
            let detail = if is_loading {
                if cn { "加载中..." } else { "loading..." }
            } else if cn {
                "展开加载"
            } else {
                "expand to load"
            };
            sub_nodes.push(tree_item(
                &sub_id,
                &sub_label,
                Some(detail),
                Some("winc:folder"),
                None,
                None,
                Some(&if cn {
                    format!("点击箭头加载第 {p_start}-{p_end} 道{}题", diff.label(true))
                } else {
                    format!("Expand to load {} problems {p_start}-{p_end}", diff.label(false))
                }),
                None,
                Some(true),
                None,
            ));
        }
    }

    tree_item(
        &folder_id,
        title,
        detail_owned.as_deref(),
        None,
        None,
        Some(server_total),
        None,
        None,
        None,
        Some(sub_nodes),
    )
}

fn build_browse_tree_items(
    ctx: &ExplorerRenderCtx<'_>,
    total_overall: usize,
    cn: bool,
) -> Vec<Value> {
    let mut roots: Vec<Value> = Vec::new();

    // ---- Layer 1: Daily, Pick One & Curated Plans ----
    // 1. Daily Challenge (direct single-row entry)
    if let Some(daily) = ctx.daily {
        roots.push(daily_tree_item(daily, cn));
    }

    // 2. Pick One (random problem selector with difficulty / unsolved filter)
    roots.push(tree_item(
        "action:random",
        if cn { "随机一题" } else { "Pick One" },
        Some(if cn { "按条件抽题" } else { "random" }),
        Some("winc:run"),
        None,
        None,
        Some(if cn {
            "随机抽取一道题目（支持按未做题 / 难度筛选）"
        } else {
            "Pick a random problem (filter by unsolved or difficulty)"
        }),
        None,
        None,
        None,
    ));

    // 3. One list entry point for official plans, account lists and local lists.
    roots.push(build_study_plans_section(ctx, cn));

    // ---- Layer 2: Full Catalog (All -> Difficulty -> Tags) ----
    // 3. All Problems -> Ordered 100-problem buckets with lazy loading
    let bucket_nodes = build_ordered_range_buckets(ctx, cn);
    roots.push(tree_item(
        "group:all",
        if cn { "全部题目" } else { "All Problems" },
        None,
        Some("winc:folder"),
        None,
        Some(total_overall),
        None,
        None,
        None,
        Some(bucket_nodes),
    ));

    // 4. By Difficulty (real server counts + lazy 100-item ranges)
    let all_synced = ctx.total_problems > 0 && ctx.problems.len() >= ctx.total_problems;
    let easy_cached: Vec<&ProblemSummary> = ctx
        .problems
        .iter()
        .filter(|p| p.difficulty == Difficulty::Easy)
        .collect();
    let med_cached: Vec<&ProblemSummary> = ctx
        .problems
        .iter()
        .filter(|p| p.difficulty == Difficulty::Medium)
        .collect();
    let hard_cached: Vec<&ProblemSummary> = ctx
        .problems
        .iter()
        .filter(|p| p.difficulty == Difficulty::Hard)
        .collect();

    let easy_total = ctx
        .difficulty_counts
        .map(|c| c.easy)
        .unwrap_or(easy_cached.len())
        .max(easy_cached.len());
    let med_total = ctx
        .difficulty_counts
        .map(|c| c.medium)
        .unwrap_or(med_cached.len())
        .max(med_cached.len());
    let hard_total = ctx
        .difficulty_counts
        .map(|c| c.hard)
        .unwrap_or(hard_cached.len())
        .max(hard_cached.len());
    let diff_total = easy_total + med_total + hard_total;

    roots.push(tree_item(
        "group:difficulty",
        if cn { "按难度" } else { "Difficulty" },
        None,
        Some("winc:layers"),
        None,
        Some(diff_total),
        None,
        None,
        None,
        Some(vec![
            build_difficulty_folder(ctx, Difficulty::Easy, &easy_cached, easy_total, all_synced, cn),
            build_difficulty_folder(ctx, Difficulty::Medium, &med_cached, med_total, all_synced, cn),
            build_difficulty_folder(ctx, Difficulty::Hard, &hard_cached, hard_total, all_synced, cn),
        ]),
    ));

    // 5. By Topic Tag (official LeetCode tag groups + lazy 100-item ranges)
    roots.push(build_tags_section(ctx, cn));

    // ---- Layer 3: Personal (Progress -> Recent -> Favorites) ----
    // 6. Progress (real server-side AC/TRIED counts + on-demand 100-item lazy loading)
    let solved_cached: Vec<&ProblemSummary> = ctx
        .problems
        .iter()
        .filter(|p| p.status == ProblemStatus::Solved)
        .collect();
    let tried_cached: Vec<&ProblemSummary> = ctx
        .problems
        .iter()
        .filter(|p| p.status == ProblemStatus::Attempted)
        .collect();

    let solved_total = ctx
        .user_progress
        .map(|p| p.solved)
        .unwrap_or(solved_cached.len())
        .max(solved_cached.len());
    let tried_total = ctx
        .user_progress
        .map(|p| p.tried)
        .unwrap_or(tried_cached.len())
        .max(tried_cached.len());

    if solved_total > 0 || tried_total > 0 {
        let breakdown_detail = ctx.user_progress.and_then(|up| {
            if up.solved > 0 {
                Some(if cn {
                    format!("简{} · 中{} · 难{}", up.easy_solved, up.medium_solved, up.hard_solved)
                } else {
                    format!("E{} · M{} · H{}", up.easy_solved, up.medium_solved, up.hard_solved)
                })
            } else {
                None
            }
        });

        let mut status_children = Vec::new();
        if solved_total > 0 {
            status_children.push(build_status_folder(
                ctx,
                ProblemStatus::Solved,
                &solved_cached,
                solved_total,
                all_synced,
                cn,
            ));
        }
        if tried_total > 0 {
            status_children.push(build_status_folder(
                ctx,
                ProblemStatus::Attempted,
                &tried_cached,
                tried_total,
                all_synced,
                cn,
            ));
        }

        roots.push(tree_item(
            "group:status",
            if cn { "刷题进度" } else { "Progress" },
            breakdown_detail.as_deref(),
            Some("winc:checklist"),
            None,
            Some(solved_total + tried_total),
            None,
            None,
            None,
            Some(status_children),
        ));
    }

    // 7. Recent
    if !ctx.recents.is_empty() {
        let rec_items: Vec<Value> = ctx
            .recents
            .iter()
            .filter_map(|slug| ctx.problems.iter().find(|p| p.title_slug == *slug))
            .take(15)
            .map(|p| problem_leaf_item("rec", p, cn))
            .collect();
        if !rec_items.is_empty() {
            roots.push(tree_item(
                "group:recent",
                if cn { "最近打开" } else { "Recent" },
                None,
                Some("winc:history"),
                None,
                Some(rec_items.len()),
                None,
                None,
                None,
                Some(rec_items),
            ));
        }
    }

    // 8. Favorites
    if !ctx.favorites.is_empty() {
        let fav_items: Vec<Value> = ctx
            .favorites
            .iter()
            .filter_map(|slug| ctx.problems.iter().find(|p| p.title_slug == *slug))
            .map(|p| problem_leaf_item("fav", p, cn))
            .collect();
        if !fav_items.is_empty() {
            roots.push(tree_item(
                "group:fav",
                if cn { "我的收藏" } else { "Favorites" },
                None,
                Some("winc:check"),
                None,
                Some(fav_items.len()),
                None,
                None,
                None,
                Some(fav_items),
            ));
        }
    }

    roots
}

/// Chunk by position, not problem ID: shared and custom lists have meaningful order.
/// Build leaves only for expanded ranges, keeping large trees small.
fn build_list_question_ranges(
    questions: &[&ProblemSummary],
    list_id: &str,
    leaf_prefix: &str,
    expanded_nodes: &HashSet<String>,
    cn: bool,
) -> Vec<Value> {
    const RANGE_SIZE: usize = 100;
    if questions.len() <= RANGE_SIZE {
        return questions.iter().map(|p| problem_leaf_item(leaf_prefix, p, cn)).collect();
    }
    questions.chunks(RANGE_SIZE).enumerate().map(|(index, chunk)| {
        let start = index * RANGE_SIZE + 1;
        let label = format!("{} - {}", start, start + chunk.len() - 1);
        let id = format!("list_range:{list_id}:{index}");
        let expanded = expanded_nodes.contains(&id);
        let children = expanded.then(|| chunk.iter().map(|p| problem_leaf_item(leaf_prefix, p, cn)).collect());
        tree_item(&id, &label, None, Some("winc:folder"), None, Some(chunk.len()), None,
            Some(expanded), Some(true), children)
    }).collect()
}

fn build_account_favorites_section(ctx: &ExplorerRenderCtx<'_>, cn: bool) -> Value {
    let state = ctx.account_favorites;
    let mut children = Vec::new();
    let status = if ctx.session.is_none() {
        if cn { "登录后自动同步".to_owned() } else { "Sign in to sync".to_owned() }
    } else if state.loading {
        if cn { "同步中…".to_owned() } else { "Syncing…".to_owned() }
    } else if state.error.is_some() {
        if cn { "同步失败，请刷新或重新登录".to_owned() } else { "Sync failed; refresh or sign in again".to_owned() }
    } else if let Some(lists) = &state.lists {
        for entry in lists {
            let id = format!("account_plan:{}", entry.slug);
            let loaded = state.details.get(&entry.slug);
            let expanded = ctx.expanded_nodes.contains(&id);
            let label = match (cn, entry.collected) {
                (true, true) => "已收藏", (true, false) => "我创建的",
                (false, true) => "Collected", (false, false) => "Created",
            };
            let detail = if state.loading_details.contains(&entry.slug) {
                if cn { "加载中…".to_owned() } else { "Loading…".to_owned() }
            } else if let Some(loaded) = loaded {
                let solved = loaded.sub_groups.iter().flat_map(|g| &g.questions).filter(|p| p.status == ProblemStatus::Solved).count();
                format!("{label} · {solved}/{}", loaded.question_num)
            } else { label.to_owned() };
            let questions = if expanded {
                loaded.map(|d| {
                    let items: Vec<_> = d.sub_groups.iter().flat_map(|g| &g.questions).collect();
                    build_list_question_ranges(&items, &id, &format!("account_{}", entry.slug), ctx.expanded_nodes, cn)
                })
            } else { None };
            children.push(tree_item(&id, &entry.name, Some(&detail), Some("winc:list"), None,
                Some(loaded.map(|d| d.question_num).unwrap_or(entry.question_num)), None,
                Some(expanded), Some(entry.question_num > 0), questions));
        }
        if state.partial {
            if cn { format!("部分同步：{} 个题单，其余请查看官网", lists.len()) }
            else { format!("Partial sync: {} lists; see website for the rest", lists.len()) }
        } else if cn { format!("{} 个题单", lists.len()) } else { format!("{} lists", lists.len()) }
    } else {
        if cn { "等待同步".to_owned() } else { "Waiting to sync".to_owned() }
    };
    if ctx.session.is_some() && !state.loading {
        children.push(tree_item("action:refresh_account_favorites", if cn { "刷新我的题单" } else { "Refresh my lists" },
            None, Some("winc:refresh"), None, None, None, None, None, None));
    }
    tree_item("group:account_favorites", if cn { "我的题单" } else { "My Problem Lists" },
        Some(&status), Some("winc:list"), None, None, None,
        Some(ctx.session.is_some() && ctx.expanded_nodes.contains("group:account_favorites")), None, Some(children))
}

fn build_study_plans_section(ctx: &ExplorerRenderCtx<'_>, cn: bool) -> Value {
    let mut official_nodes = Vec::new();
    let mut local_nodes = Vec::new();

    for (p_idx, entry) in ctx.saved_plans.iter().enumerate() {
        let shared_slug = entry.slug.strip_prefix("shared:");
        // Account lists are the primary view. Hide only exact, same-site shared
        // links; the locally saved entry remains intact for use after sign-out.
        if !entry.is_custom && ctx.endpoint == Endpoint::Cn && ctx.session.is_some()
            && shared_slug.is_some_and(|slug| ctx.account_favorites.contains(slug))
        {
            continue;
        }
        let plan_nodes = if entry.is_local() {
            &mut local_nodes
        } else {
            &mut official_nodes
        };
        let plan_id = format!("plan:{}", entry.slug);
        let is_expanded = ctx.expanded_nodes.contains(&plan_id);
        let is_loading = ctx.loading_plan == Some(entry.slug.as_str());

        if entry.is_custom {
            let resolved = ctx.custom_plan_items.get(&entry.slug);
            let total = entry.problem_ids.len();
            let solved_cnt = resolved
                .map(|list| list.iter().filter(|p| p.status == ProblemStatus::Solved).count())
                .unwrap_or(0);
            let detail_text = if is_loading {
                Some(if cn { "加载中...".to_string() } else { "loading...".to_string() })
            } else if ctx.session.is_some() && resolved.is_some() && total > 0 {
                Some(if cn {
                    format!("自定义 · 已做 {solved_cnt}/{total}")
                } else {
                    format!("Custom · {solved_cnt}/{total}")
                })
            } else {
                Some(if cn { "自定义".to_string() } else { "Custom".to_string() })
            };

            if is_expanded {
                if let Some(items_list) = resolved {
                    let questions: Vec<_> = items_list.iter().collect();
                    let children = build_list_question_ranges(&questions, &plan_id, &format!("pl{p_idx}"), ctx.expanded_nodes, cn);
                    plan_nodes.push(tree_item(
                        &plan_id,
                        &entry.name,
                        detail_text.as_deref(),
                        Some("winc:list"),
                        None,
                        Some(items_list.len()),
                        None,
                        None,
                        None,
                        Some(children),
                    ));
                } else {
                    plan_nodes.push(tree_item(
                        &plan_id,
                        &entry.name,
                        detail_text.as_deref(),
                        Some("winc:list"),
                        None,
                        Some(total),
                        None,
                        None,
                        Some(true),
                        None,
                    ));
                }
            } else {
                plan_nodes.push(tree_item(
                    &plan_id,
                    &entry.name,
                    detail_text.as_deref(),
                    Some("winc:list"),
                    None,
                    Some(total),
                    None,
                    None,
                    Some(total > 0),
                    None,
                ));
            }
        } else if let Some(det) = ctx.plan_details.get(&entry.slug) {
            let solved_cnt: usize = det
                .sub_groups
                .iter()
                .flat_map(|g| g.questions.iter())
                .filter(|p| p.status == ProblemStatus::Solved)
                .count();
            let detail_text = if ctx.session.is_some() {
                Some(if cn {
                    format!("已做 {}/{}", solved_cnt, det.question_num)
                } else {
                    format!("{}/{} done", solved_cnt, det.question_num)
                })
            } else {
                None
            };

            if is_expanded {
                let children: Vec<Value> = if shared_slug.is_some() {
                    let questions: Vec<_> = det.sub_groups.iter().flat_map(|g| &g.questions).collect();
                    build_list_question_ranges(&questions, &plan_id, &format!("pl{p_idx}"), ctx.expanded_nodes, cn)
                } else if det.sub_groups.len() <= 1 {
                    det.sub_groups
                        .iter()
                        .flat_map(|g| g.questions.iter())
                        .map(|p| problem_leaf_item(&format!("pl{p_idx}"), p, cn))
                        .collect()
                } else {
                    det.sub_groups
                        .iter()
                        .enumerate()
                        .map(|(sg_idx, sg)| {
                            let sg_id = format!("plan_sg:{}:{sg_idx}", entry.slug);
                            let sg_solved = sg
                                .questions
                                .iter()
                                .filter(|p| p.status == ProblemStatus::Solved)
                                .count();
                            let sg_detail = if ctx.session.is_some() && sg_solved > 0 {
                                Some(format!("{sg_solved}/{}", sg.questions.len()))
                            } else {
                                None
                            };
                            if ctx.expanded_nodes.contains(&sg_id) {
                                let qs: Vec<Value> = sg
                                    .questions
                                    .iter()
                                    .map(|p| {
                                        problem_leaf_item(&format!("pl{p_idx}g{sg_idx}"), p, cn)
                                    })
                                    .collect();
                                tree_item(
                                    &sg_id,
                                    &sg.name,
                                    sg_detail.as_deref(),
                                    Some("winc:folder"),
                                    None,
                                    Some(sg.questions.len()),
                                    None,
                                    None,
                                    None,
                                    Some(qs),
                                )
                            } else {
                                tree_item(
                                    &sg_id,
                                    &sg.name,
                                    sg_detail.as_deref(),
                                    Some("winc:folder"),
                                    None,
                                    Some(sg.questions.len()),
                                    None,
                                    None,
                                    Some(true),
                                    None,
                                )
                            }
                        })
                        .collect()
                };
                plan_nodes.push(tree_item(
                    &plan_id,
                    &det.name,
                    detail_text.as_deref(),
                    Some("winc:list"),
                    None,
                    Some(det.question_num),
                    None,
                    None,
                    None,
                    Some(children),
                ));
            } else {
                plan_nodes.push(tree_item(
                    &plan_id,
                    &det.name,
                    detail_text.as_deref(),
                    Some("winc:list"),
                    None,
                    Some(det.question_num),
                    None,
                    None,
                    Some(true),
                    None,
                ));
            }
        } else {
            let detail = if is_loading {
                if cn { "加载中..." } else { "loading..." }
            } else if cn {
                "展开加载"
            } else {
                "expand to load"
            };
            plan_nodes.push(tree_item(
                &plan_id,
                &entry.name,
                Some(detail),
                Some("winc:list"),
                None,
                None,
                Some(&if cn {
                    format!("点击箭头加载题单「{}」", entry.name)
                } else {
                    format!("Expand to load study plan '{}'", entry.name)
                }),
                None,
                Some(true),
                None,
            ));
        }
    }

    let group = |id: &str, label: &str, nodes: Vec<Value>| {
        let count = nodes.len();
        tree_item(id, label, None, Some("winc:list"), None, Some(count), None,
            Some(count > 0 && ctx.expanded_nodes.contains(id)), None, Some(nodes))
    };
    let mut sections = vec![group("group:official_plans",
        if cn { "官方推荐" } else { "Official Plans" }, official_nodes)];
    if ctx.endpoint == Endpoint::Cn {
        sections.push(build_account_favorites_section(ctx, cn));
    }
    sections.push(group("group:local_plans",
        if cn { "本地题单" } else { "Local Lists" }, local_nodes));
    sections.push(tree_item(
        "action:manage_plans",
        if cn { "管理题单" } else { "Manage Lists" },
        Some(if cn { "添加 / 删除" } else { "add / remove" }),
        Some("winc:add"), None, None,
        Some(if cn {
            "添加官方题单、导入分享链接、新建或删除本地题单；账号题单只读"
        } else {
            "Add official plans, import shared links, create or remove local lists; account lists are read-only"
        }),
        None, None, None,
    ));
    tree_item(
        "group:plans",
        if cn { "题单" } else { "Problem Lists" },
        None, Some("winc:list"), None, None, None,
        Some(ctx.expanded_nodes.contains("group:plans")), None, Some(sections),
    )
}

fn build_tags_section(ctx: &ExplorerRenderCtx<'_>, cn: bool) -> Value {
    let total_tags: usize = ctx.tag_groups.iter().map(|g| g.tags.len()).sum();
    let tags_detail = if ctx.loading_tags {
        Some(if cn { "加载中...".to_string() } else { "loading...".to_string() })
    } else if total_tags > 0 {
        Some(if cn {
            format!("{total_tags} 个标签")
        } else {
            format!("{total_tags} tags")
        })
    } else {
        None
    };

    if !ctx.expanded_nodes.contains("group:tags") {
        return tree_item(
            "group:tags",
            if cn { "按标签" } else { "Tags" },
            tags_detail.as_deref(),
            Some("winc:tag"),
            None,
            None,
            None,
            None,
            Some(true),
            None,
        );
    }

    if ctx.tag_groups.is_empty() {
        let detail = if ctx.loading_tags {
            if cn { "加载中..." } else { "loading..." }
        } else if cn {
            "展开加载"
        } else {
            "expand to load"
        };
        return tree_item(
            "group:tags",
            if cn { "按标签" } else { "Tags" },
            Some(detail),
            Some("winc:tag"),
            None,
            None,
            None,
            None,
            Some(true),
            None,
        );
    }

    let children: Vec<Value> = if ctx.tag_groups.len() > 1 {
        ctx.tag_groups
            .iter()
            .enumerate()
            .map(|(g_idx, grp)| {
                let gid = format!("tag_group:{g_idx}");
                let grp_detail = if cn {
                    format!("{} 个标签", grp.tags.len())
                } else {
                    format!("{} tags", grp.tags.len())
                };
                if ctx.expanded_nodes.contains(&gid) {
                    let tag_nodes: Vec<Value> = grp
                        .tags
                        .iter()
                        .map(|t| build_single_tag_node(ctx, t, cn))
                        .collect();
                    tree_item(
                        &gid,
                        grp.display(cn),
                        Some(&grp_detail),
                        Some("winc:folder"),
                        None,
                        None,
                        None,
                        None,
                        None,
                        Some(tag_nodes),
                    )
                } else {
                    tree_item(
                        &gid,
                        grp.display(cn),
                        Some(&grp_detail),
                        Some("winc:folder"),
                        None,
                        None,
                        None,
                        None,
                        Some(true),
                        None,
                    )
                }
            })
            .collect()
    } else {
        ctx.tag_groups
            .first()
            .map(|g| {
                g.tags
                    .iter()
                    .map(|t| build_single_tag_node(ctx, t, cn))
                    .collect()
            })
            .unwrap_or_default()
    };

    tree_item(
        "group:tags",
        if cn { "按标签" } else { "Tags" },
        tags_detail.as_deref(),
        Some("winc:tag"),
        None,
        None,
        None,
        None,
        None,
        Some(children),
    )
}

fn build_single_tag_node(ctx: &ExplorerRenderCtx<'_>, tag: &TopicTagInfo, cn: bool) -> Value {
    let tid = format!("tag_item:{}", tag.slug);
    let known_total = ctx.tag_totals.get(&tag.slug).copied().or(tag.question_num);
    let is_loading_p0 = ctx
        .loading_tag_bucket
        .map(|(s, p)| s == &tag.slug && *p == 0)
        .unwrap_or(false);

    if !ctx.expanded_nodes.contains(&tid) {
        return tree_item(
            &tid,
            tag.display(cn),
            None,
            Some("winc:tag"),
            None,
            known_total,
            None,
            None,
            Some(true),
            None,
        );
    }

    // If total > 100 -> split cleanly into 100-item sub-buckets!
    if let Some(tot) = known_total {
        if tot > 100 {
            let page_count = tot.div_ceil(100);
            let mut sub_nodes = Vec::with_capacity(page_count);
            for page in 0..page_count {
                let p_start = page * 100 + 1;
                let p_end = ((page + 1) * 100).min(tot);
                let sub_id = format!("tag_bucket:{}:{page}", tag.slug);
                let sub_label = format!("{p_start} - {p_end}");
                let is_loading = ctx
                    .loading_tag_bucket
                    .map(|(s, p)| s == &tag.slug && *p == page)
                    .unwrap_or(false);

                if let Some(page_items) = ctx.tag_pages.get(&(tag.slug.clone(), page)) {
                    if ctx.expanded_nodes.contains(&sub_id) {
                        let qs: Vec<Value> = page_items
                            .iter()
                            .map(|p| problem_leaf_item(&format!("tg_{}_{page}", tag.slug), p, cn))
                            .collect();
                        sub_nodes.push(tree_item(
                            &sub_id,
                            &sub_label,
                            None,
                            Some("winc:folder"),
                            None,
                            Some(page_items.len()),
                            None,
                            None,
                            None,
                            Some(qs),
                        ));
                    } else {
                        sub_nodes.push(tree_item(
                            &sub_id,
                            &sub_label,
                            None,
                            Some("winc:folder"),
                            None,
                            Some(page_items.len()),
                            None,
                            None,
                            Some(true),
                            None,
                        ));
                    }
                } else {
                    let detail = if is_loading {
                        if cn { "加载中..." } else { "loading..." }
                    } else if cn {
                        "展开加载"
                    } else {
                        "expand to load"
                    };
                    sub_nodes.push(tree_item(
                        &sub_id,
                        &sub_label,
                        Some(detail),
                        Some("winc:folder"),
                        None,
                        None,
                        None,
                        None,
                        Some(true),
                        None,
                    ));
                }
            }
            return tree_item(
                &tid,
                tag.display(cn),
                None,
                Some("winc:tag"),
                None,
                Some(tot),
                None,
                None,
                None,
                Some(sub_nodes),
            );
        }
    }

    // Small tag (<= 100) or count not yet fetched (COM): load page 0 directly
    if let Some(page0) = ctx.tag_pages.get(&(tag.slug.clone(), 0)) {
        let qs: Vec<Value> = page0
            .iter()
            .map(|p| problem_leaf_item(&format!("tg_{}_0", tag.slug), p, cn))
            .collect();
        return tree_item(
            &tid,
            tag.display(cn),
            None,
            Some("winc:tag"),
            None,
            known_total.or(Some(page0.len())),
            None,
            None,
            None,
            Some(qs),
        );
    }

    tree_item(
        &tid,
        tag.display(cn),
        Some(if is_loading_p0 {
            if cn { "加载中..." } else { "loading..." }
        } else if cn {
            "展开加载"
        } else {
            "expand to load"
        }),
        Some("winc:tag"),
        None,
        known_total,
        None,
        None,
        Some(true),
        None,
    )
}

fn build_status_folder(
    ctx: &ExplorerRenderCtx<'_>,
    status: ProblemStatus,
    cached_for_status: &[&ProblemSummary],
    server_total: usize,
    all_synced: bool,
    cn: bool,
) -> Value {
    let (folder_id, title, prefix) = match status {
        ProblemStatus::Solved => (
            "group:status:solved",
            if cn { "✅ 已通过" } else { "✅ Solved" },
            "ss",
        ),
        _ => (
            "group:status:tried",
            if cn { "🟠 尝试过" } else { "🟠 Attempted" },
            "sa",
        ),
    };

    if !ctx.expanded_nodes.contains(folder_id) {
        return tree_item(
            folder_id,
            title,
            None,
            None,
            None,
            Some(server_total),
            None,
            None,
            Some(server_total > 0),
            None,
        );
    }

    // Lists with <= 100 items render directly under the status folder
    if server_total <= 100 {
        let is_loading = ctx.loading_status_bucket == Some((status, 0));
        if all_synced || cached_for_status.len() >= server_total {
            let items: Vec<Value> = cached_for_status
                .iter()
                .map(|p| problem_leaf_item(prefix, p, cn))
                .collect();
            return tree_item(
                folder_id,
                title,
                None,
                None,
                None,
                Some(server_total),
                None,
                None,
                None,
                Some(items),
            );
        }
        if let Some(page0) = ctx.status_pages.get(&(status, 0)) {
            let items: Vec<Value> = page0
                .iter()
                .map(|p| problem_leaf_item(prefix, p, cn))
                .collect();
            return tree_item(
                folder_id,
                title,
                None,
                None,
                None,
                Some(server_total),
                None,
                None,
                None,
                Some(items),
            );
        }
        return tree_item(
            folder_id,
            title,
            Some(if is_loading {
                if cn { "加载中..." } else { "loading..." }
            } else if cn {
                "展开加载"
            } else {
                "expand to load"
            }),
            None,
            None,
            Some(server_total),
            None,
            None,
            Some(true),
            None,
        );
    }

    // Larger lists (> 100 items) split into 100-item lazy-loaded ranges
    let page_count = server_total.div_ceil(100).max(1);
    let mut sub_nodes: Vec<Value> = Vec::with_capacity(page_count);
    let s_key = status.key();

    for page in 0..page_count {
        let p_start = page * 100 + 1;
        let p_end = ((page + 1) * 100).min(server_total.max(p_start));
        let sub_id = format!("status_bucket:{s_key}:{page}");
        let sub_label = format!("{p_start} - {p_end}");
        let is_loading = ctx.loading_status_bucket == Some((status, page));

        if all_synced {
            let lo = page * 100;
            let hi = ((page + 1) * 100).min(cached_for_status.len());
            if lo >= hi {
                continue;
            }
            let slice = &cached_for_status[lo..hi];
            if ctx.expanded_nodes.contains(&sub_id) {
                let children: Vec<Value> = slice
                    .iter()
                    .map(|p| problem_leaf_item(&format!("{prefix}{page}"), p, cn))
                    .collect();
                sub_nodes.push(tree_item(
                    &sub_id,
                    &sub_label,
                    None,
                    Some("winc:folder"),
                    None,
                    Some(slice.len()),
                    None,
                    None,
                    None,
                    Some(children),
                ));
            } else {
                sub_nodes.push(tree_item(
                    &sub_id,
                    &sub_label,
                    None,
                    Some("winc:folder"),
                    None,
                    Some(slice.len()),
                    None,
                    None,
                    Some(true),
                    None,
                ));
            }
        } else if let Some(page_items) = ctx.status_pages.get(&(status, page)) {
            if ctx.expanded_nodes.contains(&sub_id) {
                let children: Vec<Value> = page_items
                    .iter()
                    .map(|p| problem_leaf_item(&format!("{prefix}{page}"), p, cn))
                    .collect();
                sub_nodes.push(tree_item(
                    &sub_id,
                    &sub_label,
                    None,
                    Some("winc:folder"),
                    None,
                    Some(page_items.len()),
                    None,
                    None,
                    None,
                    Some(children),
                ));
            } else {
                sub_nodes.push(tree_item(
                    &sub_id,
                    &sub_label,
                    None,
                    Some("winc:folder"),
                    None,
                    Some(page_items.len()),
                    None,
                    None,
                    Some(true),
                    None,
                ));
            }
        } else {
            let detail = if is_loading {
                if cn { "加载中..." } else { "loading..." }
            } else if cn {
                "展开加载"
            } else {
                "expand to load"
            };
            sub_nodes.push(tree_item(
                &sub_id,
                &sub_label,
                Some(detail),
                Some("winc:folder"),
                None,
                None,
                None,
                None,
                Some(true),
                None,
            ));
        }
    }

    tree_item(
        folder_id,
        title,
        None,
        None,
        None,
        Some(server_total),
        None,
        None,
        None,
        Some(sub_nodes),
    )
}

fn daily_tree_item(daily: &DailyChallenge, cn: bool) -> Value {
    let status = ProblemStatus::from_api(daily.user_status.as_deref());
    let prefix = if cn { "每日一题" } else { "Daily" };
    let short_date = daily.date.get(5..).unwrap_or(&daily.date);
    let text = format!(
        "{} · {}#{} {}",
        prefix,
        status.badge(),
        daily.frontend_id,
        daily.display_title(cn)
    );
    let detail = format!("{} · {}", daily.difficulty.label(cn), short_date);
    let mark = match status {
        ProblemStatus::Solved => Some("added"),
        ProblemStatus::Attempted => Some("modified"),
        ProblemStatus::Todo => None,
    };
    tree_item(
        &format!("prob:daily:{}", daily.title_slug),
        &text,
        Some(&detail),
        Some("winc:clock"),
        mark,
        None,
        Some(&format!(
            "{} ({}) — #{} {}",
            prefix,
            daily.date,
            daily.frontend_id,
            daily.display_title(cn)
        )),
        None,
        None,
        None,
    )
}

// =========================================================================
// Right Panel ("problem") — 5 Tabs: Description | Solutions | Testcase | Result | Hints
// =========================================================================

pub const SOL_PAGE_SIZE: usize = 15;
pub const MAX_LOADED_SOLUTIONS: usize = 150;

pub const SOL_LANG_SLUGS: &[(&str, &str)] = &[
    ("", "全部语言"),
    ("cpp", "C++"),
    ("python3", "Python3"),
    ("java", "Java"),
    ("rust", "Rust"),
    ("golang", "Go"),
    ("javascript", "JavaScript"),
    ("typescript", "TypeScript"),
];

pub struct ProblemPanelCtx<'a> {
    pub endpoint: Endpoint,
    pub zh: bool,
    pub session: Option<&'a UserSession>,
    pub detail: Option<&'a ProblemDetail>,
    pub loading_slug: Option<&'a str>,
    pub detail_error: Option<&'a str>,
    pub selected_lang: &'a str,
    pub active_tab: usize, // 0=Desc, 1=Solutions, 2=Testcase, 3=Result, 4=Hints
    pub testcase_text: &'a str,
    pub judging: bool,
    pub judge_status_text: Option<&'a str>,
    pub judge_error: Option<&'a str>,
    pub last_result: Option<&'a JudgeResult>,
    pub is_favorite: bool,

    // Solutions tab state
    pub solutions: &'a [SolutionSummary],
    pub total_solutions: usize,
    pub loading_solutions: bool,
    pub loading_more_solutions: bool,
    pub solutions_has_more: bool,
    pub solutions_error: Option<&'a str>,
    pub sol_sort_idx: usize,
    pub sol_lang_idx: usize,
    pub sol_search_query: &'a str,
    pub active_solution: Option<&'a SolutionArticle>,
    pub loading_solution_article: bool,
    pub sol_code_tabs: &'a HashMap<usize, usize>,
    pub sol_code_lang: Option<&'a str>,
    pub sol_carousel_idx: &'a HashMap<usize, usize>,
    pub is_random_picked: bool,
    pub active_editor_problem_id: Option<&'a str>,
    pub cross_judge_notice: Option<&'a CrossProblemJudgeNotice>,
    pub image_keys: &'a HashMap<String, String>,
    pub copied_tag: Option<&'a str>,
}

pub fn build_problem_panel_nodes(ctx: &ProblemPanelCtx<'_>) -> Vec<Value> {
    let cn = ctx.zh;

    if let Some(slug) = ctx.loading_slug {
        return vec![
            node_heading(if cn { "加载题目中..." } else { "Loading Problem..." }),
            node_text(
                &format!(
                    "{}: {}",
                    if cn { "正在从力扣拉取" } else { "Fetching from LeetCode" },
                    slug
                ),
                true,
            ),
            json!({ "type": "progress", "value": 0.6, "tone": "info" }),
        ];
    }

    if let Some(err) = ctx.detail_error {
        let is_judge_err = if cn {
            err.contains("判题") || err.contains("提交")
        } else {
            err.contains("Judge") || err.contains("judg")
        };
        return vec![
            node_heading(if is_judge_err {
                if cn { "判题失败" } else { "Judge Failed" }
            } else if cn {
                "加载题目失败"
            } else {
                "Failed to Load Problem"
            }),
            node_text_tone(err, "error"),
            node_row(
                6,
                vec![
                    node_button(
                        "btn_daily",
                        if cn { "每日一题" } else { "Daily" },
                        true,
                        Some("winc:clock"),
                        false,
                        None,
                        false,
                    ),
                    node_button(
                        "btn_random",
                        if cn { "随机一题" } else { "Pick One" },
                        false,
                        Some("winc:run"),
                        false,
                        None,
                        false,
                    ),
                    node_button(
                        "btn_quick_search",
                        if cn { "搜索题目" } else { "Search" },
                        false,
                        Some("winc:search"),
                        false,
                        None,
                        false,
                    ),
                ],
            ),
        ];
    }

    let Some(detail) = ctx.detail else {
        return vec![
            node_heading(if cn {
                "Winc 力扣刷题面板"
            } else {
                "Winc LeetCode Problem Panel"
            }),
            node_text(
                if cn {
                    "从左侧点击题目查看题面、题解与判题结果。"
                } else {
                    "Click a problem in the sidebar to view details, solutions, and results."
                },
                true,
            ),
            node_separator(),
            node_row(
                6,
                vec![
                    node_button(
                        "btn_daily",
                        if cn { "每日一题" } else { "Daily" },
                        true,
                        Some("winc:clock"),
                        false,
                        Some(if cn { "打开今日每日一题" } else { "Open today's daily challenge" }),
                        false,
                    ),
                    node_button(
                        "btn_random",
                        if cn { "随机一题" } else { "Pick One" },
                        false,
                        Some("winc:run"),
                        false,
                        Some(if cn { "随机抽取一道题目" } else { "Pick a random problem" }),
                        false,
                    ),
                    node_button(
                        "btn_quick_search",
                        if cn { "快速搜题" } else { "Search" },
                        false,
                        Some("winc:search"),
                        false,
                        None,
                        false,
                    ),
                    node_button(
                        "btn_load_from_editor",
                        if cn { "当前题目" } else { "From File" },
                        false,
                        Some("winc:file-code"),
                        false,
                        Some(if cn { "读取当前打开代码文件对应的题目" } else { "Load problem from active editor file" }),
                        false,
                    ),
                ],
            ),
            if let Some(sess) = ctx.session {
                node_text(
                    &format!(
                        "{}: {} ({})",
                        if cn { "当前账号" } else { "Signed in as" },
                        sess.username,
                        ctx.endpoint.short_label()
                    ),
                    true,
                )
            } else {
                node_column(
                    Some("login_tip_card"),
                    4,
                    false,
                    true,
                    vec![
                        node_text(
                            if cn {
                                "浏览题库与题解无需登录；测试或提交代码请先登录。"
                            } else {
                                "Sign in to run tests and submit code."
                            },
                            true,
                        ),
                        node_button(
                            "btn_signin",
                            if cn { "一键登录" } else { "Sign In" },
                            false,
                            Some("winc:key"),
                            false,
                            Some(if cn { "打开系统默认浏览器一键登录力扣" } else { "Open default browser to sign in" }),
                            false,
                        ),
                    ],
                )
            },
        ];
    };

    let mut nodes: Vec<Value> = Vec::new();

    // Contextual sync bar: shown only when panel diverges from the active editor problem or just arrived from Pick One
    if ctx.active_editor_problem_id.is_some() || ctx.is_random_picked {
        let mut nav_btns: Vec<Value> = Vec::new();
        if let Some(fid) = ctx.active_editor_problem_id {
            nav_btns.push(node_button(
                "btn_back_to_editor",
                &if cn {
                    format!("回到 #{fid}")
                } else {
                    format!("Back #{fid}")
                },
                false,
                Some("winc:file-code"),
                false,
                Some(&if cn {
                    format!("回到当前编辑器打开的题目 #{fid}")
                } else {
                    format!("Return to active editor problem #{fid}")
                }),
                false,
            ));
        }
        if ctx.is_random_picked {
            nav_btns.push(node_button(
                "btn_random_again",
                if cn { "换一题" } else { "Another" },
                false,
                Some("winc:refresh"),
                false,
                Some(if cn {
                    "按当前筛选条件再随机抽取一题"
                } else {
                    "Pick another random problem with the same filter"
                }),
                false,
            ));
        }
        nodes.push(node_row(6, nav_btns));
    }

    if let Some(notice) = ctx.cross_judge_notice {
        let tone = if notice.is_error || !notice.accepted {
            "error"
        } else {
            "success"
        };
        let label_tag = if notice.is_submit {
            if cn { "提交" } else { "Submit" }
        } else if cn {
            "测试"
        } else {
            "Test"
        };
        let headline = if notice.frontend_id.is_empty() {
            format!("[{label_tag}] {} — {}", notice.title, notice.summary)
        } else {
            format!(
                "[{label_tag}] #{} {} — {}",
                notice.frontend_id, notice.title, notice.summary
            )
        };
        let view_label = if notice.frontend_id.is_empty() {
            if cn { "查看结果".to_string() } else { "View Result".to_string() }
        } else if cn {
            format!("查看 #{} 结果", notice.frontend_id)
        } else {
            format!("View #{} Result", notice.frontend_id)
        };
        nodes.push(node_column(
            Some("cross_judge_notice_card"),
            4,
            false,
            true,
            vec![
                node_text_tone(&headline, tone),
                node_row(
                    6,
                    vec![
                        node_button(
                            "btn_open_cross_judge",
                            &view_label,
                            !notice.accepted,
                            Some("winc:test"),
                            false,
                            None,
                            false,
                        ),
                        node_button(
                            "btn_dismiss_cross_judge",
                            if cn { "关闭" } else { "Dismiss" },
                            false,
                            Some("winc:clean"),
                            false,
                            None,
                            false,
                        ),
                    ],
                ),
            ],
        ));
    }

    // Fixed Header
    let main_title = format!("#{} {}", detail.frontend_id, detail.display_title_for(cn));
    nodes.push(node_heading(&main_title));

    let mut meta_spans = vec![
        json!({
            "text": format!(" {} ", detail.difficulty.label(cn)),
            "bold": true,
            "fg": match detail.difficulty {
                Difficulty::Easy => "ansi:green",
                Difficulty::Medium => "ansi:yellow",
                Difficulty::Hard => "ansi:red",
            }
        }),
        json!({ "text": format!(" · {} {} · 👍 {} · {} ", if cn { "通过率" } else { "AC" }, detail.ac_rate_text, detail.likes, detail.endpoint.short_label()) }),
    ];
    if cn && detail.translated_title.is_some() && detail.display_title_for(cn) != detail.title {
        meta_spans.push(json!({ "text": format!("· {}", detail.title), "dim": true }));
    }
    nodes.push(node_rich_text(meta_spans));

    let snippet_options: Vec<String> = if detail.code_snippets.is_empty() {
        vec![ctx.selected_lang.to_string()]
    } else {
        detail.code_snippets.iter().map(|s| s.lang.clone()).collect()
    };
    let selected_lang_idx = match_snippet_lang(&detail.code_snippets, ctx.selected_lang)
        .and_then(|matched| {
            detail
                .code_snippets
                .iter()
                .position(|s| s.lang_slug.eq_ignore_ascii_case(matched))
        })
        .unwrap_or(0);

    nodes.push(node_row(
        6,
        vec![
            node_select(
                "sel_lang",
                snippet_options,
                selected_lang_idx,
                true,
                None,
                Some("winc:code"),
            ),
            node_button(
                "btn_code_now",
                if cn { "开始答题" } else { "Code Now" },
                true,
                Some("winc:code"),
                false,
                Some(if cn {
                    "生成兼容 vscode-leetcode 的代码文件并打开"
                } else {
                    "Generate & open solution file"
                }),
                false,
            ),
            node_button(
                "btn_run_test",
                if cn { "运行测试" } else { "Test" },
                false,
                Some("winc:test"),
                false,
                Some(if cn {
                    "使用测试用例运行当前编辑器代码 (Ctrl+Alt+T)"
                } else {
                    "Test active solution (Ctrl+Alt+T)"
                }),
                ctx.judging,
            ),
            node_button(
                "btn_submit_code",
                if cn { "提交代码" } else { "Submit" },
                false,
                Some("winc:upload"),
                false,
                Some(if cn {
                    "提交当前编辑器代码到力扣判题 (Ctrl+Alt+S)"
                } else {
                    "Submit active solution (Ctrl+Alt+S)"
                }),
                ctx.judging,
            ),
            node_button(
                "btn_toggle_fav",
                if ctx.is_favorite { "★" } else { "☆" },
                false,
                None,
                false,
                Some(if cn { "收藏 / 取消收藏此题" } else { "Toggle Favorite" }),
                false,
            ),
            node_button(
                "btn_copy_problem_url",
                if ctx.copied_tag == Some("problem") {
                    if cn { "已复制" } else { "Copied" }
                } else if cn {
                    "复制链接"
                } else {
                    "Copy Link"
                },
                false,
                Some(if ctx.copied_tag == Some("problem") {
                    "winc:check"
                } else {
                    "winc:copy"
                }),
                true,
                Some(&if ctx.copied_tag == Some("problem") {
                    if cn { "已复制题目链接".to_string() } else { "Problem link copied".to_string() }
                } else if cn {
                    format!("复制题目链接：{}", detail.web_url())
                } else {
                    format!("Copy link: {}", detail.web_url())
                }),
                false,
            ),
            node_link(if cn { "网页打开" } else { "Web" }, &detail.web_url()),
        ],
    ));

    nodes.push(node_separator());

    let active_tab = ctx.active_tab.min(4);
    let tab_titles = if cn {
        vec![
            "题目描述".into(),
            "题解".into(),
            "测试用例".into(),
            "判题结果".into(),
            "提示与信息".into(),
        ]
    } else {
        vec![
            "Description".into(),
            "Solutions".into(),
            "Testcase".into(),
            "Result".into(),
            "Hints & Info".into(),
        ]
    };

    // Pin the main tab bar (plus the Solutions toolbar/search bar when on Tab 1) above the
    // scrolling region so switching tabs or returning/copying a solution link stays always reachable.
    let empty_tab_head = || node_column(None, 0, false, false, Vec::new());
    let sol_sticky_head = if active_tab == 1 {
        build_solutions_sticky_header(ctx, detail, cn)
    } else {
        empty_tab_head()
    };
    nodes.push(node_tabs(
        "problem_tabs",
        tab_titles,
        Some(active_tab),
        false,
        vec![
            empty_tab_head(),
            sol_sticky_head,
            empty_tab_head(),
            empty_tab_head(),
            empty_tab_head(),
        ],
    ));

    // Only the active tab's body scrolls (`grow: true`) with a per-view ID so switching
    // problems/tabs or opening a solution resets scroll cleanly without jumping on link copy.
    let (scroll_id, body_children) = match active_tab {
        0 => {
            let md_raw = html_to_markdown(detail.display_html_for(cn));
            let md_body = rewrite_markdown_images(&md_raw, ctx.image_keys);
            let children = if md_body.is_empty() {
                vec![
                    node_text_tone(
                        if cn {
                            "该题暂无可用题面（可能为会员专享题）。"
                        } else {
                            "Problem description unavailable (may require Premium)."
                        },
                        "warning",
                    ),
                    node_link(if cn { "网页查看" } else { "Open on Web" }, &detail.web_url()),
                ]
            } else {
                vec![node_markdown(&md_body)]
            };
            (format!("problem_scroll:{}:desc", detail.title_slug), children)
        }
        1 => {
            let id = if let Some(art) = ctx.active_solution {
                format!("problem_scroll:{}:sol:{}", detail.title_slug, art.slug)
            } else {
                format!("problem_scroll:{}:sol_list", detail.title_slug)
            };
            (id, build_solutions_body(ctx, detail, cn))
        }
        2 => (
            format!("problem_scroll:{}:tc", detail.title_slug),
            vec![
                node_text(
                    if cn {
                        "每行一个参数（同力扣网页格式）："
                    } else {
                        "One parameter per line:"
                    },
                    true,
                ),
                node_input(
                    "testcase_input",
                    ctx.testcase_text,
                    if cn { "输入测试样例..." } else { "Enter custom test cases..." },
                    None,
                    true,
                ),
                node_row(
                    6,
                    vec![
                        node_button(
                            "btn_run_test_custom",
                            if cn { "运行用例" } else { "Run Test" },
                            true,
                            Some("winc:run"),
                            false,
                            None,
                            ctx.judging,
                        ),
                        node_button(
                            "btn_reset_testcase",
                            if cn { "恢复默认" } else { "Reset" },
                            false,
                            Some("winc:refresh"),
                            false,
                            None,
                            false,
                        ),
                    ],
                ),
            ],
        ),
        3 => (
            format!("problem_scroll:{}:res", detail.title_slug),
            vec![build_result_tab(ctx, cn)],
        ),
        _ => (
            format!("problem_scroll:{}:hints", detail.title_slug),
            vec![build_hints_tab(detail, cn)],
        ),
    };

    nodes.push(node_column(Some(&scroll_id), 8, true, false, body_children));

    nodes
}

fn build_solutions_sticky_header(
    ctx: &ProblemPanelCtx<'_>,
    detail: &ProblemDetail,
    cn: bool,
) -> Value {
    let web_solutions_url = format!(
        "{}/problems/{}/solutions/",
        detail.endpoint.base_url(),
        detail.title_slug
    );

    if ctx.loading_solution_article {
        return node_column(
            None,
            6,
            false,
            false,
            vec![node_row(
                6,
                vec![node_button(
                    "btn_sol_back",
                    if cn { "返回列表" } else { "Back" },
                    false,
                    None,
                    false,
                    None,
                    false,
                )],
            )],
        );
    }

    if let Some(art) = ctx.active_solution {
        let is_copied = ctx.copied_tag == Some("active_sol");
        return node_column(
            None,
            6,
            false,
            false,
            vec![node_row(
                6,
                vec![
                    node_button(
                        "btn_sol_back",
                        if cn { "返回列表" } else { "Back" },
                        false,
                        None,
                        false,
                        None,
                        false,
                    ),
                    node_button(
                        "btn_copy_active_sol",
                        if is_copied {
                            if cn { "已复制" } else { "Copied" }
                        } else if cn {
                            "复制链接"
                        } else {
                            "Copy Link"
                        },
                        false,
                        Some(if is_copied { "winc:check" } else { "winc:copy" }),
                        false,
                        Some(&art.web_url),
                        false,
                    ),
                    node_link(if cn { "官网查看" } else { "Web" }, &art.web_url),
                ],
            )],
        );
    }

    // List view pinned controls: sort + language filter + refresh + web link + search bar
    let sort_opts = if cn {
        vec!["默认推荐".into(), "最多点赞".into(), "最新发布".into()]
    } else {
        vec!["Hot".into(), "Most Votes".into(), "Newest".into()]
    };
    let lang_opts: Vec<String> = SOL_LANG_SLUGS
        .iter()
        .map(|(slug, label)| {
            if !cn && slug.is_empty() {
                "All Langs".to_string()
            } else {
                (*label).to_string()
            }
        })
        .collect();

    let sol_searching = !ctx.sol_search_query.trim().is_empty();
    let mut sol_search_row = vec![node_input(
        "sol_search_input",
        ctx.sol_search_query,
        if cn {
            "搜题解 / 作者 / 解法"
        } else {
            "Search title / author / approach"
        },
        None,
        false,
    )];
    if sol_searching {
        sol_search_row.push(node_button(
            "btn_clear_sol_search",
            if cn { "清空" } else { "Clear" },
            false,
            Some("winc:clean"),
            true,
            Some(if cn { "清空题解搜索" } else { "Clear solution search" }),
            false,
        ));
    }

    node_column(
        None,
        6,
        false,
        false,
        vec![
            node_row(
                6,
                vec![
                    node_select("sel_sol_sort", sort_opts, ctx.sol_sort_idx, true, None, Some("winc:list")),
                    node_select("sel_sol_lang", lang_opts, ctx.sol_lang_idx, true, None, Some("winc:code")),
                    node_button(
                        "btn_refresh_solutions",
                        if cn { "刷新" } else { "Refresh" },
                        false,
                        Some("winc:refresh"),
                        true,
                        Some(if cn { "重新拉取题解列表" } else { "Refresh solutions" }),
                        ctx.loading_solutions,
                    ),
                    node_link(if cn { "官网题解" } else { "Web" }, &web_solutions_url),
                ],
            ),
            node_row(4, sol_search_row),
        ],
    )
}

fn build_solutions_body(
    ctx: &ProblemPanelCtx<'_>,
    detail: &ProblemDetail,
    cn: bool,
) -> Vec<Value> {
    let mut children: Vec<Value> = Vec::new();
    let web_solutions_url = format!(
        "{}/problems/{}/solutions/",
        detail.endpoint.base_url(),
        detail.title_slug
    );

    if ctx.loading_solution_article {
        children.push(node_text(
            if cn { "正在加载题解正文..." } else { "Loading solution article..." },
            true,
        ));
        children.push(json!({ "type": "progress", "value": 0.6, "tone": "info" }));
        return children;
    }

    if let Some(art) = ctx.active_solution {
        let prefix = if art.by_leetcode { "🏆 " } else { "" };
        children.push(node_heading(&format!("{prefix}{}", art.title)));
        let tags_line = if art.tags.is_empty() {
            String::new()
        } else {
            format!(" · {}", art.tags.join(" / "))
        };
        children.push(node_text(
            &format!("{} · 👍 {}{}", art.author, art.upvotes, tags_line),
            true,
        ));
        children.push(node_separator());

        let segments = parse_solution_segments(&art.content);
        if segments.is_empty() {
            children.push(node_text(
                if cn {
                    "该题解正文为空，请点击上方链接在官网查看。"
                } else {
                    "Empty article body."
                },
                true,
            ));
        } else {
            let preferred_lang = ctx.sol_code_lang.unwrap_or(ctx.selected_lang);
            let mut code_grp_idx = 0usize;
            let mut carousel_idx = 0usize;
            for seg in segments {
                match seg {
                    SolutionSegment::Markdown(md) => {
                        let rewritten = rewrite_markdown_images(&md, ctx.image_keys);
                        if !rewritten.trim().is_empty() {
                            children.push(node_markdown(&rewritten));
                        }
                    }
                    SolutionSegment::ImageCarousel(slides) => {
                        let total = slides.len();
                        let cur = ctx
                            .sol_carousel_idx
                            .get(&carousel_idx)
                            .copied()
                            .unwrap_or(0)
                            .min(total.saturating_sub(1));
                        let slide = &slides[cur];
                        let img_md = rewrite_markdown_images(
                            &format!("![{}]({})", slide.alt, slide.url),
                            ctx.image_keys,
                        );
                        let controls = node_row(
                            6,
                            vec![
                                node_button(
                                    &format!("btn_slide_prev:{carousel_idx}"),
                                    if cn { "← 上一张" } else { "← Prev" },
                                    false,
                                    None,
                                    true,
                                    None,
                                    cur == 0,
                                ),
                                node_text(&format!("{} / {}", cur + 1, total), true),
                                node_button(
                                    &format!("btn_slide_next:{carousel_idx}"),
                                    if cn { "下一张 →" } else { "Next →" },
                                    false,
                                    None,
                                    true,
                                    None,
                                    cur + 1 >= total,
                                ),
                            ],
                        );
                        children.push(node_column(
                            None,
                            6,
                            false,
                            true,
                            vec![node_markdown(&img_md), controls],
                        ));
                        carousel_idx += 1;
                    }
                    SolutionSegment::VideoNote => {
                        children.push(node_text(
                            if cn {
                                "🎬 视频暂不支持在编辑器内播放，可点击上方「官网查看」。"
                            } else {
                                "🎬 Video playback is not supported in the editor; use Web above to watch."
                            },
                            true,
                        ));
                    }
                    SolutionSegment::CodeTabs(tabs) => {
                        let selected = ctx
                            .sol_code_tabs
                            .get(&code_grp_idx)
                            .copied()
                            .filter(|&i| i < tabs.len())
                            .or_else(|| {
                                tabs.iter().position(|t| {
                                    solution_lang_matches(&t.lang, preferred_lang)
                                        || solution_lang_matches(&t.label, preferred_lang)
                                })
                            })
                            .unwrap_or(0);
                        let titles: Vec<String> = tabs.iter().map(|t| t.label.clone()).collect();
                        let tab_nodes: Vec<Value> = tabs
                            .iter()
                            .map(|t| node_code(&t.lang, &t.code))
                            .collect();
                        children.push(node_tabs(
                            &format!("sol_code_tab:{code_grp_idx}"),
                            titles,
                            Some(selected),
                            false,
                            tab_nodes,
                        ));
                        code_grp_idx += 1;
                    }
                }
            }
        }
        return children;
    }

    let sol_searching = !ctx.sol_search_query.trim().is_empty();

    if let Some(err) = ctx.solutions_error {
        children.push(node_text_tone(err, "error"));
    }

    if ctx.loading_solutions {
        children.push(node_text(
            if sol_searching {
                if cn { "正在搜索题解..." } else { "Searching solutions..." }
            } else if cn {
                "正在拉取社区热门题解..."
            } else {
                "Loading community solutions..."
            },
            true,
        ));
        children.push(json!({ "type": "progress", "value": 0.5, "tone": "info" }));
        return children;
    }

    if ctx.solutions.is_empty() {
        children.push(node_text(
            if sol_searching {
                if cn {
                    "未找到匹配题解，可更换关键词或清空搜索。"
                } else {
                    "No matching solutions found."
                }
            } else if cn {
                "暂无匹配题解，可切换语言筛选或点击「刷新」重试。"
            } else {
                "No solutions found for current filter."
            },
            true,
        ));
        return children;
    }

    let shown = ctx.solutions.len().min(MAX_LOADED_SOLUTIONS);
    let total = ctx.total_solutions.max(shown);
    let count_line = if sol_searching {
        if cn {
            format!("匹配 {shown} / {total} 篇")
        } else {
            format!("Matched {shown} / {total}")
        }
    } else if cn {
        format!("已显示 {shown} / {total} 篇")
    } else {
        format!("Showing {shown} / {total}")
    };
    children.push(node_text(&count_line, true));

    for (idx, sol) in ctx.solutions.iter().take(MAX_LOADED_SOLUTIONS).enumerate() {
        let mut title_spans = Vec::new();
        if sol.by_leetcode {
            title_spans.push(json!({
                "text": if cn { "[官方] " } else { "[Official] " },
                "bold": true,
                "fg": "ansi:yellow"
            }));
        }
        title_spans.push(json!({ "text": sol.title, "bold": true }));

        let tags_str = if sol.tags.is_empty() {
            String::new()
        } else {
            format!(" · {}", sol.tags.iter().take(4).cloned().collect::<Vec<_>>().join(" / "))
        };
        let meta = format!("{} · 👍 {} · 👁 {}{}", sol.author, sol.upvotes, sol.hit_count, tags_str);
        let summary_clean: String = sol
            .summary
            .replace('\n', " ")
            .chars()
            .take(140)
            .collect();

        let mut card_children = vec![node_rich_text(title_spans), node_text(&meta, true)];
        if !summary_clean.trim().is_empty() {
            card_children.push(node_text(&summary_clean, true));
        }

        let sol_url = sol.web_url(detail.endpoint, &detail.title_slug);
        let copy_tag = format!("sol:{idx}");
        let is_copied = ctx.copied_tag == Some(copy_tag.as_str());
        card_children.push(node_row(
            6,
            vec![
                node_button(
                    &format!("btn_copy_sol:{idx}"),
                    if is_copied {
                        if cn { "已复制" } else { "Copied" }
                    } else if cn {
                        "复制链接"
                    } else {
                        "Copy Link"
                    },
                    false,
                    Some(if is_copied { "winc:check" } else { "winc:copy" }),
                    false,
                    Some(&sol_url),
                    false,
                ),
                node_link(if cn { "官网打开" } else { "Web" }, &sol_url),
            ],
        ));

        children.push(node_clickable_card(
            &format!("sol_card:{idx}"),
            4,
            false,
            card_children,
        ));
    }

    // Strict bounded pagination footer (never loads all remaining at once)
    if ctx.solutions_has_more && shown < MAX_LOADED_SOLUTIONS {
        let next_batch = SOL_PAGE_SIZE.min(MAX_LOADED_SOLUTIONS - shown);
        children.push(node_row(
            6,
            vec![
                node_button(
                    "btn_load_more_solutions",
                    if ctx.loading_more_solutions {
                        if cn { "加载中…" } else { "Loading…" }
                    } else if cn {
                        "加载更多"
                    } else {
                        "Load More"
                    },
                    false,
                    Some("winc:add"),
                    false,
                    Some(&if cn {
                        format!("再加载 {next_batch} 篇（当前 {shown}/{total}）")
                    } else {
                        format!("Load {next_batch} more ({shown}/{total})")
                    }),
                    ctx.loading_more_solutions,
                ),
                node_text(
                    &if cn {
                        format!("每次 +{next_batch} 篇")
                    } else {
                        format!("+{next_batch} per click")
                    },
                    true,
                ),
            ],
        ));
    } else if shown >= MAX_LOADED_SOLUTIONS && total > shown {
        children.push(node_row(
            6,
            vec![
                node_text(
                    &if cn {
                        format!("已展示前 {shown} 篇，可通过上方搜索或前往官网查看")
                    } else {
                        format!("Showing top {shown}; search above or open on web for more")
                    },
                    true,
                ),
                node_link(if cn { "官网题解" } else { "Web" }, &web_solutions_url),
            ],
        ));
    } else if shown > 0 {
        children.push(node_text(
            &if cn {
                format!("已显示全部 {shown} 篇")
            } else {
                format!("All {shown} shown")
            },
            true,
        ));
    }

    children
}

fn build_result_tab(ctx: &ProblemPanelCtx<'_>, cn: bool) -> Value {
    let mut children: Vec<Value> = Vec::new();

    if ctx.judging {
        children.push(node_text_tone(
            ctx.judge_status_text.unwrap_or(if cn {
                "⏳ 正在力扣云端判题中，请稍候..."
            } else {
                "⏳ Judging on LeetCode..."
            }),
            "info",
        ));
        children.push(json!({ "type": "progress", "value": 0.6, "tone": "info" }));
    } else if let Some(err) = ctx.judge_error {
        children.push(node_text_tone(err, "error"));
    } else if let Some(res) = ctx.last_result {
        let accepted = res.is_accepted();
        let kind_label = if res.is_submit {
            if cn { "正式提交" } else { "Submission" }
        } else if cn {
            "样例测试"
        } else {
            "Test Run"
        };
        let status_line = if accepted {
            format!(
                "✅ [{}] {} — #{} {}",
                kind_label, res.status_msg, res.problem_id, res.problem_title
            )
        } else {
            format!(
                "❌ [{}] {} — #{} {}",
                kind_label, res.status_msg, res.problem_id, res.problem_title
            )
        };
        children.push(node_text_tone(
            &status_line,
            if accepted { "success" } else { "error" },
        ));

        let runtime_str = match res.runtime_percentile {
            Some(p) => format!("{} ({:.1}%)", res.status_runtime, p),
            None => res.status_runtime.clone(),
        };
        let memory_str = match res.memory_percentile {
            Some(p) => format!("{} ({:.1}%)", res.status_memory, p),
            None => res.status_memory.clone(),
        };
        let cases_str = match (res.total_correct, res.total_testcases) {
            (Some(c), Some(t)) => format!("{c} / {t}"),
            _ => "-".to_string(),
        };

        let head = vec![vec![
            json!(if cn { "指标" } else { "Metric" }),
            json!(if cn { "数值" } else { "Value" }),
        ]];
        let body = vec![
            vec![json!(if cn { "语言" } else { "Language" }), json!(res.lang)],
            vec![json!(if cn { "执行用时" } else { "Runtime" }), json!(runtime_str)],
            vec![json!(if cn { "内存消耗" } else { "Memory" }), json!(memory_str)],
            vec![json!(if cn { "通过用例" } else { "Testcases" }), json!(cases_str)],
            vec![json!(if cn { "完成时间" } else { "Time" }), json!(res.timestamp)],
        ];
        children.push(node_table(None, head, body));

        if let Some(err) = res.full_compile_error.as_deref().or(res.compile_error.as_deref()) {
            children.push(node_text_tone(
                if cn { "编译错误 (Compile Error)" } else { "Compile Error" },
                "error",
            ));
            children.push(node_code("text", err));
        }

        if let Some(err) = res.full_runtime_error.as_deref().or(res.runtime_error.as_deref()) {
            children.push(node_text_tone(
                if cn { "运行错误 (Runtime Error)" } else { "Runtime Error" },
                "error",
            ));
            children.push(node_code("text", err));
        }

        if let Some(input) = res.last_testcase.as_deref().or(res.input_formatted.as_deref()) {
            let mut input_header = vec![node_text(
                if cn { "测试输入 (Input):" } else { "Input:" },
                false,
            )];
            if !accepted && !input.trim().is_empty() {
                input_header.push(node_button(
                    "btn_use_failed_testcase",
                    if cn { "设为测试" } else { "Use Case" },
                    false,
                    Some("winc:test"),
                    false,
                    Some(if cn {
                        "填入「测试用例」并切换过去方便直接调试"
                    } else {
                        "Load this failing input into the Testcase tab"
                    }),
                    false,
                ));
            }
            children.push(node_row(6, input_header));
            children.push(node_code("text", input));
        }

        if !res.code_output.is_empty() {
            children.push(node_text(if cn { "你的输出 (Output):" } else { "Output:" }, false));
            children.push(node_code("text", &res.code_output.join("\n")));
        }

        if !res.expected_output.is_empty() {
            children.push(node_text(
                if cn { "预期结果 (Expected):" } else { "Expected:" },
                false,
            ));
            children.push(node_code("text", &res.expected_output.join("\n")));
        }

        let non_empty_stdout: Vec<&str> = res
            .std_output
            .iter()
            .map(|s| s.as_str())
            .filter(|s| !s.trim().is_empty())
            .collect();
        if !non_empty_stdout.is_empty() {
            children.push(node_text(
                if cn { "标准输出 (Stdout):" } else { "Stdout:" },
                false,
            ));
            children.push(node_code("text", &non_empty_stdout.join("\n---\n")));
        }
    } else {
        children.push(node_text(
            if cn {
                "尚无运行或提交记录。点击上方「运行测试」(Ctrl+Alt+T) 或「提交代码」(Ctrl+Alt+S) 后，判题结果将实时展示在此处。"
            } else {
                "No judge results yet. Click Test (Ctrl+Alt+T) or Submit (Ctrl+Alt+S) to evaluate your solution."
            },
            true,
        ));
    }

    node_column(None, 8, false, false, children)
}

fn build_hints_tab(detail: &ProblemDetail, cn: bool) -> Value {
    let mut children: Vec<Value> = Vec::new();

    if !detail.topic_tags.is_empty() {
        let tags = detail
            .topic_tags
            .iter()
            .map(|t| format!("`{}`", t.display(cn)))
            .collect::<Vec<_>>()
            .join("  ");
        children.push(node_markdown(&format!(
            "**{}：** {}",
            if cn { "相关标签" } else { "Topic Tags" },
            tags
        )));
    }

    if !detail.hints.is_empty() {
        let titles: Vec<String> = (1..=detail.hints.len())
            .map(|i| {
                if cn {
                    format!("提示 {i}")
                } else {
                    format!("Hint {i}")
                }
            })
            .collect();
        let hint_nodes: Vec<Value> = detail
            .hints
            .iter()
            .map(|h| node_markdown(&html_to_markdown(h)))
            .collect();
        children.push(node_tabs("hints_accordion", titles, None, true, hint_nodes));
    } else {
        children.push(node_text(
            if cn { "本题暂无官方提示。" } else { "No hints for this problem." },
            true,
        ));
    }

    children.push(node_separator());
    let head = vec![vec![
        json!(if cn { "属性" } else { "Field" }),
        json!(if cn { "值" } else { "Value" }),
    ]];
    let body = vec![
        vec![json!("Frontend ID"), json!(detail.frontend_id)],
        vec![json!("Question ID"), json!(detail.question_id)],
        vec![json!("Slug"), json!(detail.title_slug)],
        vec![
            json!(if cn { "通过次数" } else { "Total Accepted" }),
            json!(detail.total_accepted),
        ],
        vec![
            json!(if cn { "提交次数" } else { "Total Submissions" }),
            json!(detail.total_submission),
        ],
        vec![
            json!(if cn { "通过率" } else { "Acceptance Rate" }),
            json!(detail.ac_rate_text),
        ],
    ];
    children.push(node_table(
        Some(if cn { "题目统计信息" } else { "Problem Statistics" }),
        head,
        body,
    ));

    node_column(None, 8, false, false, children)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_list_ranges_keep_original_order_and_only_render_expanded_leaves() {
        let problems: Vec<_> = (1..=205).rev().map(|n| ProblemSummary {
            frontend_id: n.to_string(), title: n.to_string(), title_cn: None,
            title_slug: format!("question-{n}"), difficulty: Difficulty::Easy,
            ac_rate: 0.0, paid_only: false, status: ProblemStatus::Todo, topic_tags: Vec::new(),
        }).collect();
        let refs: Vec<_> = problems.iter().collect();
        let mut expanded = HashSet::new();
        let list_id = "account_plan:ordered";
        let ranges = build_list_question_ranges(&refs, list_id, "ordered", &expanded, false);
        assert_eq!(ranges.iter().map(|r| r["text"].as_str().unwrap()).collect::<Vec<_>>(), ["1 - 100", "101 - 200", "201 - 205"]);
        assert!(ranges.iter().all(|r| r.get("items").is_none() && r["expandable"] == true));
        expanded.insert("list_range:account_plan:ordered:1".to_owned());
        let ranges = build_list_question_ranges(&refs, list_id, "ordered", &expanded, false);
        assert!(ranges[0].get("items").is_none());
        assert!(ranges[2].get("items").is_none());
        let leaves = ranges[1]["items"].as_array().unwrap();
        assert_eq!(leaves.len(), 100);
        assert_eq!(leaves[0]["id"], "prob:ordered:question-105");
        assert_eq!(leaves[99]["id"], "prob:ordered:question-6");
        let small = build_list_question_ranges(&refs[..100], list_id, "ordered", &expanded, false);
        assert_eq!(small.len(), 100);
        assert_eq!(small[0]["id"], "prob:ordered:question-205");
    }

    #[test]
    fn sorts_frontend_ids_naturally() {
        let mut ids = vec!["100", "2", "LCR 010", "10", "1", "LCR 002", "面试题 01.02", "面试题 01.01"];
        ids.sort_by_key(|s| frontend_id_sort_key(s));
        assert_eq!(
            ids,
            vec!["1", "2", "10", "100", "LCR 002", "LCR 010", "面试题 01.01", "面试题 01.02"]
        );
    }
}
