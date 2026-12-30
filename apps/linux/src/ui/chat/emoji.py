#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Writes emoji.tsv from the emojibase-data package the web UI installs:

    python3 emoji.py ../../../../../node_modules/emojibase-data > emoji.tsv

A line `# key<tab>title` starts a group; the others are an emoji, its name, its
search words and, if it takes a skin tone, its form with one, a `~` in each
place of the tone."""

import json
import re
import sys
from pathlib import Path

TONES = "\U0001f3fb\U0001f3fc\U0001f3fd\U0001f3fe\U0001f3ff"
PRESENTATION = "\ufe0f"


def template(emoji):
    """The emoji with its skin tones' places marked, if one tone fits all."""
    plain = emoji["unicode"]
    toned = {}
    for skin in emoji.get("skins", []):
        tones = {c for c in skin["unicode"] if c in TONES}
        if len(tones) == 1:
            toned[tones.pop()] = skin["unicode"]
    if not toned:
        return plain
    marked = {re.sub(f"[{TONES}]", "~", t) for t in toned.values()}
    assert len(toned) == 5 and len(marked) == 1, plain
    return marked.pop()


def main():
    package = Path(sys.argv[1])
    emoji = json.loads((package / "en/compact.json").read_text())
    messages = json.loads((package / "en/messages.json").read_text())
    version = json.loads((package / "package.json").read_text())["version"]
    print(f"## Made by emoji.py from emojibase-data {version}, under this license:")
    for line in (package / "LICENSE").read_text().strip().splitlines():
        print(f"## {line}".rstrip())
    for group in messages["groups"]:
        if group["key"] == "component":
            continue
        print(f"# {group['key']}\t{group['message']}")
        members = [e for e in emoji if e.get("group") == group["order"]]
        for e in sorted(members, key=lambda e: e["order"]):
            marked, plain = template(e), e["unicode"]
            row = [plain, e["label"], " ".join(e.get("tags", []))]
            if marked != plain:
                row.append(marked)
            assert not any("\t" in c or "\n" in c for c in row)
            print("\t".join(row))


main()
