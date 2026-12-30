# Changelog

## 0.1.1 - 2026-12-30

- **Lazy Activation & Non-Intrusive Workspace**: Initialization no longer creates workspace files or sends network requests until a plugin page or command is used. Default solutions directory is now `~/.winc-leetcode` with internal helper directory `.winc-lc/{lsp, data}`, and LSP configs (`pyrightconfig.json`, `ruff.toml`, `.clangd`, etc.) are never injected into unrelated external projects (e.g., projects with `pyproject.toml`, `Cargo.toml`, `CMakeLists.txt`, or `package.json`).
- **Judge Accuracy & Result Isolation**: Run Test now strictly matches testcase input to the active editor's problem and endpoint; failed test/submission runs clear any previous `Accepted` result and display the error directly in the Result tab; judge results and errors are isolated per problem; HTTP 429 / 401 / 5xx errors are clearly distinguished; duplicate running banners and the Session History table were removed.
- **Endpoint & Explorer UX**: Switching sites while the problem list is loading now resets loading state cleanly and drops stale responses; focusing an editor tab from another site no longer silently switches the active endpoint; clicking a problem in Explorer automatically opens its existing local solution file if present (read-only, same site, never creates files).
- **Security, Privacy & Branding**: Restricted Unix permissions on the config directory (`0700`) and `sessions.json` (`0600` atomic write); signing out (or cancelling first-time browser sign-in) deletes the isolated `browser-auth-*` profile directory; hardened remote HTTPS image fetching against SSRF (public IPs only across redirects, no cookies, domain-scoped `Referer`) and documented third-party community image hosts in the README; explicitly noted unofficial plugin status in descriptions and docs.

## 0.1.0 - 2026-12-30

- Initial release of `yicenlab.leetcode`, a cross-platform Rust Code Plugin for Winc (`>= 0.4.0`) on Windows, macOS, and Linux.
- Dual-site support for **LeetCode China (`leetcode.cn`)** and **LeetCode Global (`leetcode.com`)**, plus configurable **UI Language** (`uiLanguage`: `auto` / `zh-CN` / `en-US`) with full bilingual panels, prompts, error messages, and browser login confirmation page.
- Cross-platform 1-click **Browser Auto-Login** (Windows Registry, macOS LaunchServices, Linux `xdg-settings`/`xdg-mime`) with manual Cookie paste fallback.
- Native **Sidebar Problem Explorer** featuring Daily Challenge, Study Plans (Hot 100, Top Interview 150, official plan picker/URL/slug, custom lists), ordered 100-problem buckets, Difficulty, Topic Tags, Progress Status, Favorites/Recent, and live local/remote search.
- Native **Right Problem & Judge Panel** with automatic panel reveal (expected in Winc `0.4.1+`), Markdown + inline image rendering, Community Solutions (keyword search, sort/language filters, bounded pagination, article view, 1-click native clipboard copy), editable custom testcases, structured judge result tables, and hints.
- Full compatibility with `vscode-leetcode` `@lc` headers, `@lc code=start`/`end` markers, default CN/US kebab-case naming, configurable subfolder grouping (`fileFolderMode`: flat, every 100 problems, by difficulty, or by language), and recursive cross-style duplicate detection.
- Multi-language non-invasive **LSP & linter auto-configuration** (C/C++, Python, TS/JS, Rust, Go, Dart, Java, C#, Kotlin, Swift, PHP, Scala, Ruby) organized under `.winc-leetcode/{lsp/<lang>/, data/}` with portable relative paths, root-anchored config resolution, and per-subfolder Go/Java helpers.
- Clean, distraction-free UI across sidebar, editor, and panel.
