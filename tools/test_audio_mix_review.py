"""Verify mix diagnostics against known low-mid and loop tail sections."""

import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

from test_audio_mix import tone


TOOLS = Path(os.environ.get("GAW_MIX_REVIEW_TOOLS", Path(__file__).parent)).resolve()


@unittest.skipUnless(importlib.util.find_spec("numpy") and importlib.util.find_spec("soundfile") and shutil.which("ffmpeg"),
                     "Mix review needs NumPy, soundfile, and FFmpeg")
class MixReviewTest(unittest.TestCase):
    def test_review_finds_the_low_mid_passage_and_its_loop_tail(self):
        with TemporaryDirectory() as folder:
            root = Path(folder).resolve()
            tone(root / "high.wav", 1500, .20, 60000)
            tone(root / "room.wav", 260, .36, 16800)
            tone(root / "muted.wav", 230, .8, 72000)
            tone(root / "remainder.wav", 269.4, .02, 60001)
            session_path = root / "base.json"
            session_path.write_text(json.dumps({
                "schema_version": 1, "sample_rate": 48000, "minimum_samples": 96000,
                "tracks": [{"file": "high.wav", "name": "Upper strings"},
                           {"file": "room.wav", "name": "Room mic", "at_sample": 48000},
                           {"file": "muted.wav", "name": "Muted layer", "mute": True},
                           {"file": "remainder.wav", "name": "One sample past the loop"}],
                "loop": {"start_sample": 24000, "end_sample": 60000},
            }))
            before = session_path.read_bytes()
            request = {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                       "params": {"name": "gaw_audio_mix_review", "arguments": {"session": "base.json"}}}
            process = subprocess.run([sys.executable, "-B", str(TOOLS / "gaw_mcp.py"), "--root", root],
                                     input=json.dumps(request) + "\n", text=True, capture_output=True,
                                     check=True, timeout=120)
            result = json.loads(process.stdout)["result"]
            self.assertFalse(result.get("isError"), result)
            report = result["structuredContent"]["report"]
            self.assertEqual(report["range"], {"start_sample": 0, "end_sample": 96000})
            self.assertEqual(len(report["hotspots"]), 1)
            hotspot = report["hotspots"][0]
            self.assertEqual((hotspot["start_sample"], hotspot["end_sample"]), (48000, 72000))
            self.assertGreater(hotspot["band_share"], .65)
            self.assertEqual(hotspot["contributors"][0]["track"], 1)
            self.assertGreater(hotspot["contributors"][0]["removal_db"], 10)
            self.assertEqual([row["track"] for row in report["loop_tails"]], [1])
            tail = report["loop_tails"][0]
            self.assertEqual(tail["loop_end_sample"], 60000)
            self.assertGreater(tail["after_dbfs"], -25)
            self.assertEqual(session_path.read_bytes(), before)


if __name__ == "__main__":
    unittest.main(verbosity=2)
