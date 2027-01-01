# Winc LeetCode 力扣刷题插件 (`yicenlab.leetcode`)

[English](./README.md) | 简体中文

**非官方** Winc 力扣插件：将 VS Code 经典的 `vscode-leetcode` 刷题工作流原生移植到 **Winc** 编辑器（`>= 0.4.0`），基于纯 Rust 编写的跨平台 **Code Plugin**，支持 **Windows / macOS / Linux**，零运行时依赖（无需 Node.js、Python 或 `leetcode-cli`）。

## 核心特性

- **双站与双语界面**：原生支持 **力扣中国站 (`leetcode.cn`)** 与 **国际站 (`leetcode.com`)** 一键切换，并提供「界面语言」（`auto` 按站点自动 / 始终简体中文 / 始终 English）设置，覆盖全部面板、弹窗、报错提示与浏览器登录页。
- **专注无打扰的三栏刷题界面**：
  - **左侧「力扣题库」侧边栏** (`sidebar`)：在左侧视图切换栏点击力扣图标打开。包含每日一题、**随机一题**（支持按未做题 / 简单 / 中等 / 困难抽题）、**题单**（官方推荐、我的题单、本地题单；支持添加官方免费题单、导入分享链接和新建自定义题单）、全部题目（按 100 题有序分桶 + 特殊题库）、按难度 / 按标签 / 按刷题进度 / 收藏与最近浏览，支持本地实时过滤与远程搜索；点击题目时若本地已有题解文件会自动在编辑器打开（纯只读查找，不新建文件）。
  - **中间代码编辑器**：纯净代码编辑，自动识别 `@lc` 文件头，右键菜单与快捷键支持查看题面、运行测试与提交判题。
  - **右侧「力扣题面」面板** (`panel`)：在 Winc `0.4.408+` 中点击题目、随机抽题或触发右键菜单/快捷键时自动展开，也可点击底栏右侧的力扣图标随时开关（Winc `0.4.0` 请手动点击底栏图标展开）。吸顶主标签与题解工具栏，原生渲染题面 Markdown 与配图，支持语言切换、**社区题解**（关键词搜索、排序/语言筛选、安全分页「加载更多」、多语言代码块 Tab 切换、动图原地轮播、一键复制链接）、自定义测试用例、判题结果详情表格（WA/TLE 错例支持一键「设为测试」，判题期间切题提供顶部跨题结果提醒）与提示。
- **100% 兼容 `vscode-leetcode` 文件格式**：
  - 完整保留 `@lc app=... id=... lang=...` 与 `@lc code=start` / `@lc code=end` 标记；仅提交标记块内代码，块外可自由写本地辅助声明或调试代码。
  - 默认采用与 `vscode-leetcode` 一致的命名规则（中国站 `1.两数之和.cpp`，国际站 `1.two-sum.cpp`），支持在设置中切换 `id-slug`、`id-camel`、`slug`。
  - 支持「子目录分组规则」（`fileFolderMode`）：平铺根目录、按每 100 题分目录（`0001-0100/`、`special/`）、按难度分目录（`easy/`、`medium/`、`hard/`）或按语言分目录（`cpp/`、`python3/` 等）。
  - 点击「开始答题」时自动跨命名规则与子目录递归查找已有题解，不挪动历史文件、绝不重复创建。
- **多语言 LSP 自动适配（绝不覆盖用户已有配置）**：
  - 将插件生成的可重建辅助文件统一收拢到 `.winc-lc/lsp/<lang>/`（并预留 `.winc-lc/data/` 供后续用户数据复用），刷题根目录保持整洁：
    - **C / C++**：纯相对路径 `.clangd`（`CompilationDatabase: .winc-lc/lsp/cpp`、`Index: Background: Skip`）、`prelude.hpp`（带 `IWYU pragma` 导出标记）、`<bits/stdc++.h>` 兼容垫片，以及自动提取本题 `class Node` 与 `isBadVersion`/`guess` 等交互 API 声明。
    - **Python**：自动生成 `pyrightconfig.json`（兼容 `basedpyright` / `pyright`）、`ruff.toml` 与 `.winc-lc/lsp/python/_leetcode_prelude.py`。
    - **TypeScript / JavaScript**：自动生成 `tsconfig.json`、`.winc-lc/lsp/ts/leetcode.d.ts`，并在 `@lc code=start` 上方注入 `export {};` 隔离文件作用域。
    - **Rust**：自动维护 `rust-project.json`（自动探测 `sysroot`、每题独立 crate、支持子目录，目录已有 `Cargo.toml` 时自动跳过），补齐 `Solution` 与 `ListNode::new` / `TreeNode::new`。
    - **Go / Dart / Java / C# / Kotlin / Swift / PHP / Scala / Ruby**：按语言生成对应配置或在 `@lc code=start` 上方注入非提交标准导入与节点类。

**导入分享题单**：在「管理题单 → 按链接 / Slug 添加」中粘贴当前站点的 `https://leetcode.cn/problem-list/<slug>/` 或 `https://leetcode.com/problem-list/<slug>/` 链接。仅查询题目，不会修改力扣账号；需要登录的题单请先登录对应站点。按原顺序读取题单名称及题目，链接跨重启保留。空题单、无权限或查询不完整时不会添加。

**我的题单（中国站）**：登录成功后，侧栏自动显示当前账号已收藏和创建的题单，展开时加载题目，可刷新题单目录。大题单按原顺序每 100 道题折叠分组。若力扣仅返回部分账号题单，侧栏将提示部分同步；其余可在官网查看或通过分享链接导入。同步只读，无需重复导入；如需创建、编辑或删除账号题单，请使用力扣官方网站。已同步的同一分享题单仅显示在「我的题单」中，本地保存的链接不会被删除；退出登录后仍可使用原本地条目。「管理题单」分别提供「删除本地题单」与「移除官方题单」，均不删除题解文件及账号收藏。

## 刷题目录结构

```text
~/.winc-leetcode/         # 默认刷题目录（可在设置中自定义 workspaceFolder）
├── .winc-lc/
│   ├── lsp/              # 纯机器生成的 LSP 辅助文件，按语言隔离（cpp/、python/、ts/），可随时删除重建
│   └── data/             # 预留的结构化用户数据目录，适合随刷题仓库 Git 同步
├── .clangd               # 纯相对路径配置（全库根目录唯一，天然覆盖所有子目录）
└── 0001-0100/            # 可选子目录分组（平铺 / 按每 100 题 / 按难度 / 按语言）
    └── 1.两数之和.cpp    # 你的题解文件
```

## 登录方式

浏览题库、查看题面/题解与生成模板代码**无需登录**；运行测试和提交判题前需登录对应站点：

- **方式一：浏览器一键登录（推荐）**
  - 点击左侧题库顶部「登录」（或菜单「力扣：登录账号」），选择 **浏览器一键登录**。
  - 插件自动拉起系统默认 Chromium 内核浏览器（也可在设置中指定浏览器路径）打开力扣官方登录页，登录成功后通过本地 CDP 自动捕获 `LEETCODE_SESSION` 与 `csrftoken`、保存到本地并关闭窗口；若目标浏览器因单实例转交或内核限制无法开启本地调试端口，会立即提示明确原因并支持一键改用「手动粘贴 Cookie」。
- **方式二：手动粘贴 Cookie**
  - 在登录菜单中选择「手动粘贴 Cookie」，或在插件设置中将登录方式切换为手动粘贴 Cookie（中国站与国际站 Cookie 按站点隔离保存，绝不跨站发送）。

## 默认快捷键

| 快捷键 | 功能 |
| :--- | :--- |
| `Ctrl+Alt+L` | 快速搜索题目并打开 |
| `Ctrl+Alt+D` | 打开今日每日一题 |
| `Ctrl+Alt+P` | 预览当前打开代码文件对应的力扣题面 |
| `Ctrl+Alt+T` | 运行测试样例（支持自定义测试用例） |
| `Ctrl+Alt+S` | 提交当前代码到力扣云端判题 |

## 数据与隐私说明

- **按需激活**：打开普通源码文件不会启动插件进程；仅在你打开插件页面或调用插件命令/快捷键后才启动并按需读取当前编辑器内容，初始化阶段不向任何工作区写入文件，也不发起网络请求。
- **读取的数据**：
  - 当前编辑器内容及你设置的刷题目录中的题解文件（用于识别 `@lc` 头部与防重复建文件）。
  - 仅在你主动触发「浏览器一键登录」时，读取系统默认浏览器配置（Windows 注册表、macOS LaunchServices、Linux `xdg-settings`/`xdg-mime`）以及独立登录窗口的 `LEETCODE_SESSION` 与 `csrftoken` Cookie。
- **本地保存的数据**：
  - 在系统应用配置目录（Windows 为 `%APPDATA%\winc-leetcode`、macOS 为 `~/Library/Application Support/winc-leetcode`、Linux 为 `~/.config/winc-leetcode`，Unix 下目录权限限制为 `0700`）保存：`sessions.json`（登录会话 Cookie，Unix 下限制为仅当前用户可读写 `0600`）、`catalog-cn.json` / `catalog-com.json`（题库缓存）、`preferences.json`（收藏、最近浏览、题单与自定义测试用例）及 `browser-auth-{cn,com}`（独立登录浏览器配置目录，Unix 下 `0700`）。退出登录时会同时清除 `sessions.json` 中的对应会话并删除该站点的 `browser-auth-*` 浏览器配置目录。
  - 在刷题目录中保存（默认 `~/.winc-leetcode`，已按目录名或 `.winc-lc/` 明确识别的刷题工作区，或在 Winc 全局/项目设置中自定义的 `workspaceFolder`；在普通项目窗口首次点击「开始答题」时——即使根目录存在单个 `@lc` 文件——也必须先征得你确认后才写入 `.winc-lc/` 或 LSP 配置，不污染普通业务项目且支持多刷题仓库独立共存）：题解代码文件、`.winc-lc/{lsp/, data/}` 及各语言 LSP 配置文件（仅开启「自动适配语言服务器」时生成；不会写入其他外部项目，且遇到 `pyproject.toml`、`CMakeLists.txt`、`Cargo.toml`、`package.json`、`pom.xml`/`build.gradle` 或非托管 `go.mod` 时自动跳过）。
- **发送到外部服务的数据**：
  - 所有账号、题库、题面、题解正文、运行测试与提交判题请求仅发往你选定的力扣站点（`https://leetcode.cn` 或 `https://leetcode.com`）。
  - 查看包含图片的题面或社区题解时，插件会通过 **HTTPS** 拉取配图用于原生展示；因社区题解作者可能引用外部图床图片，打开社区题解时可能会向对应的第三方图片宿主发起 HTTPS `GET` 请求。所有图片拉取均拦截私网/本机回环地址（含重定向），**不发送 Cookie**，且向非力扣域名请求时**不发送 `Referer` / `Origin`**。
  - **不包含任何第三方统计、遥测或中转服务器。**

## 权限与依赖说明

- **权限**：
  - `process`：启动插件自带的原生二进制程序（`winc-leetcode` / `winc-leetcode.exe`）。
  - `file (scope: all)`：默认刷题目录（`~/.winc-leetcode`）及用户自定义目录常位于当前打开的工作区之外，需要跨目录读写题解与配置。
- **运行依赖**：核心功能零外部依赖；浏览器一键登录需本机具备 Chromium 内核浏览器（Chrome / Edge / Brave / Chromium 等），若无也可直接使用手动粘贴 Cookie 登录。
