"""Verify the JSFX host, sample alignment, and saved session revisions."""

from array import array
import hashlib
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
import wave


TOOLS = Path(os.environ.get("GAW_JSFX_TOOLS", Path(__file__).parent)).resolve()
HOST = os.environ.get("GAW_JSFX_TEST_HOST")


@unittest.skipUnless(HOST and shutil.which("ffmpeg"), "Set GAW_JSFX_TEST_HOST and install FFmpeg")
class JsfxTest(unittest.TestCase):
    def setUp(self):
        stage = TemporaryDirectory()
        self.addCleanup(stage.cleanup)
        self.root = Path(stage.name).resolve()
        self.effects = self.root / "effects"
        self.effects.mkdir()
        (self.effects / "gain.jsfx-inc").write_text(
            "@init\nfunction scale_sample(value, gain) (value * gain);\n", encoding="utf-8")
        (self.effects / "delay.jsfx").write_text(
            """desc:Delay and level
import gain.jsfx-inc
slider1:1<0,2,0.01>Gain multiplier
in_pin:Left
in_pin:Right
out_pin:Left
out_pin:Right
@init
pdc_delay = 3; pdc_bot_ch = 0; pdc_top_ch = 2;
left = 0; right = 16; slot = 0;
@sample
past_left = left[slot]; past_right = right[slot];
left[slot] = scale_sample(spl0, slider1);
right[slot] = scale_sample(spl1, slider1);
spl0 = past_left; spl1 = past_right;
slot = (slot + 1) % 3;
""", encoding="utf-8")
        self.frames = 1063
        self.dry = array("h", (value for index in range(self.frames)
                               for value in ((index * 53) % 24001 - 12000, 8000 - (index * 81) % 16001)))
        samples = self.dry[:]
        if sys.byteorder != "little":
            samples.byteswap()
        with wave.open(str(self.root / "input.wav"), "wb") as stream:
            stream.setparams((2, 2, 48000, 0, "NONE", "PCM"))
            stream.writeframes(samples.tobytes())
        self.save("settings.json", {"schema_version": 1, "effect": "delay.jsfx", "sliders": {"1": .25}, "mix": .5})

    def save(self, name, value):
        (self.root / name).write_text(json.dumps(value), encoding="utf-8")

    def call(self, tool, **arguments):
        request = {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                   "params": {"name": tool, "arguments": arguments}}
        process = subprocess.run([sys.executable, "-B", TOOLS / "gaw_mcp.py", "--root", self.root,
                                  "--jsfx-host", HOST, "--jsfx-effects", self.effects],
                                 input=json.dumps(request) + "\n", capture_output=True, text=True, timeout=120)
        self.assertEqual(process.returncode, 0, process.stderr)
        result = json.loads(process.stdout)["result"]
        return result

    def report(self, tool, **arguments):
        result = self.call(tool, **arguments)
        self.assertFalse(result.get("isError"), result)
        return result["structuredContent"]["report"]

    def assert_audio(self, path):
        result = subprocess.run(["ffmpeg", "-v", "error", "-i", str(path), "-f", "f32le", "pipe:1"],
                                capture_output=True, check=True, timeout=20)
        samples = array("f")
        samples.frombytes(result.stdout)
        if sys.byteorder != "little":
            samples.byteswap()
        self.assertEqual(len(samples), self.frames * 2)
        difference = max(abs(actual - dry / 32768 * .625) for actual, dry in zip(samples, self.dry, strict=True))
        self.assertLess(difference, 1e-7)

    def test_control_metadata_and_aligned_dry_wet_audio(self):
        installed = self.report("gaw_audio_jsfx_list")
        self.assertEqual(installed["effects"], ["delay.jsfx"])
        details = self.report("gaw_audio_jsfx_inspect", effect="delay.jsfx")
        self.assertEqual((details["name"], details["inputs"], details["outputs"]), ("Delay and level", 2, 2))
        [slider] = details["sliders"]
        self.assertEqual((slider["index"], slider["name"], slider["minimum"], slider["maximum"]),
                         (1, "Gain multiplier", 0, 2))
        report = self.report("gaw_audio_jsfx_render", source="input.wav", recipe="settings.json", output="print")
        self.assertEqual(report["latency_samples"], 3)
        self.assertEqual(report["sample_frames"], self.frames)
        self.assertEqual({row["path"] for row in report["dependencies"]}, {"delay.jsfx", "gain.jsfx-inc"})
        self.assert_audio(self.root / "print/processed.wav")

    def test_effect_revision_changes_one_source_and_keeps_placement_and_loop(self):
        original = {"schema_version": 1, "sample_rate": 48000, "tracks": [
            {"file": "input.wav", "name": "Lead", "at_sample": 80, "in_sample": 12, "out_sample": 1040,
             "fade_in_samples": 20, "pan": .2, "gain_db": -4},
            {"file": "input.wav", "name": "Room", "at_sample": 200},
        ], "loop": {"start_sample": 201, "end_sample": 999}}
        self.save("original.json", original)
        dry_hash = hashlib.sha256((self.root / "input.wav").read_bytes()).hexdigest()
        before = self.report("gaw_audio_session_inspect", session="original.json")["session"]
        result = self.report("gaw_audio_jsfx_apply", session="original.json", track=0,
                             recipe="settings.json", output="processed-take")
        self.assertEqual(result["session"], "processed-take/mix-session.json")
        session = json.loads((self.root / result["session"]).read_bytes())
        self.assertEqual(session["tracks"][0], {**before["tracks"][0], "file": "processed-take/stems/processed.wav"})
        self.assertEqual(session["tracks"][1], before["tracks"][1])
        self.assertEqual(session["loop"], before["loop"])
        self.assertEqual(hashlib.sha256((self.root / "input.wav").read_bytes()).hexdigest(), dry_hash)
        self.assertEqual(json.loads((self.root / "processed-take/effect-settings.json").read_bytes())["sliders"], {"1": .25})
        self.assert_audio(self.root / session["tracks"][0]["file"])

    def test_unknown_sliders_leave_no_output(self):
        self.save("settings.json", {"schema_version": 1, "effect": "delay.jsfx", "sliders": {"99": .5}})
        result = self.call("gaw_audio_jsfx_render", source="input.wav", recipe="settings.json", output="bad")
        self.assertTrue(result.get("isError"), result)
        self.assertIn("slider 99", result["content"][0]["text"])
        self.assertFalse((self.root / "bad").exists())

    def test_bundled_reaper_compressor_renders_and_compensates_oversampling(self):
        dry = array("h", (round(math.sin(i * math.tau * 440 / 48000) * level)
                          for i in range(48000) for level in (22000, 18400)))
        encoded = dry[:]
        if sys.byteorder != "little":
            encoded.byteswap()
        with wave.open(str(self.root / "tone.wav"), "wb") as stream:
            stream.setparams((2, 2, 48000, 0, "NONE", "PCM"))
            stream.writeframes(encoded.tobytes())
        self.save("compressor.json", {"schema_version": 1, "effect": "Tight_Compressor.jsfx",
                                      "sliders": {"1": -28, "12": 2}})
        process = subprocess.run([sys.executable, "-B", TOOLS / "audio_jsfx.py", "render",
                                  "--project-root", self.root, "--jsfx-host", HOST, "--source", "tone.wav",
                                  "--recipe", "compressor.json", "--out-dir", "compressor"],
                                 capture_output=True, text=True, timeout=90)
        self.assertEqual(process.returncode, 0, process.stderr)
        report = json.loads(process.stdout)
        self.assertEqual((report["sample_frames"], report["latency_samples"]), (48000, 32))
        self.assertEqual({entry["path"] for entry in report["dependencies"]},
                         {"Tight_Compressor.jsfx", "saike_upsamplers.jsfx-inc"})
        wet = array("f")
        wet.frombytes(subprocess.check_output(
            ["ffmpeg", "-v", "error", "-i", str(self.root / report["audio"]), "-f", "f32le", "pipe:1"], timeout=20))
        if sys.byteorder != "little":
            wet.byteswap()
        self.assertEqual(len(wet), len(dry))
        dry_power = sum((value / 32768) ** 2 for value in dry[48000:])
        wet_power = sum(value ** 2 for value in wet[48000:])
        self.assertLess(wet_power, dry_power / 2)


if __name__ == "__main__":
    unittest.main(verbosity=2)
