use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// Converts LeetCode HTML problem descriptions into crisp Markdown
/// suitable for Winc's native `markdown` node (which supports headings,
/// code blocks, GFM tables, lists, LaTeX math, and `winc-image:` native images).
pub fn html_to_markdown(html: &str) -> String {
    if html.trim().is_empty() {
        return String::new();
    }

    // Normalize line endings and non-breaking spaces EARLY so `<strong>foo&nbsp;</strong>`
    // doesn't leave trailing whitespace inside `**...**` (which breaks CommonMark bold!).
    let mut s = html
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace("&nbsp;", " ")
        .replace("&#160;", " ")
        .replace("&#xA0;", " ")
        .replace("&#xa0;", " ")
        .replace('\u{00a0}', " ")
        .replace('\u{200b}', "");

    // 1. Protect and format <pre> blocks first (LeetCode examples live inside <pre>).
    s = re_pre()
        .replace_all(&s, |caps: &regex::Captures| {
            let inner = &caps[1];
            let cleaned = strip_tags(inner);
            let decoded = html_escape::decode_html_entities(&cleaned).into_owned();
            let trimmed = decoded.trim_matches('\n');
            format!("\n\n```text\n{}\n```\n\n", trimmed)
        })
        .into_owned();

    // 2. Convert HTML <table> blocks into GFM Markdown tables.
    s = re_table()
        .replace_all(&s, |caps: &regex::Captures| {
            convert_html_table_to_gfm(&caps[1])
        })
        .into_owned();

    // 3. Protect LeetCode `<span class="example-io">...</span>` as inline code
    // so arrays like `edges = [[0,1]]` are not parsed as Markdown/Wikilinks.
    s = re_example_io()
        .replace_all(&s, |caps: &regex::Captures| {
            let inner = strip_tags(&caps[1]);
            let trimmed = inner.trim();
            if trimmed.is_empty() {
                String::new()
            } else if trimmed.contains('`') {
                format!("`` {trimmed} ``")
            } else {
                format!("`{trimmed}`")
            }
        })
        .into_owned();

    // 4. Headings h1..h6
    for level in (1..=6).rev() {
        let pat = format!(r"(?is)<h{level}[^>]*>(.*?)</h{level}>");
        if let Ok(re) = Regex::new(&pat) {
            let prefix = "#".repeat(level.min(4));
            s = re
                .replace_all(&s, |caps: &regex::Captures| {
                    format!("\n\n{} {}\n\n", prefix, caps[1].trim())
                })
                .into_owned();
        }
    }

    // 5. Images: <img ... src="..." alt="..." ...> -> real Markdown image `![alt](url)`
    // (later rewritten to `![alt](winc-image:<key>)` once downloaded via `winc/putImage`).
    s = re_img()
        .replace_all(&s, |caps: &regex::Captures| convert_img_tag(&caps[0]))
        .into_owned();

    // 6. Links: <a href="...">text</a>
    s = re_link()
        .replace_all(&s, |caps: &regex::Captures| {
            let attrs = &caps[1];
            let text = strip_tags(&caps[2]);
            let href = extract_attr(attrs, "href").unwrap_or_default();
            if href.is_empty() {
                text
            } else {
                format!("[{}]({})", text.trim(), href)
            }
        })
        .into_owned();

    // 7. Superscripts & subscripts (common in LeetCode constraints like 10<sup>4</sup>, nums<sub>i</sub>)
    s = re_sup()
        .replace_all(&s, |caps: &regex::Captures| {
            let inner = strip_tags(&caps[1]);
            format!("^{}", inner.trim())
        })
        .into_owned();
    s = re_sub()
        .replace_all(&s, |caps: &regex::Captures| {
            let inner = strip_tags(&caps[1]);
            format!("_{}", inner.trim())
        })
        .into_owned();

    // 8. Inline code, bold, and italic (keeping CommonMark-safe spacing outside `**...**`).
    s = re_code()
        .replace_all(&s, |caps: &regex::Captures| {
            let inner = strip_tags(&caps[1]);
            let trimmed = inner.trim();
            if trimmed.is_empty() {
                String::new()
            } else if trimmed.contains('`') {
                format!("`` {trimmed} ``")
            } else {
                format!("`{trimmed}`")
            }
        })
        .into_owned();

    s = re_strong()
        .replace_all(&s, |caps: &regex::Captures| format_emphasis(&caps[1], "**"))
        .into_owned();

    s = re_em()
        .replace_all(&s, |caps: &regex::Captures| format_emphasis(&caps[1], "*"))
        .into_owned();

    // 9. Lists & Blockquotes & Paragraphs
    s = re_blockquote()
        .replace_all(&s, |caps: &regex::Captures| {
            let inner = strip_tags(&caps[1]);
            let quoted = inner
                .lines()
                .map(|l| format!("> {}", l.trim()))
                .collect::<Vec<_>>()
                .join("\n");
            format!("\n\n{quoted}\n\n")
        })
        .into_owned();

    s = re_li()
        .replace_all(&s, |caps: &regex::Captures| {
            let inner = caps[1].trim().replace('\n', " ");
            format!("\n- {inner}")
        })
        .into_owned();

    s = re_br().replace_all(&s, "\n").into_owned();
    s = re_hr().replace_all(&s, "\n\n---\n\n").into_owned();
    s = re_p_open().replace_all(&s, "\n\n").into_owned();
    s = re_p_close().replace_all(&s, "\n\n").into_owned();
    s = re_list_wrap().replace_all(&s, "\n").into_owned();

    // 10. Strip any remaining HTML tags
    s = strip_tags(&s);

    // 11. Decode remaining HTML entities (&lt;, &gt;, &amp;, etc.)
    let decoded = html_escape::decode_html_entities(&s)
        .replace('\u{00a0}', " ")
        .replace('\u{200b}', "");

    // 12. Normalize excessive blank lines while preserving fenced code blocks
    let mut result_lines: Vec<String> = Vec::new();
    let mut in_code = false;
    let mut blank_run = 0usize;

    for raw_line in decoded.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            in_code = !in_code;
            blank_run = 0;
            result_lines.push(trimmed.to_string());
            continue;
        }
        if in_code {
            result_lines.push(raw_line.to_string());
            continue;
        }
        if trimmed.is_empty() {
            blank_run += 1;
            if blank_run <= 1 && !result_lines.is_empty() {
                result_lines.push(String::new());
            }
        } else {
            blank_run = 0;
            result_lines.push(trimmed.to_string());
        }
    }

    while result_lines.last().map(|l| l.is_empty()).unwrap_or(false) {
        result_lines.pop();
    }

    result_lines.join("\n")
}

/// Formats `<strong>` / `<em>` safely for CommonMark even when LeetCode puts spaces
/// or CJK punctuation (`（`, `）`, `：`) inside or adjacent to the tags.
fn format_emphasis(raw_inner: &str, marker: &str) -> String {
    let inner_no_nl = raw_inner.replace('\n', " ");
    let trimmed = inner_no_nl.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let has_lead_ws = inner_no_nl
        .chars()
        .next()
        .map(|c| c.is_whitespace())
        .unwrap_or(false);
    let has_trail_ws = inner_no_nl
        .chars()
        .last()
        .map(|c| c.is_whitespace())
        .unwrap_or(false);

    // CommonMark flanking rule: if bold/italic starts or ends with punctuation
    // (e.g. `**有向无环图（DAG）**` or `**示例 1：**`), adding surrounding spaces
    // ensures the closing `**` is always recognized as right-flanking next to CJK text.
    let starts_punct = trimmed
        .chars()
        .next()
        .map(|c| !c.is_alphanumeric())
        .unwrap_or(false);
    let ends_punct = trimmed
        .chars()
        .last()
        .map(|c| !c.is_alphanumeric())
        .unwrap_or(false);

    let lead = if has_lead_ws || starts_punct { " " } else { "" };
    let trail = if has_trail_ws || ends_punct { " " } else { "" };
    format!("{lead}{marker}{trimmed}{marker}{trail}")
}

fn convert_html_table_to_gfm(table_inner: &str) -> String {
    let mut rows: Vec<Vec<String>> = Vec::new();
    for tr_cap in re_tr().captures_iter(table_inner) {
        let mut cells = Vec::new();
        for cell_cap in re_td_th().captures_iter(&tr_cap[1]) {
            let mut c = cell_cap[1].replace('\n', " ");
            c = re_sup()
                .replace_all(&c, |cap: &regex::Captures| format!("^{}", strip_tags(&cap[1]).trim()))
                .into_owned();
            c = re_sub()
                .replace_all(&c, |cap: &regex::Captures| format!("_{}", strip_tags(&cap[1]).trim()))
                .into_owned();
            c = re_code()
                .replace_all(&c, |cap: &regex::Captures| format!("`{}`", strip_tags(&cap[1]).trim()))
                .into_owned();
            c = strip_tags(&c);
            let decoded = html_escape::decode_html_entities(&c)
                .replace('\u{00a0}', " ")
                .replace('|', "\\|");
            let collapsed = decoded.split_whitespace().collect::<Vec<_>>().join(" ");
            cells.push(collapsed);
        }
        if !cells.is_empty() {
            rows.push(cells);
        }
    }

    if rows.is_empty() {
        return String::new();
    }

    let col_count = rows.iter().map(|r| r.len()).max().unwrap_or(1);
    let mut md = String::from("\n\n");

    let header = &rows[0];
    md.push('|');
    for i in 0..col_count {
        let cell = header.get(i).map(|s| s.as_str()).unwrap_or("");
        md.push_str(&format!(" {cell} |"));
    }
    md.push('\n');

    md.push('|');
    for _ in 0..col_count {
        md.push_str(" --- |");
    }
    md.push('\n');

    for row in rows.iter().skip(1) {
        md.push('|');
        for i in 0..col_count {
            let cell = row.get(i).map(|s| s.as_str()).unwrap_or("");
            md.push_str(&format!(" {cell} |"));
        }
        md.push('\n');
    }
    md.push('\n');
    md
}

fn convert_img_tag(tag: &str) -> String {
    let raw_src = extract_attr(tag, "src").unwrap_or_default();
    let src = normalize_image_url(&raw_src);
    if src.is_empty() {
        return String::new();
    }
    let alt_raw = extract_attr(tag, "alt").unwrap_or_default();
    let alt = if alt_raw.trim().is_empty() {
        "image"
    } else {
        alt_raw.trim()
    };
    format!("\n\n![{alt}]({src})\n\n")
}

fn normalize_image_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("//") {
        format!("https://{rest}")
    } else {
        trimmed.to_string()
    }
}

/// Normalizes LeetCode community/official solution Markdown for Winc's native Markdown renderer.
/// Converts LeetCode multi-tab code fence headers like:
///   ```C++ [sol1-C++]   ->   **C++**\n```cpp
///   ```Python3 []       ->   **Python3**\n```python
/// and converts raw `<img ...>` tags into Markdown images so `winc/putImage` renders them natively.
pub fn normalize_solution_markdown(raw: &str) -> String {
    let mut out = Vec::new();
    let mut in_fence = false;

    for raw_line in raw.replace("\r\n", "\n").lines() {
        let trimmed = raw_line.trim();
        if let Some(after_ticks) = trimmed.strip_prefix("```") {
            if !in_fence {
                in_fence = true;
                let info = after_ticks.trim();
                if let Some((lang_part, _bracket_rest)) = info.split_once('[') {
                    let display_lang = lang_part.trim();
                    let norm_lang = normalize_fence_lang(display_lang);
                    if !display_lang.is_empty() {
                        out.push(format!("**{display_lang}**"));
                    }
                    out.push(format!("```{norm_lang}"));
                } else {
                    let norm_lang = normalize_fence_lang(info);
                    out.push(format!("```{norm_lang}"));
                }
            } else {
                in_fence = false;
                out.push("```".to_string());
            }
            continue;
        }

        if in_fence {
            out.push(raw_line.to_string());
        } else {
            let mut cleaned = raw_line
                .replace("<br>", "  \n")
                .replace("<br/>", "  \n")
                .replace("<br />", "  \n");
            if cleaned.contains("<img") || cleaned.contains("<IMG") {
                cleaned = re_img()
                    .replace_all(&cleaned, |caps: &regex::Captures| convert_img_tag(&caps[0]))
                    .into_owned();
            }
            out.push(cleaned);
        }
    }

    out.join("\n")
}

/// Extracts unique remote `http(s)://` image URLs from Markdown (`![alt](url)`).
pub fn extract_remote_image_urls(md: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut urls = Vec::new();
    for cap in re_md_image().captures_iter(md) {
        let raw = cap[2].trim();
        let url_part = raw.split_whitespace().next().unwrap_or("");
        let normalized = normalize_image_url(url_part);
        if (normalized.starts_with("https://") || normalized.starts_with("http://"))
            && seen.insert(normalized.clone())
        {
            urls.push(normalized);
        }
    }
    urls
}

/// Rewrites Markdown images `![alt](https://...)` to `![alt](winc-image:<key>)`
/// whenever the image has been cached into Winc via `winc/putImage`.
pub fn rewrite_markdown_images(md: &str, url_to_key: &HashMap<String, String>) -> String {
    re_md_image()
        .replace_all(md, |caps: &regex::Captures| {
            let alt = &caps[1];
            let raw = caps[2].trim();
            let url_part = raw.split_whitespace().next().unwrap_or("");
            let normalized = normalize_image_url(url_part);
            if let Some(key) = url_to_key.get(&normalized) {
                format!("![{alt}](winc-image:{key})")
            } else {
                caps[0].to_string()
            }
        })
        .into_owned()
}

/// Minimal zero-dependency RFC 4648 standard base64 encoder for `winc/putImage`.
pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let (chunks, remainder) = input.as_chunks::<3>();
    for c in chunks {
        let n = ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | (c[2] as u32);
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        out.push(TABLE[(n & 0x3F) as usize] as char);
    }
    match remainder {
        [a] => {
            let n = (*a as u32) << 16;
            out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
            out.push('=');
            out.push('=');
        }
        [a, b] => {
            let n = ((*a as u32) << 16) | ((*b as u32) << 8);
            out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

fn normalize_fence_lang(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "c++" | "cpp" | "cc" => "cpp",
        "c" => "c",
        "python" | "python3" | "py" => "python",
        "java" => "java",
        "rust" | "rs" => "rust",
        "go" | "golang" => "go",
        "javascript" | "js" => "javascript",
        "typescript" | "ts" => "typescript",
        "c#" | "csharp" | "cs" => "csharp",
        "kotlin" | "kt" => "kotlin",
        "swift" => "swift",
        "php" => "php",
        "ruby" | "rb" => "ruby",
        "scala" => "scala",
        "dart" => "dart",
        "sql" | "mysql" | "postgresql" => "sql",
        "bash" | "sh" | "shell" => "bash",
        _ => "text",
    }
}

fn strip_tags(input: &str) -> String {
    re_any_tag().replace_all(input, "").into_owned()
}

fn extract_attr(tag: &str, name: &str) -> Option<String> {
    let pat = format!(r#"(?i)\b{name}\s*=\s*(?:"([^"]*)"|'([^']*)')"#);
    let re = Regex::new(&pat).ok()?;
    let caps = re.captures(tag)?;
    caps.get(1)
        .or_else(|| caps.get(2))
        .map(|m| m.as_str().to_string())
}

fn re_pre() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<pre[^>]*>(.*?)</pre>").unwrap())
}

fn re_table() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<table[^>]*>(.*?)</table>").unwrap())
}

fn re_tr() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<tr[^>]*>(.*?)</tr>").unwrap())
}

fn re_td_th() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<(?:th|td)[^>]*>(.*?)</(?:th|td)>").unwrap())
}

fn re_example_io() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?is)<span[^>]*class\s*=\s*["'][^"']*example-io[^"']*["'][^>]*>(.*?)</span>"#)
            .unwrap()
    })
}

fn re_img() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<img\b[^>]*>").unwrap())
}

fn re_md_image() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"!\[([^\]]*)\]\(([^)]+)\)").unwrap())
}

fn re_link() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<a\b([^>]*)>(.*?)</a>").unwrap())
}

fn re_sup() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<sup[^>]*>(.*?)</sup>").unwrap())
}

fn re_sub() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<sub[^>]*>(.*?)</sub>").unwrap())
}

fn re_code() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<code[^>]*>(.*?)</code>").unwrap())
}

fn re_strong() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<(?:strong|b)[^>]*>(.*?)</(?:strong|b)>").unwrap())
}

fn re_em() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<(?:em|i)[^>]*>(.*?)</(?:em|i)>").unwrap())
}

fn re_blockquote() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<blockquote[^>]*>(.*?)</blockquote>").unwrap())
}

fn re_li() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<li[^>]*>(.*?)</li>").unwrap())
}

fn re_br() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<br\s*/?>").unwrap())
}

fn re_hr() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<hr\s*/?>").unwrap())
}

fn re_p_open() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<(?:p|div)[^>]*>").unwrap())
}

fn re_p_close() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)</(?:p|div)>").unwrap())
}

fn re_list_wrap() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)</?(?:ul|ol)[^>]*>").unwrap())
}

fn re_any_tag() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<[^>]+>").unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_leetcode_html_cleanly() {
        let html = r#"<p>Given an array <code>nums</code> and <code>target</code>.</p>
<p><strong>Example 1:</strong></p>
<pre><strong>Input:</strong> nums = [2,7,11,15], target = 9
<strong>Output:</strong> [0,1]</pre>
<ul><li><code>2 &lt;= nums.length &lt;= 10<sup>4</sup></code></li></ul>"#;
        let md = html_to_markdown(html);
        assert!(md.contains("`nums`"));
        assert!(md.contains("**Example 1:**"));
        assert!(md.contains("```text"));
        assert!(md.contains("Input: nums = [2,7,11,15], target = 9"));
        assert!(md.contains("10^4"));
    }

    #[test]
    fn fixes_nbsp_bold_tables_example_io_and_images_from_3530() {
        let html = r#"<p><strong>拓扑排序&nbsp;</strong>是一个线性排序。</p>
<p><strong>输入：</strong> <span class="example-io">n = 2, edges = [[0,1]], score = [2,3]</span></p>
<p><img src="https://pic.leetcode.cn/test.png" style="width: 200px;" /></p>
<table><thead><tr><th>节点</th><th>得分</th></tr></thead><tbody><tr><td>0</td><td>2</td></tr></tbody></table>"#;
        let md = html_to_markdown(html);
        assert!(md.contains("**拓扑排序**"), "bold with trailing &nbsp; failed: {md}");
        assert!(!md.contains("**拓扑排序 **"), "trailing space inside bold: {md}");
        assert!(md.contains("`n = 2, edges = [[0,1]], score = [2,3]`"), "example-io not wrapped: {md}");
        assert!(md.contains("![image](https://pic.leetcode.cn/test.png)"), "image syntax failed: {md}");
        assert!(md.contains("| 节点 | 得分 |\n| --- | --- |\n| 0 | 2 |"), "table conversion failed: {md}");

        let urls = extract_remote_image_urls(&md);
        assert_eq!(urls, vec!["https://pic.leetcode.cn/test.png"]);

        let mut map = HashMap::new();
        map.insert("https://pic.leetcode.cn/test.png".to_string(), "lc-img-1".to_string());
        let rewritten = rewrite_markdown_images(&md, &map);
        assert!(rewritten.contains("![image](winc-image:lc-img-1)"));
    }

    #[test]
    fn encodes_base64_per_rfc4648() {
        assert_eq!(encode_base64(b"Man"), "TWFu");
        assert_eq!(encode_base64(b"Ma"), "TWE=");
        assert_eq!(encode_base64(b"M"), "TQ==");
        assert_eq!(encode_base64(b""), "");
    }
}
