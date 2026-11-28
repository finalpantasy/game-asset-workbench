"""Verify the stem mixer and its project-scoped MCP entry points."""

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


TOOLS = Path(os.environ.get("GAW_MIX_TOOLS", Path(__file__).parent)).resolve()
RATE = 48000


def tone(path, frequency, amplitude, frames):
    with wave.open(str(path), "wb") as wav:
        wav.setparams((1, 2, RATE, 0, "NONE", "not compressed"))
        samples = (round(amplitude * 32767 * math.sin(math.tau * frequency * i / RATE)) for i in range(frames))
        wav.writeframes(struct.pack(f"<{frames}h", *samples))


def pcm24(path, index):
    with wave.open(str(path), "rb") as wav:
        wav.setpos(index)
        frame = wav.readframes(1)
    return tuple(int.from_bytes(frame[start:start + 3], "little", signed=True) for start in (0, 3))


class MixTest(unittest.TestCase):
    def run_mix(self, root, *args):
        return subprocess.run([sys.executable, "-B", TOOLS / "audio_mix.py", *args], cwd=root,
                              text=True, capture_output=True, timeout=240)

    def mcp(self, root, requests):
        messages = [{"jsonrpc": "2.0", "id": i, "method": "tools/call",
                     "params": {"name": name, "arguments": args}}
                    for i, (name, args) in enumerate(requests)]
        result = subprocess.run([sys.executable, "-B", TOOLS / "gaw_mcp.py", "--root", root],
                                input="".join(json.dumps(msg) + "\n" for msg in messages),
                                text=True, capture_output=True, check=True, timeout=420)
        return [json.loads(line)["result"] for line in result.stdout.splitlines()]

    def test_rejects_a_session_pointing_outside_the_project(self):
        with TemporaryDirectory() as folder:
            parent = Path(folder)
            (parent / "outside.wav").touch()
            root = parent / "project"
            root.mkdir()
            (root / "edit.json").write_text(json.dumps({
                "schema_version": 1, "tracks": [{"file": "../outside.wav"}],
            }), encoding="utf-8")
            result = self.mcp(root, [("gaw_audio_mix", {"session": "edit.json", "output": "mix"})])[0]
            self.assertTrue(result["isError"])
            self.assertIn("outside the audio project", result["content"][0]["text"])
            self.assertFalse((root / "mix").exists())

    def test_mcp_timeline_recipe_trims_moves_and_rejects_invalid_windows(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            tone(root / "wind.wav", 340, .17, 4800)
            session = {"schema_version": 1, "tracks": [{"file": "wind.wav", "at_sample": 100,
                       "window": {"start_sample": 200, "end_sample": 3200}}]}
            (root / "original.json").write_text(json.dumps(session))
            (root / "edit.json").write_text(json.dumps({"edits": [
                {"op": "trim", "track": 0, "start_sample": 250, "end_sample": 1300},
                {"op": "move", "track": 0, "at_sample": 600},
                {"op": "clip", "track": 0, "settings": {"gain_db": -5, "pan": -.25}},
            ]}))
            (root / "invalid.json").write_text(json.dumps({"edits": [
                {"op": "trim", "track": 0, "start_sample": 0, "end_sample": 1300},
            ]}))
            good, bad = self.mcp(root, [
                ("gaw_audio_session_edit", {"session": "original.json", "edits": "edit.json", "output": "after.json"}),
                ("gaw_audio_session_edit", {"session": "original.json", "edits": "invalid.json", "output": "bad.json"}),
            ])
            self.assertFalse(good.get("isError"), good)
            result = json.loads((root / "after.json").read_text())["tracks"][0]
            self.assertEqual(result["window"], {"start_sample": 350, "end_sample": 1400})
            self.assertEqual((result["at_sample"], result["gain_db"], result["pan"]), (600, -5, -.25))
            self.assertTrue(bad["isError"])
            self.assertFalse((root / "bad.json").exists())
            self.assertEqual(json.loads((root / "original.json").read_text()), session)

    @unittest.skipUnless(shutil.which("ffmpeg"), "FFmpeg is needed for audio bounces")
    def test_mcp_split_inside_a_fade_preserves_eq_and_every_output_sample(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            tone(root / "strings.wav", 585, .22, RATE * 2)
            original = {"schema_version": 1, "tracks": [{
                "file": "strings.wav", "in_sample": 41, "out_sample": 48041, "at_sample": 259,
                "fade_in_samples": 25000, "fade_out_samples": 9500, "gain_db": -3, "pan": .33,
                "eq": [{"frequency_hz": 590, "q": 2, "gain_db": 6}],
            }], "loop": {"start_sample": 6000, "end_sample": 48000}}
            (root / "original.json").write_text(json.dumps(original), encoding="utf-8")
            (root / "splits.json").write_text(json.dumps({"edits": [
                {"op": "split", "track": 0, "sample": 11987},
                {"op": "split", "track": 1, "sample": 45123},
            ]}), encoding="utf-8")
            outputs = self.mcp(root, [
                ("gaw_audio_session_edit", {"session": "original.json", "edits": "splits.json", "output": "split.json"}),
                ("gaw_audio_session_inspect", {"session": "split.json"}),
                ("gaw_audio_mix", {"session": "original.json", "output": "original"}),
                ("gaw_audio_mix", {"session": "split.json", "output": "split"}),
            ])
            for result in outputs:
                self.assertFalse(result.get("isError"), result)
            reopened = outputs[1]["structuredContent"]["report"]
            self.assertEqual([track["at_sample"] for track in reopened["session"]["tracks"]], [259, 11987, 45123])
            self.assertEqual(reopened["session"]["loop"], original["loop"])
            self.assertEqual([source["samples"] for source in reopened["sources"]], [RATE * 2] * 3)
            for artifact in ("premaster.wav", "master.wav", "loop-seam.wav"):
                self.assertEqual((root / "original" / artifact).read_bytes(), (root / "split" / artifact).read_bytes(), artifact)

    @unittest.skipUnless(shutil.which("ffmpeg"), "FFmpeg is needed for audio bounces")
    def test_stem_trim_placement_fade_pan_and_loop(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            tone(root / "left.wav", 400, .18, RATE * 2)
            tone(root / "right.wav", 660, .12, RATE)
            original = (root / "left.wav").read_bytes()
            spec = {"schema_version": 1, "tracks": [
                {"file": "left.wav", "pan": -1, "in_sample": 30, "out_sample": 48030,
                 "fade_in_samples": 480, "fade_out_samples": 480},
                {"file": "right.wav", "pan": 1, "at_sample": 24001},
            ], "master": {"target_lufs": -18}, "loop": {"start_sample": 12000, "end_sample": 60000}}
            (root / "edit.json").write_text(json.dumps(spec), encoding="utf-8")
            result = self.run_mix(root, "render", "--session", "edit.json", "--out-dir", "mix")
            self.assertEqual(result.returncode, 0, result.stderr)
            output = root / "mix"
            report = json.loads((output / "mix-report.json").read_text(encoding="utf-8"))
            self.assertEqual(report["sample_frames"], 72001)
            self.assertEqual(report["tracks"][0]["clip_samples"], 48000)
            self.assertEqual(report["tracks"][1]["at_sample"], 24001)
            self.assertAlmostEqual(report["master"]["delivered_levels"]["integrated_lufs"], -18, delta=.12)
            self.assertFalse(report["master"]["peak_limited"])
            master = output / "master.wav"
            self.assertEqual(pcm24(master, 0), (0, 0))
            self.assertGreater(abs(pcm24(master, 600)[0]), 1_000_000)
            self.assertEqual(pcm24(master, 24000)[1], 0)
            self.assertEqual(pcm24(master, 24001)[1], 0)
            self.assertGreater(abs(pcm24(master, 24002)[1]), 80_000)
            self.assertEqual(pcm24(master, 48000)[0], 0)
            self.assertEqual(report["loop"]["end_sample"], 60000)
            with wave.open(str(output / "loop-seam.wav"), "rb") as preview:
                self.assertEqual(preview.getnframes(), 96000)
            self.assertEqual((root / "left.wav").read_bytes(), original)

    @unittest.skipUnless(shutil.which("ffmpeg"), "FFmpeg is needed for audio bounces")
    def test_mcp_mastering_reports_actual_loudness_and_true_peak(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            tone(root / "tone.wav", 440, .2, RATE * 2)
            base = {"schema_version": 1, "tracks": [{"file": "tone.wav", "solo": True}]}
            limited = {"target_lufs": -5, "max_true_peak_db": -12,
                       "compressor": {"threshold_db": -24, "ratio": 3}}
            (root / "limited.json").write_text(json.dumps({**base, "master": limited}), encoding="utf-8")
            bounce, meter = self.mcp(root, [
                ("gaw_audio_mix", {"session": "limited.json", "output": "limited"}),
                ("gaw_audio_meter", {"audio": "limited/master.wav"}),
            ])
            for result in (bounce, meter):
                self.assertFalse(result.get("isError"), result)
            report = bounce["structuredContent"]["report"]
            capped = report["master"]
            self.assertTrue(capped["peak_limited"])
            self.assertNotEqual(capped["processed_levels"], report["premaster"])
            self.assertLessEqual(capped["delivered_levels"]["true_peak_dbtp"], -12)
            self.assertLess(capped["loudness_delta_lu"], -1)
            self.assertEqual(meter["structuredContent"]["report"], capped["delivered_levels"])


if __name__ == "__main__":
    unittest.main(verbosity=2)
