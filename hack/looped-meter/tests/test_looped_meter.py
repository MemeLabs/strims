# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""tokens.py over a dump written here in its format, and sanity.py's weights
over a schema of a few fields: the reader gives back what was written and
refuses offsets that don't tile tokens.bin, and the sanity net reads its one
field. strims-sim's bench::meter tests run both over a real run.

  python3 hack/looped-meter/tests/test_looped_meter.py
"""

import io
import json
import os
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
TOOLS = HERE.parent
sys.path.insert(0, str(TOOLS))

import sanity  # noqa: E402
import tokens  # noqa: E402

SCHEMA = {
    "id": "test/1",
    "numeric": ["q_copies", "q_copies_lg", "q_taken_1s", "q_taken_1s_lg", "b_start", "b_start_lg"],
    "units": ["count", "lg count", "B", "lg B", "s", "lg s"],
    "categorical": [
        {"name": "kind", "values": ["query", "link", "bin"]},
        {"name": "role", "values": ["seed", "relay"]},
    ],
}


def write_dump(d, readings):
    """Writes `readings` ((t, truth, numeric rows, categorical rows)) into
    `d` as the bench does."""
    with open(os.path.join(d, "schema.json"), "w") as f:
        json.dump(SCHEMA, f)
    data = bytearray()
    lines = []
    for t, truth, num, cat in readings:
        a = len(data)
        for row in num:
            data += struct.pack(f"<{len(row)}d", *row)
        b = len(data)
        for row in cat:
            data += struct.pack(f"<{len(row)}I", *row)
        lines.append(json.dumps({"t": t, "n": len(num), "numeric": a, "categorical": b, "truth": truth}))
    with open(os.path.join(d, "tokens.bin"), "wb") as f:
        f.write(data)
    with open(os.path.join(d, "tokens.jsonl"), "w") as f:
        f.write("\n".join(lines) + "\n")


READINGS = [
    (0, None, [[1.0, 1.0, 0.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.0, -0.1, -0.13750352374993502]], [[0, 0], [2, 0]]),
    (
        200_000,
        125_000,
        [[2.0, 1.584962500721156, 4096.0, 12.0003522, 0.0, 0.0], [0.0] * 6, [0.0, 0.0, 0.0, 0.0, -0.2, -0.263]],
        [[0, 1], [1, 0], [2, 0]],
    ),
]


class Tokens(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)

    def test_a_dump_reads_back_as_written(self):
        write_dump(self.dir.name, READINGS)
        dump = tokens.read(self.dir.name)
        self.assertEqual(len(dump.readings), 2)
        for r, (t, truth, num, cat) in zip(dump.readings, READINGS):
            self.assertEqual((r.t, r.truth, r.n), (t, truth, len(num)))
            self.assertEqual(r.numeric, num)
            self.assertEqual(r.categorical, cat)
        self.assertEqual(dump.field("q_taken_1s_lg"), 3)
        lines = tokens.summary(dump)
        self.assertIn("2 readings from 0.00 s to 0.20 s, 2-3 tokens each", lines[0])
        self.assertIn("tokens by kind: query 2, link 1, bin 2", lines)

    def test_the_cli_prints_every_reading_as_json(self):
        write_dump(self.dir.name, READINGS)
        out = subprocess.run(
            [sys.executable, str(TOOLS / "tokens.py"), self.dir.name, "--json"],
            capture_output=True,
            text=True,
            check=True,
        ).stdout
        got = [json.loads(line) for line in out.splitlines()]
        self.assertEqual([g["numeric"] for g in got], [r[2] for r in READINGS])
        self.assertEqual([g["truth"] for g in got], [None, 125_000])

    def test_offsets_that_dont_tile_the_file_are_refused(self):
        write_dump(self.dir.name, READINGS)
        path = os.path.join(self.dir.name, "tokens.bin")
        with open(path, "ab") as f:
            f.write(b"\0" * 4)
        with self.assertRaises(ValueError):
            tokens.read(self.dir.name)
        write_dump(self.dir.name, READINGS)
        index = os.path.join(self.dir.name, "tokens.jsonl")
        lines = Path(index).read_text().splitlines()
        e = json.loads(lines[1])
        e["n"] += 1
        lines[1] = json.dumps(e)
        Path(index).write_text("\n".join(lines) + "\n")
        with self.assertRaises(ValueError):
            tokens.read(self.dir.name)


class Sanity(unittest.TestCase):
    def test_the_sanity_net_reads_its_field_through_a_zero_block(self):
        w = sanity.weights(SCHEMA)
        self.assertEqual(w["format"], "strims-looped/1")
        self.assertEqual(w["numeric"], len(SCHEMA["numeric"]))
        self.assertEqual(w["categorical"], [3, 2])
        e = w["embedding"]["numeric"]
        self.assertEqual(e["shape"], [6, sanity.D])
        ones = [i for i, x in enumerate(e["data"]) if x != 0.0]
        self.assertEqual(ones, [3 * sanity.D])
        self.assertEqual(w["readout"]["w"]["data"], [1.0, 0.0, 0.0, 0.0])
        layer = w["layers"][0]
        for key in ("o", "w1", "b1", "w2", "b2"):
            self.assertTrue(all(x == 0.0 for x in layer[key]["data"]), key)
        for t, values in zip(w["embedding"]["tables"], (3, 2)):
            self.assertEqual(t["shape"], [values, sanity.D])
        # The meter refuses weights whose meta.schema isn't its schema's id.
        self.assertEqual(w["meta"]["schema"], SCHEMA["id"])

    def test_the_cli_reads_the_schema_from_stdin(self):
        out = subprocess.run(
            [sys.executable, str(TOOLS / "sanity.py")],
            input=json.dumps(SCHEMA),
            capture_output=True,
            text=True,
            check=True,
        ).stdout
        self.assertEqual(json.load(io.StringIO(out)), sanity.weights(SCHEMA))


if __name__ == "__main__":
    unittest.main()
