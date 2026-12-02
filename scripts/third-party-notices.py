#!/usr/bin/env python3
"""Writes THIRD_PARTY_NOTICES.md: every Rust crate Parcel is built from, with its licence and the licence text
it ships. Run from the repository root after changing dependencies:  python3 scripts/third-party-notices.py"""
import hashlib, json, os, subprocess, sys

OWN = {"parcel"}
NAMES = ("license", "licence", "copying", "notice", "unlicense")

meta = json.loads(subprocess.check_output(["cargo", "metadata", "--format-version", "1", "--locked"], text=True))
groups = {}  # text hash -> (text, {(name, version, licence)})
missing = []
for p in sorted(meta["packages"], key=lambda p: (p["name"], p["version"])):
    if p["name"] in OWN:
        continue
    root = os.path.dirname(p["manifest_path"])
    found = False
    for f in sorted(os.listdir(root)):
        if f.lower().startswith(NAMES) and os.path.isfile(os.path.join(root, f)):
            with open(os.path.join(root, f), encoding="utf-8", errors="replace") as fh:
                text = fh.read().strip()
            if not text:
                continue
            found = True
            h = hashlib.sha256(text.encode()).hexdigest()
            groups.setdefault(h, (text, set()))[1].add((p["name"], p["version"], p.get("license") or "see licence text"))
    if not found:
        missing.append(p)

out = ["# Third-party notices", "",
       "Parcel is MIT licensed (see `LICENSE`). It is built from the open-source crates below, and bundles the icons and",
       "themes listed at the end. Each is used under its own licence; the notices are reproduced as the authors ship them.",
       "Regenerate this file with `python3 scripts/third-party-notices.py`.", ""]
for text, crates in sorted(groups.values(), key=lambda g: min(c[0].lower() for c in g[1])):
    out.append("## " + ", ".join(sorted({f"{n} {v}" for n, v, _ in crates}, key=str.lower)))
    out.append("")
    out.append("Licence: " + " / ".join(sorted({l for _, _, l in crates})))
    out.append("")
    out.append("```text")
    out.append(text.replace("```", "'''"))
    out.append("```")
    out.append("")
if missing:
    out.append("## Crates that ship no licence file")
    out.append("")
    out.append("Used under the licence their manifest names:")
    out.append("")
    for p in missing:
        out.append(f"- {p['name']} {p['version']}: {p.get('license') or 'unspecified'}")
    out.append("")
out += ["## Assets", "",
        "- **Symbol Icons** by Miguel Solorio (MIT), `assets/symbols/`: file and folder icons. Licence in `assets/symbols/LICENSE`.",
        "- **LobeHub icons** (MIT), `assets/cli/`: the agent logos. Licence in `assets/cli/LICENSE-LobeHub`, sources in `assets/cli/SOURCES.md`. The logos are trademarks of their owners and appear only to name the tool.",
        "- **GitHub Dark / Light** colours (MIT, from GitHub's Primer), `assets/themes/`.",
        "- **models.dev** (MIT): model prices, fetched when Parcel runs, not bundled.", ""]
with open("THIRD_PARTY_NOTICES.md", "w", encoding="utf-8") as fh:
    fh.write("\n".join(out))
print(f"{len(groups)} distinct licence texts, {len(missing)} crates without a licence file, {os.path.getsize('THIRD_PARTY_NOTICES.md') // 1024} KB", file=sys.stderr)
