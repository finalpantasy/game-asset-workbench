"""Exercise MCP stdio and, with GAW_TEST_BIN set, the native tool behind it."""

import json
import os
import runpy
import struct
import subprocess
import sys
import unittest
import zlib
from pathlib import Path
from tempfile import TemporaryDirectory


SERVER = Path(__file__).with_name("gaw_mcp.py")
NATIVE = os.environ.get("GAW_TEST_BIN")


def request(ident, method, **params):
    return {"jsonrpc": "2.0", "id": ident, "method": method, "params": params}


def call(ident, name, **arguments):
    return request(ident, "tools/call", name=name, arguments=arguments)


def png(path, color, pixels, width=2, height=1):
    def chunk(tag, data):
        complete = tag + data
        return struct.pack(">I", len(data)) + complete + struct.pack(">I", zlib.crc32(complete))

    header = struct.pack(">IIBBBBB", width, height, 8, color, 0, 0, 0)
    stride = len(pixels) // height
    raw = b"".join(b"\x00" + bytes(pixels[start:start + stride]) for start in range(0, len(pixels), stride))
    path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
                     + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


class McpTest(unittest.TestCase):
    def exchange(self, root, messages, native=None, launch=(), timeout=30):
        argv = [sys.executable, "-B", str(SERVER), "--root", str(root)]
        if native:
            argv.extend(["--gaw", native])
        argv.extend(launch)
        transcript = "\n".join(map(json.dumps, messages)) + "\n"
        process = subprocess.run(argv, input=transcript, capture_output=True, text=True, timeout=timeout)
        self.assertEqual(process.returncode, 0, process.stderr)
        return {row["id"]: row for row in map(json.loads, process.stdout.splitlines())}

    def test_discovery_and_project_path_scope(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            (root / "a.png").touch()
            replies = self.exchange(root, [
                request(1, "initialize", protocolVersion="2025-11-25"),
                {"jsonrpc": "2.0", "method": "notifications/initialized"},
                request(2, "tools/list"),
                call(3, "gaw_texture_mask_check", before="a.png", after="a.png", mask="../private.png"),
                call(4, "gaw_extract_texture", model="a.png", image_index=0, output="a.png"),
                call(5, "gaw_audio_loop", audio="a.png", executable="unexpected"),
                call(6, "gaw_ffix_search", query="fixture", library="third-party"),
            ])
            self.assertEqual(replies[1]["result"]["protocolVersion"], "2025-11-25")
            self.assertEqual(len(replies), 6)
            listed = {tool["name"] for tool in replies[2]["result"]["tools"]}
            self.assertTrue({"gaw_texture_mask_check", "gaw_face_fit_setup", "gaw_face_fit",
                             "gaw_audio_loop", "gaw_audio_rank", "gaw_audio_profile",
                             "gaw_audio_restore_check"} <= listed)
            for i in (3, 4, 5, 6):
                self.assertTrue(replies[i]["result"]["isError"])

    @unittest.skipUnless(NATIVE, "Set GAW_TEST_BIN to a built gaw executable")
    def test_stdio_returns_a_native_policy_violation_as_data(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            png(root / "before.png", 6, [25, 50, 75, 255] * 2)
            png(root / "after.png", 6, [25, 50, 75, 255, 100, 50, 75, 255])
            png(root / "mask.png", 0, [255, 0])
            reply = self.exchange(root, [
                call(1, "gaw_texture_mask_check", before="before.png", after="after.png", mask="mask.png"),
            ], NATIVE)
            result = reply[1]["result"]["structuredContent"]
            self.assertEqual(result["exit_code"], 2)
            self.assertEqual(result["report"]["changed_outside_mask"], {"pixels": 1, "bbox": [1, 0, 2, 1]})

    @unittest.skipUnless(NATIVE, "Set GAW_TEST_BIN to a built gaw executable")
    def test_native_request_and_pattern_reports(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            (root / "request.json").write_text('{"note":"fixture paint request"}')
            fixture = runpy.run_path(str(SERVER.parent / "prop_portability/make_fixture.py"))
            (root / "fixture.glb").write_bytes(fixture["model_bytes"]())
            reply = self.exchange(root, [
                call(1, "gaw_request", request="request.json"),
                call(2, "gaw_pattern", model="fixture.glb", output="pattern", size=256),
            ], NATIVE)
            requested = reply[1]["result"]["structuredContent"]
            self.assertEqual(requested["report"]["note"], "fixture paint request")
            layout = reply[2]["result"]["structuredContent"]
            self.assertTrue(layout["report"]["passed"])

    @unittest.skipUnless(NATIVE, "Set GAW_TEST_BIN to a built gaw executable")
    def test_ffix_queries_use_the_library_chosen_at_launch(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            index = root / "library/index"
            index.mkdir(parents=True)
            (index / "query.py").write_text(
                "import json, os, sys\n"
                "action = sys.argv[2]\n"
                "entry = {'action': action, 'read_only': os.environ['FFIX_REFERENCE_READ_ONLY']}\n"
                "print(json.dumps([entry] if action == 'search' else entry))\n",
                encoding="utf-8",
            )
            replies = self.exchange(root, [
                call(1, "gaw_ffix_search", query="fixture"),
                call(2, "gaw_ffix_field", id="1"),
                call(3, "gaw_ffix_model", key="2"),
            ], NATIVE, launch=("--ffix-library", str(index.parent)))
            for ident, action in enumerate(("search", "field", "model"), start=1):
                report = replies[ident]["result"]["structuredContent"]["report"]
                self.assertEqual(report[0] if action == "search" else report,
                                 {"action": action, "read_only": "1"})

    @unittest.skipUnless(NATIVE, "Set GAW_TEST_BIN to a built gaw executable")
    def test_terrain_workflow_reports_a_gate_failure_and_preserves_zero_mask(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            (root / "mask.f32").write_bytes(struct.pack("<4096f", *([0.0] * 2048 + [1.0] * 2048)))
            (root / "taken.f32").write_bytes(b"leave this file alone")
            height = "field/bumps.hf.json"
            replies = self.exchange(root, [
                call(1, "gaw_terrain_synth", kind="bumps", output="field", nx=64, nz=64, origin="-32,-32"),
                call(2, "gaw_terrain_artifacts", heightfield=height, output="gate", window=32, periodic_max=0.1),
                call(3, "gaw_terrain_artifacts", heightfield=height, output="bad", window=3),
                call(4, "gaw_terrain_erode", heightfield=height, output="eroded", mask="mask.f32",
                     droplets=100, thermal_iters=1),
                call(5, "gaw_terrain_section", heightfield=height, output="section", line="-24,-24;180,180"),
                call(6, "gaw_terrain_shade", heightfield=height, output="shade.png",
                     overlay="eroded/flow.hf.json", overlay_mode="log"),
                call(7, "gaw_terrain_convert", heightfield=height, output="converted.png"),
                call(8, "gaw_terrain_convert", heightfield="converted.png", output="reimport.hf.json",
                     min=14, max=26, cell=4),
                call(9, "gaw_terrain_convert", heightfield=height, output="taken.hf.json"),
            ], NATIVE)
            data = {ident: replies[ident]["result"]["structuredContent"] for ident in (1, 2, 4, 5, 6, 7, 8)}
            self.assertIn(height, data[1]["artifacts"])
            self.assertEqual(data[2]["exit_code"], 1)
            self.assertFalse(data[2]["report"]["pass"])
            self.assertIn("gate/artifacts-overlay.png", data[2]["artifacts"])
            self.assertTrue(replies[3]["result"]["isError"])
            self.assertEqual(data[4]["report"]["mask0_cells"], 2048)
            self.assertEqual(data[4]["report"]["max_change_where_mask0_m"], 0)
            self.assertGreater(data[5]["report"]["profile_summary"]["length_m"], 0)
            self.assertTrue((root / "shade.png").is_file())
            self.assertEqual(Path(data[8]["outputs"]["samples"]).name, "reimport.f32")
            self.assertTrue(replies[9]["result"]["isError"])
            self.assertEqual((root / "taken.f32").read_bytes(), b"leave this file alone")

    @unittest.skipUnless(NATIVE, "Set GAW_TEST_BIN to a built gaw executable")
    def test_bake_workflow_keeps_reports_and_project_safe_output_names(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            fixture = runpy.run_path(str(SERVER.parent / "prop_portability/make_fixture.py"))
            model = fixture["model_bytes"]()
            (root / "crate.glb").write_bytes(model)
            (root / "unsafe.glb").write_bytes(model.replace(b"crate.png", b"../ab.png"))
            png(root / "mask.png", 0, bytes(64 * 64), width=64, height=64)
            replies = self.exchange(root, [
                call(1, "gaw_bake_guide", model="crate.glb", output="guide", size=256,
                     views=["front", "oblique=35,10"]),
                call(2, "gaw_bake_register", model="crate.glb", output="register", view_dir="guide",
                     paints={"front": "guide/front-guide.png", "oblique": "guide/oblique-guide.png"}),
                call(3, "gaw_bake_demo", model="crate.glb", output="demo", size=256,
                     views=["front"], mask_part="other"),
                call(4, "gaw_bake_paint", model="crate.glb", output="paint", view_dir="demo/views",
                     paints={"front": "demo/inputs/front-painted.png"}, mask_meshes=["Crate"],
                     leak_check=True),
                call(5, "gaw_pattern", model="crate.glb", output="layout", size=256),
                call(6, "gaw_bake_roundtrip", model="crate.glb", pattern="layout/crate-pattern.glb",
                     output="roundtrip", size=128, up=1),
                call(7, "gaw_bake_guide", model="crate.glb", output="bad-guide", views=["../bad=0,0"]),
                call(8, "gaw_bake_paint", model="unsafe.glb", output="bad-atlas", view_dir="guide",
                     paints={"front": "guide/front-guide.png"}),
                call(9, "gaw_bake_paint", model="crate.glb", output="protected", view_dir="demo/views",
                     paints={"front": "demo/inputs/front-painted.png"}, masks={"crate": "mask.png"},
                     no_seam=True, pad=0, leak_check=True),
            ], NATIVE, timeout=60)
            data = {ident: replies[ident]["result"]["structuredContent"] for ident in range(1, 7)}
            self.assertIn("guide/oblique-view.json", data[1]["artifacts"])
            self.assertEqual(set(data[2]["report"]["views"]), {"front", "oblique"})
            self.assertIn("demo/bake-report.json", data[3]["artifacts"])
            self.assertTrue(data[4]["verification"]["passed"])
            self.assertGreater(data[4]["verification"]["texels_changed_total"], 0)
            self.assertEqual(data[4]["verification"]["texels_changed_outside_mask"], 0)
            self.assertTrue(data[5]["report"]["passed"])
            self.assertIn("texel_error_vs_truth", data[6]["report"])
            protected = replies[9]["result"]["structuredContent"]["verification"]
            self.assertEqual(protected["texels_changed_total"], 0)
            self.assertEqual(protected["texels_changed_outside_mask"], 0)
            for ident, directory in [(7, "bad-guide"), (8, "bad-atlas")]:
                self.assertTrue(replies[ident]["result"]["isError"])
                self.assertFalse((root / directory).exists())


if __name__ == "__main__":
    unittest.main()
