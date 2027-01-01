use regex::Regex;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::html2md::html_to_markdown;
use crate::models::{CodeSnippet, Endpoint, LcFileMeta, ProblemDetail};

#[derive(Debug, Clone, Copy)]
pub struct LangInfo {
    pub slug: &'static str,
    pub ext: &'static str,
    pub line_comment: &'static str,
    pub block_start: &'static str,
    pub block_mid: &'static str,
    pub block_end: &'static str,
}

pub const LANGUAGES: &[LangInfo] = &[
    LangInfo { slug: "cpp", ext: "cpp", line_comment: "//", block_start: "/*", block_mid: " * ", block_end: " */" },
    LangInfo { slug: "python3", ext: "py", line_comment: "#", block_start: "#", block_mid: "# ", block_end: "#" },
    LangInfo { slug: "python", ext: "py", line_comment: "#", block_start: "#", block_mid: "# ", block_end: "#" },
    LangInfo { slug: "java", ext: "java", line_comment: "//", block_start: "/*", block_mid: " * ", block_end: " */" },
    LangInfo { slug: "rust", ext: "rs", line_comment: "//", block_start: "/*", block_mid: " * ", block_end: " */" },
    LangInfo { slug: "golang", ext: "go", line_comment: "//", block_start: "/*", block_mid: " * ", block_end: " */" },
    LangInfo { slug: "javascript", ext: "js", line_comment: "//", block_start: "/*", block_mid: " * ", block_end: " */" },
    LangInfo { slug: "typescript", ext: "ts", line_comment: "//", block_start: "/*", block_mid: " * ", block_end: " */" },
    LangInfo { slug: "c", ext: "c", line_comment: "//", block_start: "/*", block_mid: " * ", block_end: " */" },
    LangInfo { slug: "csharp", ext: "cs", line_comment: "//", block_start: "/*", block_mid: " * ", block_end: " */" },
    LangInfo { slug: "kotlin", ext: "kt", line_comment: "//", block_start: "/*", block_mid: " * ", block_end: " */" },
    LangInfo { slug: "swift", ext: "swift", line_comment: "//", block_start: "/*", block_mid: " * ", block_end: " */" },
    LangInfo { slug: "php", ext: "php", line_comment: "//", block_start: "/*", block_mid: " * ", block_end: " */" },
    LangInfo { slug: "ruby", ext: "rb", line_comment: "#", block_start: "#", block_mid: "# ", block_end: "#" },
    LangInfo { slug: "scala", ext: "scala", line_comment: "//", block_start: "/*", block_mid: " * ", block_end: " */" },
    LangInfo { slug: "dart", ext: "dart", line_comment: "//", block_start: "/*", block_mid: " * ", block_end: " */" },
    LangInfo { slug: "mysql", ext: "sql", line_comment: "--", block_start: "--", block_mid: "-- ", block_end: "--" },
    LangInfo { slug: "mssql", ext: "sql", line_comment: "--", block_start: "--", block_mid: "-- ", block_end: "--" },
    LangInfo { slug: "oraclesql", ext: "sql", line_comment: "--", block_start: "--", block_mid: "-- ", block_end: "--" },
    LangInfo { slug: "postgresql", ext: "sql", line_comment: "--", block_start: "--", block_mid: "-- ", block_end: "--" },
    LangInfo { slug: "pythondata", ext: "py", line_comment: "#", block_start: "#", block_mid: "# ", block_end: "#" },
    LangInfo { slug: "bash", ext: "sh", line_comment: "#", block_start: "#", block_mid: "# ", block_end: "#" },
    LangInfo { slug: "elixir", ext: "ex", line_comment: "#", block_start: "#", block_mid: "# ", block_end: "#" },
    LangInfo { slug: "erlang", ext: "erl", line_comment: "%", block_start: "%", block_mid: "% ", block_end: "%" },
    LangInfo { slug: "racket", ext: "rkt", line_comment: ";", block_start: ";", block_mid: "; ", block_end: ";" },
    LangInfo { slug: "cangjie", ext: "cj", line_comment: "//", block_start: "/*", block_mid: " * ", block_end: " */" },
];

/// Normalizes language display names, file extensions, and common aliases to canonical LeetCode `langSlug`.
pub fn normalize_lang_slug(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "go" | "golang" => "golang".to_string(),
        "c++" | "cpp" | "cc" | "cxx" => "cpp".to_string(),
        "c#" | "cs" | "csharp" => "csharp".to_string(),
        "js" | "javascript" | "node" | "nodejs" => "javascript".to_string(),
        "ts" | "typescript" => "typescript".to_string(),
        "py" | "py3" | "python3" => "python3".to_string(),
        "python" => "python".to_string(),
        "pandas" | "pythondata" => "pythondata".to_string(),
        "rs" | "rust" => "rust".to_string(),
        "kt" | "kotlin" => "kotlin".to_string(),
        "rb" | "ruby" => "ruby".to_string(),
        "sh" | "bash" | "shell" => "bash".to_string(),
        "sql" | "mysql" => "mysql".to_string(),
        "postgres" | "postgresql" | "pgsql" => "postgresql".to_string(),
        "oracle" | "oraclesql" => "oraclesql".to_string(),
        "mssql" | "sqlserver" | "ms sql server" => "mssql".to_string(),
        other => other.to_string(),
    }
}

/// Finds the canonical `lang_slug` in `snippets` matching `desired` (accepting aliases & display names).
pub fn match_snippet_lang<'a>(snippets: &'a [CodeSnippet], desired: &str) -> Option<&'a str> {
    let norm = normalize_lang_slug(desired);
    if norm.is_empty() {
        return None;
    }
    if let Some(s) = snippets
        .iter()
        .find(|s| s.lang_slug.eq_ignore_ascii_case(&norm) || normalize_lang_slug(&s.lang) == norm)
    {
        return Some(s.lang_slug.as_str());
    }
    if norm == "python" {
        if let Some(s) = snippets
            .iter()
            .find(|s| s.lang_slug.eq_ignore_ascii_case("python3"))
        {
            return Some(s.lang_slug.as_str());
        }
    } else if norm == "python3" {
        if let Some(s) = snippets
            .iter()
            .find(|s| s.lang_slug.eq_ignore_ascii_case("python"))
        {
            return Some(s.lang_slug.as_str());
        }
    }
    None
}

pub fn lang_info(slug: &str) -> LangInfo {
    let norm = normalize_lang_slug(slug);
    LANGUAGES
        .iter()
        .copied()
        .find(|l| l.slug == norm)
        .unwrap_or(LangInfo {
            slug: "cpp",
            ext: "txt",
            line_comment: "//",
            block_start: "/*",
            block_mid: " * ",
            block_end: " */",
        })
}

/// Computes the optional subfolder name under the solutions root for a new solution file.
///
/// Supported modes:
/// - `"none"` (default): flat in root directory
/// - `"bucket100"`: 4-digit zero-padded 100-problem buckets (`0001-0100`, `0101-0200`, ...; non-numeric IDs -> `special`)
/// - `"difficulty"`: `easy` / `medium` / `hard`
/// - `"language"`: normalized language slug (`cpp`, `python3`, `rust`, `golang`, ...)
pub fn solution_subfolder(
    detail: &ProblemDetail,
    lang_slug: &str,
    folder_mode: &str,
) -> Option<String> {
    match folder_mode.trim().to_ascii_lowercase().as_str() {
        "bucket100" => {
            let bucket = match detail.frontend_id.trim().parse::<usize>() {
                Ok(n) if n > 0 => {
                    let start = ((n - 1) / 100) * 100 + 1;
                    let end = start + 99;
                    format!("{start:04}-{end:04}")
                }
                _ => "special".to_string(),
            };
            Some(bucket)
        }
        "difficulty" => Some(detail.difficulty.key().to_string()),
        "language" => {
            let clean = sanitize_filename_part(&lang_slug.trim().to_ascii_lowercase());
            if clean.is_empty() {
                Some("code".to_string())
            } else {
                Some(clean)
            }
        }
        _ => None,
    }
}

pub fn build_solution_path(
    base_dir: &Path,
    detail: &ProblemDetail,
    lang_slug: &str,
    name_format: &str,
    folder_mode: &str,
) -> PathBuf {
    let info = lang_info(lang_slug);
    let safe_id = sanitize_filename_part(&detail.frontend_id);
    let safe_slug = sanitize_filename_part(&detail.title_slug);
    let kebab_title = title_to_kebab_stem(detail.display_title());
    let camel = slug_to_camel(&detail.title_slug);

    let stem = match name_format {
        "id-slug" => format!("{safe_id}.{safe_slug}"),
        "id-camel" => format!("{safe_id}.{camel}"),
        "slug" => safe_slug,
        _ => format!("{safe_id}.{kebab_title}"),
    };

    let filename = format!("{stem}.{}", info.ext);
    match solution_subfolder(detail, lang_slug, folder_mode) {
        Some(sub) => base_dir.join(sub).join(filename),
        None => base_dir.join(filename),
    }
}

const MAX_SOLUTION_SEARCH_DEPTH: usize = 3;

fn should_skip_scan_dir(name: &str) -> bool {
    name.starts_with('.')
        || matches!(
            name,
            "target" | "node_modules" | "__pycache__" | "build" | "dist"
        )
}

fn walk_solution_files_bfs<F>(base_dir: &Path, mut visit: F)
where
    F: FnMut(PathBuf) -> bool,
{
    if !base_dir.is_dir() {
        return;
    }
    let mut queue: VecDeque<(PathBuf, usize)> = VecDeque::new();
    queue.push_back((base_dir.to_path_buf(), 0));

    while let Some((dir, depth)) = queue.pop_front() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = Vec::new();
        let mut subdirs: Vec<PathBuf> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if path.is_dir() {
                if depth < MAX_SOLUTION_SEARCH_DEPTH && !should_skip_scan_dir(name) {
                    subdirs.push(path);
                }
            } else if path.is_file() {
                files.push(path);
            }
        }
        files.sort();
        subdirs.sort();

        for path in files {
            if visit(path) {
                return;
            }
        }
        for sub in subdirs {
            queue.push_back((sub, depth + 1));
        }
    }
}

fn lc_meta_matches_problem(meta: &LcFileMeta, detail: &ProblemDetail) -> bool {
    if meta.endpoint != detail.endpoint {
        return false;
    }
    let fid = detail.frontend_id.trim();
    meta.frontend_id.trim().eq_ignore_ascii_case(fid)
        || meta
            .slug
            .as_deref()
            .map(|s| s.eq_ignore_ascii_case(&detail.title_slug))
            .unwrap_or(false)
}

/// Recursively scans `base_dir` (up to depth 3, skipping dot-dirs like `.winc-lc`/`.git`
/// and build folders) to find an existing solution file for the same problem, site & language
/// regardless of naming style or subfolder grouping, preventing duplicate file creation.
pub fn find_existing_solution_file(
    base_dir: &Path,
    detail: &ProblemDetail,
    lang_slug: &str,
) -> Option<PathBuf> {
    let target_ext = lang_info(lang_slug).ext;
    let fid = detail.frontend_id.trim();
    let fid_sanitized = sanitize_filename_part(fid);
    let mut exact_match: Option<PathBuf> = None;
    let mut prefix_match: Option<PathBuf> = None;

    walk_solution_files_bfs(base_dir, |path| {
        let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
            return false;
        };
        if !ext_matches_lang(ext, target_ext) {
            return false;
        }

        // Priority 1: Authoritative `@lc ... app=... id=... lang=...` header match
        if let Some(meta) = read_file_head(&path, 4096).and_then(|h| parse_lc_file(&h)) {
            if lc_meta_matches_problem(&meta, detail) && langs_compatible(&meta.lang, lang_slug) {
                exact_match = Some(path);
                return true;
            }
            // Do not let a file explicitly tagged for another site/problem fall through to prefix match.
            return false;
        }

        // Priority 2: Filename stem starts with `<id>.` / `<id>_` / `<id>-` / `<id> `
        if prefix_match.is_none() {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                if stem_matches_problem_id(stem, fid)
                    || stem_matches_problem_id(stem, &fid_sanitized)
                {
                    prefix_match = Some(path);
                }
            }
        }
        false
    });

    exact_match.or(prefix_match)
}

/// Finds an existing local solution file for `detail`, prioritizing `preferred_lang` first
/// and falling back to an authoritative `@lc` header match (for the same endpoint) in any language.
/// Purely read-only: returns `None` cleanly if `base_dir` does not exist or the file was deleted.
pub fn find_existing_solution_file_any_lang(
    base_dir: &Path,
    detail: &ProblemDetail,
    preferred_lang: &str,
) -> Option<PathBuf> {
    if let Some(p) = find_existing_solution_file(base_dir, detail, preferred_lang) {
        if p.is_file() {
            return Some(p);
        }
    }

    let mut found: Option<PathBuf> = None;
    walk_solution_files_bfs(base_dir, |path| {
        if let Some(meta) = read_file_head(&path, 4096).and_then(|h| parse_lc_file(&h)) {
            if lc_meta_matches_problem(&meta, detail) && path.is_file() {
                found = Some(path);
                return true;
            }
        }
        false
    });
    found
}

fn read_file_head(path: &Path, max_bytes: usize) -> Option<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; max_bytes];
    let n = f.read(&mut buf).ok()?;
    buf.truncate(n);
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn ext_matches_lang(file_ext: &str, target_ext: &str) -> bool {
    let e = file_ext.to_ascii_lowercase();
    let t = target_ext.to_ascii_lowercase();
    if e == t {
        return true;
    }
    matches!((t.as_str(), e.as_str()), ("cpp", "cc" | "cxx" | "c++"))
}

fn langs_compatible(a: &str, b: &str) -> bool {
    let norm = |s: &str| match s.trim().to_ascii_lowercase().as_str() {
        "python" | "python3" | "py" => "python",
        "go" | "golang" => "golang",
        "c++" | "cpp" => "cpp",
        "js" | "javascript" => "javascript",
        "ts" | "typescript" => "typescript",
        "cs" | "csharp" | "c#" => "csharp",
        other => {
            if other == "mysql" || other == "mssql" || other == "oraclesql" || other == "postgresql" {
                "sql"
            } else {
                ""
            }
        }
    };
    let na = norm(a);
    let nb = norm(b);
    if !na.is_empty() && !nb.is_empty() {
        na == nb
    } else {
        a.trim().eq_ignore_ascii_case(b.trim())
    }
}

fn stem_matches_problem_id(stem: &str, fid: &str) -> bool {
    let s = stem.trim();
    let f = fid.trim();
    if f.is_empty() || s.len() < f.len() {
        return false;
    }
    if !s.is_char_boundary(f.len()) {
        return false;
    }
    let (prefix, rest) = s.split_at(f.len());
    if !prefix.eq_ignore_ascii_case(f) {
        return false;
    }
    matches!(rest.chars().next(), None | Some('.' | '_' | '-' | ' '))
}

fn sanitize_filename_part(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            ' ' => '_',
            _ => c,
        })
        .collect()
}

/// Formats a problem title into vscode-leetcode's kebab-case filename stem
/// (lowercased, spaces/punctuation collapsed to `-`, leading/trailing `-`/`.` trimmed).
fn title_to_kebab_stem(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut prev_dash = true;
    for ch in title.trim().chars() {
        let is_sep = ch.is_whitespace()
            || matches!(
                ch,
                '-' | '/'
                    | '\\'
                    | ':'
                    | '*'
                    | '?'
                    | '"'
                    | '<'
                    | '>'
                    | '|'
                    | ','
                    | ';'
                    | '!'
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | '\''
                    | '`'
                    | '，'
                    | '。'
                    | '：'
                    | '；'
                    | '（'
                    | '）'
                    | '！'
                    | '？'
                    | '、'
                    | '“'
                    | '”'
                    | '‘'
                    | '’'
            );
        if is_sep {
            if !prev_dash {
                out.push('-');
                prev_dash = true;
            }
        } else {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            prev_dash = false;
        }
    }
    while out.ends_with('-') || out.ends_with('.') {
        out.pop();
    }
    if out.is_empty() {
        "problem".to_string()
    } else {
        out
    }
}

fn slug_to_camel(slug: &str) -> String {
    slug.split('-')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut chars = p.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect()
}

const MANAGED_YAML_MARKER: &str = "# Auto-generated by winc-leetcode";
const MANAGED_CODE_MARKER: &str = "// Auto-generated by winc-leetcode";
const MANAGED_JSON_MARKER: &str = "\"_managed_by\": \"winc-leetcode\"";
const LSP_HELPER_DIR: &str = ".winc-lc";
const LSP_SUBDIR: &str = "lsp";
const DATA_SUBDIR: &str = "data";
const MAX_RUST_PROJECT_CRATES: usize = 150;

/// Ensures the two-folder workspace metadata layout exists:
/// `.winc-lc/lsp/` (regenerable LSP helpers) and `.winc-lc/data/` (user data).
fn ensure_winc_meta_dirs(base_dir: &Path) -> (PathBuf, PathBuf) {
    let meta = base_dir.join(LSP_HELPER_DIR);
    let lsp = meta.join(LSP_SUBDIR);
    let data = meta.join(DATA_SUBDIR);
    let _ = std::fs::create_dir_all(&lsp);
    let _ = std::fs::create_dir_all(&data);
    (lsp, data)
}

/// Writes `content` to `path` if it doesn't exist, or upgrades it in-place ONLY when the
/// existing file starts with `managed_marker` (meaning it was auto-generated by winc-leetcode
/// and not hand-customized by the user). Never touches user-authored config files.
fn write_or_upgrade_managed_file(path: &Path, managed_marker: &str, content: &str) {
    if path.exists() {
        let Ok(existing) = std::fs::read_to_string(path) else {
            return;
        };
        if !existing.starts_with(managed_marker) || existing == content {
            return;
        }
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, content);
}

/// Same as `write_or_upgrade_managed_file`, but checks whether `managed_marker` appears
/// anywhere in the file (used for strict JSON files like `rust-project.json` that cannot
/// carry leading comment lines).
fn write_or_upgrade_managed_json(path: &Path, managed_marker: &str, content: &str) {
    if path.exists() {
        let Ok(existing) = std::fs::read_to_string(path) else {
            return;
        };
        if !existing.contains(managed_marker) || existing == content {
            return;
        }
    }
    let _ = std::fs::write(path, content);
}

/// Discovers Rust's `sysroot` and `sysroot_src` once per process (only called when Rust LSP
/// setup is triggered). Returns `(sysroot, Option<sysroot_src>)` using forward slashes.
fn discover_rust_sysroot() -> Option<(String, Option<String>)> {
    static CACHE: OnceLock<Option<(String, Option<String>)>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let mut candidates: Vec<PathBuf> = vec![PathBuf::from("rustc")];
            if let Some(home) = dirs::home_dir() {
                let cargo_rustc = if cfg!(windows) {
                    home.join(".cargo").join("bin").join("rustc.exe")
                } else {
                    home.join(".cargo").join("bin").join("rustc")
                };
                if cargo_rustc.is_file() {
                    candidates.push(cargo_rustc);
                }
            }
            for bin in candidates {
                let mut cmd = std::process::Command::new(&bin);
                cmd.args(["--print", "sysroot"]);
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
                }
                if let Ok(out) = cmd.output() {
                    if out.status.success() {
                        let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
                        if !raw.is_empty() {
                            let sr_path = PathBuf::from(&raw);
                            let lib_src = sr_path
                                .join("lib")
                                .join("rustlib")
                                .join("src")
                                .join("rust")
                                .join("library");
                            let sr_norm = raw.replace('\\', "/");
                            let src_norm = if lib_src.is_dir() {
                                Some(lib_src.to_string_lossy().replace('\\', "/"))
                            } else {
                                None
                            };
                            return Some((sr_norm, src_norm));
                        }
                    }
                }
            }
            None
        })
        .clone()
}

/// Recursively collects relative `.rs` file paths up to `max_depth`, skipping dot-dirs
/// (such as `.winc-leetcode` / `.git`) and `target/`.
fn collect_rs_files(
    root: &Path,
    dir: &Path,
    depth: usize,
    max_depth: usize,
    out: &mut Vec<(String, std::time::SystemTime)>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if p.is_dir() {
            if depth < max_depth && !should_skip_scan_dir(name) {
                collect_rs_files(root, &p, depth + 1, max_depth, out);
            }
            continue;
        }
        if !p.is_file() {
            continue;
        }
        let Some(ext) = p.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if !ext.eq_ignore_ascii_case("rs") {
            continue;
        }
        if let Ok(rel) = p.strip_prefix(root) {
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            let mtime = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(std::time::UNIX_EPOCH);
            out.push((rel_str, mtime));
        }
    }
}

/// Maintains a managed `rust-project.json` in `base_dir` mapping each standalone `*.rs` file
/// (in root or subdirectories, excluding `.winc-lc`) to its own isolated crate so
/// `rust-analyzer` provides full stdlib completion & diagnostics without `Solution` collisions.
/// Caps at the most recently modified `MAX_RUST_PROJECT_CRATES` files to stay fast at scale.
/// Never runs when `Cargo.toml` exists or when the user wrote a custom `rust-project.json`.
fn ensure_rust_project_json(base_dir: &Path) {
    if base_dir.join("Cargo.toml").exists() {
        return;
    }
    let proj_path = base_dir.join("rust-project.json");
    if proj_path.exists() {
        let Ok(existing) = std::fs::read_to_string(&proj_path) else {
            return;
        };
        if !existing.contains(MANAGED_JSON_MARKER) {
            return;
        }
    }

    let mut found: Vec<(String, std::time::SystemTime)> = Vec::new();
    collect_rs_files(base_dir, base_dir, 0, 3, &mut found);
    if found.is_empty() {
        return;
    }
    if found.len() > MAX_RUST_PROJECT_CRATES {
        found.sort_by_key(|item| std::cmp::Reverse(item.1));
        found.truncate(MAX_RUST_PROJECT_CRATES);
    }
    let mut rs_files: Vec<String> = found.into_iter().map(|(p, _)| p).collect();
    rs_files.sort();

    let crates: Vec<serde_json::Value> = rs_files
        .iter()
        .enumerate()
        .map(|(idx, fname)| {
            serde_json::json!({
                "display_name": format!("lc_{idx}"),
                "root_module": fname,
                "edition": "2021",
                "deps": []
            })
        })
        .collect();

    let mut obj = serde_json::Map::new();
    obj.insert(
        "_managed_by".to_string(),
        serde_json::Value::String("winc-leetcode".to_string()),
    );
    if let Some((sysroot, sysroot_src)) = discover_rust_sysroot() {
        obj.insert("sysroot".to_string(), serde_json::Value::String(sysroot));
        if let Some(src) = sysroot_src {
            obj.insert("sysroot_src".to_string(), serde_json::Value::String(src));
        }
    }
    obj.insert("crates".to_string(), serde_json::Value::Array(crates));

    if let Ok(mut json) = serde_json::to_string_pretty(&serde_json::Value::Object(obj)) {
        json.push('\n');
        write_or_upgrade_managed_json(&proj_path, MANAGED_JSON_MARKER, &json);
    }
}

/// Ensures lightweight, non-invasive workspace LSP & linter config files exist in `base_dir`
/// for each language (C/C++, Python, TS/JS, Rust, Go, Dart, Java), with all regenerable LSP
/// helper assets isolated inside `.winc-lc/lsp/<lang>/` alongside `.winc-lc/data/`.
/// Automatically upgrades files previously generated by winc-leetcode (preserving the managed
/// marker), and NEVER overwrites user-customized config files.
pub fn ensure_lsp_workspace_files(base_dir: &Path, lang_slug: &str) {
    if !base_dir.exists() {
        return;
    }
    match normalize_lang_slug(lang_slug).as_str() {
        "cpp" | "c" => {
            if base_dir.join("CMakeLists.txt").exists()
                || base_dir.join("compile_commands.json").exists()
            {
                return;
            }
            let (lsp_dir, _data_dir) = ensure_winc_meta_dirs(base_dir);
            let cpp_dir = lsp_dir.join("cpp");
            let prelude_path = cpp_dir.join("prelude.hpp");
            write_or_upgrade_managed_file(&prelude_path, MANAGED_CODE_MARKER, CPP_PRELUDE_HPP);

            // Forwarding shim so `#include <bits/stdc++.h>` also works under MSVC clangd
            let bits_shim = cpp_dir.join("include").join("bits").join("stdc++.h");
            write_or_upgrade_managed_file(
                &bits_shim,
                MANAGED_CODE_MARKER,
                "// Auto-generated by winc-leetcode so #include <bits/stdc++.h> works on all platforms.\n#pragma once\n#include \"../../prelude.hpp\" // IWYU pragma: export\n",
            );

            // `compile_flags.txt` inside `.winc-lc/lsp/cpp/` anchors clangd's working
            // directory so relative paths in `.clangd` work from root and any subdirectories.
            let compile_flags = cpp_dir.join("compile_flags.txt");
            if !compile_flags.exists() {
                let _ = std::fs::write(&compile_flags, "-I../../..\n");
            }

            let clangd_path = base_dir.join(".clangd");
            let clangd_yaml = r#"# Auto-generated by winc-leetcode (remove this line to customize).
CompileFlags:
  CompilationDatabase: .winc-lc/lsp/cpp
Index:
  Background: Skip
Diagnostics:
  UnusedIncludes: None
  MissingIncludes: None
  ClangTidy:
    Remove:
      - "*"
---
If:
  PathMatch: .*\.(cpp|cc|cxx|c\+\+|CPP|CC|CXX)$
CompileFlags:
  Add:
    - -std=c++20
    - -I
    - include
    - -include
    - prelude.hpp
    - -Wno-unused-variable
    - -Wno-unused-parameter
    - -Wno-unused-function
    - -Wno-unused-but-set-variable
    - -Wno-sign-compare
    - -Wno-reorder
    - -Wno-vla-cxx-extension
    - -Wno-narrowing
---
If:
  PathMatch: .*\.[cC]$
CompileFlags:
  Add:
    - -std=c11
    - -I
    - include
    - -include
    - prelude.hpp
    - -Wno-unused-variable
    - -Wno-unused-parameter
    - -Wno-unused-function
    - -Wno-unused-but-set-variable
    - -Wno-sign-compare
---
If:
  PathMatch: .*\.(hpp|hh|hxx|HPP|HH|HXX)$
CompileFlags:
  Add:
    - -std=c++20
"#;
            write_or_upgrade_managed_file(&clangd_path, MANAGED_YAML_MARKER, clangd_yaml);
        }
        "python3" | "python" | "pythondata" => {
            // Never create pyrightconfig.json or ruff.toml in a project with pyproject.toml,
            // because both standalone files override [tool.pyright] and [tool.ruff] settings.
            if base_dir.join("pyproject.toml").exists() {
                return;
            }
            let (lsp_dir, _data_dir) = ensure_winc_meta_dirs(base_dir);
            let py_prelude = lsp_dir.join("python").join("_leetcode_prelude.py");
            write_or_upgrade_managed_file(&py_prelude, MANAGED_YAML_MARKER, PY_LEETCODE_PRELUDE);

            let pyright_cfg = base_dir.join("pyrightconfig.json");
            write_or_upgrade_managed_file(&pyright_cfg, MANAGED_CODE_MARKER, PYRIGHT_CONFIG_JSON);

            if !base_dir.join(".ruff.toml").exists() {
                let ruff_cfg = base_dir.join("ruff.toml");
                write_or_upgrade_managed_file(&ruff_cfg, MANAGED_YAML_MARKER, RUFF_TOML);
            }
        }
        "typescript" | "javascript" => {
            if base_dir.join("package.json").exists() {
                return;
            }
            let (lsp_dir, _data_dir) = ensure_winc_meta_dirs(base_dir);
            let dts_path = lsp_dir.join("ts").join("leetcode.d.ts");
            write_or_upgrade_managed_file(&dts_path, MANAGED_CODE_MARKER, TS_LEETCODE_DTS);

            // `tsconfig.json` covers both .ts and .js (`allowJs: true, checkJs: false`);
            // skip if the user already has a custom `jsconfig.json`.
            if !base_dir.join("jsconfig.json").exists() {
                let ts_cfg = base_dir.join("tsconfig.json");
                write_or_upgrade_managed_file(&ts_cfg, MANAGED_CODE_MARKER, TS_CONFIG_JSON);
            }
        }
        "rust" => {
            let _ = ensure_winc_meta_dirs(base_dir);
            ensure_rust_project_json(base_dir);
        }
        "golang" => {
            let go_mod = base_dir.join("go.mod");
            if go_mod.exists() {
                let is_managed = std::fs::read_to_string(&go_mod)
                    .map(|s| s.starts_with(MANAGED_CODE_MARKER))
                    .unwrap_or(false);
                if !is_managed {
                    return;
                }
            }
            let _ = ensure_winc_meta_dirs(base_dir);
            write_or_upgrade_managed_file(
                &go_mod,
                MANAGED_CODE_MARKER,
                "// Auto-generated by winc-leetcode (remove this line to customize).\nmodule leetcode\n\ngo 1.22\n",
            );
            let go_types = base_dir.join("leetcode_types.go");
            write_or_upgrade_managed_file(&go_types, MANAGED_CODE_MARKER, GO_LEETCODE_TYPES);
        }
        "dart" => {
            let _ = ensure_winc_meta_dirs(base_dir);
            let analysis = base_dir.join("analysis_options.yaml");
            write_or_upgrade_managed_file(
                &analysis,
                MANAGED_YAML_MARKER,
                DART_ANALYSIS_OPTIONS_YAML,
            );
        }
        "java" => {
            if base_dir.join("pom.xml").exists()
                || base_dir.join("build.gradle").exists()
                || base_dir.join("build.gradle.kts").exists()
            {
                return;
            }
            let _ = ensure_winc_meta_dirs(base_dir);
            let list_node = base_dir.join("ListNode.java");
            write_or_upgrade_managed_file(&list_node, MANAGED_CODE_MARKER, JAVA_LISTNODE);
            let tree_node = base_dir.join("TreeNode.java");
            write_or_upgrade_managed_file(&tree_node, MANAGED_CODE_MARKER, JAVA_TREENODE);
        }
        _ => {}
    }
}

fn paths_equal_normalized(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    #[cfg(windows)]
    {
        let na = a.to_string_lossy().replace('/', "\\");
        let nb = b.to_string_lossy().replace('/', "\\");
        na.trim_end_matches('\\')
            .eq_ignore_ascii_case(nb.trim_end_matches('\\'))
    }
    #[cfg(not(windows))]
    {
        let na = a.to_string_lossy();
        let nb = b.to_string_lossy();
        na.trim_end_matches('/') == nb.trim_end_matches('/')
    }
}

/// Ensures per-directory LSP helpers for languages whose tooling resolves sibling types
/// per directory (Go packages and package-less Java files). Only runs when `file_dir` is a
/// subdirectory of `root_dir`, and never overwrites user-customized files.
pub fn ensure_lsp_subdir_files(
    root_dir: &Path,
    file_dir: &Path,
    lang_slug: &str,
    code_hint: &str,
) {
    if !file_dir.is_dir() || paths_equal_normalized(root_dir, file_dir) {
        return;
    }
    match normalize_lang_slug(lang_slug).as_str() {
        "golang" => {
            let go_types = file_dir.join("leetcode_types.go");
            write_or_upgrade_managed_file(&go_types, MANAGED_CODE_MARKER, GO_LEETCODE_TYPES);
        }
        "java" => {
            if code_hint.contains("ListNode") {
                let list_node = file_dir.join("ListNode.java");
                write_or_upgrade_managed_file(&list_node, MANAGED_CODE_MARKER, JAVA_LISTNODE);
            }
            if code_hint.contains("TreeNode") {
                let tree_node = file_dir.join("TreeNode.java");
                write_or_upgrade_managed_file(&tree_node, MANAGED_CODE_MARKER, JAVA_TREENODE);
            }
        }
        _ => {}
    }
}

/// Extracts a brace-balanced `class <Name> { ... }` (or `struct <Name> { ... }`) definition
/// from leading `/* ... */` or `// ...` comment blocks in a LeetCode code snippet (used for
/// per-problem `Node`, `_Node`, `MountainArray`, `Master`, `NestedInteger`, etc.).
fn extract_commented_c_style_class(snippet: &str, class_name: &str, trailing_semi: bool) -> Option<String> {
    let mut uncommented_lines: Vec<String> = Vec::new();
    let mut in_block = false;
    for raw in snippet.lines() {
        let trimmed = raw.trim();
        if in_block {
            if let Some(end_idx) = trimmed.find("*/") {
                let before = trimmed[..end_idx].trim();
                let cleaned = before.strip_prefix('*').map(str::trim_start).unwrap_or(before);
                if !cleaned.is_empty() {
                    uncommented_lines.push(cleaned.to_string());
                }
                in_block = false;
            } else {
                let cleaned = trimmed
                    .strip_prefix('*')
                    .map(str::trim_start)
                    .unwrap_or(trimmed);
                let cleaned = cleaned.strip_prefix("//").map(str::trim_start).unwrap_or(cleaned);
                uncommented_lines.push(cleaned.to_string());
            }
            continue;
        }
        if let Some(start_idx) = trimmed.find("/*") {
            let after = &trimmed[start_idx + 2..];
            if let Some(end_idx) = after.find("*/") {
                let inner = after[..end_idx].trim();
                if !inner.is_empty() {
                    uncommented_lines.push(inner.to_string());
                }
            } else {
                in_block = true;
                let inner = after.trim_start_matches('*').trim();
                if !inner.is_empty() {
                    uncommented_lines.push(inner.to_string());
                }
            }
        } else if let Some(rest) = trimmed.strip_prefix("//") {
            uncommented_lines.push(rest.trim_start().to_string());
        } else if !trimmed.is_empty() {
            // Stop once real code starts
            break;
        }
    }

    let target_class = format!("class {class_name}");
    let target_struct = format!("struct {class_name}");
    let start_idx = uncommented_lines.iter().position(|line| {
        let t = line.trim_start();
        let rest = t
            .strip_prefix(&target_class)
            .or_else(|| t.strip_prefix(&target_struct));
        match rest {
            Some(r) => r.is_empty() || r.starts_with(|c: char| !c.is_ascii_alphanumeric() && c != '_'),
            None => false,
        }
    })?;

    let mut out: Vec<String> = Vec::new();
    let mut depth: i32 = 0;
    let mut saw_open = false;
    for line in &uncommented_lines[start_idx..] {
        for ch in line.chars() {
            if ch == '{' {
                depth += 1;
                saw_open = true;
            } else if ch == '}' {
                depth -= 1;
            }
        }
        out.push(line.clone());
        if saw_open && depth == 0 {
            let mut joined = out.join("\n");
            if trailing_semi && !joined.trim_end().ends_with(';') {
                joined.push(';');
            }
            return Some(joined);
        }
        if depth < 0 {
            return None;
        }
    }
    None
}

/// Extracts a commented Python `class Node:` definition inside leading `""" ... """` docstrings
/// or `#` comment blocks (for problems like #133, #138, #116, #429, #430, #427).
fn extract_commented_python_class(snippet: &str, class_name: &str) -> Option<String> {
    let mut lines: Vec<&str> = Vec::new();
    let mut in_triple = false;
    let mut quote = "";
    for raw in snippet.lines() {
        let trimmed = raw.trim();
        if in_triple {
            if let Some(end_idx) = raw.find(quote) {
                let before = &raw[..end_idx];
                if !before.trim().is_empty() {
                    lines.push(before);
                }
                in_triple = false;
            } else {
                lines.push(raw);
            }
            continue;
        }
        if trimmed.starts_with("\"\"\"") || trimmed.starts_with("'''") {
            quote = &trimmed[..3];
            let after = &trimmed[3..];
            if !after.contains(quote) {
                in_triple = true;
                if !after.trim().is_empty() {
                    lines.push(after);
                }
            }
        } else if let Some(rest) = trimmed.strip_prefix('#') {
            lines.push(rest.strip_prefix(' ').unwrap_or(rest));
        } else if !trimmed.is_empty() {
            break;
        }
    }

    let prefix = format!("class {class_name}");
    let start_idx = lines.iter().position(|line| {
        let t = line.trim_start();
        match t.strip_prefix(&prefix) {
            Some(r) => r.starts_with(':') || r.starts_with('('),
            None => false,
        }
    })?;

    let base_indent = lines[start_idx].len() - lines[start_idx].trim_start().len();
    let mut out: Vec<String> = Vec::new();
    out.push(lines[start_idx][base_indent..].to_string());
    for line in &lines[start_idx + 1..] {
        if line.trim().is_empty() {
            out.push(String::new());
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        if indent <= base_indent {
            break;
        }
        out.push(line[base_indent..].to_string());
    }
    while out.last().map(|s| s.trim().is_empty()).unwrap_or(false) {
        out.pop();
    }
    if out.len() >= 2 {
        Some(out.join("\n"))
    } else {
        None
    }
}

/// Extracts non-submitted C++ interactive API forward declarations & helper classes
/// (`class Node`, `MountainArray`, `Master`, `NestedInteger`, `isBadVersion`, `guess`, etc.)
/// that LeetCode embeds only as comments in the snippet.
fn build_cpp_snippet_preamble(snippet: &str) -> String {
    let mut pre = String::new();
    for cls in [
        "Node",
        "MountainArray",
        "Master",
        "NestedInteger",
        "CustomFunction",
        "HtmlParser",
        "Robot",
        "Sea",
        "GridMaster",
        "ArrayReader",
        "BinaryMatrix",
        "ImmutableListNode",
    ] {
        if let Some(def) = extract_commented_c_style_class(snippet, cls, true) {
            pre.push_str(&def);
            pre.push_str("\n\n");
        }
    }
    for (needle, decl) in [
        ("bool isBadVersion(int", "bool isBadVersion(int version);"),
        ("int guess(int", "int guess(int num);"),
        ("int read4(char", "int read4(char *buf4);"),
        ("bool knows(int", "bool knows(int a, int b);"),
    ] {
        if snippet.contains(needle) {
            pre.push_str(decl);
            pre.push('\n');
        }
    }
    if !pre.is_empty() && !pre.ends_with("\n\n") {
        pre.push('\n');
    }
    pre
}

/// Generates non-submitted LSP header preamble placed ABOVE `@lc code=start`
/// so language servers and local compilers resolve LeetCode's implicit imports,
/// types, and per-problem definitions with zero false positives (never submitted!).
fn build_lsp_file_preamble(lang_slug: &str, snippet: &str) -> String {
    match lang_slug.trim().to_ascii_lowercase().as_str() {
        "cpp" => build_cpp_snippet_preamble(snippet),
        "python3" | "python" | "pythondata" => {
            let mut pre = String::from("from _leetcode_prelude import *  # noqa: F401, F403, F405\n");
            if let Some(node_cls) = extract_commented_python_class(snippet, "Node") {
                pre.push('\n');
                pre.push_str(&node_cls);
                pre.push('\n');
            }
            pre.push('\n');
            pre
        }
        "typescript" | "javascript" => {
            let mut pre = String::from("export {};\n");
            for cls in ["_Node", "Node"] {
                if let Some(def) = extract_commented_c_style_class(snippet, cls, false) {
                    pre.push('\n');
                    pre.push_str(&def);
                    pre.push('\n');
                    break;
                }
            }
            pre.push('\n');
            pre
        }
        "rust" => {
            let mut pre = String::from(
                "#![allow(dead_code, unused_imports, unused_variables, unused_mut)]\n\
                 use std::collections::*;\n\
                 use std::cmp::*;\n\
                 pub struct Solution;\n",
            );
            if snippet.contains("ListNode") {
                pre.push_str(
                    "\n#[derive(PartialEq, Eq, Clone, Debug)]\n\
                     pub struct ListNode {\n\
                     \x20   pub val: i32,\n\
                     \x20   pub next: Option<Box<ListNode>>,\n\
                     }\n\
                     impl ListNode {\n\
                     \x20   #[inline]\n\
                     \x20   pub fn new(val: i32) -> Self {\n\
                     \x20       ListNode { next: None, val }\n\
                     \x20   }\n\
                     }\n",
                );
            }
            if snippet.contains("TreeNode") {
                pre.push_str(
                    "\nuse std::rc::Rc;\n\
                     use std::cell::RefCell;\n\
                     #[derive(Debug, PartialEq, Eq)]\n\
                     pub struct TreeNode {\n\
                     \x20   pub val: i32,\n\
                     \x20   pub left: Option<Rc<RefCell<TreeNode>>>,\n\
                     \x20   pub right: Option<Rc<RefCell<TreeNode>>>,\n\
                     }\n\
                     impl TreeNode {\n\
                     \x20   #[inline]\n\
                     \x20   pub fn new(val: i32) -> Self {\n\
                     \x20       TreeNode { val, left: None, right: None }\n\
                     \x20   }\n\
                     }\n",
                );
            }
            pre.push('\n');
            pre
        }
        "golang" => "package leetcode\n\n".to_string(),
        "java" => {
            let mut pre = String::from("import java.util.*;\nimport java.math.*;\n");
            if let Some(def) = extract_commented_c_style_class(snippet, "Node", false) {
                pre.push('\n');
                pre.push_str(&def);
                pre.push('\n');
            }
            pre.push('\n');
            pre
        }
        "csharp" => {
            let mut pre = String::from(
                "using System;\n\
                 using System.Collections.Generic;\n\
                 using System.Linq;\n\
                 using System.Text;\n",
            );
            if snippet.contains("ListNode") {
                pre.push_str(
                    "\npublic class ListNode {\n\
                     \x20   public int val;\n\
                     \x20   public ListNode next;\n\
                     \x20   public ListNode(int val = 0, ListNode next = null) { this.val = val; this.next = next; }\n\
                     }\n",
                );
            }
            if snippet.contains("TreeNode") {
                pre.push_str(
                    "\npublic class TreeNode {\n\
                     \x20   public int val;\n\
                     \x20   public TreeNode left;\n\
                     \x20   public TreeNode right;\n\
                     \x20   public TreeNode(int val = 0, TreeNode left = null, TreeNode right = null) { this.val = val; this.left = left; this.right = right; }\n\
                     }\n",
                );
            }
            if let Some(def) = extract_commented_c_style_class(snippet, "Node", false) {
                pre.push('\n');
                pre.push_str(&def);
                pre.push('\n');
            }
            pre.push('\n');
            pre
        }
        "kotlin" => {
            let mut pre = String::from("import java.util.*\n");
            if snippet.contains("ListNode") {
                pre.push_str("\nclass ListNode(var `val`: Int) { var next: ListNode? = null }\n");
            }
            if snippet.contains("TreeNode") {
                pre.push_str("\nclass TreeNode(var `val`: Int) { var left: TreeNode? = null; var right: TreeNode? = null }\n");
            }
            pre.push('\n');
            pre
        }
        "swift" => {
            let mut pre = String::from("import Foundation\n");
            if snippet.contains("ListNode") {
                pre.push_str(
                    "\npublic class ListNode {\n\
                     \x20   public var val: Int\n\
                     \x20   public var next: ListNode?\n\
                     \x20   public init(_ val: Int = 0, _ next: ListNode? = nil) { self.val = val; self.next = next }\n\
                     }\n",
                );
            }
            if snippet.contains("TreeNode") {
                pre.push_str(
                    "\npublic class TreeNode {\n\
                     \x20   public var val: Int\n\
                     \x20   public var left: TreeNode?\n\
                     \x20   public var right: TreeNode?\n\
                     \x20   public init(_ val: Int = 0, _ left: TreeNode? = nil, _ right: TreeNode? = nil) { self.val = val; self.left = left; self.right = right }\n\
                     }\n",
                );
            }
            pre.push('\n');
            pre
        }
        "dart" => {
            let mut pre = String::from("import 'dart:collection';\nimport 'dart:math';\n");
            if snippet.contains("ListNode") {
                pre.push_str("\nclass ListNode { int val; ListNode? next; ListNode([this.val = 0, this.next]); }\n");
            }
            if snippet.contains("TreeNode") {
                pre.push_str("\nclass TreeNode { int val; TreeNode? left; TreeNode? right; TreeNode([this.val = 0, this.left, this.right]); }\n");
            }
            pre.push('\n');
            pre
        }
        "php" => {
            let mut pre = if snippet.trim_start().starts_with("<?php") {
                String::new()
            } else {
                String::from("<?php\n")
            };
            if snippet.contains("ListNode") {
                pre.push_str("\nclass ListNode { public $val = 0; public $next = null; function __construct($val = 0, $next = null) { $this->val = $val; $this->next = $next; } }\n");
            }
            if snippet.contains("TreeNode") {
                pre.push_str("\nclass TreeNode { public $val = 0; public $left = null; public $right = null; function __construct($val = 0, $left = null, $right = null) { $this->val = $val; $this->left = $left; $this->right = $right; } }\n");
            }
            if !pre.is_empty() {
                pre.push('\n');
            }
            pre
        }
        "scala" => {
            let mut pre = String::from("import scala.collection.mutable\n");
            if snippet.contains("ListNode") {
                pre.push_str("\nclass ListNode(_x: Int = 0, _next: ListNode = null) { var next: ListNode = _next; var x: Int = _x }\n");
            }
            if snippet.contains("TreeNode") {
                pre.push_str("\nclass TreeNode(_value: Int = 0, _left: TreeNode = null, _right: TreeNode = null) { var value: Int = _value; var left: TreeNode = _left; var right: TreeNode = _right }\n");
            }
            pre.push('\n');
            pre
        }
        "ruby" => {
            let mut pre = String::new();
            if snippet.contains("ListNode") {
                pre.push_str("class ListNode; attr_accessor :val, :next; def initialize(val = 0, _next = nil); @val = val; @next = _next; end; end\n");
            }
            if snippet.contains("TreeNode") {
                pre.push_str("class TreeNode; attr_accessor :val, :left, :right; def initialize(val = 0, left = nil, right = nil); @val = val; @left = left; @right = right; end; end\n");
            }
            if !pre.is_empty() {
                pre.push('\n');
            }
            pre
        }
        _ => String::new(),
    }
}

const CPP_PRELUDE_HPP: &str = r#"// Auto-generated by winc-leetcode for clangd LSP support (never submitted to LeetCode).
#pragma once

#ifndef _USE_MATH_DEFINES
#define _USE_MATH_DEFINES
#endif

#ifdef __cplusplus
// IWYU pragma: begin_exports
#include <algorithm>
#include <array>
#include <bit>
#include <bitset>
#include <cassert>
#include <cctype>
#include <cfloat>
#include <charconv>
#include <chrono>
#include <climits>
#include <cmath>
#include <complex>
#include <concepts>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <forward_list>
#include <functional>
#include <initializer_list>
#include <iomanip>
#include <iostream>
#include <iterator>
#include <limits>
#include <list>
#include <map>
#include <memory>
#include <numbers>
#include <numeric>
#include <optional>
#include <queue>
#include <random>
#include <ranges>
#include <ratio>
#include <regex>
#include <set>
#include <span>
#include <sstream>
#include <stack>
#include <string>
#include <string_view>
#include <tuple>
#include <type_traits>
#include <unordered_map>
#include <unordered_set>
#include <utility>
#include <valarray>
#include <variant>
#include <vector>
// IWYU pragma: end_exports

using namespace std;

#ifndef WINC_LEETCODE_LISTNODE_DEFINED
#define WINC_LEETCODE_LISTNODE_DEFINED
struct ListNode {
    int val;
    ListNode *next;
    ListNode() : val(0), next(nullptr) {}
    ListNode(int x) : val(x), next(nullptr) {}
    ListNode(int x, ListNode *next) : val(x), next(next) {}
};
#endif

#ifndef WINC_LEETCODE_TREENODE_DEFINED
#define WINC_LEETCODE_TREENODE_DEFINED
struct TreeNode {
    int val;
    TreeNode *left;
    TreeNode *right;
    TreeNode() : val(0), left(nullptr), right(nullptr) {}
    TreeNode(int x) : val(x), left(nullptr), right(nullptr) {}
    TreeNode(int x, TreeNode *left, TreeNode *right) : val(x), left(left), right(right) {}
};
#endif
#else
// IWYU pragma: begin_exports
#include <ctype.h>
#include <limits.h>
#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
// IWYU pragma: end_exports

struct ListNode {
    int val;
    struct ListNode *next;
};

struct TreeNode {
    int val;
    struct TreeNode *left;
    struct TreeNode *right;
};
#endif
"#;

const PY_LEETCODE_PRELUDE: &str = r#"# Auto-generated by winc-leetcode for Python LSP support (never submitted to LeetCode).
# Re-exports LeetCode's implicit runtime modules, typing aliases, and ListNode/TreeNode.
import bisect as bisect
import collections as collections
import copy as copy
import datetime as datetime
import functools as functools
import heapq as heapq
import io as io
import itertools as itertools
import json as json
import math as math
import operator as operator
import random as random
import re as re
import statistics as statistics
import string as string
import sys as sys
from bisect import (
    bisect as bisect_fn,
    bisect_left as bisect_left,
    bisect_right as bisect_right,
    insort as insort,
    insort_left as insort_left,
    insort_right as insort_right,
)
from collections import (
    Counter as Counter,
    OrderedDict as OrderedDict,
    defaultdict as defaultdict,
    deque as deque,
)
from copy import deepcopy as deepcopy
from functools import cmp_to_key as cmp_to_key, lru_cache as lru_cache, reduce as reduce
from heapq import (
    heapify as heapify,
    heappop as heappop,
    heappush as heappush,
    heappushpop as heappushpop,
    heapreplace as heapreplace,
    nlargest as nlargest,
    nsmallest as nsmallest,
)
from itertools import (
    accumulate as accumulate,
    chain as chain,
    combinations as combinations,
    combinations_with_replacement as combinations_with_replacement,
    compress as compress,
    count as count,
    cycle as cycle,
    dropwhile as dropwhile,
    filterfalse as filterfalse,
    groupby as groupby,
    islice as islice,
    permutations as permutations,
    product as product,
    repeat as repeat,
    starmap as starmap,
    takewhile as takewhile,
    zip_longest as zip_longest,
)
from math import (
    ceil as ceil,
    comb as comb,
    dist as dist,
    e as e,
    fabs as fabs,
    factorial as factorial,
    floor as floor,
    gcd as gcd,
    inf as inf,
    isqrt as isqrt,
    log as log,
    log2 as log2,
    log10 as log10,
    nan as nan,
    perm as perm,
    pi as pi,
    prod as prod,
    sqrt as sqrt,
)
from string import (
    ascii_letters as ascii_letters,
    ascii_lowercase as ascii_lowercase,
    ascii_uppercase as ascii_uppercase,
    digits as digits,
)
from typing import (
    Any as Any,
    Callable as Callable,
    DefaultDict as DefaultDict,
    Deque as Deque,
    Dict as Dict,
    Generator as Generator,
    Iterable as Iterable,
    Iterator as Iterator,
    List as List,
    Mapping as Mapping,
    NamedTuple as NamedTuple,
    Optional as Optional,
    Sequence as Sequence,
    Set as Set,
    Tuple as Tuple,
    TypeVar as TypeVar,
    Union as Union,
)

try:
    from functools import cache as cache
except ImportError:
    cache = lru_cache(maxsize=None)  # type: ignore[assignment]

try:
    from math import lcm as lcm
except ImportError:
    def lcm(*integers: int) -> int:  # type: ignore[misc]
        res = 1
        for x in integers:
            res = abs(res * x) // gcd(res, x) if res and x else 0
        return res

try:
    from itertools import pairwise as pairwise
except ImportError:
    def pairwise(iterable: Iterable[Any]) -> Iterator[Tuple[Any, Any]]:  # type: ignore[misc]
        it = iter(iterable)
        prev = next(it, None)
        for cur in it:
            yield (prev, cur)
            prev = cur


class ListNode:
    def __init__(self, val: int = 0, next: Optional["ListNode"] = None):
        self.val: int = val
        self.next: Optional["ListNode"] = next


class TreeNode:
    def __init__(
        self,
        val: int = 0,
        left: Optional["TreeNode"] = None,
        right: Optional["TreeNode"] = None,
    ):
        self.val: int = val
        self.left: Optional["TreeNode"] = left
        self.right: Optional["TreeNode"] = right


__all__ = [
    "bisect", "collections", "copy", "datetime", "functools", "heapq", "io",
    "itertools", "json", "math", "operator", "random", "re", "statistics",
    "string", "sys",
    "bisect_left", "bisect_right", "insort", "insort_left", "insort_right",
    "Counter", "OrderedDict", "defaultdict", "deque", "deepcopy",
    "cache", "cmp_to_key", "lru_cache", "reduce",
    "heapify", "heappop", "heappush", "heappushpop", "heapreplace", "nlargest", "nsmallest",
    "accumulate", "chain", "combinations", "combinations_with_replacement",
    "compress", "count", "cycle", "dropwhile", "filterfalse", "groupby",
    "islice", "pairwise", "permutations", "product", "repeat", "starmap",
    "takewhile", "zip_longest",
    "ceil", "comb", "dist", "e", "fabs", "factorial", "floor", "gcd", "inf",
    "isqrt", "lcm", "log", "log2", "log10", "nan", "perm", "pi", "prod", "sqrt",
    "ascii_letters", "ascii_lowercase", "ascii_uppercase", "digits",
    "Any", "Callable", "DefaultDict", "Deque", "Dict", "Generator", "Iterable",
    "Iterator", "List", "Mapping", "NamedTuple", "Optional", "Sequence", "Set",
    "Tuple", "TypeVar", "Union",
    "ListNode", "TreeNode",
]
"#;

const PYRIGHT_CONFIG_JSON: &str = r#"// Auto-generated by winc-leetcode (remove this line to customize).
{
  "extraPaths": [".winc-lc/lsp/python"],
  "exclude": [".winc-lc"],
  "typeCheckingMode": "basic",
  "reportUnusedImport": "none",
  "reportUnusedVariable": "none",
  "reportUnusedFunction": "none",
  "reportUnusedClass": "none",
  "reportOptionalMemberAccess": "none",
  "reportOptionalSubscript": "none",
  "reportOptionalOperand": "none",
  "reportOptionalCall": "none",
  "reportWildcardImportFromLibrary": "none"
}
"#;

const RUFF_TOML: &str = r#"# Auto-generated by winc-leetcode (remove this line to customize).
extend-exclude = [".winc-lc"]

[lint]
ignore = [
  "F401",  # unused imports from LeetCode prelude
  "F403",  # wildcard prelude import
  "F405",  # symbols from wildcard prelude import
  "F841",  # unused local variable while drafting
  "N802",  # LeetCode camelCase method names (e.g. twoSum, maxArea)
  "N803",  # LeetCode camelCase argument names
  "N806",  # LeetCode camelCase local variable names
  "E402",  # module-level import not at top of file
  "E741",  # short pointer names like l
]
"#;

const TS_LEETCODE_DTS: &str = r#"// Auto-generated by winc-leetcode for TS/JS LSP support (never submitted to LeetCode).
declare class ListNode {
    val: number;
    next: ListNode | null;
    constructor(val?: number, next?: ListNode | null);
}

declare class TreeNode {
    val: number;
    left: TreeNode | null;
    right: TreeNode | null;
    constructor(val?: number, left?: TreeNode | null, right?: TreeNode | null);
}

declare class _Node {
    val: number;
    left?: _Node | null;
    right?: _Node | null;
    next?: _Node | null;
    random?: _Node | null;
    children?: _Node[];
    neighbors?: _Node[];
    constructor(val?: number);
}
"#;

const TS_CONFIG_JSON: &str = r#"// Auto-generated by winc-leetcode (remove this line to customize).
{
  "compilerOptions": {
    "target": "ES2022",
    "module": "ESNext",
    "lib": ["ES2022", "DOM"],
    "allowJs": true,
    "checkJs": false,
    "strict": false,
    "noImplicitAny": false,
    "strictNullChecks": false,
    "noUnusedLocals": false,
    "noUnusedParameters": false,
    "noEmit": true
  },
  "include": ["./**/*.ts", "./**/*.js", "./.winc-lc/lsp/ts/leetcode.d.ts"],
  "exclude": ["node_modules", ".winc-lc/data", ".winc-lc/lsp/cpp", ".winc-lc/lsp/python"]
}
"#;

const GO_LEETCODE_TYPES: &str = r#"// Auto-generated by winc-leetcode for gopls LSP support (never submitted to LeetCode).
package leetcode

type ListNode struct {
	Val  int
	Next *ListNode
}

type TreeNode struct {
	Val   int
	Left  *TreeNode
	Right *TreeNode
}
"#;

const DART_ANALYSIS_OPTIONS_YAML: &str = r#"# Auto-generated by winc-leetcode (remove this line to customize).
analyzer:
  exclude:
    - .winc-lc/**
  errors:
    unused_import: ignore
    unused_local_variable: ignore
    unused_element: ignore
    dead_code: ignore
"#;

const JAVA_LISTNODE: &str = r#"// Auto-generated by winc-leetcode for Java tooling (never submitted to LeetCode).
class ListNode {
    int val;
    ListNode next;
    ListNode() {}
    ListNode(int val) { this.val = val; }
    ListNode(int val, ListNode next) { this.val = val; this.next = next; }
}
"#;

const JAVA_TREENODE: &str = r#"// Auto-generated by winc-leetcode for Java tooling (never submitted to LeetCode).
class TreeNode {
    int val;
    TreeNode left;
    TreeNode right;
    TreeNode() {}
    TreeNode(int val) { this.val = val; }
    TreeNode(int val, TreeNode left, TreeNode right) {
        this.val = val;
        this.left = left;
        this.right = right;
    }
}
"#;

/// Generates a solution file 100% compatible with `vscode-leetcode` (@lc header & code markers).
pub fn generate_solution_content(
    detail: &ProblemDetail,
    lang_slug: &str,
    show_comment_description: bool,
    lsp_friendly: bool,
) -> String {
    let resolved_lang = match_snippet_lang(&detail.code_snippets, lang_slug)
        .map(|s| s.to_string())
        .unwrap_or_else(|| normalize_lang_slug(lang_slug));
    let info = lang_info(&resolved_lang);
    let snippet = detail
        .code_snippets
        .iter()
        .find(|s| s.lang_slug.eq_ignore_ascii_case(&resolved_lang))
        .map(|s| s.code.as_str())
        .unwrap_or("// Code template unavailable for this language");

    let mut out = String::new();
    out.push_str(info.block_start);
    out.push('\n');
    out.push_str(&format!(
        "{}@lc app={} id={} lang={}\n",
        info.block_mid,
        detail.endpoint.app_tag(),
        detail.frontend_id,
        resolved_lang
    ));
    out.push_str(&format!("{}@lc slug={}\n", info.block_mid, detail.title_slug));
    out.push_str(info.block_mid.trim_end());
    out.push('\n');
    out.push_str(&format!(
        "{}[{}] {}\n",
        info.block_mid,
        detail.frontend_id,
        detail.display_title()
    ));
    out.push_str(&format!("{}{}\n", info.block_mid, detail.web_url()));
    out.push_str(&format!(
        "{}{} ({})\n",
        info.block_mid,
        detail.difficulty.label(detail.endpoint == Endpoint::Cn),
        detail.ac_rate_text
    ));

    if show_comment_description {
        let md = html_to_markdown(detail.display_html());
        if !md.is_empty() {
            out.push_str(info.block_mid.trim_end());
            out.push('\n');
            for line in md.lines().take(80) {
                let safe_line = line.replace("*/", "* /");
                out.push_str(&format!("{}{}\n", info.block_mid, safe_line));
            }
        }
    }

    out.push_str(info.block_end);
    out.push_str("\n\n");
    if lsp_friendly {
        out.push_str(&build_lsp_file_preamble(lang_slug, snippet));
    }
    out.push_str(&format!("{} @lc code=start\n", info.line_comment));
    out.push_str(snippet);
    if !snippet.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&format!("{} @lc code=end\n", info.line_comment));
    out
}

/// Parses `@lc app=... id=... lang=...`, optional `@lc slug=...`, and `@lc code=start`
/// from any solution file (compatible with both winc-leetcode and vscode-leetcode).
pub fn parse_lc_file(text: &str) -> Option<LcFileMeta> {
    let header_re = re_lc_header();
    let slug_re = re_lc_slug();
    let url_re = re_lc_url();

    let mut endpoint = None;
    let mut frontend_id = None;
    let mut lang = None;
    let mut slug = None;
    let mut code_start_line = None;

    for (idx, line) in text.lines().enumerate() {
        let line_no = idx + 1;
        if frontend_id.is_none() {
            if let Some(caps) = header_re.captures(line) {
                endpoint = Some(Endpoint::from_str_loose(&caps[1]));
                frontend_id = Some(caps[2].trim().to_string());
                lang = Some(normalize_lang_slug(&caps[3]));
            }
        }
        if slug.is_none() {
            if let Some(caps) = slug_re.captures(line) {
                slug = Some(caps[1].trim().to_string());
            } else if let Some(caps) = url_re.captures(line) {
                slug = Some(caps[1].trim().to_string());
            }
        }
        if code_start_line.is_none() && line.contains("@lc code=start") {
            code_start_line = Some(line_no);
        }
    }

    Some(LcFileMeta {
        endpoint: endpoint?,
        frontend_id: frontend_id?,
        lang: lang?,
        slug,
        code_start_line,
    })
}

/// Extracts only the submission code between `@lc code=start` and `@lc code=end` markers.
/// Supports multiple start/end pairs (matching vscode-leetcode), and falls back to the
/// full document text when no markers are present.
pub fn extract_submission_code(text: &str) -> String {
    let mut blocks: Vec<String> = Vec::new();
    let mut in_code = false;
    let mut current: Vec<&str> = Vec::new();

    for line in text.lines() {
        if line.contains("@lc code=start") {
            in_code = true;
            current.clear();
            continue;
        }
        if line.contains("@lc code=end") {
            if in_code {
                blocks.push(current.join("\n"));
                current.clear();
                in_code = false;
            }
            continue;
        }
        if in_code {
            current.push(line);
        }
    }

    if blocks.is_empty() {
        text.to_string()
    } else {
        blocks.join("\n")
    }
}

fn re_lc_header() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"@lc\s+app=(\S+)\s+id=(.+?)\s+lang=(\S+)").unwrap()
    })
}

fn re_lc_slug() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"@lc\s+slug=([a-zA-Z0-9_-]+)").unwrap())
}

fn re_lc_url() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"https?://leetcode\.(?:cn|com)/problems/([a-zA-Z0-9_-]+)").unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vscode_leetcode_file() {
        let src = r#"/*
 * @lc app=leetcode.cn id=1 lang=cpp
 *
 * [1] 两数之和
 *
 * https://leetcode.cn/problems/two-sum/description/
 */

#include <vector>
using namespace std;

// @lc code=start
class Solution {
public:
    vector<int> twoSum(vector<int>& nums, int target) {
        return {};
    }
};
// @lc code=end

int main() { return 0; }
"#;
        let meta = parse_lc_file(src).expect("should parse @lc header");
        assert_eq!(meta.endpoint, Endpoint::Cn);
        assert_eq!(meta.frontend_id, "1");
        assert_eq!(meta.lang, "cpp");
        assert_eq!(meta.slug.as_deref(), Some("two-sum"));
        assert_eq!(meta.code_start_line, Some(12));

        let code = extract_submission_code(src);
        assert!(code.contains("class Solution"));
        assert!(!code.contains("#include <vector>"));
        assert!(!code.contains("int main()"));
    }

    #[test]
    fn parses_lcr_id_with_space() {
        let src = "# @lc app=leetcode.cn id=LCR 001 lang=python3\n# @lc code=start\nclass Solution:\n    pass\n# @lc code=end\n";
        let meta = parse_lc_file(src).expect("should parse LCR id");
        assert_eq!(meta.frontend_id, "LCR 001");
        assert_eq!(meta.lang, "python3");
    }

    #[test]
    fn finds_existing_cn_titled_solution_without_duplicate() {
        let dir = std::env::temp_dir().join(format!("winc_lc_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let existing = dir.join("215.数组中的第k个最大元素.cpp");
        std::fs::write(
            &existing,
            "/*\n * @lc app=leetcode.cn id=215 lang=cpp\n */\n// @lc code=start\nclass Solution {};\n// @lc code=end\n",
        )
        .unwrap();
        let other_lang = dir.join("215.数组中的第k个最大元素.py");
        std::fs::write(&other_lang, "# @lc app=leetcode.cn id=215 lang=python3\n").unwrap();

        let detail = ProblemDetail {
            question_id: "215".into(),
            frontend_id: "215".into(),
            title: "Kth Largest Element in an Array".into(),
            translated_title: Some("数组中的第K个最大元素".into()),
            title_slug: "kth-largest-element-in-an-array".into(),
            difficulty: crate::models::Difficulty::Medium,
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
        };

        let found_cpp = find_existing_solution_file(&dir, &detail, "cpp").unwrap();
        assert_eq!(found_cpp, existing);

        let found_py = find_existing_solution_file(&dir, &detail, "python3").unwrap();
        assert_eq!(found_py, other_lang);

        assert!(find_existing_solution_file(&dir, &detail, "rust").is_none());

        // Cross-language lookup falls back to an existing @lc file in another language,
        // ignores files tagged for another endpoint, and returns None once deleted.
        let mut detail_us = detail.clone();
        detail_us.endpoint = Endpoint::Com;
        assert_eq!(find_existing_solution_file(&dir, &detail_us, "cpp"), None);
        assert_eq!(
            find_existing_solution_file_any_lang(&dir, &detail_us, "cpp"),
            None
        );

        assert_eq!(
            find_existing_solution_file_any_lang(&dir, &detail, "cpp"),
            Some(existing.clone())
        );
        assert_eq!(
            find_existing_solution_file_any_lang(&dir, &detail, "rust"),
            Some(existing.clone())
        );
        std::fs::remove_file(&existing).unwrap();
        assert_eq!(
            find_existing_solution_file_any_lang(&dir, &detail, "cpp"),
            Some(other_lang.clone())
        );
        std::fs::remove_file(&other_lang).unwrap();
        assert_eq!(
            find_existing_solution_file_any_lang(&dir, &detail, "cpp"),
            None
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn generates_lsp_config_without_overwriting_and_excludes_preamble_on_submit() {
        let dir = std::env::temp_dir().join(format!("winc_lc_lsp_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // 1. C/C++: .clangd (relative paths + Background: Skip) + .winc-lc/{lsp/cpp/*, data/}
        ensure_lsp_workspace_files(&dir, "cpp");
        assert!(dir.join(".clangd").exists());
        assert!(!dir.join("compile_flags.txt").exists());
        let meta = dir.join(".winc-lc");
        let lsp = meta.join("lsp");
        let cpp_lsp = lsp.join("cpp");
        assert!(meta.join("data").is_dir());
        assert!(cpp_lsp.join("compile_flags.txt").exists());
        assert!(cpp_lsp.join("prelude.hpp").exists());
        assert!(cpp_lsp.join("include").join("bits").join("stdc++.h").exists());
        let clangd_text = std::fs::read_to_string(dir.join(".clangd")).unwrap();
        assert!(clangd_text.contains("CompilationDatabase: .winc-lc/lsp/cpp"));
        assert!(clangd_text.contains("Index:\n  Background: Skip"));
        assert!(clangd_text.contains("\n  PathMatch: "));
        assert!(clangd_text.contains("\n  Add:\n    - -std=c++20"));
        assert!(clangd_text.contains("    - prelude.hpp\n"));
        assert!(clangd_text.contains("    - include\n"));
        assert!(clangd_text.contains("-Wno-vla-cxx-extension"));
        assert!(clangd_text.contains("UnusedIncludes: None"));
        assert!(clangd_text.contains("ClangTidy:\n    Remove:\n      - \"*\""));
        let prelude_text = std::fs::read_to_string(cpp_lsp.join("prelude.hpp")).unwrap();
        assert!(prelude_text.contains("IWYU pragma: begin_exports"));

        // Older auto-generated .clangd (with managed header) upgrades cleanly
        std::fs::write(
            dir.join(".clangd"),
            "# Auto-generated by winc-leetcode for LeetCode C/C++ clangd support.\n",
        )
        .unwrap();
        ensure_lsp_workspace_files(&dir, "cpp");
        assert!(std::fs::read_to_string(dir.join(".clangd"))
            .unwrap()
            .contains("ClangTidy:"));

        // Must never overwrite a user-customized .clangd (no managed header)
        std::fs::write(dir.join(".clangd"), "# custom user config\n").unwrap();
        ensure_lsp_workspace_files(&dir, "cpp");
        assert_eq!(
            std::fs::read_to_string(dir.join(".clangd")).unwrap(),
            "# custom user config\n"
        );

        // 2. Python: .winc-lc/lsp/python/_leetcode_prelude.py + pyrightconfig.json + ruff.toml
        ensure_lsp_workspace_files(&dir, "python3");
        let py_prelude = std::fs::read_to_string(lsp.join("python").join("_leetcode_prelude.py")).unwrap();
        assert!(py_prelude.contains("class TreeNode:"));
        assert!(py_prelude.contains("__all__"));
        let pyright_cfg = std::fs::read_to_string(dir.join("pyrightconfig.json")).unwrap();
        assert!(pyright_cfg.contains("\"extraPaths\": [\".winc-lc/lsp/python\"]"));
        assert!(pyright_cfg.contains("\"exclude\": [\".winc-lc\"]"));
        assert!(pyright_cfg.contains("\"typeCheckingMode\": \"basic\""));
        assert!(pyright_cfg.contains("\"reportUnusedImport\": \"none\""));
        let ruff_cfg = std::fs::read_to_string(dir.join("ruff.toml")).unwrap();
        assert!(ruff_cfg.contains("extend-exclude = [\".winc-lc\"]"));
        assert!(ruff_cfg.contains("\"N802\""));
        assert!(ruff_cfg.contains("\"F401\""));

        // Never drop pyrightconfig.json or ruff.toml into a directory with pyproject.toml
        let py_proj = dir.join("with_pyproject");
        std::fs::create_dir_all(&py_proj).unwrap();
        std::fs::write(py_proj.join("pyproject.toml"), "[tool.ruff]\nline-length = 100\n").unwrap();
        ensure_lsp_workspace_files(&py_proj, "python3");
        assert!(!py_proj.join("pyrightconfig.json").exists());
        assert!(!py_proj.join("ruff.toml").exists());
        assert!(!py_proj.join(".winc-lc").exists());

        // 3. TypeScript / JavaScript: tsconfig.json + .winc-lc/lsp/ts/leetcode.d.ts
        ensure_lsp_workspace_files(&dir, "typescript");
        assert!(lsp.join("ts").join("leetcode.d.ts").exists());
        let ts_cfg = std::fs::read_to_string(dir.join("tsconfig.json")).unwrap();
        assert!(ts_cfg.contains("\"allowJs\": true"));
        assert!(ts_cfg.contains("\"strictNullChecks\": false"));
        assert!(ts_cfg.contains("./.winc-lc/lsp/ts/leetcode.d.ts"));
        assert!(ts_cfg.contains(".winc-lc/data"));

        // Never pollute existing Node/Go/Java projects
        let js_proj = dir.join("with_pkg_json");
        std::fs::create_dir_all(&js_proj).unwrap();
        std::fs::write(js_proj.join("package.json"), "{\"name\":\"app\"}\n").unwrap();
        ensure_lsp_workspace_files(&js_proj, "typescript");
        assert!(!js_proj.join("tsconfig.json").exists());

        let go_proj = dir.join("with_user_gomod");
        std::fs::create_dir_all(&go_proj).unwrap();
        std::fs::write(go_proj.join("go.mod"), "module example.com/app\n\ngo 1.22\n").unwrap();
        ensure_lsp_workspace_files(&go_proj, "golang");
        assert!(!go_proj.join("leetcode_types.go").exists());

        let java_proj = dir.join("with_pom");
        std::fs::create_dir_all(&java_proj).unwrap();
        std::fs::write(java_proj.join("pom.xml"), "<project/>\n").unwrap();
        ensure_lsp_workspace_files(&java_proj, "java");
        assert!(!java_proj.join("ListNode.java").exists());

        // 4. Rust: rust-project.json indexes standalone *.rs files (including subdirs), skips .winc-lc
        std::fs::write(dir.join("1.两数之和.rs"), "pub struct Solution;\n").unwrap();
        std::fs::create_dir_all(dir.join("dp")).unwrap();
        std::fs::write(dir.join("dp").join("104.二叉树的最大深度.rs"), "pub struct Solution;\n").unwrap();
        std::fs::write(meta.join("data").join("ignored.rs"), "pub struct Ignored;\n").unwrap();
        ensure_lsp_workspace_files(&dir, "rust");
        let ra_json = std::fs::read_to_string(dir.join("rust-project.json")).unwrap();
        assert!(ra_json.contains("\"_managed_by\": \"winc-leetcode\""));
        assert!(ra_json.contains("1.两数之和.rs"));
        assert!(ra_json.contains("dp/104.二叉树的最大深度.rs"));
        assert!(!ra_json.contains("ignored.rs"));

        // Never touch rust-project.json if Cargo.toml is present
        let ra_dir2 = dir.join("with_cargo");
        std::fs::create_dir_all(&ra_dir2).unwrap();
        std::fs::write(ra_dir2.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        std::fs::write(ra_dir2.join("1.two-sum.rs"), "pub struct Solution;\n").unwrap();
        ensure_lsp_workspace_files(&ra_dir2, "rust");
        assert!(!ra_dir2.join("rust-project.json").exists());

        // 5. Go, Dart, Java workspace files
        ensure_lsp_workspace_files(&dir, "golang");
        assert!(std::fs::read_to_string(dir.join("go.mod")).unwrap().contains("go 1.22"));
        assert!(dir.join("leetcode_types.go").exists());

        ensure_lsp_workspace_files(&dir, "dart");
        let dart_cfg = std::fs::read_to_string(dir.join("analysis_options.yaml")).unwrap();
        assert!(dart_cfg.contains("unused_import: ignore"));
        assert!(dart_cfg.contains(".winc-lc/**"));

        ensure_lsp_workspace_files(&dir, "java");
        assert!(dir.join("ListNode.java").exists());
        assert!(dir.join("TreeNode.java").exists());

        // 6. Preamble exclusion on submission across multiple languages + Node/API extraction
        let make_detail = |lang: &str, slug: &str, code: &str| ProblemDetail {
            question_id: "133".into(),
            frontend_id: "133".into(),
            title: "Clone Graph".into(),
            translated_title: Some("克隆图".into()),
            title_slug: "clone-graph".into(),
            difficulty: crate::models::Difficulty::Medium,
            content: None,
            translated_content: None,
            sample_test_case: String::new(),
            example_testcases: String::new(),
            code_snippets: vec![crate::models::CodeSnippet {
                lang: lang.into(),
                lang_slug: slug.into(),
                code: code.into(),
            }],
            hints: vec![],
            topic_tags: vec![],
            likes: 0,
            dislikes: 0,
            ac_rate_text: String::new(),
            total_accepted: String::new(),
            total_submission: String::new(),
            endpoint: Endpoint::Cn,
        };

        // Python with commented class Node
        let py_detail = make_detail(
            "Python3",
            "python3",
            "\"\"\"\n# Definition for a Node.\nclass Node:\n    def __init__(self, val = 0, neighbors = None):\n        self.val = val\n        self.neighbors = neighbors if neighbors is not None else []\n\"\"\"\n\nclass Solution:\n    def cloneGraph(self, node: Optional['Node']) -> Optional['Node']:\n        pass\n",
        );
        let py_src = generate_solution_content(&py_detail, "python3", false, true);
        assert!(py_src.contains("from _leetcode_prelude import *"));
        assert!(py_src.contains("\nclass Node:\n"));
        let py_sub = extract_submission_code(&py_src);
        assert!(py_sub.contains("class Solution:"));
        assert!(!py_sub.contains("_leetcode_prelude"));

        // C++ with commented class Node + interactive API
        let cpp_detail = make_detail(
            "C++",
            "cpp",
            "/*\n// Definition for a Node.\nclass Node {\npublic:\n    int val;\n    vector<Node*> neighbors;\n};\n*/\n// bool isBadVersion(int version);\nclass Solution {\npublic:\n    Node* cloneGraph(Node* node) { return nullptr; }\n};\n",
        );
        let cpp_src = generate_solution_content(&cpp_detail, "cpp", false, true);
        assert!(cpp_src.contains("vector<Node*> neighbors;"));
        assert!(cpp_src.contains("bool isBadVersion(int version);"));
        let cpp_sub = extract_submission_code(&cpp_src);
        assert!(cpp_sub.starts_with("/*"));
        assert!(!cpp_sub.starts_with("class Node"));

        // TypeScript: export {}; isolates file scope, excluded from submit
        let ts_detail = make_detail(
            "TypeScript",
            "typescript",
            "/**\n * Definition for _Node.\n * class _Node {\n *     val: number\n *     neighbors: _Node[]\n * }\n */\nfunction cloneGraph(node: _Node | null): _Node | null {\n    return null;\n};\n",
        );
        let ts_src = generate_solution_content(&ts_detail, "typescript", false, true);
        assert!(ts_src.contains("export {};"));
        assert!(ts_src.contains("class _Node {"));
        let ts_sub = extract_submission_code(&ts_src);
        assert!(!ts_sub.contains("export {};"));
        assert!(ts_sub.contains("function cloneGraph"));

        // Rust: includes #![allow(...)], std::collections::*, TreeNode::new, excluded from submit
        let rs_detail = make_detail(
            "Rust",
            "rust",
            "impl Solution {\n    pub fn max_depth(root: Option<Rc<RefCell<TreeNode>>>) -> i32 { 0 }\n}\n",
        );
        let rs_src = generate_solution_content(&rs_detail, "rust", false, true);
        assert!(rs_src.contains("#![allow(dead_code"));
        assert!(rs_src.contains("pub fn new(val: i32) -> Self"));
        let rs_sub = extract_submission_code(&rs_src);
        assert!(!rs_sub.contains("pub struct Solution;"));
        assert!(rs_sub.contains("impl Solution"));

        // PHP: prepends <?php outside @lc code=start
        let php_detail = make_detail("PHP", "php", "class Solution {\n    function twoSum($nums, $target) {}\n}\n");
        let php_src = generate_solution_content(&php_detail, "php", false, true);
        assert!(php_src.contains("<?php\n"));
        assert!(!extract_submission_code(&php_src).contains("<?php"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn builds_vscode_leetcode_style_filenames() {
        let dir = Path::new("solutions");
        let make_detail = |fid: &str, title: &str, cn: Option<&str>, slug: &str, ep: Endpoint| {
            ProblemDetail {
                question_id: fid.into(),
                frontend_id: fid.into(),
                title: title.into(),
                translated_title: cn.map(str::to_string),
                title_slug: slug.into(),
                difficulty: crate::models::Difficulty::Medium,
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
            }
        };

        let p1 = make_detail("1", "Two Sum", Some("两数之和"), "two-sum", Endpoint::Cn);
        assert_eq!(
            build_solution_path(dir, &p1, "cpp", "id-title", "none"),
            dir.join("1.两数之和.cpp")
        );
        assert_eq!(
            build_solution_path(dir, &p1, "cpp", "id-slug", "none"),
            dir.join("1.two-sum.cpp")
        );
        assert_eq!(
            build_solution_path(dir, &p1, "cpp", "id-camel", "none"),
            dir.join("1.TwoSum.cpp")
        );
        assert_eq!(
            build_solution_path(dir, &p1, "cpp", "slug", "none"),
            dir.join("two-sum.cpp")
        );

        let p146 = make_detail("146", "LRU Cache", Some("LRU 缓存"), "lru-cache", Endpoint::Cn);
        assert_eq!(
            build_solution_path(dir, &p146, "cpp", "id-title", "none"),
            dir.join("146.lru-缓存.cpp")
        );

        let p215 = make_detail(
            "215",
            "Kth Largest Element in an Array",
            Some("数组中的第K个最大元素"),
            "kth-largest-element-in-an-array",
            Endpoint::Cn,
        );
        assert_eq!(
            build_solution_path(dir, &p215, "cpp", "id-title", "none"),
            dir.join("215.数组中的第k个最大元素.cpp")
        );

        let p347 = make_detail(
            "347",
            "Top K Frequent Elements",
            Some("前 K 个高频元素"),
            "top-k-frequent-elements",
            Endpoint::Cn,
        );
        assert_eq!(
            build_solution_path(dir, &p347, "cpp", "id-title", "none"),
            dir.join("347.前-k-个高频元素.cpp")
        );

        // On US endpoint, id-title automatically uses English kebab-case title
        let p1_us = make_detail("1", "Two Sum", Some("两数之和"), "two-sum", Endpoint::Com);
        assert_eq!(
            build_solution_path(dir, &p1_us, "cpp", "id-title", "none"),
            dir.join("1.two-sum.cpp")
        );
    }

    #[test]
    fn builds_grouped_subfolder_paths_for_all_modes() {
        let dir = Path::new("solutions");
        let make_detail = |fid: &str, title: &str, cn: Option<&str>, slug: &str, diff: crate::models::Difficulty| {
            ProblemDetail {
                question_id: fid.into(),
                frontend_id: fid.into(),
                title: title.into(),
                translated_title: cn.map(str::to_string),
                title_slug: slug.into(),
                difficulty: diff,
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
            }
        };

        let p1 = make_detail("1", "Two Sum", Some("两数之和"), "two-sum", crate::models::Difficulty::Easy);
        let p100 = make_detail("100", "Same Tree", Some("相同的树"), "same-tree", crate::models::Difficulty::Easy);
        let p101 = make_detail("101", "Symmetric Tree", Some("对称二叉树"), "symmetric-tree", crate::models::Difficulty::Easy);
        let p3530 = make_detail("3530", "DAG Profit", Some("拓扑最大利润"), "dag-profit", crate::models::Difficulty::Hard);
        let plcr = make_detail("LCR 001", "Divide", Some("两数相除"), "xoh6Oh", crate::models::Difficulty::Easy);

        // bucket100
        assert_eq!(
            build_solution_path(dir, &p1, "cpp", "id-title", "bucket100"),
            dir.join("0001-0100").join("1.两数之和.cpp")
        );
        assert_eq!(
            build_solution_path(dir, &p100, "cpp", "id-title", "bucket100"),
            dir.join("0001-0100").join("100.相同的树.cpp")
        );
        assert_eq!(
            build_solution_path(dir, &p101, "cpp", "id-title", "bucket100"),
            dir.join("0101-0200").join("101.对称二叉树.cpp")
        );
        assert_eq!(
            build_solution_path(dir, &p3530, "cpp", "id-title", "bucket100"),
            dir.join("3501-3600").join("3530.拓扑最大利润.cpp")
        );
        assert_eq!(
            build_solution_path(dir, &plcr, "cpp", "id-title", "bucket100"),
            dir.join("special").join("LCR_001.两数相除.cpp")
        );

        // difficulty
        assert_eq!(
            build_solution_path(dir, &p1, "cpp", "id-title", "difficulty"),
            dir.join("easy").join("1.两数之和.cpp")
        );
        assert_eq!(
            build_solution_path(dir, &p3530, "cpp", "id-title", "difficulty"),
            dir.join("hard").join("3530.拓扑最大利润.cpp")
        );

        // language
        assert_eq!(
            build_solution_path(dir, &p1, "python3", "id-slug", "language"),
            dir.join("python3").join("1.two-sum.py")
        );
        assert_eq!(
            build_solution_path(dir, &p1, "golang", "id-slug", "language"),
            dir.join("golang").join("1.two-sum.go")
        );
    }

    #[test]
    fn finds_existing_solution_recursively_and_generates_subdir_helpers() {
        let dir = std::env::temp_dir().join(format!("winc_lc_sub_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("dp")).unwrap();
        std::fs::create_dir_all(dir.join("0001-0100")).unwrap();
        std::fs::create_dir_all(dir.join(".winc-lc").join("lsp").join("cpp")).unwrap();

        // Ignored file inside .winc-lc must never match
        std::fs::write(
            dir.join(".winc-lc").join("lsp").join("cpp").join("322.ignored.cpp"),
            "/* @lc app=leetcode.cn id=322 lang=cpp */\n",
        )
        .unwrap();

        // Real file inside nested custom folder `dp/`
        let nested_322 = dir.join("dp").join("322.零钱兑换.cpp");
        std::fs::write(
            &nested_322,
            "/*\n * @lc app=leetcode.cn id=322 lang=cpp\n * @lc slug=coin-change\n */\n",
        )
        .unwrap();

        // Prefix-only decoy in root vs authoritative @lc header in `0001-0100/`
        std::fs::write(dir.join("1.notes.cpp"), "// not an @lc file\n").unwrap();
        let real_1 = dir.join("0001-0100").join("1.两数之和.cpp");
        std::fs::write(
            &real_1,
            "/*\n * @lc app=leetcode.cn id=1 lang=cpp\n * @lc slug=two-sum\n */\n",
        )
        .unwrap();

        let make_detail = |fid: &str, slug: &str| ProblemDetail {
            question_id: fid.into(),
            frontend_id: fid.into(),
            title: slug.into(),
            translated_title: None,
            title_slug: slug.into(),
            difficulty: crate::models::Difficulty::Medium,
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
        };

        assert_eq!(
            find_existing_solution_file(&dir, &make_detail("322", "coin-change"), "cpp"),
            Some(nested_322.clone())
        );
        assert_eq!(
            find_existing_solution_file(&dir, &make_detail("1", "two-sum"), "cpp"),
            Some(real_1.clone())
        );

        // Go & Java subdir helpers only appear in subdirs and Java only on demand
        let go_sub = dir.join("0001-0100");
        ensure_lsp_subdir_files(&dir, &go_sub, "golang", "package leetcode\n");
        assert!(go_sub.join("leetcode_types.go").exists());

        let java_sub = dir.join("easy");
        std::fs::create_dir_all(&java_sub).unwrap();
        ensure_lsp_subdir_files(&dir, &java_sub, "java", "class Solution { ListNode f(ListNode a) { return a; } }");
        assert!(java_sub.join("ListNode.java").exists());
        assert!(!java_sub.join("TreeNode.java").exists());

        // C++ never duplicates .clangd inside subdirs
        ensure_lsp_subdir_files(&dir, &go_sub, "cpp", "class Solution {};");
        assert!(!go_sub.join(".clangd").exists());
        assert!(!go_sub.join(".winc-lc").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalizes_language_aliases_and_matches_snippets() {
        assert_eq!(normalize_lang_slug("Go"), "golang");
        assert_eq!(normalize_lang_slug("go"), "golang");
        assert_eq!(normalize_lang_slug("C++"), "cpp");
        assert_eq!(normalize_lang_slug("C#"), "csharp");
        assert_eq!(normalize_lang_slug("js"), "javascript");
        assert_eq!(normalize_lang_slug("TS"), "typescript");
        assert_eq!(normalize_lang_slug("py"), "python3");
        assert_eq!(normalize_lang_slug("rs"), "rust");
        assert_eq!(lang_info("go").ext, "go");
        assert_eq!(lang_info("pythondata").ext, "py");
        assert_eq!(lang_info("cangjie").ext, "cj");

        let snippets = vec![
            CodeSnippet {
                lang: "C++".to_string(),
                lang_slug: "cpp".to_string(),
                code: String::new(),
            },
            CodeSnippet {
                lang: "Python3".to_string(),
                lang_slug: "python3".to_string(),
                code: String::new(),
            },
            CodeSnippet {
                lang: "Go".to_string(),
                lang_slug: "golang".to_string(),
                code: String::new(),
            },
        ];
        assert_eq!(match_snippet_lang(&snippets, "go"), Some("golang"));
        assert_eq!(match_snippet_lang(&snippets, "Go"), Some("golang"));
        assert_eq!(match_snippet_lang(&snippets, "python"), Some("python3"));
        assert_eq!(match_snippet_lang(&snippets, "c++"), Some("cpp"));
        assert_eq!(match_snippet_lang(&snippets, "rust"), None);
    }
}
