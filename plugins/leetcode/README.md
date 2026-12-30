# LeetCode for Winc (`yicenlab.leetcode`)

English | [简体中文](./README.zh-CN.md)

A cross-platform native Rust **Code Plugin** bringing the classic `vscode-leetcode` workflow to the **Winc** editor (`>= 0.4.0`) on **Windows**, **macOS**, and **Linux** — with zero external runtime dependencies (no Node.js, Python, or `leetcode-cli` required).

## Features

- **Dual-Site & Bilingual UI**: Switch seamlessly between **LeetCode China (`leetcode.cn`)** and **LeetCode Global (`leetcode.com`)**, with configurable **UI Language** (`auto` by site, always `zh-CN`, or always `en-US`) covering all panels, prompts, error messages, and browser login feedback.
- **Focused 3-Pane Workflow**:
  - **Left Problem Explorer (`sidebar`)**: Switch via the LeetCode icon in Winc's sidebar view switcher. Includes Daily Challenge, Study Plans (Hot 100, Top Interview 150, add/remove official free plans by picker/URL/slug or custom lists), All Problems (ordered 100-problem buckets + special series), Difficulty, Topic Tags, Progress Status, Favorites & Recent, and live local/remote search.
  - **Center Code Editor**: Distraction-free editing with `@lc` header detection, context menu actions (`Preview`, `Run Test`, `Submit`), and keyboard shortcuts.
  - **Right Problem & Judge Panel (`panel`)**: Toggle via the LeetCode icon on the right end of the status bar (auto-opening on problem click and context-menu actions is expected in Winc `0.4.1+`; on earlier versions, click the status bar icon manually to open it). Native Markdown + inline image rendering, language selector, **Community Solutions** (keyword search, sort/language filters, bounded pagination, full article view, 1-click link copy), custom testcases, judge result tables, and hints.
- **100% `vscode-leetcode` Compatible**:
  - Uses standard `@lc app=... id=... lang=...` and `@lc code=start` / `@lc code=end` markers; only code inside the markers is submitted.
  - Defaults to `vscode-leetcode`-style naming (`1.两数之和.cpp` on CN / `1.two-sum.cpp` on Global), configurable to `id-slug`, `id-camel`, or `slug`.
  - Optional subfolder grouping (`fileFolderMode`): flat root (`none`), every 100 problems (`0001-0100/`, `special/`), by difficulty (`easy/`, `medium/`, `hard/`), or by language (`cpp/`, `python3/`, ...).
  - Recursively locates existing solution files across naming styles and subfolders so clicking **Start Coding** never creates duplicates or moves existing files.
- **Multi-Language Auto LSP Setup (Non-Invasive)**:
  - Automatically configures LSP/linter helpers without overwriting user-customized configs; all in-file preambles stay above `@lc code=start` and are never submitted.
  - Consolidates regenerable helpers under `.winc-leetcode/lsp/<lang>/` (alongside `.winc-leetcode/data/` reserved for portable user data):
    - **C / C++**: Relative-path `.clangd` (`CompilationDatabase: .winc-leetcode/lsp/cpp`, `Index: Background: Skip`), `prelude.hpp` (with `IWYU pragma` exports), `<bits/stdc++.h>` shim, and per-problem `class Node` / interactive API stubs.
    - **Python**: `pyrightconfig.json` (`basedpyright` & `pyright`), `ruff.toml`, and `.winc-leetcode/lsp/python/_leetcode_prelude.py`.
    - **TypeScript / JavaScript**: `tsconfig.json`, `.winc-leetcode/lsp/ts/leetcode.d.ts`, and `export {};` scope isolation.
    - **Rust**: Managed `rust-project.json` indexing standalone `*.rs` files as isolated crates with auto-discovered `sysroot` (skipped when `Cargo.toml` exists).
    - **Go / Dart / Java / C# / Kotlin / Swift / PHP / Scala / Ruby**: Language-appropriate workspace configs and non-submitted preambles.

## Workspace Layout

```text
<solutions-folder>/
├── .winc-leetcode/
│   ├── lsp/              # Regenerable LSP helper files grouped by language (cpp/, python/, ts/)
│   └── data/             # Reserved for portable user data
├── .clangd               # Pure relative paths (generated once at root, covers all subfolders)
└── 0001-0100/            # Optional subfolder grouping (none / bucket100 / difficulty / language)
    └── 1.two-sum.cpp     # Your solution files
```

## Sign In

Browsing problems, viewing descriptions/solutions, and generating code templates require no login. To run tests or submit solutions:

1. **Browser Auto-Login (Recommended)**: Launches your system default Chromium-based browser (or a custom Chromium path set in settings) to the official LeetCode login page, captures `LEETCODE_SESSION` and `csrftoken` via local Chrome DevTools Protocol (CDP), saves the session locally, and closes the login window.
2. **Manual Cookie Paste**: Choose **Manual Cookie Paste** in the sign-in menu or switch Login Method in plugin settings.

## Default Keybindings

| Shortcut | Action |
| :--- | :--- |
| `Ctrl+Alt+L` | Quick search and open a problem |
| `Ctrl+Alt+D` | Open Today's Daily Challenge |
| `Ctrl+Alt+P` | Preview the problem for the active editor file |
| `Ctrl+Alt+T` | Run test cases |
| `Ctrl+Alt+S` | Submit solution to LeetCode |

## Data & Privacy

- **Data read**:
  - The active editor buffer and solution files inside your configured solutions folder (to detect `@lc` headers and avoid duplicate files).
  - System default browser registration (OS registry on Windows, LaunchServices on macOS, `xdg-settings`/`xdg-mime` on Linux) when you explicitly trigger **Browser Auto-Login**.
  - `LEETCODE_SESSION` and `csrftoken` cookies from the dedicated local login browser profile during **Browser Auto-Login**.
- **Data saved locally**:
  - Under the OS application config directory (`%APPDATA%\winc-leetcode` on Windows, `~/Library/Application Support/winc-leetcode` on macOS, `~/.config/winc-leetcode` on Linux): `sessions.json` (your LeetCode session cookies), `catalog-cn.json` / `catalog-com.json` (cached problem catalog), and `preferences.json` (favorites, recent problems, saved study plans, custom testcases).
  - Under your configured solutions folder: generated solution files, `.winc-leetcode/{lsp/, data/}`, and non-invasive LSP configuration files (only when **Auto-Configure LSP** is enabled).
- **Data sent to external services**:
  - Network requests are sent **only** to the LeetCode site you selected (`https://leetcode.cn` or `https://leetcode.com`) to fetch problem catalogs, descriptions, embedded problem images, community solutions, and to run/submit your code.
  - No third-party analytics, telemetry, or external proxy servers are used.

## Permissions & Dependencies

- **Permissions**:
  - `process`: Starts the plugin's bundled native binary (`winc-leetcode` / `winc-leetcode.exe`).
  - `file (scope: all)`: Required because users commonly configure a solutions directory outside the currently open workspace folder (e.g., `~/.leetcode`).
- **Runtime Dependencies**: None for core functionality. Optional Chromium-based browser for 1-click browser login (manual Cookie paste works without any browser).
