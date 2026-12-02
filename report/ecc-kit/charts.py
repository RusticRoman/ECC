import csv
import re

from chartstyle import BLUE, INK, REF, plt


def tok(s):
    s = s.replace("~", "").replace("<", "").replace(",", "").strip()
    if not s:
        return 0.0
    return float(s[:-1]) * 1000 if s.endswith("k") else float(s)


def always_on(path):
    m = re.search(r"Always-on:\s+~([\d,]+)", open(path).read())
    return int(m.group(1).replace(",", ""))


kept = {r["name"]: r for r in csv.DictReader(open("data/kept.tsv"), delimiter="\t")}
cat = {r["name"]: r["category"] for r in csv.DictReader(open("data/categories.tsv"), delimiter="\t")}

full, trimmed = always_on("data/details-full.txt"), always_on("data/details-trimmed.txt")
fig, ax = plt.subplots(figsize=(5.6, 1.7))
labels = ["Trimmed (now)", "Full ECC"]
vals = [trimmed, full]
bars = ax.barh(labels, vals, color=[BLUE, REF], height=0.55)
for b, v in zip(bars, vals):
    ax.text(v + 600, b.get_y() + b.get_height() / 2, f"{v:,}", va="center", color=INK)
ax.set_xlim(0, full * 1.15)
ax.set_xlabel("Tokens added to every session before the first prompt")
ax.grid(axis="y", visible=False)
fig.savefig("fig/always-on.png")

by = {}
for n, r in kept.items():
    by[cat[n]] = by.get(cat[n], 0) + tok(r["always_on"])
items = sorted(by.items(), key=lambda x: x[1])
fig, ax = plt.subplots(figsize=(5.6, 2.6))
ax.barh([k for k, _ in items], [v for _, v in items], color=BLUE, height=0.6)
for i, (_, v) in enumerate(items):
    ax.text(v + 20, i, f"{v:,.0f}", va="center", color=INK)
ax.set_xlabel("Always-on tokens, sum of per-item estimates")
ax.grid(axis="y", visible=False)
ax.set_xlim(0, max(by.values()) * 1.15)
fig.savefig("fig/by-category.png")

top = sorted(kept.items(), key=lambda x: tok(x[1]["on_invoke"]))[-15:]
fig, ax = plt.subplots(figsize=(5.6, 3.6))
ax.barh([n for n, _ in top], [tok(r["on_invoke"]) / 1000 for _, r in top], color=BLUE, height=0.6)
for i, (_, r) in enumerate(top):
    ax.text(tok(r["on_invoke"]) / 1000 + 0.15, i, r["on_invoke"].replace("~", ""), va="center", color=INK)
ax.set_xlabel("Thousand tokens loaded each time the item is used")
ax.grid(axis="y", visible=False)
ax.set_xlim(0, tok(top[-1][1]["on_invoke"]) / 1000 * 1.15)
fig.savefig("fig/on-invoke.png")
print(full, trimmed, round(sum(by.values())), {k: round(v) for k, v in items})
