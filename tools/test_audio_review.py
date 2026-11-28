"""Portable tests for the audio review adapters."""

from argparse import Namespace
import subprocess
import sys
import unittest
import wave
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

sys.dont_write_bytecode = True
import audio_review as review


class AudioReviewTest(unittest.TestCase):
    def test_exclusive_boundary_and_channel_local_preview(self):
        with TemporaryDirectory() as folder:
            source = Path(folder) / "input.wav"
            preview = Path(folder) / "join.wav"
            frames = [(0, 0), (1, -4000000), (5, 0), (3, 4000000), (1, 4000000), (999, 999)]
            pcm = b"".join(x.to_bytes(3, "little", signed=True) for frame in frames for x in frame)
            with wave.open(str(source), "wb") as out:
                out.setparams((2, 3, 1000, 0, "NONE", "not compressed"))
                out.writeframes(pcm)
            pair = {"start_sample": 1, "end_sample": 5}
            original = source.read_bytes()
            with wave.open(str(source), "rb") as wav:
                report = review.seam(wav, pair)
                self.assertEqual(report["channels"][0]["jump"], 0)
                self.assertAlmostEqual(report["channels"][1]["jump"], 8000000 / 8388608)
                self.assertEqual(report["end_seconds"], 0.005)
                review.write_preview(wav, pair, preview)
                with self.assertRaises(FileExistsError):
                    review.write_preview(wav, pair, preview)
                with self.assertRaises(ValueError):
                    review.seam(wav, {"start_sample": 1, "end_sample": 8})
            with wave.open(str(preview), "rb") as out:
                expected = frames[1:5] * 2
                joined = review.sample_frames(out.readframes(8), 2)
                self.assertEqual(joined, [tuple(x / 8388608 for x in f) for f in expected])
            self.assertEqual(source.read_bytes(), original)

    def test_parse_pymusiclooper_with_diagnostics(self):
        stdout = "Progress\n120 24120 0.04 0.03 0.97\n120 12120 0.06 0.05 0.92\n"
        result = subprocess.CompletedProcess([], 0, stdout, "")
        parsed = review.loop_candidates(result, 1)
        self.assertEqual(parsed, [{"start_sample": 120, "end_sample": 24120, "pymusiclooper_score": 0.97}])
        with self.assertRaisesRegex(ValueError, "no usable"):
            review.loop_candidates(subprocess.CompletedProcess([], 0, "", "No loop found"), 5)

    def test_memoria_style_tags_and_end_conversion(self):
        args = Namespace(ffprobe="ffprobe", end_inclusive=True)
        raw = '{"streams":[{"tags":{"LoopStart":"15","LOOPEND":"20"}}]}'
        with patch.object(review, "run", return_value=subprocess.CompletedProcess([], 0, raw, "")):
            self.assertEqual(review.tagged_pair(args, Path("track.ogg"), Path(".")),
                             {"start_sample": 15, "end_sample": 21})
        raw = '{"streams":[{"tags":{"LoopStart":"15"}}]}'
        with patch.object(review, "run", return_value=subprocess.CompletedProcess([], 0, raw, "")):
            with self.assertRaisesRegex(ValueError, "loopend"):
                review.tagged_pair(args, Path("track.ogg"), Path("."))

    def test_rank_stages_inputs_and_rejects_missing_scores(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            baseline, renders, stage = (root / name for name in ("reference", "candidates", "scratch"))
            for path in (baseline, renders, stage):
                path.mkdir()
            (baseline / "baseline.wav").write_bytes(b"reference")
            (renders / "First, take.wav").write_bytes(b"render one")
            (renders / "Second.ogg").write_bytes(b"render two")
            (renders / "notes.txt").write_text("ignore")

            def fake_fadtk(program, args, cwd):
                model, refs, candidates, scores, *flags = args
                self.assertEqual(program, "fadtk")
                self.assertEqual(model, "encodec-emb")
                self.assertEqual(flags, ["--indiv", "--workers", "1"])
                self.assertEqual((refs / "00001.wav").read_bytes(), b"reference")
                self.assertEqual((candidates / "00001.wav").read_bytes(), b"render one")
                self.assertEqual((candidates / "00002.ogg").read_bytes(), b"render two")
                self.assertEqual(sorted(p.name for p in candidates.iterdir()), ["00001.wav", "00002.ogg"])
                scores.write_text(f"{candidates / '00001.wav'},5\n{candidates / '00002.ogg'},2\n")
                return subprocess.CompletedProcess(args, 0, "", "")

            with patch.object(review, "run", side_effect=fake_fadtk):
                args = Namespace(reference=baseline, renders=renders, fadtk="fadtk")
                report = review.rank(args, stage)
            output = report["ranking"]
            self.assertEqual([(Path(row["file"]).name, row["fad"]) for row in output],
                             [("Second.ogg", 2), ("First, take.wav", 5)])
            scores = stage / "scores.csv"
            scores.write_text("00002.ogg,2\n")
            with self.assertRaisesRegex(ValueError, "omitted scores"):
                review.scores_from_csv(scores, {"00001.wav": renders / "First, take.wav",
                                                "00002.ogg": renders / "Second.ogg"})
            self.assertFalse((baseline / "embeddings").exists())


if __name__ == "__main__":
    unittest.main()
