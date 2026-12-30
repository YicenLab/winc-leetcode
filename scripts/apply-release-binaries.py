#!/usr/bin/env python3
"""Applies release.yml's binaries.json to plugins/leetcode/plugin.json and switches
all process permissions, main.command, discover commands, and contributed commands
to the verified cross-platform Winc manifest format (macos / linux / windows).

Usage:
    python3 scripts/apply-release-binaries.py path/to/binaries.json
    python3 scripts/apply-release-binaries.py path/to/binaries.json --manifest plugins/leetcode/plugin.json
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

REQUIRED_TARGETS = (
    "macos-arm64",
    "macos-x64",
    "linux-arm64",
    "linux-x64",
    "windows-arm64",
    "windows-x64",
)
UNIX_BIN = "${plugin:dir}/.winc-bin/winc-leetcode"
WIN_BIN = "${plugin:dir}/.winc-bin/winc-leetcode.exe"


def load_binaries(path: Path) -> dict:
    raw = json.loads(path.read_text(encoding="utf-8"))
    binaries = raw["binaries"] if isinstance(raw, dict) and "binaries" in raw else raw
    if not isinstance(binaries, dict):
        raise ValueError("binaries.json must contain a JSON object")

    ordered = {}
    for target in REQUIRED_TARGETS:
        entry = binaries.get(target)
        if not isinstance(entry, dict):
            raise ValueError(f"Missing required target in binaries.json: {target}")
        url = entry.get("url")
        sha256 = entry.get("sha256")
        size = entry.get("size")
        if not isinstance(url, str) or not url.startswith("https://"):
            raise ValueError(f"Invalid url for {target}: {url!r}")
        if not isinstance(sha256, str) or len(sha256) != 64:
            raise ValueError(f"Invalid sha256 for {target}: {sha256!r}")
        if not isinstance(size, int) or size <= 0:
            raise ValueError(f"Invalid size for {target}: {size!r}")
        ordered[target] = {"url": url, "sha256": sha256, "size": size}
    return ordered


def is_plugin_binary_ref(cmd: object) -> bool:
    if isinstance(cmd, str):
        return ".winc-bin/winc-leetcode" in cmd
    if isinstance(cmd, dict):
        return any(isinstance(v, str) and ".winc-bin/winc-leetcode" in v for v in cmd.values())
    return False


def apply_cross_platform_manifest(manifest: dict, binaries: dict) -> dict:
    # Winc cross-platform native plugins declare platforms inside `main`
    manifest.pop("platforms", None)

    # Permissions must authorize both Unix and Windows binary paths
    non_bin_perms = [
        p
        for p in manifest.get("permissions", [])
        if not (isinstance(p, dict) and p.get("kind") == "process" and is_plugin_binary_ref(p.get("command")))
    ]
    manifest["permissions"] = [
        {"kind": "process", "command": UNIX_BIN},
        {"kind": "process", "command": WIN_BIN},
        *non_bin_perms,
    ]

    # Main entry: 3-OS command map + platforms + 6-target release binaries
    main = manifest.setdefault("main", {})
    main["command"] = {
        "macos": UNIX_BIN,
        "linux": UNIX_BIN,
        "windows": WIN_BIN,
    }
    main["platforms"] = ["macos", "linux", "windows"]
    main["binaries"] = binaries

    # Contributed settings (`discover.command`) and commands referencing the plugin binary
    contributes = manifest.get("contributes", {})
    xplat_cmd_map = {"default": UNIX_BIN, "windows": WIN_BIN}

    for setting in contributes.get("settings", []):
        discover = setting.get("discover")
        if isinstance(discover, dict):
            cmd_obj = discover.get("command")
            if isinstance(cmd_obj, dict) and is_plugin_binary_ref(cmd_obj.get("command")):
                cmd_obj["command"] = dict(xplat_cmd_map)

    for cmd in contributes.get("commands", []):
        if isinstance(cmd, dict) and is_plugin_binary_ref(cmd.get("command")):
            cmd["command"] = dict(xplat_cmd_map)

    return manifest


def main() -> int:
    parser = argparse.ArgumentParser(description="Apply release binaries.json to plugin.json")
    parser.add_argument("binaries_json", type=Path, help="Path to binaries.json from GitHub Release")
    parser.add_argument(
        "--manifest",
        type=Path,
        default=Path("plugins/leetcode/plugin.json"),
        help="Path to plugin.json (default: plugins/leetcode/plugin.json)",
    )
    args = parser.parse_args()

    binaries = load_binaries(args.binaries_json)
    manifest = json.loads(args.manifest.read_text(encoding="utf-8"))
    apply_cross_platform_manifest(manifest, binaries)
    with args.manifest.open("w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n")
    print(f"Updated {args.manifest} with 6-target cross-platform main.binaries.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
