"""Verify spectral triage and timing with generated audio and local FFmpeg."""

import json
import shutil
import subprocess
import sys
import unittest
import wave
from pathlib import Path
from tempfile import TemporaryDirectory

try:
    import numpy as np
except ImportError:
    np = None


SCRIPT = Path(__file__).with_name("audio_remaster.py")
RATE = 48000


def save_wave(path, samples):
    with wave.open(str(path), "wb") as out:
        out.setparams((samples.shape[1], 2, RATE, 0, "NONE", "not compressed"))
        out.writeframes(np.rint(samples * 32767).astype("<i2").tobytes())


@unittest.skipUnless(np is not None and shutil.which("ffmpeg") and shutil.which("ffprobe"),
                     "Requires NumPy and FFmpeg")
class AudioRemasterTest(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        count = RATE * 2
        time = np.arange(count) / RATE
        rng = np.random.default_rng(848)
        self.source = self.root / "source.wav"
        envelope = np.sin(np.pi * time / 2)[:, None] ** 0.3
        self.samples = (0.08 * rng.normal(size=(count, 2))
                        + 0.1 * np.sin(np.pi * 2 * time[:, None] * [237, 403])) * envelope
        save_wave(self.source, self.samples)

    def invoke(self, *args, code=0):
        result = subprocess.run([sys.executable, "-B", str(SCRIPT), *map(str, args)],
                                capture_output=True, text=True, check=False)
        self.assertEqual(result.returncode, code, result.stderr or result.stdout)
        return json.loads(result.stdout)

    def transcode(self, source, target, *flags):
        subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-i", str(source),
                        *map(str, flags), str(target)], check=True, capture_output=True)

    def test_profile_distinguishes_a_full_band_master_and_a_low_pass_lossy_source(self):
        full = self.invoke("profile", self.source)
        self.assertGreater(full["p90_band_fraction_db"]["20000"], -35)
        self.assertEqual(full["listening_trials"], [])
        lossy = self.root / "limited.ogg"
        self.transcode(self.source, lossy, "-c:a", "libvorbis", "-af", "lowpass=f=6600:p=2,lowpass=f=6600:p=2")
        limited = self.invoke("profile", lossy)
        self.assertEqual(limited["codec"], "vorbis")
        self.assertLess(limited["p90_band_fraction_db"]["16000"], -45)
        tools = [row["tool"] for row in limited["listening_trials"]]
        self.assertEqual(tools, ["Apollo", "AudioSR"])
        self.assertEqual(self.invoke("profile", lossy, "--known-clean")["listening_trials"], [])

    def test_maps_loop_and_compares_a_rate_changed_candidate(self):
        low_rate = self.root / "low-rate.wav"
        candidate = self.root / "candidate.wav"
        preview = self.root / "loop.wav"
        self.transcode(self.source, low_rate, "-ar", "32000")
        original = low_rate.read_bytes()
        self.transcode(low_rate, candidate, "-ar", "48000")
        report = self.invoke("compare", low_rate, candidate, "--start", 8000, "--end", 47999,
                             "--end-inclusive", "--preview", preview)
        self.assertTrue(report["timing_verified"])
        self.assertEqual(report["loop"]["candidate_bounds"],
                         {"start_sample": 12000, "end_sample": 72000})
        self.assertEqual(report["findings"], [])
        self.assertEqual(len(report["alignment"]), 5)
        self.assertEqual(low_rate.read_bytes(), original)
        with wave.open(str(preview), "rb") as audio:
            self.assertEqual(audio.getframerate(), 48000)

    def test_equal_duration_does_not_hide_shift_or_lost_stereo(self):
        delayed = self.root / "delayed.wav"
        shift = round(RATE * 0.028)
        shifted = np.concatenate((np.zeros((shift, 2)), self.samples[:-shift]))
        save_wave(delayed, shifted)
        report = self.invoke("compare", self.source, delayed, code=2)
        self.assertEqual(report["expected_candidate_frames"], report["actual_candidate_frames"])
        self.assertEqual(report["findings"], ["timing_shifted"])
        for probe in report["alignment"]:
            for channel in probe["channels"]:
                self.assertAlmostEqual(channel["lag_ms"], 28.0, delta=0.25)
        mono = self.root / "mono.wav"
        save_wave(mono, self.samples[:, :1])
        report = self.invoke("compare", self.source, mono, code=2)
        self.assertEqual(report["findings"], ["channels_changed"])


if __name__ == "__main__":
    unittest.main()
