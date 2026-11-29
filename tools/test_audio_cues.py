"""Verify native cue timing, rendered layers, and reuse of unaffected cues."""

import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
import wave

from test_audio_mix import pcm24, tone


TOOLS = Path(os.environ.get("GAW_CUE_AUDIO_TOOLS", Path(__file__).parent)).resolve()


class CueTest(unittest.TestCase):
    def setUp(self):
        temporary = TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        (self.root / "cache").mkdir()

    def write(self, name, data):
        (self.root / name).write_text(json.dumps(data), encoding="utf-8")

    def mcp(self, *requests):
        messages = [{"jsonrpc": "2.0", "id": i, "method": "tools/call", "params": {"name": name, "arguments": args}}
                    for i, (name, args) in enumerate(requests)]
        result = subprocess.run([sys.executable, "-B", TOOLS / "gaw_mcp.py", "--root", self.root],
                                input="".join(json.dumps(msg) + "\n" for msg in messages),
                                text=True, capture_output=True, check=True, timeout=120)
        return [json.loads(line)["result"] for line in result.stdout.splitlines()]

    def report(self, call):
        self.assertFalse(call.get("isError"), call)
        return call["structuredContent"]["report"]

    def capture(self):
        path = self.root / "capture"
        path.mkdir()
        marks = [
            f"{i},{i / 60:.6f},{(i - 6) // 4 + 1 if 6 <= i <= 26 else -999},100,{int(i >= 14)}"
            for i in range(36)
        ]
        (path / "frames.csv").write_text("frame,seconds,native_tick,primary_hp,primary_status\n" + "\n".join(marks) + "\n")
        (path / "complete.txt").write_text("Captured 36 native camera frames.\n")
        (path / "trace.txt").write_text(
            "Caster prepare ANIMATION capture time 0.017\nCaster chant ANIMATION capture time 0.067\n")
        self.write("capture/capture.json", {"spell": "protect", "captureFPS": 60, "gameTPS": 15})

    def recipe(self, name="cue.json"):
        phases = ("cast", "charge", "impact", "tail")
        for i, phase in enumerate(phases):
            tone(self.root / f"{phase}.wav", 440 + 20 * i, .2, 400)
        self.write(name, {"schema_version": 1, "id": "protect", "layers": [
            {"id": phase, "phase": phase, "variants": [{"id": "a", "clip": {"file": f"{phase}.wav"}}]}
            for phase in phases
        ]})

    @unittest.skipUnless(shutil.which("ffmpeg"), "FFmpeg is needed for cue rendering")
    def test_recorded_markers_drive_four_mix_layers_at_exact_samples(self):
        self.capture()
        self.recipe()
        imported, rendered = self.mcp(
            ("gaw_audio_cue_import_ffix", {"capture": "capture", "output": "timing.json"}),
            ("gaw_audio_cue_render", {"recipe": "cue.json", "timing": "timing.json", "cache": "cache"}),
        )
        timing = self.report(imported)
        self.assertEqual(timing["markers"], {"cast": 800, "charge": 3200, "impact": 11200, "tail": 20800})
        self.assertEqual(timing["source"]["anchors"]["impact"], {"cue": "status_change", "frame": 14, "native_tick": 3})
        self.assertEqual(timing["duration_samples"], 28800)
        report = self.report(rendered)
        self.assertTrue(all(layer["mixed"] for layer in report["layers"]))
        self.assertEqual([layer["start_sample"] for layer in report["layers"]], [800, 3200, 11200, 20800])
        self.assertEqual([layer["variant"] for layer in report["layers"]], ["a"] * 4)
        master = self.root / report["bundle"] / "bounce/master.wav"
        with wave.open(str(master), "rb") as audio:
            self.assertEqual(audio.getnframes(), 28800)
        for sample in timing["markers"].values():
            self.assertEqual(pcm24(master, sample - 1), (0, 0))
            self.assertGreater(abs(pcm24(master, sample + 4)[0]), 100000)

    @unittest.skipUnless(shutil.which("ffmpeg"), "FFmpeg is needed for cue rendering")
    def test_only_a_changed_selected_take_creates_a_new_render(self):
        for variant, frequency in (("first", 440), ("second", 490)):
            tone(self.root / f"{variant}.wav", frequency, .2, 960)
        self.write("cue.json", {"schema_version": 1, "id": "chime", "layers": [{
            "id": "hit", "phase": "impact", "offset_samples": -64, "variants": [
                {"id": variant, "clip": {"file": f"{variant}.wav"}} for variant in ("first", "second")
            ],
        }]})
        self.write("marks.json", {"schema_version": 1, "sample_rate": 48000, "duration_samples": 3000,
                                  "markers": {"impact": 512}})
        call = ("gaw_audio_cue_render", {"recipe": "cue.json", "timing": "marks.json", "cache": "cache", "seed": 12})
        first = self.report(self.mcp(call)[0])
        self.assertEqual(first["status"], "rendered")
        selected = first["layers"][0]["variant"]
        other = {"first": "second", "second": "first"}[selected]
        original = self.root / first["bundle"] / "bounce/master.wav"
        digest = hashlib.sha256(original.read_bytes()).hexdigest()

        tone(self.root / f"{other}.wav", 540, .4, 960)
        reuse = self.report(self.mcp(call)[0])
        self.assertEqual((reuse["status"], reuse["bundle"]), ("reused", first["bundle"]))
        self.assertEqual(first["layers"][0]["start_sample"], 448)

        tone(self.root / f"{selected}.wav", 620, .4, 960)
        next_take = self.report(self.mcp(call)[0])
        self.assertEqual(next_take["status"], "rendered")
        self.assertNotEqual(next_take["bundle"], first["bundle"])
        self.assertEqual(next_take["layers"][0]["variant"], selected)
        self.assertEqual(hashlib.sha256(original.read_bytes()).hexdigest(), digest)
        self.assertEqual(len(list((self.root / "cache").iterdir())), 2)
        receipt = self.root / next_take["bundle"] / "cue-report.json"
        receipt.write_text(json.dumps({**next_take, "bundle": first["bundle"]}), encoding="utf-8")
        rejected = self.mcp(call)[0]
        self.assertTrue(rejected["isError"], rejected)
        self.assertIn("does not match", rejected["content"][0]["text"])
        layers = [{**row, "variant": other} for row in next_take["layers"]]
        receipt.write_text(json.dumps({**next_take, "layers": layers}), encoding="utf-8")
        rejected = self.mcp(call)[0]
        self.assertTrue(rejected.get("isError"), rejected)
        self.assertIn("does not match", rejected["content"][0]["text"])

    @unittest.skipUnless(shutil.which("ffmpeg"), "FFmpeg is needed for cue comparisons")
    def test_comparison_uses_the_same_markers_and_cached_renders_for_two_recipes(self):
        self.recipe("approved.json")
        candidate = json.loads((self.root / "approved.json").read_text())
        candidate["layers"][2]["variants"][0]["clip"]["gain_db"] = 6
        self.write("candidate.json", candidate)
        self.write("marks.json", {"schema_version": 1, "sample_rate": 48000, "duration_samples": 16000,
                                  "markers": {"cast": 0, "charge": 4000, "impact": 8000, "tail": 12000}})
        args = {"approved": "approved.json", "candidate": "candidate.json", "timing": "marks.json",
                "cache": "cache", "seed": 17}
        first, second = (self.report(result) for result in self.mcp(
            ("gaw_audio_cue_compare", {**args, "output": "first"}),
            ("gaw_audio_cue_compare", {**args, "output": "second"}),
        ))
        self.assertEqual(first["sample_frames"], 16000)
        self.assertEqual(first["revision"]["markers"]["impact"], 8000)
        self.assertEqual(first["revision"]["approved"]["status"], "rendered")
        self.assertEqual(second["revision"]["approved"]["status"], "reused")
        self.assertEqual(second["revision"]["candidate"]["status"], "reused")
        self.assertEqual(first["candidate"]["sha256"], second["candidate"]["sha256"])

    @unittest.skipUnless(shutil.which("ffmpeg"), "FFmpeg is needed for event layer exports")
    def test_event_export_prints_only_audible_clips_with_relative_offsets_and_exact_edits(self):
        self.recipe()
        recipe = json.loads((self.root / "cue.json").read_text())
        recipe["layers"] = recipe["layers"][:3]
        cast, charge, impact = recipe["layers"]
        cast["offset_samples"] = -50
        cast["variants"][0]["clip"].update(in_sample=10, out_sample=130, fade_in_samples=12, pan=-.4,
                                          window={"start_sample": 5, "end_sample": 65})
        charge["variants"][0]["clip"]["mute"] = True
        impact["offset_samples"] = 120
        self.write("cue.json", recipe)
        self.write("marks.json", {"schema_version": 1, "sample_rate": 48000, "duration_samples": 16000,
                                  "markers": {"cast": 400, "charge": 3200, "impact": 8000}})
        args = {"recipe": "cue.json", "timing": "marks.json", "seed": 19}
        exported, rendered = (self.report(result) for result in self.mcp(
            ("gaw_audio_cue_export_events", {**args, "output": "events"}),
            ("gaw_audio_cue_render", {**args, "cache": "cache"}),
        ))
        manifest = json.loads((self.root / "events/event-cue.json").read_text())
        self.assertEqual(exported["layers"], manifest["layers"])
        self.assertEqual(manifest["fingerprint"], rendered["fingerprint"])
        self.assertEqual(manifest["sample_rate"], 48000)
        self.assertEqual(manifest["seed"], 19)
        self.assertEqual([(x["id"], x["phase"], x["offset_samples"], x["sample_frames"], x["variant"])
                          for x in manifest["layers"]],
                         [("cast", "cast", -50, 60, "a"), ("impact", "impact", 120, 400, "a")])
        with wave.open(str(self.root / rendered["bundle"] / "bounce/master.wav"), "rb") as preview:
            for row, start in zip(manifest["layers"], (350, 8120), strict=True):
                path = self.root / "events" / row["file"]
                self.assertEqual(row["sha256"], hashlib.sha256(path.read_bytes()).hexdigest())
                samples = subprocess.run(["ffmpeg", "-v", "error", "-i", path, "-f", "s24le", "-"],
                                         capture_output=True, check=True, timeout=30).stdout
                preview.setpos(start)
                self.assertEqual(len(samples), row["sample_frames"] * 6)
                self.assertEqual(samples, preview.readframes(row["sample_frames"]))


if __name__ == "__main__":
    unittest.main(verbosity=2)
