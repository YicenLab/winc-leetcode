# Changelog

## 0.1.3 - 2026-12-31

- **Shared Problem-List URL Import (CN & Global)**: Import `leetcode.cn` / `leetcode.com` (including `www.`) `/problem-list/<slug>/` links via **Manage Lists → Add by Slug / URL**, preserving original question order and persisting across restarts, with strict same-site validation and bounded pagination (`MAX_PAGES = 200`, up to 10,000 questions).
- **Read-Only Account Problem Lists (CN)**: Automatically sync created and collected problem lists for signed-in LeetCode CN accounts (read-only), displaying a clear bilingual partial-sync notice if LeetCode returns a server-capped catalog.
- **Unified Problem Lists & Large-List Ranges**: Group official recommendations, CN account lists, and local shared/custom lists under one **Problem Lists** section, deduplicate identical shared links while keeping local copies intact, separate **Delete Local List** from **Remove Official Plan**, keep empty/signed-out sections collapsed, and chunk lists over 100 questions into collapsible positional 100-item ranges (`1 - 100`, `101 - 200`, ...).

## 0.1.2 - 2026-12-31

- **Site-Isolated Manual Cookies**: Split the manual Cookie setting into separate `cookieCn` (`leetcode.cn`) and `cookieCom` (`leetcode.com`) secrets so switching endpoints never sends one site's session cookie to the other.
- **Cross-Problem Judge Error Visibility**: If judging or testing a problem from the editor fails while loading its details (when another problem is shown in the panel), the failure is now surfaced directly in the visible panel instead of leaving the previous problem's `Accepted` result on screen.
- **First-Time Solutions Directory Guidance**: Shortened the `workspaceFolder` placeholder to `~/.winc-leetcode`, recognized existing LeetCode workspaces by folder name, `.winc-lc/`, or root `@lc` files, and added a one-time picker on first **Code Now** inside ordinary workspaces (`~/.winc-leetcode`, mark current workspace with `.winc-lc/`, or configure custom folder) to support multiple independent LeetCode repos without polluting business projects.
- **Pick One & One-Click Failed Testcase**: Added **Pick One** (`随机一题`) with Unsolved / Easy / Medium / Hard / Any filters, contextual `Back #<id>` / `Another` navigation controls when the panel diverges from the active editor, and a 1-click **Use Case** (`设为测试`) button on failing judge inputs to copy `last_testcase` straight into the Testcase tab.
- **Solution Reading & Image Rendering Upgrade**: Pinned problem tabs and solution toolbars above the scrolling area, grouped multi-language solution code fences into interactive language tabs, turned LeetCode `<![fig1](...),...>` galleries into in-place prev/next image carousels, replaced embedded video placeholders with a clean bilingual notice, and allowed DNS-resolved `198.18.0.0/15` TUN Fake-IP proxy addresses for real HTTPS image hostnames (while keeping literal IP URLs and private/loopback/link-local ranges blocked).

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
