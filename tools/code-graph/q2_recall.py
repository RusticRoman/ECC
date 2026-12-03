# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Compute the Q2 dead set from ecc-graph output; rule in docs/code-graph/pilot-runner.md."""

import argparse
import json
import re
import shutil
import subprocess
import sys
from pathlib import Path

SEEDS = ["wb_views::agg::on", "wb_views::Source", "wb_views::source"]
ON = re.compile(r"(?<![\w:.])(?:crate::)?(?:agg::)?on\(\)")
RAW = re.compile(r'b?r(#*)"')
CHAR = re.compile(r"'(?:\\(?:u\{[0-9a-fA-F]+\}|x[0-9a-fA-F]{2}|.)|[^\\'\n])'")
RETURN_LAST = re.compile(r"(?:^|[;{}])\s*return\b[^;]*;?\s*$")
OPEN, CLOSE = "([{", ")]}"


class Graph:
    def __init__(self, repo, binary):
        self.repo, self.binary = repo, binary
        self.queries = 0
        self.unresolved = []
        self.cache = {}

    def run(self, *args):
        if args in self.cache:
            return self.cache[args]
        self.queries += 1
        p = subprocess.run(
            [self.binary, "--json", *args],
            cwd=self.repo,
            capture_output=True,
            text=True,
        )
        try:
            obj = json.loads(p.stdout) if p.returncode == 0 else None
        except ValueError:
            obj = None
        if obj is None:
            self.unresolved.append(" ".join(args))
        elif obj.get("status"):
            sys.exit(f"ecc-graph status {obj['status']}; run ecc-graph index first")
        self.cache[args] = obj
        return obj

    def hits(self, *args):
        obj = self.run(*args)
        return None if obj is None else obj["hits"]


def mask(src):
    """Blank comments and literal contents so braces and keywords in them are not code."""
    out = list(src)
    n = len(src)

    def blank(a, b, fill):
        for k in range(a, b):
            if out[k] != "\n":
                out[k] = fill

    i = 0
    while i < n:
        c = src[i]
        word_start = i == 0 or not (src[i - 1].isalnum() or src[i - 1] == "_")
        raw = RAW.match(src, i) if word_start else None
        if src.startswith("//", i):
            j = src.find("\n", i)
            j = n if j < 0 else j
            blank(i, j, " ")
            i = j
        elif src.startswith("/*", i):
            depth, j = 1, i + 2
            while j < n and depth:
                if src.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif src.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            blank(i, j, " ")
            i = j
        elif raw:
            close = '"' + raw.group(1)
            end = src.find(close, raw.end())
            end = n if end < 0 else end
            blank(raw.end(), end, "_")
            i = end + len(close)
        elif c == '"':
            j = i + 1
            while j < n and src[j] != '"':
                j += 2 if src[j] == "\\" else 1
            blank(i + 1, j, "_")
            i = j + 1
        elif c == "'" and (m := CHAR.match(src, i)):
            blank(i + 1, m.end() - 1, "_")
            i = m.end()
        else:
            i += 1
    return "".join(out)


class Source:
    def __init__(self, text):
        self.text = mask(text)
        self.starts = [0] + [m.end() for m in re.finditer("\n", self.text)]
        self.pair = {}
        stack = []
        for i, c in enumerate(self.text):
            if c == "{":
                stack.append(i)
            elif c == "}" and stack:
                self.pair[stack.pop()] = i
        self.old = bytearray(len(self.text))

    def line_span(self, line):
        a = self.starts[line - 1]
        b = self.starts[line] if line < len(self.starts) else len(self.text)
        return a, b

    def enclosing(self, pos):
        best = None
        for a, b in self.pair.items():
            if a < pos < b and (best is None or a > best[0]):
                best = (a, b)
        return best

    def block_after(self, pos):
        """Offset of the first `{` at bracket depth 0 from pos."""
        depth = 0
        for i in range(pos, len(self.text)):
            c = self.text[i]
            if c == "{" and depth == 0:
                return i
            if c in OPEN:
                depth += 1
            elif c in CLOSE:
                depth -= 1
        return None

    def keyword_before(self, pos):
        depth = 0
        for i in range(pos - 1, -1, -1):
            c = self.text[i]
            if c in CLOSE:
                depth += 1
            elif c in OPEN:
                depth -= 1
                if c == "{" and depth < 0:
                    return None
            elif c == ";" and depth <= 0:
                return None
            if depth <= 0:
                for kw in ("if", "match"):
                    a = i - len(kw) + 1
                    if (
                        a >= 0
                        and self.text[a : i + 1] == kw
                        and not (
                            a > 0
                            and (self.text[a - 1].isalnum() or self.text[a - 1] == "_")
                        )
                        and not (self.text[i + 1].isalnum() or self.text[i + 1] == "_")
                    ):
                        return kw, a
        return None

    def if_end(self, kw):
        """End offset (exclusive) of the if chain whose `if` keyword starts at kw."""
        then = self.block_after(kw + 2)
        end = self.pair[then] + 1
        rest = self.text[end:]
        m = re.match(r"\s*else\b\s*", rest)
        if not m:
            return end
        nxt = end + m.end()
        if self.text.startswith("if", nxt):
            return self.if_end(nxt)
        return self.pair[nxt] + 1

    def mark(self, a, b):
        for k in range(a, b):
            self.old[k] = 1

    def branch(self, line):
        """Mark code that cannot run once on() is always true; return columns of on() calls left unclassified."""
        a, b = self.line_span(line)
        unclassified = []
        for m in ON.finditer(self.text, a, b):
            found = self.keyword_before(m.start())
            body = found and self.block_after(found[1] + len(found[0]))
            value = None
            if body and found[1] < m.start() < body:
                value = truth(ON.sub("T", self.text[found[1] + len(found[0]) : body]))
            if value is None:
                unclassified.append(m.start() - a + 1)
                continue
            kw, at = found
            close = self.pair[body]
            if kw == "match":
                self.match_arm(body, close, "false" if value else "true")
                continue
            if not value:
                self.mark(body + 1, close)
                continue
            end = self.if_end(at)
            if end > close + 1:
                self.mark(close + 1, end)
            elif RETURN_LAST.search(self.text[body + 1 : close]):
                outer = self.enclosing(at)
                if outer:
                    self.mark(end, outer[1])
        return unclassified

    def match_arm(self, body, close, pattern):
        arm = re.compile(rf"(?<![\w]){pattern}\s*=>\s*")
        depth, i = 0, body + 1
        while i < close:
            c = self.text[i]
            depth += (c in OPEN) - (c in CLOSE)
            m = arm.match(self.text, i) if depth == 0 else None
            if not m:
                i += 1
                continue
            j = m.end()
            if self.text[j] == "{":
                j = self.pair[j] + 1
            else:
                d = 0
                while j < close and not (self.text[j] == "," and d == 0):
                    d += (self.text[j] in OPEN) - (self.text[j] in CLOSE)
                    j += 1
            if comma := re.match(r"\s*,", self.text[j:close]):
                j += comma.end()
            self.mark(i, j)
            i = j

    def old_lines(self):
        lines = set()
        for n in range(1, len(self.starts) + 1):
            a, b = self.line_span(n)
            code = [k for k in range(a, b) if not self.text[k].isspace()]
            if code and all(self.old[k] for k in code):
                lines.add(n)
        return lines


def split_top(cond, op):
    parts, depth, start, i = [], 0, 0, 0
    while i < len(cond):
        c = cond[i]
        if c in OPEN:
            depth += 1
        elif c in CLOSE:
            depth -= 1
        elif depth == 0 and cond.startswith(op, i):
            parts.append(cond[start:i])
            start = i + len(op)
            i = start
            continue
        i += 1
    parts.append(cond[start:])
    return [strip_parens(p) for p in parts]


def strip_parens(s):
    s = s.strip()
    while s.startswith("(") and s.endswith(")"):
        depth = 0
        for i, c in enumerate(s):
            depth += (c in OPEN) - (c in CLOSE)
            if depth == 0:
                break
        if i != len(s) - 1:
            break
        s = s[1:-1].strip()
    return s


def truth(cond):
    """Value of a condition with on() written as T, when it no longer depends on the rest."""
    if "T" in split_top(cond, "||"):
        return True
    if "!T" in split_top(cond, "&&"):
        return False
    return None


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument(
        "--repo", type=Path, default=Path.home() / "source/products/workboard-pilot"
    )
    ap.add_argument("--out", type=Path, required=True)
    args = ap.parse_args()
    binary = shutil.which("ecc-graph") or str(
        Path.home() / ".local/share/ecc-plugin/bin/ecc-graph"
    )
    g = Graph(args.repo, binary)

    sources = {}
    hosts = {}
    seen = set()
    unclassified = 0
    for h in g.hits("callers", SEEDS[0]) or []:
        if h["is_test"]:
            continue
        hosts.setdefault(h["enclosing"], f"{h['path']}:{h['line']}")
        if (h["path"], h["line"]) in seen:
            continue
        seen.add((h["path"], h["line"]))
        src = sources.get(h["path"])
        if src is None:
            src = sources[h["path"]] = Source((args.repo / h["path"]).read_text())
        for col in src.branch(h["line"]):
            unclassified += 1
            print(
                f"warning: unclassified on() {h['path']}:{h['line']}:{col}",
                file=sys.stderr,
            )
    old = {p: s.old_lines() for p, s in sources.items()}

    def on_old_path(h):
        return h["line"] in old.get(h["path"], ())

    dead = set(SEEDS)
    candidates = set()
    for seed in SEEDS:
        for h in g.hits("callers", seed) or []:
            if h["is_test"] or h["enclosing"] is None:
                continue
            if h["enclosing"].startswith(seed + "::"):
                dead.add(h["enclosing"])
            else:
                candidates.add(h["enclosing"])
    for symbol in hosts.values():
        for h in g.hits("callees", symbol) or []:
            if on_old_path(h):
                candidates.add(h["enclosing"])

    expanded = set()
    changed = True
    while changed:
        changed = False
        for item in sorted(dead - expanded):
            expanded.add(item)
            candidates.update(h["enclosing"] for h in g.hits("callees", item) or [])
        for c in sorted(candidates - dead):
            live = [h for h in g.hits("callers", c) or [] if not h["is_test"]]
            if live and all(on_old_path(h) or h["enclosing"] in dead for h in live):
                dead.add(c)
                changed = True
        changed = changed or bool(dead - expanded)

    defs = 0
    with args.out.open("w") as fh:
        for item in sorted(dead):
            obj = g.run("defs", item)
            if obj is not None:
                fh.write(json.dumps(obj) + "\n")
                defs += 1
    for item in sorted(dead):
        print(f"dead {item}")
    for q in g.unresolved:
        print(f"unresolved {q}", file=sys.stderr)
    print(
        f"old_path_lines={sum(map(len, old.values()))} hosts={len(hosts)} "
        f"candidates={len(candidates)} dead_items={len(dead)} defs_written={defs} "
        f"queries={g.queries} unresolved={len(g.unresolved)} unclassified={unclassified}"
    )


if __name__ == "__main__":
    main()
