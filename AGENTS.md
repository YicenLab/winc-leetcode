# Development & Pre-Commit Guidelines

## Mandatory Cross-Platform Verification Before Commit

Before creating any Git commit, pushing changes, or tagging a release, verify the project on **at least both Windows and Ubuntu (Linux / WSL)** with zero warnings and all tests passing:

### 1. Windows
- `cargo clippy --all-targets -- -D warnings`
- `cargo test`
- `cargo build --release` (or run `.\build.ps1`)
- `winc plugin check plugins\leetcode` (`0 errors, 0 warnings`)

### 2. Ubuntu (Linux / WSL)
- `bash -n build.sh`
- `cargo clippy --all-targets -- -D warnings`
- `cargo test`
- `cargo build --release`
  - When building from WSL against a Windows-mounted repository (`/mnt/...`), set `CARGO_TARGET_DIR=/tmp/winc-leetcode-wsl-target` to keep builds fast on native Linux storage and avoid mixing Linux artifacts with Windows `target/` or `.winc-bin/`.

> **Note for external contributors:** If you don't have access to both Windows and Linux locally, opening a PR (or draft PR) to run the three-platform GitHub Actions CI (`ubuntu-latest`, `macos-latest`, `windows-latest`) is completely fine—maintainers will handle any remaining local `winc plugin check` / Windows verification before merge.

## Additional Checks
- Before every commit, audit code, comments, and docs: remove redundant/duplicated logic, unused helpers, or debug leftovers; update or trim outdated/verbose comments; and keep `README*`, `CHANGELOG.md`, and `locales/*.json` accurate and concise.
- Whenever modifying OS-conditional code (`#[cfg(...)]`), inspect all platform branches (`windows`, `macos`, `linux`) for `dead_code` and `clippy` lints.
- Never commit build binaries (`/target/`, `/bin/`, `**/.winc-bin/`), personal local paths, or user credentials.
