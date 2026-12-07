"""Summarises You Talk 2 Much match logs for a side-by-side test.

    python tools/compare-logs.py <match log> [<match log> ...]

Per log and group: lines the game asked for, lines heard, lines held back (by this plugin:
SKIPPED; by anything else: heard no), and lines whose buffer could not be asked (unsure).
"""
import re
import sys
from collections import defaultdict

LINE = re.compile(
    r"\s*(\d+) ms\s+(\w+)\s+type\s+(\d+)\s+sound\s+(\d+)\s+"
    r"(?:(played|passed), (\d+) ms(?:, heard (yes|no|\?))?|SKIPPED \((\d+) ms left\))"
)
GROUPS = ["orders", "units", "buildings", "ready", "workdone"]

for path in sys.argv[1:]:
    asked = defaultdict(int)
    heard = defaultdict(int)
    held = defaultdict(int)
    unknown = defaultdict(int)
    with open(path, errors="replace") as f:
        for raw in f:
            m = LINE.match(raw)
            if not m:
                continue
            group = m[2]
            asked[group] += 1
            if m[5] is None or m[7] == "no":
                held[group] += 1
                continue
            if m[7] == "?":
                unknown[group] += 1
            heard[group] += 1
    print(path)
    print(f"  {'group':10} {'asked':>6} {'heard':>6} {'held':>6} {'held %':>7} {'unsure':>7}")
    for g in GROUPS:
        if asked[g]:
            print(f"  {g:10} {asked[g]:6} {heard[g]:6} {held[g]:6} "
                  f"{100 * held[g] / asked[g]:6.0f}% {unknown[g]:7}")
