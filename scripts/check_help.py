#!/usr/bin/env python3
"""Verify the two canonical offline guides and contextual target data."""
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
GUIDE = ROOT / "docs" / "desktop"
ANCHOR = re.compile(r'^<a id="([a-z0-9-]+)"></a>$', re.M)
LINK = re.compile(r'\]\(([^)]+)\)')
ERRORS = []
REQUIRED_TARGETS = {
    "open", "recent", "new", "range", "sequence", "size", "transfer",
    "find", "replace", "compare", "compare-search", "save", "export", "reload",
    "history", "settings", "configuration", "inspector", "checksum", "bookmarks",
    "busy", "manual", "shortcuts", "file-defaults", "navigate",
}

def fail(file, line, why):
    ERRORS.append(f"{file}:{line}: {why}")

def read_guide(file):
    text = file.read_text(encoding="utf-8")
    anchors = {}
    for match in ANCHOR.finditer(text):
        key = match[1]
        line = text.count("\n", 0, match.start()) + 1
        if key in anchors:
            fail(file, line, f"duplicate chapter {key}")
        anchors[key] = line
        if not re.match(r'\n## [^\n]+', text[match.end():]):
            fail(file, line, "chapter heading missing")
    for match in re.finditer(r'^## ', text, re.M):
        if not re.search(r'<a id="[a-z0-9-]+"></a>\n$', text[:match.start()]):
            fail(file, text.count("\n", 0, match.start()) + 1, "heading missing identifier")
    for match in LINK.finditer(text):
        target, _, fragment = match[1].partition("#")
        line = text.count("\n", 0, match.start()) + 1
        if "://" in target:
            fail(file, line, "external link is not an offline resource")
            continue
        path = file.parent / target if target else file
        if not path.is_file():
            fail(file, line, f"missing link {target}")
        elif fragment and fragment not in ANCHOR.findall(path.read_text(encoding="utf-8")):
            fail(file, line, f"unknown anchor {fragment}")
    for picture in ("help/hex-ascii.png", "help/comparison.png"):
        if f"]({picture})" not in text:
            fail(file, 1, f"missing figure {picture}")
    if "shortcuts" not in anchors:
        fail(file, 1, "missing shortcut chapter")
    table = text.split('<a id="shortcuts"></a>')[-1]
    keys = []
    for n, line in enumerate(table.splitlines(), anchors.get("shortcuts", 1)):
        if not line.startswith("| "):
            continue
        fields = [f.strip() for f in line.strip("|").split("|")]
        if len(fields) != 3 or not all(fields):
            fail(file, n, "shortcut row needs key, action, context")
        elif fields[0] not in ("Key", "按鍵", "---"):
            keys.append(fields[0])
    if len(keys) != len(set(keys)) or not keys:
        fail(file, 1, "duplicate or empty shortcuts")
    return list(anchors), keys

def main():
    en, enkeys = read_guide(GUIDE / "USER_GUIDE.md")
    zh, zhkeys = read_guide(GUIDE / "USER_GUIDE.zh-TW.md")
    if en != zh:
        fail(GUIDE, 1, "language chapter IDs or order differ")
    if enkeys != zhkeys:
        fail(GUIDE, 1, "language shortcut lists differ")
    targets = json.loads((GUIDE / "help/targets.json").read_text())
    for context in sorted(REQUIRED_TARGETS - targets.keys()):
        fail(GUIDE / "help/targets.json", 1, f"missing context {context}")
    for context, target in targets.items():
        if target not in en or target not in zh:
            fail(GUIDE / "help/targets.json", 1, f"context {context} has no chapter {target}")
    if ERRORS:
        print("\n".join(ERRORS), file=sys.stderr)
        return 1
    print(f"Help: {len(en)} aligned chapters, {len(enkeys)} shortcuts, {len(targets)} contextual targets; OK")
    return 0

if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError) as error:
        print(f"Help check: {error}", file=sys.stderr)
        sys.exit(1)
