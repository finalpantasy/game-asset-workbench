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


TOOLS = Path(__file__).parent
SERVER = TOOLS / "gaw_mcp.py"
FIXTURE = TOOLS / "prop_portability/make_fixture.py"
NATIVE = os.environ.get("GAW_TEST_BIN")
BLENDER = os.environ.get("GAW_TEST_BLENDER")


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


def skinned_fixture(crate, *, bad_weights=False, texture="crate.png"):
    """Attach one animated joint to the generated crate."""
    doc_len = struct.unpack_from("<I", crate, 12)[0]
    doc = json.loads(crate[20:20 + doc_len])
    data = bytearray(crate[28 + doc_len:])

    def accessor(values, fmt, component, shape, count):
        data.extend(bytes(-len(data) % 4))
        packed = struct.pack(f"<{len(values)}{fmt}", *values)
        doc["bufferViews"].append({"buffer": 0, "byteOffset": len(data), "byteLength": len(packed)})
        data.extend(packed)
        doc["accessors"].append({"bufferView": len(doc["bufferViews"]) - 1,
                                 "componentType": component, "type": shape, "count": count})
        return len(doc["accessors"]) - 1

    identity = [float(i % 5 == 0) for i in range(16)]
    count = doc["accessors"][0]["count"]
    attributes = doc["meshes"][0]["primitives"][0]["attributes"]
    attributes["JOINTS_0"] = accessor([0, 0, 0, 0] * count, "H", 5123, "VEC4", count)
    weights = [1.0, 0, 0, 0] * count
    if bad_weights:
        weights[0] = 0.25
    attributes["WEIGHTS_0"] = accessor(weights, "f", 5126, "VEC4", count)
    binds = accessor(identity, "f", 5126, "MAT4", 1)
    times = accessor([0.0, 1.0], "f", 5126, "SCALAR", 2)
    doc["accessors"][times].update(min=[0.0], max=[1.0])
    translations = accessor([0, 0, 0, 0, 0.2, 0], "f", 5126, "VEC3", 2)
    doc["nodes"][0]["skin"] = 0
    doc["nodes"].append({"name": "bone000"})
    doc["scenes"][0]["nodes"].append(1)
    doc["skins"] = [{"joints": [1], "inverseBindMatrices": binds, "skeleton": 1}]
    doc["animations"] = [{"name": "Fixture move",
                          "samplers": [{"input": times, "output": translations}],
                          "channels": [{"sampler": 0, "target": {"node": 1, "path": "translation"}}]}]
    doc["images"][0]["name"] = texture
    doc["buffers"][0]["byteLength"] = len(data)
    encoded = json.dumps(doc, separators=(",", ":")).encode()
    encoded += b" " * (-len(encoded) % 4)
    return (struct.pack("<4sIIII", b"glTF", 2, 28 + len(encoded) + len(data), len(encoded), 0x4E4F534A)
            + encoded + struct.pack("<II", len(data), 0x004E4942) + data)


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
                             "gaw_audio_restore_check", "gaw_weights", "gaw_deform_check", "gaw_fbx",
                             "gaw_character_scene"} <= listed)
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
            fixture = runpy.run_path(str(FIXTURE))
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


    @unittest.skipUnless(NATIVE and BLENDER, "Set GAW_TEST_BIN and GAW_TEST_BLENDER")
    def test_character_scene_reopens_with_one_rig_and_editable_layers(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            crate = runpy.run_path(str(FIXTURE))["model_bytes"]()
            rig = skinned_fixture(crate)
            (root / "body.glb").write_bytes(rig)
            (root / "face.glb").write_bytes(crate)
            (root / "hair.glb").write_bytes(crate)
            (root / "armor.glb").write_bytes(rig)
            png(root / "front.png", 6, [180, 100, 40, 255] * 10000, 100, 100)
            png(root / "side.png", 6, [40, 100, 180, 255] * 10000, 100, 100)
            anchors = {"crown": [50, 10], "ground": [50, 90]}
            points = [[25, 50], [75, 50]]
            (root / "marks.json").write_text(json.dumps({
                "height": 1.8, "tolerance_percent": 2, "front": anchors, "side": anchors,
                "sections": [{"name": "Waist", "front": points, "side": points}],
            }), encoding="utf-8")
            replies = self.exchange(root, [
                call(1, "gaw_character_references", front="front.png", side="side.png",
                     landmarks="marks.json", output="refs"),
                call(2, "gaw_character_scene", references="refs", body="body.glb", face="face.glb",
                     face_bone="bone000", hair="hair.glb", hair_bone="bone000", armor="armor.glb", output="scene"),
                call(3, "gaw_character_scene", references="refs", body="body.glb", hair="hair.glb",
                     hair_bone="absent", output="invalid"),
            ], NATIVE, launch=("--blender", BLENDER), timeout=180)
            self.assertFalse(replies[2]["result"].get("isError"), replies[2])
            result = replies[2]["result"]["structuredContent"]
            self.assertEqual(set(result["artifacts"]), {"scene/character.blend", "scene/character-scene.json"})
            report = result["report"]
            self.assertTrue(report["readback"]["passed"])
            self.assertEqual(report["readback"]["packed_views"], 2)
            self.assertEqual(report["readback"]["armatures"], 1)
            self.assertEqual(set(report["layers"]), {"Body", "Face", "Hair", "Armor"})
            self.assertEqual(report["layers"]["Hair"]["binding"], "rigid")
            self.assertEqual(report["layers"]["Armor"]["binding"], "weights")
            self.assertAlmostEqual(report["body_fit"]["height"], 1.8)
            self.assertAlmostEqual(report["sections"][0]["body_width"], 1.8, places=5)
            self.assertTrue(replies[3]["result"]["isError"])
            self.assertFalse((root / "invalid/character.blend").exists())
            self.assertEqual((root / "body.glb").read_bytes(), rig)
            self.assertEqual((root / "hair.glb").read_bytes(), crate)
            pose_test = """
import bpy
from mathutils import Vector

rig, = (obj for obj in bpy.context.scene.objects if obj.type == 'ARMATURE')
parts = [next(iter(bpy.data.collections[name].objects)) for name in ('Face', 'Hair', 'Armor')]
body, = (obj for obj in bpy.data.collections['Body'].objects if obj.type == 'MESH')
rig.animation_data_clear()
rig.data.pose_position = 'POSE'
def points():
    bpy.context.view_layer.update()
    graph = bpy.context.evaluated_depsgraph_get()
    return [obj.matrix_world @ obj.data.vertices[0].co
            for obj in (source.evaluated_get(graph) for source in [body, *parts])]
rest = points()
rig.pose.bones['bone000'].location = Vector((0.15, 0.0, 0.0))
delta = [b - a for a, b in zip(rest, points())]
assert delta[0].length > 0.1
assert all((value - delta[0]).length < 1e-5 for value in delta[1:]), delta
print('All four layers follow the shared rig')
"""
            result = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--disable-autoexec", str(root / "scene/character.blend"),
                 "--python-exit-code", "1", "--python-expr", pose_test],
                capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=60,
                creationflags=subprocess.BELOW_NORMAL_PRIORITY_CLASS if os.name == "nt" else 0,
            )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn("All four layers follow the shared rig", result.stdout)

    @unittest.skipUnless(NATIVE, "Set GAW_TEST_BIN to a built gaw executable")
    def test_character_references_align_views_and_keep_disagreements(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            png(root / "front.png", 6, [180, 100, 40, 255] * (120 * 160), 120, 160)
            png(root / "side.png", 6, [40, 100, 180, 255] * (160 * 240), 160, 240)
            spec = {
                "height": 1.8,
                "tolerance_percent": 2.0,
                "front": {"crown": [58, 20], "ground": [60, 140]},
                "side": {"crown": [80, 40], "ground": [80, 220]},
                "sections": [
                    {"name": "Shoulders", "front": [[40, 60], [80, 60]],
                     "side": [[60, 100], [105, 100]]},
                    {"name": "Hips", "front": [[42, 100], [78, 100]],
                     "side": [[65, 170], [99, 170]]},
                ],
            }
            (root / "landmarks.json").write_text(json.dumps(spec), encoding="utf-8")
            invalid = {**spec, "side": {**spec["side"], "crown": [161, 40]}}
            (root / "invalid.json").write_text(json.dumps(invalid), encoding="utf-8")
            paths = {"front": "front.png", "side": "side.png"}
            replies = self.exchange(root, [
                call(1, "gaw_character_references", **paths, landmarks="landmarks.json", output="refs"),
                call(2, "gaw_character_references", **paths, landmarks="invalid.json", output="invalid"),
                call(3, "gaw_character_references", **paths, landmarks="landmarks.json", output="refs"),
            ], NATIVE)
            self.assertFalse(replies[1]["result"].get("isError"), replies[1])
            result = replies[1]["result"]["structuredContent"]
            self.assertFalse(result["report"]["aligned"])
            shoulders, hips = result["report"]["sections"]
            self.assertAlmostEqual(shoulders["width"], 0.6)
            self.assertAlmostEqual(shoulders["depth"], 0.45)
            self.assertAlmostEqual(shoulders["front_z"], 1.2)
            self.assertTrue(shoulders["within_tolerance"])
            self.assertAlmostEqual(hips["height_difference"], 0.1)
            self.assertFalse(hips["within_tolerance"])
            self.assertEqual(set(result["artifacts"]), {
                "refs/aligned-front.png", "refs/aligned-side.png", "refs/reference-sheet.png",
                "refs/landmarks.json", "refs/reference-report.json",
            })
            for name in ("aligned-front.png", "aligned-side.png"):
                self.assertEqual(struct.unpack_from(">II", (root / "refs" / name).read_bytes(), 16),
                                 (768, 768))
            self.assertTrue(replies[2]["result"]["isError"])
            self.assertTrue(replies[3]["result"]["isError"])
            self.assertFalse((root / "invalid").exists())
            self.assertEqual(json.loads((root / "refs/landmarks.json").read_text(encoding="utf-8")), spec)

    @unittest.skipUnless(NATIVE, "Set GAW_TEST_BIN to a built gaw executable")
    def test_character_workflow_adopts_rig_checks_motion_and_reads_back_fbx(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            crate = runpy.run_path(str(FIXTURE))["model_bytes"]()
            reference = skinned_fixture(crate)
            (root / "bare.glb").write_bytes(crate)
            (root / "rig.glb").write_bytes(reference)
            (root / "fault.glb").write_bytes(skinned_fixture(crate, bad_weights=True))
            (root / "unsafe.glb").write_bytes(skinned_fixture(crate, texture="../outside.png"))
            (root / "reserved.glb").write_bytes(skinned_fixture(crate, texture="NUL.texture.png"))
            weighted = "transfer/weighted.glb"
            replies = self.exchange(root, [
                call(1, "gaw_weights", model="bare.glb", reference="rig.glb",
                     output="transfer", adopt_skeleton=True),
                call(2, "gaw_deform_check", model=weighted, reference="rig.glb",
                     output="deform", steps=3, size=120),
                call(3, "gaw_deform_check", model="fault.glb", reference="rig.glb",
                     output="fault", steps=3, size=120),
                call(4, "gaw_deform_check", model="bare.glb", output="invalid"),
                call(5, "gaw_fbx", model=weighted, output="export", geo_id=7),
                call(6, "gaw_fbx", model="unsafe.glb", output="unsafe"),
                call(7, "gaw_weights", model="bare.glb", reference="rig.glb",
                     output="transfer", adopt_skeleton=True),
                call(8, "gaw_fbx", model="reserved.glb", output="reserved"),
            ], NATIVE, timeout=90)
            for ident in (1, 2, 3, 5):
                self.assertFalse(replies[ident]["result"].get("isError"), replies[ident])
            result = {ident: replies[ident]["result"]["structuredContent"] for ident in (1, 2, 3, 5)}
            adopted = result[1]["report"]["skeleton"]["adopted_from_reference"]
            self.assertEqual(adopted["clips"], ["Fixture move"])
            self.assertEqual(adopted["joints"], 1)
            self.assertIn(weighted, result[1]["artifacts"])
            self.assertTrue(result[2]["report"]["pass"])
            self.assertGreaterEqual(result[2]["report"]["frames"]["posed"], 3)
            self.assertFalse(result[3]["report"]["pass"])
            self.assertEqual(result[3]["exit_code"], 1)
            self.assertIn("fault/sheet-weights.png", result[3]["artifacts"])
            self.assertTrue(result[5]["report"]["passed"])
            self.assertIn("export/7.fbx", result[5]["artifacts"])
            self.assertEqual(len(result[5]["report"]["views"]), 5)
            for ident in (4, 6, 7, 8):
                self.assertTrue(replies[ident]["result"]["isError"], replies[ident])
            for ident in (6, 8):
                self.assertIn("texture name", replies[ident]["result"]["content"][0]["text"].lower())
            self.assertFalse((root / "outside.png").exists())
            self.assertEqual((root / "bare.glb").read_bytes(), crate)
            self.assertEqual((root / "rig.glb").read_bytes(), reference)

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
            fixture = runpy.run_path(str(FIXTURE))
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
