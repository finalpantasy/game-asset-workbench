"""Verify sample-based attack review and linked microphone edits through MCP."""

import importlib.util
import json
import math
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
import wave


TOOLS = Path(os.environ.get("GAW_ATTACK_TOOLS", Path(__file__).parent)).resolve()
RATE = 48000
ANCHORS = [4800, 14400]


def pulses(path, starts):
    frames = [0] * 22000
    for start in starts:
        for i in range(1000):
            level = min(1, i / 24) * (1 - i / 1000) ** 2
            frames[start + i] = round(14000 * level * math.sin(math.tau * 930 * i / RATE))
    with wave.open(str(path), "wb") as output:
        output.setparams((2, 2, RATE, 0, "NONE", "not compressed"))
        # An antiphase stereo fixture catches detectors that cancel a room mic when downmixing.
        output.writeframes(b"".join(struct.pack("<hh", value, -value) for value in frames))


@unittest.skipUnless(importlib.util.find_spec("librosa") and shutil.which("ffmpeg"), "Attack review needs librosa and FFmpeg")
class AttackTest(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()

    def write(self, name, data):
        (self.root / name).write_text(json.dumps(data), encoding="utf-8")

    def fixture(self, close_delays=(960, 960), pickup=False):
        attacks = [sample + delay for sample, delay in zip(ANCHORS, close_delays, strict=True)]
        pulses(self.root / "close.wav", attacks)
        pulses(self.root / "room.wav", [*(sample + 385 for sample in attacks), *([18] if pickup else [])])
        self.write("session.json", {"schema_version": 1, "sample_rate": RATE,
                                   "tracks": [{"file": "close.wav"}, {"file": "room.wav"}],
                                   "minimum_samples": 24000, "loop": {"start_sample": 1200, "end_sample": 24000}})
        self.write("anchors.json", {"schema_version": 1, "reference_track": 0, "linked_tracks": [1],
                                    "anchors": ANCHORS, "radius_ms": 50, "tolerance_ms": 4})

    def call(self, tool, **arguments):
        request = {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                   "params": {"name": tool, "arguments": arguments}}
        process = subprocess.run([sys.executable, "-B", str(TOOLS / "gaw_mcp.py"), "--root", self.root],
                                 input=json.dumps(request) + "\n", text=True, capture_output=True, check=True, timeout=120)
        return json.loads(process.stdout)["result"]

    def review(self):
        result = self.call("gaw_audio_attack_review", session="session.json", targets="anchors.json", output="edits.json")
        self.assertFalse(result.get("isError"), result)
        return result["structuredContent"]["report"]

    def test_linked_mics_move_together_by_trimming_only_leading_silence(self):
        self.fixture()
        before = {name: (self.root / name).read_bytes() for name in ("session.json", "close.wav", "room.wav")}
        review = self.review()
        self.assertEqual(review["status"], "proposed")
        shift = review["displacement_samples"]
        self.assertLessEqual(abs(shift + 960), 64)
        self.assertEqual(len(review["observations"]), 2)
        result = self.call("gaw_audio_session_edit", session="session.json", edits="edits.json", output="aligned.json")
        self.assertFalse(result.get("isError"), result)
        aligned = json.loads((self.root / "aligned.json").read_text())
        self.assertEqual([track["window"] for track in aligned["tracks"]],
                         [{"start_sample": -shift, "end_sample": 22000}] * 2)
        self.assertEqual([track["at_sample"] for track in aligned["tracks"]], [0, 0])
        self.assertEqual(aligned["loop"], {"start_sample": 1200, "end_sample": 24000})
        self.assertEqual(before, {name: (self.root / name).read_bytes() for name in before})
        pulses(self.root / "room.wav", [5000, 15000])
        stale = self.call("gaw_audio_session_edit", session="session.json", edits="edits.json", output="stale.json")
        self.assertTrue(stale.get("isError"), stale)
        self.assertFalse((self.root / "stale.json").exists())

    def test_review_keeps_an_audible_pickup(self):
        self.fixture(pickup=True)
        review = self.review()
        self.assertEqual(review["status"], "blocked")
        self.assertEqual(review["blocker"]["track"], 1)
        self.assertFalse((self.root / "edits.json").exists())

    def test_different_attack_delays_do_not_create_a_single_clip_shift(self):
        self.fixture(close_delays=(400, 1300))
        review = self.review()
        self.assertEqual(review["status"], "variable")
        self.assertFalse((self.root / "edits.json").exists())


if __name__ == "__main__":
    unittest.main(verbosity=2)
