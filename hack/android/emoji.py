#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Writes the emoji of the app's emote menu (res/raw*/emoji.txt), a file for
each language in assets/locales, from the emojibase-data package the web UI
serves: a directory given as the argument, or the checkout's own.

A line starting with "=" is a group's key and name. The rest are its emoji:
the emoji, its form in the lightest skin tone if it has skin tones, its
label, then its tags, with tabs between.
"""

import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RES = ROOT / "apps/android/app/src/main/res"
TONES = "\U0001f3fb\U0001f3fc\U0001f3fd\U0001f3fe\U0001f3ff"


def toned(emoji: dict) -> str:
    """The emoji with one skin tone throughout, the lightest; the app puts others in its place."""
    forms = {}
    for skin in emoji.get("skins", []):
        tones = {c for c in skin["unicode"] if c in TONES}
        if len(tones) == 1:
            forms.setdefault(tones.pop(), skin["unicode"])
    if not forms:
        return ""
    lightest = forms[TONES[0]]
    assert all(forms[t] == lightest.replace(TONES[0], t) for t in TONES), emoji["label"]
    return lightest


def main() -> None:
    data = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "node_modules/emojibase-data"
    version = json.loads((data / "package.json").read_text())["version"]
    for language in sorted(d.name for d in (ROOT / "assets/locales").iterdir()):
        emoji = json.loads((data / language / "compact.json").read_text())
        groups = json.loads((data / language / "messages.json").read_text())["groups"]
        lines = [f"# emojibase-data {version} (MIT, Miles Johnson), by hack/android/emoji.py"]
        for group in groups:
            if group["key"] == "component":
                continue
            lines.append(f"={group['key']}\t{group['message']}")
            for e in sorted((e for e in emoji if e.get("group") == group["order"]), key=lambda e: e["order"]):
                lines.append("\t".join([e["unicode"], toned(e), e["label"], *e.get("tags", [])]))
        out = RES / ("raw" if language == "en" else f"raw-{language}") / "emoji.txt"
        out.parent.mkdir(exist_ok=True)
        out.write_text("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
