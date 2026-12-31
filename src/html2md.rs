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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SolutionCodeTab {
    pub label: String,
    pub lang: String,
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SolutionSlide {
    pub alt: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SolutionSegment {
    Markdown(String),
    CodeTabs(Vec<SolutionCodeTab>),
    ImageCarousel(Vec<SolutionSlide>),
    VideoNote,
}

/// Returns true if a solution code-tab language (normalized or raw) matches the user's
/// selected LeetCode language slug (e.g., `"cpp"` <-> `"C++"`, `"golang"` <-> `"go"`).
pub fn solution_lang_matches(tab_lang: &str, selected_lang: &str) -> bool {
    let a = normalize_fence_lang(tab_lang);
    let b = normalize_fence_lang(selected_lang);
    a != "text" && a == b
}

/// Parses LeetCode CN's angle-bracket image carousel syntax:
///   `<![fig1](https://.../1.png),![fig2](https://.../2.png)>`
/// into ordered slides (only when the entire line consists of comma-separated Markdown images).
fn parse_carousel_slides(line: &str) -> Option<Vec<SolutionSlide>> {
    let trimmed = line.trim();
    if !(trimmed.starts_with('<') && trimmed.ends_with('>') && trimmed.contains("![")) {
        return None;
    }
    let inner = &trimmed[1..trimmed.len() - 1];
    let mut slides = Vec::new();
    for cap in re_md_image().captures_iter(inner) {
        let alt = cap[1].trim().to_string();
        let raw = cap[2].trim();
        let url_part = raw.split_whitespace().next().unwrap_or("");
        let url = normalize_image_url(url_part);
        if !url.is_empty() {
            slides.push(SolutionSlide {
                alt: if alt.is_empty() { "image".to_string() } else { alt },
                url,
            });
        }
    }
    if slides.is_empty() {
        return None;
    }
    let leftover = re_md_image().replace_all(inner, "");
    if leftover.chars().all(|c| c == ',' || c.is_whitespace()) {
        Some(slides)
    } else {
        None
    }
}

/// Unwraps LeetCode CN's angle-bracket image carousel syntax into standalone Markdown images
/// (used when extracting all remote image URLs for preloading).
fn unwrap_carousel_images(line: &str) -> Option<String> {
    let slides = parse_carousel_slides(line)?;
    let rendered: Vec<String> = slides
        .into_iter()
        .map(|s| format!("![{}]({})", s.alt, s.url))
        .collect();
    Some(format!("\n\n{}\n\n", rendered.join("\n\n")))
}

fn clean_solution_prose_line(raw_line: &str) -> String {
    if let Some(unwrapped) = unwrap_carousel_images(raw_line) {
        return unwrapped;
    }
    let mut cleaned = raw_line
        .replace("<br>", "  \n")
        .replace("<br/>", "  \n")
        .replace("<br />", "  \n");
    if cleaned.contains("<img") || cleaned.contains("<IMG") {
        cleaned = re_img()
            .replace_all(&cleaned, |caps: &regex::Captures| convert_img_tag(&caps[0]))
            .into_owned();
    }
    cleaned
}

fn pretty_lang_label(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "c++" | "cpp" | "cc" => "C++".to_string(),
        "c" => "C".to_string(),
        "python" => "Python".to_string(),
        "python3" | "py" => "Python3".to_string(),
        "java" => "Java".to_string(),
        "rust" | "rs" => "Rust".to_string(),
        "go" | "golang" => "Go".to_string(),
        "javascript" | "js" => "JavaScript".to_string(),
        "typescript" | "ts" => "TypeScript".to_string(),
        "c#" | "csharp" | "cs" => "C#".to_string(),
        "kotlin" | "kt" => "Kotlin".to_string(),
        "swift" => "Swift".to_string(),
        "php" => "PHP".to_string(),
        "ruby" | "rb" => "Ruby".to_string(),
        "scala" => "Scala".to_string(),
        "dart" => "Dart".to_string(),
        "mysql" => "MySQL".to_string(),
        "sql" => "SQL".to_string(),
        _ => raw.trim().to_string(),
    }
}

/// Parses LeetCode bracketed code-fence metadata like `C++ [sol1-C++]`, `Python [sol1-Python3]`,
/// `cpp []`, or `cpp [方法一]` into `(optional_group_key, display_tab_label)`.
fn parse_fence_group_and_label(lang_raw: &str, bracket_inner: &str) -> (Option<String>, String) {
    let b = bracket_inner.trim();
    if b.is_empty() {
        let lbl = pretty_lang_label(lang_raw);
        return (None, if lbl.is_empty() { "Code".to_string() } else { lbl });
    }
    if let Some((grp, suffix)) = b.split_once('-') {
        let g = grp.trim();
        let s = suffix.trim();
        let group = (!g.is_empty()).then(|| g.to_ascii_lowercase());
        let label = if !s.is_empty() {
            s.to_string()
        } else {
            pretty_lang_label(lang_raw)
        };
        return (
            group,
            if label.is_empty() { "Code".to_string() } else { label },
        );
    }
    // Single token inside `[...]`: if it looks like an opaque group id (`sol1`, `group1`),
    // prefer the language name as tab title; otherwise use the bracket label directly.
    let lower_b = b.to_ascii_lowercase();
    let looks_like_group_id = (lower_b.starts_with("sol") || lower_b.starts_with("group"))
        && lower_b
            .chars()
            .skip_while(|c| c.is_ascii_alphabetic())
            .all(|c| c.is_ascii_digit());
    if looks_like_group_id {
        let lbl = pretty_lang_label(lang_raw);
        (
            Some(lower_b),
            if lbl.is_empty() { b.to_string() } else { lbl },
        )
    } else {
        (None, b.to_string())
    }
}

fn is_video_ext(text: &str) -> bool {
    let lower = text
        .trim()
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    lower.ends_with(".mp4")
        || lower.ends_with(".mov")
        || lower.ends_with(".webm")
        || lower.ends_with(".mkv")
        || lower.ends_with(".m4v")
        || lower.ends_with(".m3u8")
}

/// Detects LeetCode embedded video placeholders (`![...xxx.mp4](<uuid-or-url>)`, `<video>`, or
/// video `<iframe>` lines) so we can show a clean notice instead of a broken filename.
fn is_video_embed_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("<video")
        || (lower.starts_with("<iframe")
            && (lower.contains("bilibili")
                || lower.contains("youtube")
                || lower.contains("youtu.be")
                || lower.contains("vimeo")
                || lower.contains("player")))
    {
        return true;
    }
    if let Some(cap) = re_md_image().captures(trimmed) {
        if cap[0].len() == trimmed.len() {
            let alt = &cap[1];
            let url = cap[2].split_whitespace().next().unwrap_or("");
            if is_video_ext(alt) || is_video_ext(url) {
                return true;
            }
        }
    }
    false
}

/// Parses LeetCode solution Markdown into alternating prose (`Markdown`), multi-language
/// tabbed code groups (`CodeTabs`), in-place image carousels (`ImageCarousel`), and video notices.
pub fn parse_solution_segments(raw: &str) -> Vec<SolutionSegment> {
    enum RawPart {
        Prose(String),
        Carousel(Vec<SolutionSlide>),
        Video,
        Fence {
            lang_raw: String,
            lang_norm: &'static str,
            bracket: Option<String>,
            code: String,
        },
    }

    let mut parts: Vec<RawPart> = Vec::new();
    let mut prose_buf: Vec<String> = Vec::new();
    let mut in_fence = false;
    let mut fence_lang_raw = String::new();
    let mut fence_lang_norm: &'static str = "text";
    let mut fence_bracket: Option<String> = None;
    let mut fence_lines: Vec<String> = Vec::new();

    let flush_prose = |buf: &mut Vec<String>, out: &mut Vec<RawPart>| {
        if !buf.is_empty() {
            out.push(RawPart::Prose(buf.join("\n")));
            buf.clear();
        }
    };

    for raw_line in raw.replace("\r\n", "\n").lines() {
        let trimmed = raw_line.trim();
        if let Some(after_ticks) = trimmed.strip_prefix("```") {
            if !in_fence {
                flush_prose(&mut prose_buf, &mut parts);
                in_fence = true;
                fence_lines.clear();
                let info = after_ticks.trim();
                if let Some((lang_part, bracket_rest)) = info.split_once('[') {
                    let display_lang = lang_part.trim();
                    let inner = bracket_rest
                        .split_once(']')
                        .map(|(b, _)| b)
                        .unwrap_or(bracket_rest)
                        .trim();
                    fence_lang_raw = display_lang.to_string();
                    fence_lang_norm = normalize_fence_lang(display_lang);
                    fence_bracket = Some(inner.to_string());
                } else {
                    fence_lang_raw = info.to_string();
                    fence_lang_norm = normalize_fence_lang(info);
                    fence_bracket = None;
                }
            } else {
                in_fence = false;
                parts.push(RawPart::Fence {
                    lang_raw: std::mem::take(&mut fence_lang_raw),
                    lang_norm: fence_lang_norm,
                    bracket: fence_bracket.take(),
                    code: fence_lines.join("\n"),
                });
                fence_lines.clear();
            }
            continue;
        }

        if in_fence {
            fence_lines.push(raw_line.to_string());
        } else if is_video_embed_line(raw_line) {
            flush_prose(&mut prose_buf, &mut parts);
            parts.push(RawPart::Video);
        } else if let Some(slides) = parse_carousel_slides(raw_line) {
            if slides.len() >= 2 {
                flush_prose(&mut prose_buf, &mut parts);
                parts.push(RawPart::Carousel(slides));
            } else if let Some(one) = slides.into_iter().next() {
                prose_buf.push(format!("\n\n![{}]({})\n\n", one.alt, one.url));
            }
        } else {
            prose_buf.push(clean_solution_prose_line(raw_line));
        }
    }
    if in_fence {
        parts.push(RawPart::Fence {
            lang_raw: fence_lang_raw,
            lang_norm: fence_lang_norm,
            bracket: fence_bracket,
            code: fence_lines.join("\n"),
        });
    }
    flush_prose(&mut prose_buf, &mut parts);

    let mut segments: Vec<SolutionSegment> = Vec::new();
    let mut md_acc = String::new();
    let mut cur_group: Option<Option<String>> = None;
    let mut cur_tabs: Vec<SolutionCodeTab> = Vec::new();

    let push_md = |acc: &mut String, text: &str| {
        if !acc.is_empty() && !acc.ends_with('\n') {
            acc.push('\n');
        }
        acc.push_str(text);
    };

    let flush_md = |acc: &mut String, segs: &mut Vec<SolutionSegment>| {
        if !acc.trim().is_empty() {
            segs.push(SolutionSegment::Markdown(std::mem::take(acc)));
        } else {
            acc.clear();
        }
    };

    let flush_tabs = |grp: &mut Option<Option<String>>,
                      tabs: &mut Vec<SolutionCodeTab>,
                      acc: &mut String,
                      segs: &mut Vec<SolutionSegment>| {
        if tabs.len() >= 2 {
            flush_md(acc, segs);
            segs.push(SolutionSegment::CodeTabs(std::mem::take(tabs)));
        } else if let Some(single) = tabs.pop() {
            if !single.label.is_empty() {
                push_md(acc, &format!("\n**{}**\n", single.label));
            }
            push_md(acc, &format!("```{}\n{}\n```\n", single.lang, single.code));
        }
        *grp = None;
    };

    for part in parts {
        match part {
            RawPart::Prose(text) => {
                if text.trim().is_empty() {
                    if cur_tabs.is_empty() {
                        push_md(&mut md_acc, &text);
                    }
                    continue;
                }
                flush_tabs(&mut cur_group, &mut cur_tabs, &mut md_acc, &mut segments);
                push_md(&mut md_acc, &text);
            }
            RawPart::Carousel(slides) => {
                flush_tabs(&mut cur_group, &mut cur_tabs, &mut md_acc, &mut segments);
                flush_md(&mut md_acc, &mut segments);
                segments.push(SolutionSegment::ImageCarousel(slides));
            }
            RawPart::Video => {
                flush_tabs(&mut cur_group, &mut cur_tabs, &mut md_acc, &mut segments);
                flush_md(&mut md_acc, &mut segments);
                segments.push(SolutionSegment::VideoNote);
            }
            RawPart::Fence {
                lang_raw,
                lang_norm,
                bracket: Some(b_inner),
                code,
            } => {
                let (grp_key, label) = parse_fence_group_and_label(&lang_raw, &b_inner);
                let lang = if lang_norm != "text" {
                    lang_norm
                } else {
                    normalize_fence_lang(&label)
                };
                let same_group = match &cur_group {
                    None => true,
                    Some(prev) => prev == &grp_key,
                };
                if !same_group {
                    flush_tabs(&mut cur_group, &mut cur_tabs, &mut md_acc, &mut segments);
                }
                cur_group = Some(grp_key);
                cur_tabs.push(SolutionCodeTab {
                    label,
                    lang: lang.to_string(),
                    code,
                });
            }
            RawPart::Fence {
                lang_norm,
                bracket: None,
                code,
                ..
            } => {
                flush_tabs(&mut cur_group, &mut cur_tabs, &mut md_acc, &mut segments);
                push_md(&mut md_acc, &format!("```{lang_norm}\n{code}\n```\n"));
            }
        }
    }
    flush_tabs(&mut cur_group, &mut cur_tabs, &mut md_acc, &mut segments);
    flush_md(&mut md_acc, &mut segments);

    segments
}

/// Normalizes LeetCode community/official solution Markdown for image extraction and plain display.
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
        } else if !is_video_embed_line(raw_line) {
            out.push(clean_solution_prose_line(raw_line));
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

    #[test]
    fn parses_solution_code_tabs_and_unwraps_carousel_images() {
        let raw = r#"思路说明。

<![fig1](https://assets.leetcode-cn.com/1.png),![fig2](https://assets.leetcode-cn.com/2.png)>

```C++ [sol1-C++]
class Solution {};
```

```Java [sol1-Java]
class Solution {}
```

```Python [sol1-Python3]
class Solution: pass
```

方法二：

```cpp []
int a = 1;
```
```golang []
var a = 1
```
"#;
        let segs = parse_solution_segments(raw);
        assert_eq!(segs.len(), 5);
        match &segs[0] {
            SolutionSegment::Markdown(md) => {
                assert!(md.contains("思路说明"));
            }
            other => panic!("expected Markdown, got {other:?}"),
        }
        match &segs[1] {
            SolutionSegment::ImageCarousel(slides) => {
                assert_eq!(slides.len(), 2);
                assert_eq!(slides[0].alt, "fig1");
                assert_eq!(slides[0].url, "https://assets.leetcode-cn.com/1.png");
                assert_eq!(slides[1].alt, "fig2");
                assert_eq!(slides[1].url, "https://assets.leetcode-cn.com/2.png");
            }
            other => panic!("expected ImageCarousel, got {other:?}"),
        }
        match &segs[2] {
            SolutionSegment::CodeTabs(tabs) => {
                assert_eq!(tabs.len(), 3);
                assert_eq!(tabs[0].label, "C++");
                assert_eq!(tabs[0].lang, "cpp");
                assert_eq!(tabs[1].label, "Java");
                assert_eq!(tabs[2].label, "Python3");
                assert_eq!(tabs[2].lang, "python");
            }
            other => panic!("expected CodeTabs, got {other:?}"),
        }
        match &segs[4] {
            SolutionSegment::CodeTabs(tabs) => {
                assert_eq!(tabs.len(), 2);
                assert_eq!(tabs[0].label, "C++");
                assert_eq!(tabs[1].label, "Go");
                assert_eq!(tabs[1].lang, "go");
            }
            other => panic!("expected CodeTabs, got {other:?}"),
        }

        let norm = normalize_solution_markdown(raw);
        assert_eq!(
            extract_remote_image_urls(&norm),
            vec![
                "https://assets.leetcode-cn.com/1.png",
                "https://assets.leetcode-cn.com/2.png"
            ]
        );
        assert!(solution_lang_matches("cpp", "C++"));
        assert!(solution_lang_matches("python", "python3"));
        assert!(solution_lang_matches("go", "golang"));

        let with_video = "📺 视频题解\n\n![..验证二叉搜索树 - Lizzi.mp4](9b7b0e2e-1234-5678-9abc-def012345678)\n\n正文";
        let v_segs = parse_solution_segments(with_video);
        assert!(v_segs.iter().any(|s| matches!(s, SolutionSegment::VideoNote)));
        assert!(!normalize_solution_markdown(with_video).contains("Lizzi.mp4"));
    }
}
