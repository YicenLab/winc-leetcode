# winc-leetcode

Cross-platform native Rust **LeetCode** plugin (`yicenlab.leetcode`) for the [Winc](https://github.com/DEEIX-AI/Winc) editor (`>= 0.4.0`).

- Plugin documentation: [English](./plugins/leetcode/README.md) · [简体中文](./plugins/leetcode/README.zh-CN.md)
- Changelog: [CHANGELOG.md](./plugins/leetcode/CHANGELOG.md)
- License: [MIT](./LICENSE)

## Repository Layout

```text
winc-leetcode/
├── .github/workflows/
│   ├── ci.yml                # Cross-platform clippy & test checks
│   └── release.yml           # 6-target native build (Win/macOS/Linux x64 & arm64) + Release ZIPs
├── plugins/
│   └── leetcode/             # Winc Registry v1 plugin directory
│       ├── plugin.json       # Plugin manifest (id: yicenlab.leetcode)
│       ├── README.md
│       ├── README.zh-CN.md
│       ├── CHANGELOG.md
│       ├── LICENSE
│       ├── icons/
│       └── locales/
├── scripts/
│   └── apply-release-binaries.py # Applies Release binaries.json & cross-platform commands to plugin.json
├── src/                      # Rust plugin backend (JSON-RPC 2.0 over stdio)
├── Cargo.toml
├── build.ps1                 # Local build & deploy script (Windows)
└── build.sh                  # Local build & deploy script (macOS / Linux)
```

## Local Development

**Windows (PowerShell):**

```powershell
.\build.ps1
.\plugins\leetcode\.winc-bin\winc-leetcode.exe --self-test
```

**macOS / Linux (Bash):**

```bash
chmod +x ./build.sh
./build.sh --update-manifest
./plugins/leetcode/.winc-bin/winc-leetcode --self-test
```

Then load `plugins/leetcode` in Winc via **Settings → Plugins → Add Plugin → Load Development Plugin**.

## Cross-Platform Release & Winc Registry Submission

1. Push a release tag (e.g. `git tag v0.1.0 && git push origin v0.1.0`).
2. GitHub Actions ([release.yml](./.github/workflows/release.yml)) compiles all 6 targets (`macos-arm64`, `macos-x64`, `linux-x64`, `linux-arm64`, `windows-x64`, `windows-arm64`), publishes the ZIP archives to the GitHub Release, and generates the ready-to-paste `main.binaries` block in the job summary (and `binaries.json`).
3. Apply the generated `binaries.json` (which updates `plugins/leetcode/plugin.json` with `main.platforms`, cross-platform `command` entries, dual `permissions`, and all 6 `main.binaries` entries), validate, and commit to `main`:
   ```bash
   gh release download v0.1.0 -p binaries.json --clobber
   python3 scripts/apply-release-binaries.py binaries.json
   winc plugin check plugins/leetcode
   ```
4. Submit `plugins/yicenlab.leetcode.toml` to [DEEIX-AI/winc-registry](https://github.com/DEEIX-AI/winc-registry) referencing the release commit SHA and GitHub Actions run URL.
