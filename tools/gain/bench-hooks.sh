#!/bin/sh
set -eu
root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
cd "$root"
old_ref="${BENCH_OLD_REF:-edb6096d^}"
old_dir="${BENCH_OLD_DIR:-$HOME/work-archive/ECC/node-hooks}"
logs="${BENCH_LOGS:-$HOME/work-archive/ECC/ecc-gain/bench}"
runs="${BENCH_RUNS:-50}"
mkdir -p "$logs"

if [ ! -d "$old_dir" ]; then
  git worktree add --detach "$old_dir" "$old_ref"
fi
cargo build --release -p ecc-hook

uv run --no-project python - "$root" "$old_dir" "$old_ref" "$logs" "$runs" <<'EOF'
import json
import os
import re
import shutil
import socket
import statistics
import subprocess
import sys
import tempfile
import time
from datetime import date
from pathlib import Path

root, old_dir, old_ref, logs, runs = sys.argv[1:]
root, old_dir, logs, runs = Path(root), Path(old_dir), Path(logs), int(runs)

RENAMED = {
    "scripts/hooks/pre-bash-dispatcher.js": "pre:bash:dispatcher",
    "scripts/hooks/session-start-bootstrap.js": "session:start",
    "scripts/hooks/posttooluse-dispatcher.js sync": "post:dispatcher:sync",
    "scripts/hooks/posttooluse-dispatcher.js async": "post:dispatcher:async",
    "pre:observe": "pre:observe:continuous-learning",
}
SKIP = {
    "stop:desktop-notify": "posts a macOS notification on every run whatever the stdin says; "
                           "not looped to avoid outside side effects",
}


def entries(doc):
    return [(ev, m.get("matcher"), h["command"])
            for ev, ms in doc["hooks"].items() for m in ms for h in m["hooks"]]


def old_label(cmd):
    tail = cmd[cmd.rfind('"') + 1:].split()
    if tail[:2] == ["node", "scripts/hooks/run-with-flags.js"]:
        return tail[2], f"run-with-flags {tail[2]} {tail[3]}"
    if tail and tail[0] == "node":
        return tail[1], tail[1]
    if "posttooluse-dispatcher.js" in cmd:
        key = f"scripts/hooks/posttooluse-dispatcher.js {tail[0]}"
        return key, key
    if "lifecycle-hook-bootstrap.js" in cmd:
        return tail[0], f"lifecycle-bootstrap {tail[0]} {tail[1]}"
    raise SystemExit(f"unrecognized old command tail {tail}")


old_doc = json.loads(subprocess.run(["git", "show", f"{old_ref}:hooks/hooks.json"],
                                    check=True, capture_output=True, text=True).stdout)
new_doc = json.loads((root / "hooks/hooks.json").read_text())
new_ids = {}
for ev, matcher, cmd in entries(new_doc):
    m = re.search(r'ecc-hook"? ([a-z][a-z0-9:-]+);', cmd)
    new_ids.setdefault((ev, matcher), []).append(m.group(1))
registry = set(re.findall(r'"([a-z][a-z-]*(?::[a-z0-9-]+)+)"',
                          (root / "crates/ecc-hook/src/registry.rs").read_text()))

table = []
for ev, matcher, cmd in entries(old_doc):
    key, label = old_label(cmd)
    hid = RENAMED.get(key, key)
    if hid not in registry or hid not in new_ids.get((ev, matcher), []):
        raise SystemExit(f"no registry id for old entry {ev} {matcher} {label}")
    table.append({"id": hid, "event": ev, "matcher": matcher,
                  "old": f"{ev} {matcher or '-'} {label}", "cmd": cmd})
if len({t["id"] for t in table}) != len(table):
    raise SystemExit("two old entries map to one id")


def stdin_for(event, hid, home, cwd):
    base = {"session_id": "gain-bench", "transcript_path": str(home / "transcript.jsonl"),
            "cwd": str(cwd), "hook_event_name": event}
    target = str(cwd / "src/notes.md")
    if event in ("PreToolUse", "PostToolUse", "PostToolUseFailure"):
        if "mcp" in hid:
            base.update(tool_name="mcp__bench__ping", tool_input={})
        elif "skill" in hid:
            base.update(tool_name="Skill", tool_input={"skill": "bench"})
        elif "powershell" in hid:
            base.update(tool_name="PowerShell", tool_input={"command": "Get-ChildItem"})
        elif hid in ("pre:bash:dispatcher", "pre:governance-capture", "pre:hookify-runtime",
                     "pre:observe:continuous-learning") or event == "PostToolUse":
            base.update(tool_name="Bash", tool_input={"command": "ls src"})
        elif hid == "pre:write:doc-file-warning":
            base.update(tool_name="Write", tool_input={"file_path": target, "content": "x\n"})
        else:
            base.update(tool_name="Edit", tool_input={"file_path": target,
                                                      "old_string": "x", "new_string": "y"})
        if event == "PostToolUse":
            base["tool_response"] = {"stdout": "notes.md\n", "stderr": "", "interrupted": False}
        if event == "PostToolUseFailure":
            base["error"] = "bench failure"
    elif event == "UserPromptSubmit":
        base["prompt"] = "list the files in src"
    elif event == "PreCompact":
        base.update(trigger="manual", custom_instructions="")
    elif event == "SessionStart":
        base["source"] = "startup"
    elif event == "Stop":
        base.update(stop_hook_active=False, last_assistant_message="Done.")
    elif event == "SessionEnd":
        base["reason"] = "exit"
    return json.dumps(base).encode()


PATH = ":".join([str(Path(shutil.which("node")).parent), "/opt/homebrew/bin",
                 "/usr/bin", "/bin", "/usr/sbin", "/sbin"])


def run_once(arm, t, keep):
    home = Path(tempfile.mkdtemp(prefix="gain-bench-"))
    cwd = home / "proj"
    (cwd / "src").mkdir(parents=True)
    (cwd / "src/notes.md").write_text("x\n")
    (home / "tmp").mkdir()
    plugin = old_dir if arm == "node" else root
    cmd = t["cmd"] if arm == "node" else f'"{root}/bin/ecc-hook" {t["id"]}'
    env = {"PATH": PATH, "HOME": str(home), "TMPDIR": str(home / "tmp"), "ECC_GAIN": "0",
           "ECC_SKIP_LLM_SUMMARY": "1", "CLAUDE_PLUGIN_ROOT": str(plugin), "LANG": "en_US.UTF-8"}
    data = stdin_for(t["event"], t["id"], home, cwd)
    out, err = home / "out.txt", home / "err.txt"
    with open(out, "wb") as fo, open(err, "wb") as fe:
        start = time.perf_counter_ns()
        rc = subprocess.run(["sh", "-c", cmd], input=data, stdout=fo, stderr=fe, cwd=cwd,
                            env=env, timeout=120).returncode
        us = (time.perf_counter_ns() - start) // 1000
    if keep:
        d = logs / "first-run" / t["id"].replace(":", "_")
        d.mkdir(parents=True, exist_ok=True)
        (d / f"{arm}.stdin.json").write_bytes(data)
        (d / f"{arm}.stdout.txt").write_bytes(out.read_bytes())
        (d / f"{arm}.stderr.txt").write_bytes(err.read_bytes())
        (d / f"{arm}.exit").write_text(f"{rc}\n")
    shutil.rmtree(home, ignore_errors=True)
    return us, rc


status = Path(os.environ.get("BENCH_STATUS", logs / "status.txt"))
result = {"host": socket.gethostname().split(".")[0], "date": date.today().isoformat(),
          "runs": runs, "old_ref": old_ref, "ids": {}}
raw = {}
for i, t in enumerate(table, 1):
    status.write_text(f"{i}/{len(table)} {t['id']}\n")
    if t["id"] in SKIP:
        result["ids"][t["id"]] = {"old": t["old"], "skipped": SKIP[t["id"]]}
        continue
    times = {"node": [], "rust": []}
    codes = {"node": set(), "rust": set()}
    for n in range(runs):
        for arm in ("node", "rust") if n % 2 == 0 else ("rust", "node"):
            us, rc = run_once(arm, t, n == 0)
            times[arm].append(us)
            codes[arm].add(rc)
    raw[t["id"]] = {"times": times, "exit_codes": {k: sorted(v) for k, v in codes.items()}}
    if codes["node"] != codes["rust"] or codes["rust"] != {0}:
        result["ids"][t["id"]] = {"old": t["old"], "skipped": f"exit codes differ: {raw[t['id']]['exit_codes']}"}
        continue
    result["ids"][t["id"]] = {"old": t["old"],
                              "node_us": int(statistics.median(times["node"])),
                              "rust_us": int(statistics.median(times["rust"]))}

(root / "docs/code-graph/gain-bench.json").write_text(json.dumps(result, indent=2) + "\n")
(logs / "raw.json").write_text(json.dumps(raw, indent=1) + "\n")
(logs / "mapping.json").write_text(json.dumps(
    [{k: t[k] for k in ("id", "event", "matcher", "old")} for t in table], indent=2) + "\n")
calib_path = root / "crates/ecc-graph/calibration.json"
calib = json.loads(calib_path.read_text())
calib["hooks"] = {i: v["node_us"] - v["rust_us"] for i, v in result["ids"].items()
                  if "node_us" in v}
calib_path.write_text(json.dumps(calib, separators=(",", ":")) + "\n")
status.write_text("done\n")
EOF

cp docs/code-graph/gain-bench.json "$logs/"
if [ -z "${BENCH_KEEP_OLD:-}" ]; then
  git worktree remove --force "$old_dir"
fi
