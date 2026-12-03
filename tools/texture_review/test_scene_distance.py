"""Tests for registered gameplay-distance texture review."""
import contextlib
import hashlib
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from PIL import Image

import scene_distance as distance
import scene_replay


class SceneDistanceTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)

    def write_image(self, name, image):
        path = self.root / name
        image.save(path, format="PNG")
        return path

    def sample(self, name, stock_path, candidate_path, *, evidence_class="offline_simulation",
               sequence_id=None, sequence_index=None, frame=12):
        sample = {
            "id": name,
            "view": f"{name}-front",
            "material_id": "bronze-trim",
            "region_id": "engraved-band",
            "bounds": [4, 4, 28, 28],
            "distance": {"value": 3.5, "unit": "m"},
            "angle": {"yaw_deg": 12.0, "pitch_deg": 4.0},
            "scale": {"screen_pixels_per_source_texel": 0.72},
            "camera": {"id": "walkaround", "aim": [0.0, 1.0, 0.0], "zoom": 0.75},
            "framing": {"coordinate_space": "registered_png", "viewport": [32, 32],
                        "crop_bounds": [0, 0, 32, 32]},
            "stock": {"image": stock_path.name},
            "candidate": {"image": candidate_path.name},
        }
        if sequence_id is not None:
            sample.update({"sequence_id": sequence_id, "sequence_index": sequence_index,
                           "frame_duration_ms": 33.333})
        if evidence_class == "measured_capture":
            camera = sample["camera"]
            for role, path, build in (("stock", stock_path, "stock-build"),
                                      ("candidate", candidate_path, "candidate-build")):
                sample[role] = {
                    "image": {"path": path.name, "sha256": hashlib.sha256(path.read_bytes()).hexdigest()},
                    "build": build,
                    "renderer": "Direct3D 11",
                    "scene": "encounter-77",
                    "frame": frame,
                    "camera": camera,
                    "input_replay_sha256": "a" * 64,
                    "fps": 30.0,
                    "dimensions": [32, 32],
                    "state": {"save": 109, "game_update": frame},
                }
        return sample

    def write_manifest(self, samples, *, evidence_class="offline_simulation", simulation=True):
        manifest = {
            "schema": 1,
            "case": {"id": "bronze-distance-study", "title": "Bronze trim distance checks"},
            "evidence_class": evidence_class,
            "samples": samples,
        }
        if simulation:
            manifest["simulation"] = {
                "method": "synthetic_orthographic_projection",
                "description": "Known checker and smooth-patch fixtures",
                "limitations": "Does not model the FFX runtime sampler or renderer",
            }
        path = self.root / "distance.json"
        path.write_text(json.dumps(manifest, indent=2), encoding="utf-8")
        return path

    def run_review(self, manifest, output="review"):
        return distance.review(manifest, self.root / output)

    def test_registered_identical_pair_passes_and_writes_contact_sheet(self):
        stock = Image.new("RGB", (32, 32), (48, 54, 58))
        candidate = stock.copy()
        for y in range(8, 24):
            for x in range(8, 24):
                if (x // 2 + y // 2) % 2:
                    stock.putpixel((x, y), (120, 114, 92))
        candidate = stock.copy()
        stock_path = self.write_image("stock.png", stock)
        candidate_path = self.write_image("candidate.png", candidate)
        before = (stock_path.read_bytes(), candidate_path.read_bytes())
        sample = self.sample("mid-range", stock_path, candidate_path, evidence_class="measured_capture")
        manifest = self.write_manifest([sample], evidence_class="measured_capture", simulation=False)

        report = self.run_review(manifest)

        self.assertEqual(report["status"], "checks_passed")
        self.assertEqual(report["evidence_class"], "measured_capture")
        self.assertEqual(report["findings"], [])
        self.assertEqual(report["samples"][0]["distance"], {"value": 3.5, "unit": "m"})
        self.assertEqual(report["samples"][0]["angle"], {"yaw_deg": 12.0, "pitch_deg": 4.0})
        self.assertEqual(report["samples"][0]["framing"]["coordinate_space"], "registered_png")
        self.assertTrue((self.root / "review" / "contact-sheet.png").is_file())
        self.assertTrue((self.root / "review" / "report.json").is_file())
        self.assertEqual(before, (stock_path.read_bytes(), candidate_path.read_bytes()))

    def test_smooth_candidate_flags_fine_detail_loss_with_capture_bounds(self):
        stock = Image.new("RGB", (32, 32), (30, 30, 30))
        for y in range(32):
            for x in range(32):
                if (x + y) % 2:
                    stock.putpixel((x, y), (230, 230, 230))
        candidate = Image.new("RGB", (32, 32), (125, 125, 125))
        stock_path = self.write_image("detail-stock.png", stock)
        candidate_path = self.write_image("detail-candidate.png", candidate)
        manifest = self.write_manifest([
            self.sample("far-front", stock_path, candidate_path)])

        report = self.run_review(manifest)

        finding = next(item for item in report["findings"] if item["kind"] == "fine_detail_loss")
        self.assertEqual(report["status"], "checks_failed")
        self.assertEqual(finding["bounds"], [4, 4, 28, 28])
        self.assertEqual(finding["size"], [32, 32])
        self.assertEqual(finding["material_id"], "bronze-trim")
        self.assertEqual(finding["region_id"], "engraved-band")

    def test_new_periodic_high_frequency_pattern_flags_aliasing_like_noise(self):
        stock = Image.new("RGB", (32, 32), (112, 112, 112))
        candidate = Image.new("RGB", (32, 32), (112, 112, 112))
        for y in range(32):
            for x in range(32):
                value = 238 if (x + y) % 2 else 18
                candidate.putpixel((x, y), (value, value, value))
        stock_path = self.write_image("smooth-stock.png", stock)
        candidate_path = self.write_image("moire-candidate.png", candidate)
        manifest = self.write_manifest([
            self.sample("grazing-angle", stock_path, candidate_path)])

        report = self.run_review(manifest)

        finding = next(item for item in report["findings"] if item["kind"] == "patterned_noise")
        self.assertTrue(finding["aliasing_like"])
        self.assertEqual(finding["bounds"], [4, 4, 28, 28])
        self.assertEqual(finding["evidence_class"], "offline_simulation")
        self.assertIn("Offline simulation results", report["interpretation"])

    def test_registered_motion_sequence_uses_texture_qc_to_flag_shimmer(self):
        samples = []
        for index in range(3):
            stock = Image.new("RGB", (32, 32), (90, 90, 90))
            candidate = stock.copy()
            if index:
                start = 8 + (index - 1) * 4
                for y in range(8, 16):
                    for x in range(start, start + 8):
                        candidate.putpixel((x, y), (220, 220, 220))
            stock_path = self.write_image(f"motion-stock-{index}.png", stock)
            candidate_path = self.write_image(f"motion-candidate-{index}.png", candidate)
            samples.append(self.sample(f"orbit-{index}", stock_path, candidate_path,
                                       sequence_id="bronze-orbit", sequence_index=index))
        manifest = self.write_manifest(samples)

        report = self.run_review(manifest)

        finding = next(item for item in report["findings"] if item["kind"] == "movement_shimmer")
        self.assertEqual(report["status"], "checks_failed")
        self.assertEqual(finding["sequence_id"], "bronze-orbit")
        self.assertEqual(finding["bounds"], [8, 8, 16, 16])
        self.assertEqual(finding["size"], [32, 32])
        shimmer_check = next(check for check in report["checks"]
                             if check["name"] == "movement_shimmer:bronze-orbit")
        self.assertEqual(shimmer_check["status"], "flagged")

    def test_camera_mismatch_blocks_pixel_judgment(self):
        stock = Image.new("RGB", (32, 32), (60, 60, 60))
        stock_path = self.write_image("paired-stock.png", stock)
        candidate_path = self.write_image("paired-candidate.png", stock.copy())
        sample = self.sample("close-front", stock_path, candidate_path,
                             evidence_class="measured_capture")
        sample["candidate"]["camera"] = {**sample["camera"], "zoom": 0.9}
        manifest = self.write_manifest([sample], evidence_class="measured_capture", simulation=False)

        report = self.run_review(manifest)

        self.assertEqual(report["status"], "blocked")
        self.assertEqual(report["findings"], [])
        check = report["checks"][0]
        self.assertEqual(check["status"], "blocked")
        self.assertTrue(any("camera" in reason for reason in check["reasons"]))

    def test_offline_manifest_requires_a_clear_simulation_label(self):
        image_path = self.write_image("source.png", Image.new("RGB", (32, 32), (0, 0, 0)))
        manifest = self.write_manifest([self.sample("sim", image_path, image_path)], simulation=False)
        with self.assertRaisesRegex(ValueError, "offline_simulation requires"):
            self.run_review(manifest)

    def test_non_object_sample_is_reported_as_blocked(self):
        manifest = self.write_manifest([17])

        report = self.run_review(manifest)

        self.assertEqual(report["status"], "blocked")
        self.assertEqual(report["samples"][0]["checks"][0]["status"], "blocked")
        self.assertIn("must be an object", report["samples"][0]["checks"][0]["reasons"][0])

    def test_offline_viewport_must_match_png_without_declared_image_dimensions(self):
        image_path = self.write_image("viewport.png", Image.new("RGB", (32, 32), (72, 72, 72)))
        sample = self.sample("bad-viewport", image_path, image_path)
        sample["framing"] = {"coordinate_space": "registered_png", "viewport": [30, 30],
                             "crop_bounds": [0, 0, 30, 30]}
        manifest = self.write_manifest([sample])

        report = self.run_review(manifest)

        self.assertEqual(report["status"], "blocked")
        reasons = report["checks"][0]["reasons"]
        self.assertTrue(any("decoded PNG dimensions" in reason for reason in reasons))

    def test_roi_outside_declared_registered_crop_is_blocked(self):
        image_path = self.write_image("crop.png", Image.new("RGB", (32, 32), (72, 72, 72)))
        sample = self.sample("bad-crop", image_path, image_path)
        sample["framing"]["crop_bounds"] = [8, 8, 24, 24]
        manifest = self.write_manifest([sample])

        report = self.run_review(manifest)

        self.assertEqual(report["status"], "blocked")
        self.assertTrue(any("inside framing.crop_bounds" in reason for reason in report["checks"][0]["reasons"]))

    def test_real_ffx_report_exposes_read_only_capture_metadata_when_present(self):
        report_path = Path(__file__).resolve().parents[2] / "target" / "auron-glutton" / "polished-runtime" / "battle-report.json"
        if not report_path.is_file():
            self.skipTest("optional runtime capture metadata is absent")
        before = report_path.read_bytes()

        report = scene_replay.inspect_ffx_report(report_path)

        self.assertTrue(report["read_only"])
        self.assertGreaterEqual(len(report["captures"]), 1)
        self.assertIn("camera", report["captures"][0])
        self.assertIn("dimensions", report["captures"][0])
        self.assertEqual(before, report_path.read_bytes())

    def test_cli_main_accepts_review_argv_and_returns_failure_for_findings(self):
        stock = Image.new("RGB", (32, 32), (100, 100, 100))
        for y in range(32):
            for x in range(32):
                if (x + y) % 2:
                    stock.putpixel((x, y), (230, 230, 230))
        candidate = Image.new("RGB", (32, 32), (120, 120, 120))
        stock_path = self.write_image("cli-stock.png", stock)
        candidate_path = self.write_image("cli-candidate.png", candidate)
        manifest = self.write_manifest([self.sample("cli-far", stock_path, candidate_path)])
        output = io.StringIO()
        args = ["review", str(manifest), "--out", str(self.root / "cli-review")]
        binary = os.environ.get("GAW_TEST_BIN")
        if binary:
            result = subprocess.run([binary, "distance", "--python", sys.executable, *args],
                                    capture_output=True, text=True, timeout=45)
            code = result.returncode
            output.write(result.stdout)
            self.assertTrue(result.stdout, result.stderr)
        else:
            with contextlib.redirect_stdout(output):
                code = distance.main(args)

        self.assertEqual(code, 2)
        self.assertEqual(json.loads(output.getvalue())["status"], "checks_failed")


if __name__ == "__main__":
    unittest.main()
