#!/usr/bin/env python3
"""Lists the overlay translations whose English text the sources no longer show.

The in-game panels are built in English and translated as they are measured
and drawn, by their English text (crates/larp-overlay/src/i18n.rs). When
upstream rewords a text, its translation stops matching and the panel shows
English. Run this after merging upstream: each text listed needs its table
entry (in both i18n/zh_cn.rs and i18n/zh_tw.rs) updated to the new wording,
or removed. Text upstream adds is drawn in English until it gets an entry;
after changing the tables, run crates/larp-overlay/assets/make-cjk-fonts.py
when the larp-overlay tests name a character the fonts lack.

    python scripts/i18n-coverage.py

A text counts as shown when every literal piece around its `{name}`
placeholders appears in a Rust source under crates/. Exits 1 if any is not.
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OVERLAY = ROOT / "crates" / "larp-overlay" / "src"
STR = r'"((?:[^"\\]|\\.)*)"'
ENTRY = re.compile(r'^\s*\(' + STR + r', ' + STR + r'\),$', re.M)


def main():
    sources = []
    for path in (ROOT / "crates").rglob("*.rs"):
        if OVERLAY / "i18n" in path.parents:
            continue
        # A string continued on the next line with a backslash reads as one line.
        sources.append(re.sub(r"\\\n\s*", "", path.read_text(encoding="utf-8")))
    blob = "\n".join(sources)
    # Both the table and the sources are Rust string literals: compare them as written.
    table = [en for en, _ in ENTRY.findall((OVERLAY / "i18n" / "zh_cn.rs").read_text(encoding="utf-8"))]
    gone = []
    for en in table:
        pieces = [p for p in re.split(r"\{[^}]*\}", en) if p.strip()]
        if not all(p in blob for p in pieces):
            gone.append(en)
    print(f"{len(table) - len(gone)} of {len(table)} translations match text in the sources")
    for en in gone:
        print(f"  not shown any more: {en!r}")
    return 1 if gone else 0


if __name__ == "__main__":
    sys.exit(main())
