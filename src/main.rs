//! Native Rust backend for the Winc LeetCode code plugin (`yicenlab.leetcode`).
//!
//! Runs as a stdio JSON-RPC 2.0 plugin server by default, and also exposes helper CLI flags
//! (`--version`, `--discover-auth`, `--browser-login`, `--self-test`) invoked by Winc manifest
//! commands and local diagnostics.

mod app;
mod browser_auth;
mod clipboard;
mod codegen;
mod html2md;
mod leetcode;
mod models;
mod protocol;
mod storage;
mod ui;

use anyhow::Result;

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version" || a == "-v") {
        println!("winc-leetcode {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    if args.iter().any(|a| a == "--self-test") {
        return run_live_self_test().await;
    }

    if args.iter().any(|a| a == "--discover-auth") {
        print_discover_auth();
        return Ok(());
    }

    if let Some(pos) = args.iter().position(|a| a == "--browser-login") {
        let ep_arg = args.get(pos + 1).map(|s| s.as_str()).unwrap_or("leetcode-cn");
        let browser_arg = args.get(pos + 2).map(|s| s.as_str()).filter(|s| !s.trim().is_empty());
        let ep = models::Endpoint::from_str_loose(ep_arg);
        let api = leetcode::LeetCodeApi::new()?;
        let sess = browser_auth::browser_interactive_sign_in(
            &api,
            ep,
            browser_arg,
            ep == models::Endpoint::Cn,
        )
        .await?;
        let mut sessions = storage::load_sessions();
        let uname = sess.username.clone();
        sessions.set(sess);
        storage::save_sessions(&sessions)?;
        println!("Signed in as {} ({})", uname, ep.short_label());
        return Ok(());
    }

    let (winc, incoming_rx) = protocol::WincClient::start_stdio();
    let application = app::App::new(winc)?;
    application.run(incoming_rx).await;
    Ok(())
}

fn print_discover_auth() {
    let sessions = storage::load_sessions();
    match &sessions.cn {
        Some(s) => println!("status-cn\t✅ leetcode.cn · {}", s.username),
        None => println!("status-cn\t⚪ leetcode.cn · —"),
    }
    match &sessions.com {
        Some(s) => println!("status-com\t✅ leetcode.com · {}", s.username),
        None => println!("status-com\t⚪ leetcode.com · —"),
    }
}

async fn run_live_self_test() -> Result<()> {
    use models::Endpoint;

    println!("=== Testing Local Browser CDP (Auto-Login Engine) ===");
    println!("  System default browser: {:?}", browser_auth::detect_default_browser());
    let cdp_status = browser_auth::self_test_browser_cdp().await?;
    println!("  {cdp_status}");

    let api = leetcode::LeetCodeApi::new()?;
    for ep in [Endpoint::Cn, Endpoint::Com] {
        println!("=== Testing {} ===", ep.display_name());
        let daily = api.fetch_daily(ep, None).await?;
        println!(
            "  Daily [{}]: #{} {} ({})",
            daily.date,
            daily.frontend_id,
            daily.display_title(ep == Endpoint::Cn),
            daily.title_slug
        );

        let (total, list) = api
            .fetch_problem_list(ep, None, 0, 5, None, None, None, None)
            .await?;
        let dc = api.fetch_difficulty_counts(ep, None).await?;
        let tag_groups = api.fetch_topic_tag_groups(ep, None).await?;
        let tag_count: usize = tag_groups.iter().map(|g| g.tags.len()).sum();
        let hot100 = api
            .fetch_study_plan_detail(ep, None, "top-100-liked", ep == Endpoint::Cn)
            .await?;
        println!(
            "  Catalog total: {}, fetched: {} | Difficulty: E={} M={} H={} (sum={}) | Tags: {} groups/{} tags | Plan '{}': {} subgroups/{} Qs",
            total,
            list.len(),
            dc.easy,
            dc.medium,
            dc.hard,
            dc.total(),
            tag_groups.len(),
            tag_count,
            hot100.name,
            hot100.sub_groups.len(),
            hot100.question_num
        );
        if let Some(first) = list.first() {
            println!(
                "  First problem: #{} {} ({:.1}%)",
                first.frontend_id,
                first.display_title(ep == Endpoint::Cn),
                first.ac_rate
            );
        }

        let detail = api
            .fetch_problem_detail(ep, None, "two-sum", ep == Endpoint::Cn)
            .await?;
        let md = html2md::html_to_markdown(detail.display_html());
        println!(
            "  Detail two-sum: qid={}, snippets={}, md_len={}",
            detail.question_id,
            detail.code_snippets.len(),
            md.len()
        );

        let (sol_total, sols) = api
            .fetch_solution_list(ep, None, "two-sum", 0, None, None, 0, 3)
            .await?;
        println!("  Solutions two-sum: total={}, fetched={}", sol_total, sols.len());
        if let Some(first_sol) = sols.first() {
            let art = api
                .fetch_solution_article(ep, None, "two-sum", first_sol, ep == Endpoint::Cn)
                .await?;
            println!(
                "  Top solution: '{}' by {} (content_len={})",
                art.title,
                art.author,
                art.content.len()
            );
        }
    }
    println!("ALL LIVE SELF-TESTS PASSED!");
    Ok(())
}
