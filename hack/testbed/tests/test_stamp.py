# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""stamp.py join-links over stand-in binaries: the way they all say (a
NODE_BIN and a BROWSER_BIN of one tree), and none where one refuses the
flag (a binary from before it, whose nodes made their links one at a
time, which run.sh must not stamp `together`) or two say different ways.

  python3 hack/testbed/tests/test_stamp.py
"""

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
TESTBED = HERE.parent
sys.path.insert(0, str(TESTBED))

import stamp  # noqa: E402


class JoinLinks(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)

    def binary(self, name, script):
        p = Path(self.dir.name) / name
        p.write_text("#!/bin/sh\n" + script + "\n")
        os.chmod(p, 0o755)
        return str(p)

    def says(self, name, way):
        return self.binary(name, f'[ "$1" = --join-links ] && {{ echo {way}; exit 0; }}; exit 1')

    def test_the_way_the_binaries_say(self):
        node, browser = self.says("node", "together"), self.says("browser", "together")
        self.assertEqual(stamp.join_links([node]), "together")
        self.assertEqual(stamp.join_links([node, browser]), "together")
        out = subprocess.run([sys.executable, str(TESTBED / "stamp.py"), "join-links", node, browser],
                             capture_output=True, text=True, check=True)
        self.assertEqual(out.stdout, "together\n")

    def test_none_from_a_binary_before_the_flag(self):
        # testbed_node's and testbed_browser's argument parsers refuse a
        # flag they don't know.
        old = self.binary("old", 'echo "testbed_node: unknown flag $1" >&2; exit 1')
        new = self.says("node", "together")
        self.assertIsNone(stamp.join_links([old]))
        self.assertIsNone(stamp.join_links([new, old]))
        self.assertIsNone(stamp.join_links([str(Path(self.dir.name) / "missing")]))
        out = subprocess.run([sys.executable, str(TESTBED / "stamp.py"), "join-links", old],
                             capture_output=True, text=True, check=True)
        self.assertEqual(out.stdout, "")

    def test_none_where_two_say_different_ways(self):
        a, b = self.says("a", "together"), self.says("b", "serial")
        self.assertIsNone(stamp.join_links([a, b]))

    def test_none_from_a_line_not_utf8(self):
        # A line that isn't UTF-8 names no way; it must not abort run.sh's
        # stamp. A stderr that isn't is no matter.
        bad = self.binary("bad", r"printf '\377\n'")
        noisy = self.binary("noisy", r"printf '\377\n' >&2; echo together")
        self.assertIsNone(stamp.join_links([bad]))
        self.assertEqual(stamp.join_links([noisy]), "together")
        out = subprocess.run([sys.executable, str(TESTBED / "stamp.py"), "join-links", bad],
                             capture_output=True, text=True, check=True)
        self.assertEqual(out.stdout, "")


if __name__ == "__main__":
    unittest.main()
