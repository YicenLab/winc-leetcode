# LeetCode for Winc (`yicenlab.leetcode`)

English | [简体中文](./README.zh-CN.md)

An **unofficial**, cross-platform native Rust **Code Plugin** bringing the classic `vscode-leetcode` workflow to the **Winc** editor (`>= 0.4.0`) on **Windows**, **macOS**, and **Linux** — with zero external runtime dependencies (no Node.js, Python, or `leetcode-cli` required).

## Features

- **Dual-Site & Bilingual UI**: Switch seamlessly between **LeetCode China (`leetcode.cn`)** and **LeetCode Global (`leetcode.com`)**, with configurable **UI Language** (`auto` by site, always `zh-CN`, or always `en-US`) covering all panels, prompts, error messages, and browser login feedback.
- **Focused 3-Pane Workflow**:
  - **Left Problem Explorer (`sidebar`)**: Switch via the LeetCode icon in Winc's sidebar view switcher. Includes Daily Challenge, **Pick One** (random unsolved / Easy / Medium / Hard), Problem Lists (official recommendations, account lists, and local shared/custom lists), All Problems (ordered 100-problem buckets + special series), Difficulty, Topic Tags, Progress Status, Favorites & Recent, and live local/remote search. Clicking a problem previews it and automatically opens its existing local solution file if present (read-only; never creates files).
  - **Center Code Editor**: Distraction-free editing with `@lc` header detection, context menu actions (`Preview`, `Run Test`, `Submit`), and keyboard shortcuts.
  - **Right Problem & Judge Panel (`panel`)**: Automatically opens on problem click, random pick, and context-menu/shortcut actions in Winc `0.4.408+`, or toggle anytime via the LeetCode icon on the right end of the status bar (on Winc `0.4.0`, click the status bar icon manually). Sticky tab bar & solution toolbars, native Markdown + inline image rendering, language selector, **Community Solutions** (keyword search, sort/language filters, bounded pagination, multi-language tabbed code blocks, in-place image carousels, 1-click link copy), custom testcases, judge result tables (with 1-click **Use Case** on failing inputs and cross-problem completion banner), and hints.
- **100% `vscode-leetcode` Compatible**:
  - Uses standard `@lc app=... id=... lang=...` and `@lc code=start` / `@lc code=end` markers; only code inside the markers is submitted.
  - Defaults to `vscode-leetcode`-style naming (`1.两数之和.cpp` on CN / `1.two-sum.cpp` on Global), configurable to `id-slug`, `id-camel`, or `slug`.
  - Optional subfolder grouping (`fileFolderMode`): flat root (`none`), every 100 problems (`0001-0100/`, `special/`), by difficulty (`easy/`, `medium/`, `hard/`), or by language (`cpp/`, `python3/`, ...).
  - Recursively locates existing solution files across naming styles and subfolders so clicking **Start Coding** never creates duplicates or moves existing files.
- **Multi-Language Auto LSP Setup (Non-Invasive)**:
  - Automatically configures LSP/linter helpers without overwriting user-customized configs; all in-file preambles stay above `@lc code=start` and are never submitted.
  - Consolidates regenerable helpers under `.winc-lc/lsp/<lang>/` (alongside `.winc-lc/data/` reserved for portable user data):
    - **C / C++**: Relative-path `.clangd` (`CompilationDatabase: .winc-lc/lsp/cpp`, `Index: Background: Skip`), `prelude.hpp` (with `IWYU pragma` exports), `<bits/stdc++.h>` shim, and per-problem `class Node` / interactive API stubs.
    - **Python**: `pyrightconfig.json` (`basedpyright` & `pyright`), `ruff.toml`, and `.winc-lc/lsp/python/_leetcode_prelude.py`.
    - **TypeScript / JavaScript**: `tsconfig.json`, `.winc-lc/lsp/ts/leetcode.d.ts`, and `export {};` scope isolation.
    - **Rust**: Managed `rust-project.json` indexing standalone `*.rs` files as isolated crates with auto-discovered `sysroot` (skipped when `Cargo.toml` exists).
    - **Go / Dart / Java / C# / Kotlin / Swift / PHP / Scala / Ruby**: Language-appropriate workspace configs and non-submitted preambles.

**Import a shared list:** In Manage Lists → Add by Slug / URL, paste a `https://leetcode.cn/problem-list/<slug>/` or `https://leetcode.com/problem-list/<slug>/` link for the active site. This is read-only; sign in first when required. The title and questions are loaded in list order, and the link persists across restarts. Empty, inaccessible or incomplete lists are not added.

**My Problem Lists (CN):** Collected and created lists appear automatically after sign-in. Expand a list to load questions or refresh the list catalog. Large lists are grouped into ordered ranges of 100 questions. If LeetCode returns a server-capped account catalog, the plugin labels it as partial; missing lists can be viewed on the website or imported by shared link. Synchronization is read-only; create, edit or delete account lists on LeetCode’s official website. A matching locally imported link is hidden while the account list is available, but remains saved for use after sign-out. Manage Lists separates Delete Local List from Remove Official Plan; neither deletes solution files or changes account favorites.

## Workspace Layout

```text
~/.winc-leetcode/         # Default solutions folder (or your configured workspaceFolder)
├── .winc-lc/
│   ├── lsp/              # Regenerable LSP helper files grouped by language (cpp/, python/, ts/)
│   └── data/             # Reserved for portable user data
├── .clangd               # Pure relative paths (generated once at root, covers all subfolders)
└── 0001-0100/            # Optional subfolder grouping (none / bucket100 / difficulty / language)
    └── 1.two-sum.cpp     # Your solution files
```

## Sign In

Browsing problems, viewing descriptions/solutions, and generating code templates require no login. To run tests or submit solutions:

1. **Browser Auto-Login (Recommended)**: Launches your system default Chromium-based browser (or a custom Chromium path set in settings) to the official LeetCode login page, captures `LEETCODE_SESSION` and `csrftoken` via local Chrome DevTools Protocol (CDP), saves the session locally, and closes the login window. If a browser build cannot expose a local CDP port (for example, single-instance handoff or restricted forks), the plugin reports the exact cause and offers a 1-click fallback to Manual Cookie Paste.
2. **Manual Cookie Paste**: Choose **Manual Cookie Paste** in the sign-in menu or switch Login Method in plugin settings (China and Global cookies are stored separately per endpoint and never sent cross-site).

## Default Keybindings

| Shortcut | Action |
| :--- | :--- |
| `Ctrl+Alt+L` | Quick search and open a problem |
| `Ctrl+Alt+D` | Open Today's Daily Challenge |
| `Ctrl+Alt+P` | Preview the problem for the active editor file |
| `Ctrl+Alt+T` | Run test cases |
| `Ctrl+Alt+S` | Submit solution to LeetCode |

## Data & Privacy

- **Lazy activation**: Opening ordinary source files never starts the plugin. It activates only when you open a plugin page or invoke a plugin command/shortcut, reads the active editor on demand, creates no workspace files on init, and sends no network requests until used.
- **Data read**:
  - The active editor buffer and solution files inside your configured solutions folder (to detect `@lc` headers and avoid duplicate files).
  - System default browser registration (OS registry on Windows, LaunchServices on macOS, `xdg-settings`/`xdg-mime` on Linux) when you explicitly trigger **Browser Auto-Login**.
  - `LEETCODE_SESSION` and `csrftoken` cookies from the dedicated local login browser profile during **Browser Auto-Login**.
- **Data saved locally**:
  - Under the OS application config directory (`%APPDATA%\winc-leetcode` on Windows, `~/Library/Application Support/winc-leetcode` on macOS, `~/.config/winc-leetcode` on Linux; `0700` on Unix): `sessions.json` (your LeetCode session cookies, restricted to `0600` on Unix), `catalog-cn.json` / `catalog-com.json` (cached problem catalog), `preferences.json` (favorites, recent problems, saved study plans, custom testcases), and `browser-auth-{cn,com}` (isolated login browser profile, `0700` on Unix). Signing out removes both the site's saved session from `sessions.json` and its `browser-auth-*` profile directory.
  - Under your solutions folder (`~/.winc-leetcode` by default, any workspace already recognized by folder name or `.winc-lc/`, or your configured Global/Project `workspaceFolder`; on first **Code Now** inside an ordinary workspace—even if its root contains an `@lc` file—the plugin asks before writing `.winc-lc/` or LSP configs, letting you choose `~/.winc-leetcode`, mark the current workspace with `.winc-lc/`, or set a custom folder): generated solution files, `.winc-lc/{lsp/, data/}`, and non-invasive LSP configuration files (only when **Auto-Configure LSP** is enabled; never written into unrelated projects, and skips project roots with `pyproject.toml`, `CMakeLists.txt`, `Cargo.toml`, `package.json`, `pom.xml`/`build.gradle`, or unmanaged `go.mod`).
- **Data sent to external services**:
  - All account, problem catalog, solution text, test, and submission requests are sent **only** to your selected LeetCode site (`https://leetcode.cn` or `https://leetcode.com`).
  - When viewing problem descriptions or community solutions that contain embedded images, the plugin fetches those image URLs over **HTTPS** so Winc can render them natively. Because community solution authors may embed images hosted on external image hosts, opening a community solution may send HTTPS `GET` requests to those third-party image hosts. All image fetches block private/local/loopback IPs (including across redirects), send **no cookies**, and omit `Referer` / `Origin` headers for non-LeetCode hosts.
  - No analytics, telemetry, or proxy servers are used.

## Permissions & Dependencies

- **Permissions**:
  - `process`: Starts the plugin's bundled native binary (`winc-leetcode` / `winc-leetcode.exe`).
  - `file (scope: all)`: Required because the default solutions directory (`~/.winc-leetcode`) and user-configured solution folders commonly live outside the currently open workspace.
- **Runtime Dependencies**: None for core functionality. Optional Chromium-based browser for 1-click browser login (manual Cookie paste works without any browser).
