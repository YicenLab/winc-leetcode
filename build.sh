#!/usr/bin/env bash
set -euo pipefail

PROJECT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PLUGIN_DIR="$PROJECT_DIR/plugins/leetcode"
cd "$PROJECT_DIR"

UPDATE_MANIFEST=false
for arg in "$@"; do
  if [ "$arg" = "--update-manifest" ]; then
    UPDATE_MANIFEST=true
  fi
done

if ! command -v cargo >/dev/null 2>&1; then
  if [ -x "$HOME/.cargo/bin/cargo" ]; then
    export PATH="$HOME/.cargo/bin:$PATH"
  else
    echo "cargo not found. Please install Rust via https://rustup.rs" >&2
    exit 1
  fi
fi

echo "[1/4] Running unit tests..."
cargo test

echo "[2/4] Building release binary..."
cargo build --release

echo "[3/4] Deploying binary to plugins/leetcode/.winc-bin/winc-leetcode..."
mkdir -p "$PLUGIN_DIR/.winc-bin"
pkill -x winc-leetcode >/dev/null 2>&1 || true
sleep 0.2
TARGET_DIR="${CARGO_TARGET_DIR:-$PROJECT_DIR/target}"
cp -f "$TARGET_DIR/release/winc-leetcode" "$PLUGIN_DIR/.winc-bin/winc-leetcode"
chmod +x "$PLUGIN_DIR/.winc-bin/winc-leetcode"

if [ "$UPDATE_MANIFEST" = true ]; then
  OS_NAME="$(uname -s)"
  case "$OS_NAME" in
    Darwin) PLATFORM="macos" ;;
    Linux)  PLATFORM="linux" ;;
    *)      echo "Unsupported Unix platform: $OS_NAME" >&2; exit 1 ;;
  esac
  python3 - "$PLUGIN_DIR/plugin.json" "$PLATFORM" <<'PY'
import json, sys
path, plat = sys.argv[1], sys.argv[2]
unix_bin = "${plugin:dir}/.winc-bin/winc-leetcode"
data = json.loads(open(path, "r", encoding="utf-8").read())
data["platforms"] = [plat]
data["permissions"] = [
    {"kind": "process", "command": unix_bin}
    if isinstance(p, dict) and p.get("kind") == "process" and ".winc-bin/winc-leetcode" in str(p.get("command", ""))
    else p
    for p in data.get("permissions", [])
]
# Deduplicate process permissions if both unix & windows were previously present
seen, dedup = set(), []
for p in data["permissions"]:
    k = json.dumps(p, sort_keys=True)
    if k not in seen:
        seen.add(k)
        dedup.append(p)
data["permissions"] = dedup
main = data.setdefault("main", {})
main["command"] = unix_bin
main.pop("platforms", None)
main.pop("binaries", None)
for s in data.get("contributes", {}).get("settings", []):
    cmd = (s.get("discover") or {}).get("command")
    if isinstance(cmd, dict) and ".winc-bin/winc-leetcode" in str(cmd.get("command", "")):
        cmd["command"] = unix_bin
for c in data.get("contributes", {}).get("commands", []):
    if isinstance(c, dict) and ".winc-bin/winc-leetcode" in str(c.get("command", "")):
        c["command"] = unix_bin
with open(path, "w", encoding="utf-8") as f:
    json.dump(data, f, indent=2, ensure_ascii=False)
    f.write("\n")
print(f"Updated {path} for local platform={plat}")
PY
fi

if command -v winc >/dev/null 2>&1; then
  echo "[4/4] Validating plugin with Winc CLI..."
  winc plugin check "$PLUGIN_DIR"
else
  echo "[4/4] Skipped winc plugin check (winc CLI not found in PATH)"
fi

echo "Build complete: $PLUGIN_DIR/.winc-bin/winc-leetcode"
