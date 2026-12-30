# Changelog

## 0.1.0 - 2026-12-30

- Initial release of `yicenlab.leetcode`, a cross-platform Rust Code Plugin for Winc (`>= 0.4.0`) on Windows, macOS, and Linux.
- Dual-site support for **LeetCode China (`leetcode.cn`)** and **LeetCode Global (`leetcode.com`)**, plus configurable **UI Language** (`uiLanguage`: `auto` / `zh-CN` / `en-US`) with full bilingual panels, prompts, error messages, and browser login confirmation page.
- Cross-platform 1-click **Browser Auto-Login** (Windows Registry, macOS LaunchServices, Linux `xdg-settings`/`xdg-mime`) with manual Cookie paste fallback.
- Native **Sidebar Problem Explorer** featuring Daily Challenge, Study Plans (Hot 100, Top Interview 150, official plan picker/URL/slug, custom lists), ordered 100-problem buckets, Difficulty, Topic Tags, Progress Status, Favorites/Recent, and live local/remote search.
- Native **Right Problem & Judge Panel** with automatic panel reveal (expected in Winc `0.4.1+`), Markdown + inline image rendering, Community Solutions (keyword search, sort/language filters, bounded pagination, article view, 1-click native clipboard copy), editable custom testcases, structured judge result tables, and hints.
- Full compatibility with `vscode-leetcode` `@lc` headers, `@lc code=start`/`end` markers, default CN/US kebab-case naming, configurable subfolder grouping (`fileFolderMode`: flat, every 100 problems, by difficulty, or by language), and recursive cross-style duplicate detection.
- Multi-language non-invasive **LSP & linter auto-configuration** (C/C++, Python, TS/JS, Rust, Go, Dart, Java, C#, Kotlin, Swift, PHP, Scala, Ruby) organized under `.winc-leetcode/{lsp/<lang>/, data/}` with portable relative paths, root-anchored config resolution, and per-subfolder Go/Java helpers.
- Clean, distraction-free UI across sidebar, editor, and panel.
