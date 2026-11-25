# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""pcap.py's captures: a run dir's libpcap file, or that file stored
zstd-compressed beside it as the farm's stored run dirs keep theirs, read
alike; one kept both ways refused.

  python3 hack/testbed/tests/test_pcap.py
"""

import struct
import sys
import tempfile
import unittest
from compression import zstd
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))

import pcap  # noqa: E402


def capture(frames):
    """A libpcap file (µs) of Ethernet frames: (t seconds, frame bytes)."""
    out = struct.pack("<IHHiIII", 0xA1B2C3D4, 2, 4, 0, 0, 65535, 1)
    for t, data in frames:
        out += struct.pack("<IIII", int(t), round(t % 1 * 1e6), len(data), len(data)) + data
    return out


def udp(src, dst, sport, dport, payload):
    """An Ethernet frame of an IPv4 UDP datagram."""
    ip = struct.pack(">BBHHHBBH4s4s", 0x45, 0, 20 + 8 + len(payload), 0, 0, 64, 17, 0,
                     bytes(src), bytes(dst))
    return b"\0" * 12 + b"\x08\x00" + ip + struct.pack(">HHHH", sport, dport, 8 + len(payload), 0) + payload


class Captures(unittest.TestCase):
    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.path = str(Path(d.name) / "pcap-0.pcap")
        self.bytes = capture([(1.5, udp([10, 77, 0, 10], [10, 77, 0, 11], 5000, 5001, bytes(range(64))))])

    def test_a_compressed_capture_reads_as_its_file_does(self):
        Path(self.path).write_bytes(self.bytes)
        raw = list(pcap.packets(self.path))
        self.assertEqual([p[:7] for p in raw], [(1.5, "10.77.0.10", 5000, "10.77.0.11", 5001, 17, 106)])
        Path(self.path + ".zst").write_bytes(zstd.compress(self.bytes))
        Path(self.path).unlink()
        self.assertEqual(list(pcap.packets(self.path)), raw)

    def test_one_kept_both_ways_is_refused(self):
        Path(self.path).write_bytes(self.bytes)
        Path(self.path + ".zst").write_bytes(zstd.compress(self.bytes))
        with self.assertRaises(SystemExit) as e:
            list(pcap.packets(self.path))
        self.assertEqual(str(e.exception), f"{self.path} and {self.path}.zst are both kept: keep one")


if __name__ == "__main__":
    unittest.main()
