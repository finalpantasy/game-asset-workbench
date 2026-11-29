"""Exercise MCP stdio and, with GAW_TEST_BIN set, the native tool behind it."""

import hashlib
import importlib.util
import json
import os
import runpy
import shutil
import struct
import subprocess
import sys
import unittest
import zlib
from pathlib import Path
from tempfile import TemporaryDirectory


TOOLS = Path(__file__).parent
SERVER = Path(os.environ.get("GAW_TEST_SERVER", TOOLS / "gaw_mcp.py"))
FIXTURE = TOOLS / "prop_portability/make_fixture.py"
NATIVE = os.environ.get("GAW_TEST_BIN")
BLENDER = os.environ.get("GAW_TEST_BLENDER")
NODE = shutil.which("node")
HAIR_PYTHON = all(importlib.util.find_spec(name) for name in ("numpy", "PIL", "scipy"))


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


def uv_mask_fixture(root, width=8, height=4):
    png(root / "atlas.png", 6, [150, 100, 60, 255] * (width * height), width, height)
    quad = [0, 1, 2, 0, 2, 3]
    blob = bytearray()
    views, accessors = [], []

    def view(data):
        blob.extend(bytes(-len(blob) % 4))
        views.append({"buffer": 0, "byteOffset": len(blob), "byteLength": len(data)})
        blob.extend(data)
        return len(views) - 1

    def attr(values, fmt, component, kind, count):
        accessors.append({"bufferView": view(struct.pack(f"<{len(values)}{fmt}", *values)),
                          "componentType": component, "type": kind, "count": count})
        return len(accessors) - 1

    positions = attr([0, 0, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0], "f", 5126, "VEC3", 4)
    first_uv = attr([0, 0, .75, 0, .75, 1, 0, 1], "f", 5126, "VEC2", 4)
    second_uv = attr([0, 0, .5, 0, .5, 1, 0, 1], "f", 5126, "VEC2", 4)
    indices = attr(quad, "H", 5123, "SCALAR", 6)
    image_view = view((root / "atlas.png").read_bytes())
    doc = {
        "asset": {"version": "2.0"},
        "meshes": [
            {"name": "Body", "primitives": [{"attributes": {"POSITION": positions, "TEXCOORD_0": first_uv},
                                              "indices": indices, "material": 0}]},
            {"name": "Hair", "primitives": [{
                "attributes": {"POSITION": positions, "TEXCOORD_0": first_uv, "TEXCOORD_1": second_uv},
                "indices": indices,
                "extensions": {"KHR_materials_variants": {"mappings": [{"material": 1, "variants": [0]}]}},
            }]},
        ],
        "extensions": {"KHR_materials_variants": {"variants": [{"name": "Alt"}]}},
        "materials": [
            {"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}},
            {"normalTexture": {"index": 0, "extensions": {
                "KHR_texture_transform": {"texCoord": 1, "offset": [.5, 0]},
            }}},
        ],
        "samplers": [{"wrapS": 33071, "wrapT": 33071}],
        "textures": [{"source": 0, "sampler": 0}],
        "images": [{"bufferView": image_view, "mimeType": "image/png"}],
        "bufferViews": views, "accessors": accessors, "buffers": [{"byteLength": len(blob)}],
    }
    encoded = json.dumps(doc, separators=(",", ":")).encode()
    encoded += b" " * (-len(encoded) % 4)
    blob.extend(bytes(-len(blob) % 4))
    (root / "overlap.glb").write_bytes(
        struct.pack("<4sIIII", b"glTF", 2, 28 + len(encoded) + len(blob), len(encoded), 0x4E4F534A)
        + encoded + struct.pack("<II", len(blob), 0x004E4942) + blob
    )


def sculpt_motion_fixture(root):
    stock = skinned_fixture(runpy.run_path(str(FIXTURE))["model_bytes"]())
    size = struct.unpack_from("<I", stock, 12)[0]
    doc = json.loads(stock[20:20 + size])
    binary = bytearray(stock[28 + size:])
    animation = doc["animations"][0]
    animation["channels"][0]["target"]["path"] = "scale"
    samples = doc["accessors"][animation["samplers"][0]["output"]]
    view = doc["bufferViews"][samples["bufferView"]]
    struct.pack_into("<6f", binary, view["byteOffset"], 1, 1, 1, 3, 1, 1)
    meta = json.dumps(doc, separators=(",", ":")).encode()
    meta += b" " * (-len(meta) % 4)
    (root / "stock.glb").write_bytes(
        struct.pack("<4sIIII", b"glTF", 2, 28 + len(meta) + len(binary), len(meta), 0x4E4F534A)
        + meta + struct.pack("<II", len(binary), 0x004E4942) + binary
    )
    recipe = {"schema_version": 1, "steps": [{
        "kind": "brush", "center": [-1, -1, 1], "radius": 0.3,
        "brush": {"mode": "grab", "offset": [-0.9, 0, 0]},
    }]}
    (root / "sculpt.json").write_text(json.dumps(recipe), encoding="utf-8")


class McpTest(unittest.TestCase):
    @unittest.skipUnless(NATIVE, "Set GAW_TEST_BIN to a built gaw executable")
    def test_sculpt_replays_a_local_welded_edit_and_preserves_skin_and_clips(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            stock = skinned_fixture(runpy.run_path(str(FIXTURE))["model_bytes"]())
            (root / "stock.glb").write_bytes(stock)
            meta_len = struct.unpack_from("<I", stock, 12)[0]
            multi = json.loads(stock[20:20 + meta_len])
            multi["meshes"].append({**multi["meshes"][0], "name": "Welded neighbor"})
            meta = json.dumps(multi, separators=(",", ":")).encode()
            meta += b" " * (-len(meta) % 4)
            chunk = stock[20 + meta_len:]
            (root / "shared.glb").write_bytes(
                struct.pack("<4sIIII", b"glTF", 2, 20 + len(meta) + len(chunk), len(meta), 0x4E4F534A) + meta + chunk
            )
            recipe = {"schema_version": 1, "steps": [{
                "kind": "brush", "center": [-1, -1, 1], "radius": 0.3, "meshes": [0],
                "brush": {"mode": "grab", "offset": [0, 0.2, 0]},
            }]}
            (root / "edit.json").write_text(json.dumps(recipe), encoding="utf-8")
            stale = {"schema_version": 1, "steps": [{"kind": "vertices", "changes": [
                {"anchor": [0, 0], "from": [0, 0, 0], "to": [1, 1, 1]},
            ]}]}
            (root / "stale.json").write_text(json.dumps(stale), encoding="utf-8")
            replies = self.exchange(root, [
                call(1, "gaw_sculpt", model="stock.glb", recipe="edit.json", output="edit", review_clip="Fixture move"),
                call(2, "gaw_sculpt", model="stock.glb", recipe="edit/sculpt.json", output="replay"),
                call(3, "gaw_sculpt", model="stock.glb", recipe="stale.json", output="stale"),
                call(4, "gaw_clips", model="edit/edited.glb", clip="Fixture move"),
                call(5, "gaw_sculpt", model="shared.glb", recipe="edit.json", output="locked"),
            ], NATIVE)
            report = replies[1]["result"]["structuredContent"]["report"]
            self.assertEqual(report["moved_groups"], 1)
            self.assertEqual(report["moved_vertices"], 3)
            self.assertTrue(report["non_shape_data_verified"])
            self.assertEqual(report["collapsed_triangles"], 0)
            self.assertEqual(report["motion"]["worsened_edges"], 0)
            self.assertEqual((root / "edit/edited.glb").read_bytes(), (root / "replay/edited.glb").read_bytes())
            self.assertEqual((root / "stock.glb").read_bytes(), stock)
            self.assertTrue(replies[3]["result"]["isError"])
            self.assertFalse((root / "stale").exists())
            self.assertFalse(replies[4]["result"].get("isError"), replies[4])
            self.assertTrue(replies[5]["result"]["isError"], replies[5])
            self.assertFalse((root / "locked").exists())

    @unittest.skipUnless(NATIVE, "Set GAW_TEST_BIN to a built gaw executable")
    def test_sculpt_motion_review_finds_extra_strain_on_the_same_edge(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            sculpt_motion_fixture(root)
            common = dict(model="stock.glb", recipe="sculpt.json", review_samples=4)
            replies = self.exchange(root, [
                call(1, "gaw_sculpt", output="review", review_clip="Fixture move", **common),
                call(2, "gaw_sculpt", output="invalid", review_clip="Missing", **common),
            ], NATIVE)
            motion = replies[1]["result"]["structuredContent"]["report"]["motion"]
            self.assertEqual(motion["samples"], 4)
            self.assertGreater(motion["worsened_edges"], 0)
            self.assertGreater(motion["peak"]["factor"], 1.25)
            self.assertAlmostEqual(motion["peak"]["time"], 0.75)
            self.assertEqual(motion["peak"]["mesh"], 0)
            self.assertTrue(replies[2]["result"]["isError"])
            self.assertFalse((root / "invalid").exists())

    @unittest.skipUnless(NATIVE, "Set GAW_TEST_BIN to a built gaw executable")
    def test_texture_uv_mask_locks_shared_and_filtered_texels(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            uv_mask_fixture(root)
            args = dict(model="overlap.glb", image_index=0, mesh_index=0)
            replies = self.exchange(root, [
                call(1, "gaw_texture_uv_mask", output="kit", **args),
                call(2, "gaw_texture_uv_mask", output="invalid", **{**args, "mesh_index": 1}),
                call(3, "gaw_texture_uv_mask", output="kit", **args),
            ], NATIVE)
            output = replies[1]["result"]["structuredContent"]
            report = output["report"]
            self.assertEqual(report["selected_texels"], 24)
            self.assertEqual(report["shared_texels"], 8)
            self.assertEqual(report["filter_guard_texels"], 4)
            self.assertEqual(report["paintable_texels"], 12)
            self.assertEqual([row["mesh_index"] for row in report["blockers"]], [1])
            self.assertEqual((root / "kit/atlas.png").read_bytes(), (root / "atlas.png").read_bytes())
            self.assertTrue(replies[2]["result"]["isError"])
            self.assertTrue(replies[3]["result"]["isError"])
            self.assertFalse((root / "invalid").exists())

    @unittest.skipUnless(NATIVE, "Set GAW_TEST_BIN to a built gaw executable")
    def test_texture_paint_replays_a_masked_recipe(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            rows = [[12, 23, 34, 193], [28, 51, 135, 255], [70, 88, 96, 147], [40, 21, 13, 255]]
            png(root / "atlas.png", 6, sum(rows, []) * 3, 4, 3)
            png(root / "mask.png", 0, [0] * 4 + [255, 0, 255, 255] + [0] * 4, 4, 3)
            recipe = {
                "schema_version": 1, "size": [4, 3], "strokes": [
                    {"points": [[0.5, 1.5]], "radius": 0.5, "opacity": 1,
                     "brush": {"mode": "paint", "color": [190, 120, 60]}},
                    {"points": [[2.5, 1.5], [3.5, 1.5]], "radius": 0.5, "opacity": 1,
                     "brush": {"mode": "clone", "offset": [-2, 0]}},
                ],
            }
            (root / "edits.json").write_text(json.dumps(recipe), encoding="utf-8")
            (root / "wrong.json").write_text(json.dumps({**recipe, "size": [3, 4]}), encoding="utf-8")
            job = dict(source="atlas.png", mask="mask.png", recipe="edits.json")
            replies = self.exchange(root, [
                call(1, "gaw_texture_paint", output="painted", **job),
                call(2, "gaw_texture_paint", output="painted", **job),
                call(3, "gaw_texture_paint", source=job["source"], mask="painted/mask.png",
                     recipe="painted/strokes.json", output="replay"),
                call(4, "gaw_texture_paint", source=job["source"], mask=job["mask"],
                     recipe="wrong.json", output="wrong"),
            ], NATIVE)
            report = replies[1]["result"]["structuredContent"]["report"]
            self.assertTrue(report["readback_verified"])
            self.assertEqual(report["stroke_count"], 2)
            self.assertEqual(report["mask_check"]["changed_inside_mask"], 3)
            self.assertEqual(report["mask_check"]["violations"], [])
            self.assertTrue(replies[2]["result"]["isError"])
            self.assertFalse(replies[3]["result"].get("isError"), replies[3])
            self.assertTrue(replies[4]["result"]["isError"])
            self.assertFalse((root / "wrong").exists())
            for name in ("painted.png", "mask.png", "strokes.json", "texture-paint.json"):
                self.assertEqual((root / "painted" / name).read_bytes(), (root / "replay" / name).read_bytes())

    @unittest.skipUnless(NATIVE, "Set GAW_TEST_BIN to a built gaw executable")
    def test_scene_patch_fits_a_crop_and_cleans_connected_edges(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            png(root / "source.png", 6, [80, 50, 30, 255] * 12, 4, 3)
            edge = [36, 135, 70, 255, 230, 15, 190, 128, 255, 0, 255, 0]
            png(root / "replacement.png", 6, edge * 2, 3, 2)
            png(root / "mask.png", 0, [255, 255], 1, 2)
            job = dict(source="source.png", patch="replacement.png", mask="mask.png",
                       at="3,1", fit="1,2", defringe=1, strength=0)
            replies = self.exchange(root, [
                call(1, "gaw_scene_patch", output="fixed", **job),
                call(2, "gaw_scene_patch", output="overflow", **{**job, "fit": "999999999,2"}),
                call(3, "gaw_scene_patch", output="wrong-mask", **{**job, "at": "0,0", "fit": "2,2"}),
                call(4, "gaw_scene_patch", output="wrong-radius", **{**job, "defringe": 65}),
            ], NATIVE)
            report = replies[1]["result"]["structuredContent"]["report"]
            self.assertEqual(report["replacement_size"], [3, 2])
            self.assertEqual(report["patch_size"], [1, 2])
            self.assertEqual(report["edge_pixels_cleaned"], 2)
            self.assertEqual(report["protected_pixels"], 10)
            self.assertTrue(report["readback_verified"])
            self.assertEqual(struct.unpack_from(">II", (root / "fixed/scene.png").read_bytes(), 16), (4, 3))
            self.assertEqual(struct.unpack_from(">II", (root / "fixed/mask.png").read_bytes(), 16), (1, 2))
            for ident, name in [(2, "overflow"), (3, "wrong-mask"), (4, "wrong-radius")]:
                self.assertTrue(replies[ident]["result"]["isError"], replies[ident])
                self.assertFalse((root / name).exists())

    @unittest.skipUnless(NATIVE, "Set GAW_TEST_BIN to a built gaw executable")
    def test_scene_patch_exports_pixels_and_a_replayable_mask(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            png(root / "source.png", 6, [132, 98, 67, 255] * 24, 6, 4)
            png(root / "patch.png", 6, [175, 76, 145, 255] * 6, 3, 2)
            png(root / "mask.png", 0, [0, 128, 255, 255, 255, 0], 3, 2)
            inputs = ["source.png", "patch.png", "mask.png"]
            original = [(root / name).read_bytes() for name in inputs]
            options = dict(source=inputs[0], patch=inputs[1], mask=inputs[2], at="2,1")
            replies = self.exchange(root, [
                call(1, "gaw_scene_patch", output="matched", **options),
                call(2, "gaw_scene_patch", output="matched", **options),
                call(3, "gaw_scene_patch", output="invalid", source_sample="0,0,2,2", **options),
                call(4, "gaw_scene_patch", output="outside", **{**options, "at": "5,1"}),
            ], NATIVE)
            answer = replies[1]["result"]["structuredContent"]
            report = answer["report"]
            self.assertTrue(report["readback_verified"])
            self.assertEqual(report["changed_pixels"], 4)
            self.assertEqual(report["protected_pixels"], 20)
            self.assertEqual((report["alpha_changes"], report["changed_outside_mask"]), (0, 0))
            self.assertLess(report["chroma_shift_ab"][0], 0)
            self.assertGreater(report["chroma_shift_ab"][1], 0)
            self.assertEqual(set(answer["artifacts"]), {
                "matched/scene.png", "matched/mask.png", "matched/scene-patch.json", "matched/purple-drift.png",
            })
            self.assertEqual(report["purple_drift"]["before_pixels"], 4)
            self.assertEqual(report["purple_drift"]["before_feathered_pixels"], 1)
            self.assertEqual(report["purple_drift"]["after_pixels"], 0)
            for i in (2, 3, 4):
                self.assertTrue(replies[i]["result"]["isError"], replies[i])
            self.assertFalse((root / "invalid").exists())
            self.assertFalse((root / "outside").exists())
            self.assertEqual([(root / name).read_bytes() for name in inputs], original)

    @unittest.skipUnless(NATIVE, "Set GAW_TEST_BIN to a built gaw executable")
    def test_scene_patch_limits_local_purple_and_preserves_other_paint(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            stone = [132, 98, 67, 255]
            purple = [175, 76, 145, 255]
            green = [50, 132, 60, 255]
            fringe = [244, 0, 244, 255]
            warm_stone = [143, 101, 69, 255]
            rose_cast = [166, 89, 111, 255]
            rust = [178, 72, 40, 255]
            png(root / "base.png", 6, stone + stone + purple + stone * 3 + warm_stone * 2, 8, 1)
            png(root / "repaint.png", 6,
                purple + green + purple + purple + fringe + [*fringe[:3], 102] + rose_cast + rust, 8, 1)
            png(root / "mask.png", 0, [255, 255, 255, 0, 102, 255, 255, 255], 8, 1)
            job = dict(source="base.png", patch="repaint.png", mask="mask.png", strength=0)
            replies = self.exchange(root, [
                call(1, "gaw_scene_patch", output="raw", **job),
                call(2, "gaw_scene_patch", output="corrected", purple_strength=1, **job),
            ], NATIVE)
            raw = replies[1]["result"]["structuredContent"]["report"]["purple_drift"]
            corrected = replies[2]["result"]["structuredContent"]["report"]["purple_drift"]
            self.assertEqual((raw["before_pixels"], raw["after_pixels"]), (4, 4))
            self.assertEqual(raw["after_bounds"], [0, 0, 7, 1])
            self.assertEqual((corrected["before_pixels"], corrected["after_pixels"]), (4, 0))
            self.assertEqual((raw["before_feathered_pixels"], raw["after_feathered_pixels"]), (2, 2))
            self.assertEqual((corrected["before_feathered_pixels"], corrected["after_feathered_pixels"]), (2, 0))
            self.assertEqual(corrected["locally_corrected_pixels"], 4)

    @unittest.skipUnless(NATIVE, "Set GAW_TEST_BIN to a built gaw executable")
    def test_scene_patch_replays_touchups_inside_visible_coverage(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            gray = [75, 75, 75, 255]
            source = gray * 18
            source[24:28] = [20, 140, 60, 255]
            png(root / "scene.png", 6, source, 6, 3)
            fringe = [240, 10, 220, 255]
            png(root / "patch.png", 6, fringe + [*fringe[:3], 128] + [*fringe[:3], 0] + fringe, 4, 1)
            png(root / "mask.png", 0, [255, 255, 255, 0], 4, 1)
            recipe = {"schema_version": 1, "size": [6, 3], "strokes": [
                {"points": [[2.5, 1.5]], "radius": 0.5, "opacity": 1,
                 "brush": {"mode": "clone", "offset": [-2, 0]}},
                {"points": [[3.5, 1.5], [5.5, 1.5]], "radius": 0.5, "opacity": 1,
                 "brush": {"mode": "paint", "color": [40, 100, 60]}},
            ]}
            (root / "strokes.json").write_text(json.dumps(recipe), encoding="utf-8")
            (root / "wrong.json").write_text(json.dumps({**recipe, "size": [4, 1]}), encoding="utf-8")
            job = dict(source="scene.png", patch="patch.png", mask="mask.png", at="2,1", strength=0)
            replies = self.exchange(root, [
                call(1, "gaw_scene_patch", output="before", **job),
                call(2, "gaw_scene_patch", output="after", strokes="strokes.json", **job),
                call(3, "gaw_scene_patch", output="wrong", strokes="wrong.json", **job),
            ], NATIVE)
            before = replies[1]["result"]["structuredContent"]["report"]
            after = replies[2]["result"]["structuredContent"]
            report = after["report"]
            self.assertGreater(before["purple_drift"]["after_pixels"], report["purple_drift"]["after_pixels"])
            self.assertEqual(report["touchup"], {"stroke_count": 2, "changed_pixels": 2})
            self.assertEqual(report["protected_pixels"], 16)
            self.assertEqual((report["alpha_changes"], report["changed_outside_mask"]), (0, 0))
            self.assertIn("after/strokes.json", after["artifacts"])
            self.assertEqual(json.loads((root / "after/strokes.json").read_text()), recipe)
            self.assertTrue(replies[3]["result"]["isError"])
            self.assertFalse((root / "wrong").exists())

    @unittest.skipUnless(NATIVE and BLENDER, "Set GAW_TEST_BIN and GAW_TEST_BLENDER")
    def test_character_layer_check_distinguishes_rest_and_animated_crossings(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            scene = root / "fixture.blend"
            subprocess.run([BLENDER, "-b", "--factory-startup", "--disable-autoexec", "--python-exit-code", "1",
                            "--python", str(TOOLS / "prop_portability/make_layer_check_fixture.py"), "--", str(scene)],
                           check=True, capture_output=True, timeout=60)
            original = hashlib.sha256(scene.read_bytes()).hexdigest()
            replies = self.exchange(root, [
                call(1, "gaw_character_layer_check", scene=scene.name, output="review", clip="Fixture bend", samples=3),
                call(2, "gaw_character_layer_check", scene=scene.name, output="invalid", clip="fixture bend"),
                call(3, "gaw_character_layer_check", scene=scene.name, output="rest"),
            ], NATIVE, launch=("--blender", BLENDER), timeout=180)
            answer = replies[1]["result"]["structuredContent"]
            report = answer["report"]
            self.assertEqual(report["source_sha256"], original)
            self.assertEqual(hashlib.sha256(scene.read_bytes()).hexdigest(), original)
            self.assertEqual(report["available_clips"], ["Fixture bend"])
            self.assertEqual([(p["frame"], p["crossings"], p["new_crossings"]) for p in report["poses"]],
                             [(None, 1, 0), (1.0, 1, 0), (5.0, 2, 1), (9.0, 1, 0)])
            self.assertEqual(report["overlay_pose"], 2)
            self.assertEqual({(p["layer"], p["kind"]) for p in report["poses"][2]["findings"]},
                             {("Face", "existing"), ("Hair", "new")})
            self.assertEqual(struct.unpack_from(">II", (root / "review/crossings.png").read_bytes(), 16), (844, 416))
            self.assertTrue(replies[2]["result"]["isError"])
            self.assertFalse((root / "invalid").exists())
            self.assertEqual(len(replies[3]["result"]["structuredContent"]["report"]["poses"]), 1)

    def exchange(self, root, messages, native=None, launch=(), timeout=30, *, catalog=None):
        argv = [sys.executable, "-B", str(SERVER), "--root", str(root)]
        if native:
            argv.extend(["--gaw", native])
        argv.extend(launch)
        if catalog is not None:
            argv = [native, "smrpg", "--catalog", str(catalog), "--mcp"]
        lines = (row if isinstance(row, bytes) else json.dumps(row).encode("utf-8") for row in messages)
        process = subprocess.run(argv, input=b"\n".join(lines) + b"\n",
                                 capture_output=True, timeout=timeout)
        self.assertEqual(process.returncode, 0, process.stderr.decode(errors="replace"))
        return {row["id"]: row for row in map(json.loads, process.stdout.splitlines())}

    def check_protocol(self, root, native=None, catalog=None):
        malformed = [
            (b'{"broken":', -32700),
            (b'{"value":' + b'9' * 5000 + b'}', -32700),
            (b'{"value":NaN}', -32700),
            (b'{"value":1e999}', -32700),
            (b'{"value":"\xff"}', -32700),
            ([], -32600),
            ({**request(5, "ping"), "jsonrpc": "1.0"}, -32600),
            ({**request(5, "ping"), "id": []}, -32600),
            (request(None, "ping"), -32600),
            ({**request(5, "ping"), "id": True}, -32600),
            ({"jsonrpc": "2.0", "id": 5}, -32600),
        ]
        for message, code in malformed:
            with self.subTest(message=repr(message)[:100], catalog=catalog is not None):
                replies = self.exchange(root, [message, request("ok", "ping")], native, catalog=catalog)
                self.assertEqual(replies[None]["error"]["code"], code)
                self.assertEqual(replies["ok"]["result"], {})
        replies = self.exchange(root, [
            b'{"jsonrpc":"2.0","id":1,"method":"tools/list","params":[]}',
            request(2, "initialize", protocolVersion=[]),
            request(3, "unknown"),
            {"jsonrpc": "2.0", "method": "notifications/initialized"},
            request(4, "ping"),
        ], native, catalog=catalog)
        self.assertEqual({key: row["error"]["code"] for key, row in replies.items() if "error" in row},
                         {1: -32602, 2: -32602, 3: -32601})
        self.assertEqual(set(replies), {1, 2, 3, 4})
        self.assertEqual(replies[4]["result"], {})

    def check_tool_schema(self, root, native=None, catalog=None):
        discover = self.exchange(root, [request(1, "tools/list")], native, catalog=catalog)
        listed = discover[1]["result"]["tools"]
        by_name = {tool["name"]: tool for tool in listed}
        self.assertEqual(len(by_name), len(listed))
        messages = []
        for tool in listed:
            name, schema = tool["name"], tool["inputSchema"]
            self.assertFalse(schema["additionalProperties"], name)
            messages.append(call(f"{name}/unknown", name, extra_argument=True))
            if schema["required"]:
                messages.append(call(f"{name}/missing", name))
        replies = self.exchange(root, messages, native, catalog=catalog)
        for message in messages:
            with self.subTest(case=message["id"]):
                self.assertTrue(replies[message["id"]]["result"]["isError"])
        return by_name

    def test_vfx_particles_build_scene_and_runtime_from_editable_recipe(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            layer = {
                "name": "staff", "start": 0, "duration": 1, "burst": 0, "rate": 2,
                "track": [[0, 0, 0, 0], [0.5, 1, 0, 0], [1, 0, 0, 0]],
                "inherit_motion": 1, "gravity": [0, -2, 0], "drag": 0,
                "life": [1, 1], "color": ["#f0ffff", "#6158ff"], "size": 0.03,
            }
            recipe = {"schema_version": 1, "seed": 7, "duration": 2, "emitters": [layer]}
            (root / "cast.json").write_text(json.dumps(recipe), encoding="utf-8")
            bad = {**recipe, "emitters": [{**layer, "track": [[0, 0, 0, 0], [0, 1, 0, 0]]}]}
            (root / "bad.json").write_text(json.dumps(bad), encoding="utf-8")
            replies = self.exchange(root, [
                call(1, "gaw_vfx_particles", recipe="cast.json", output="first", time=0.75),
                call(2, "gaw_vfx_particles", recipe="cast.json", output="second", time=0.75),
                call(3, "gaw_vfx_particles", recipe="bad.json", output="invalid"),
                call(4, "gaw_vfx_particles", preset="aura", output="aura"),
                call(5, "gaw_vfx_particles", preset="cast", time=0.82, emitter="impact-sparks", output="cast"),
                call(6, "gaw_vfx_particles", preset="cast", time=0.82, emitter="missing", output="wrong-layer"),
            ])
            self.assertFalse(replies[1]["result"].get("isError"), replies[1]["result"])
            report = replies[1]["result"]["structuredContent"]["report"]
            self.assertEqual(report["particle_count"], 2)
            self.assertEqual(report["peak_active"], 2)
            self.assertEqual(report["sample"]["particles"][0]["position"], [1.5, -0.5625, 0.0])
            self.assertEqual(report["sample"]["particles"][1]["position"], [1.5, -0.0625, 0.0])
            for name in ("effect.json", "particles.json", "GawParticles.cs", "preview.html", "vfx-report.json"):
                self.assertEqual((root / "first" / name).read_bytes(), (root / "second" / name).read_bytes())
            self.assertTrue(replies[3]["result"]["isError"])
            self.assertFalse((root / "invalid").exists())
            self.assertGreater(replies[4]["result"]["structuredContent"]["report"]["particle_count"], 0)
            sample = replies[5]["result"]["structuredContent"]["report"]["sample"]
            self.assertGreater(sample["active_count"], sample["sampled_layer_count"])
            self.assertEqual({p["emitter"] for p in sample["particles"]}, {"impact-sparks"})
            self.assertTrue(replies[6]["result"]["isError"])
            self.assertFalse((root / "wrong-layer").exists())

    def test_vfx_vortex_and_envelopes_follow_particle_age(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            layer = {
                "name": "orbit", "duration": 0, "burst": 1, "position": [1, 0, 0],
                "life": [1, 1], "color": ["#99fff2", "#5553ff"], "size": 0.1,
                "style": "ribbon", "trail": 0.24,
                "vortex": {"center": [0, 0], "turns": 1, "decay": 0},
                "envelope": {"size": [[0, 1], [0.5, 2], [1, 0]],
                             "opacity": [[0, 0], [0.5, 1], [1, 0]]},
            }
            recipe = {"schema_version": 1, "seed": 1, "duration": 1, "emitters": [layer]}
            (root / "orbit.json").write_text(json.dumps(recipe), encoding="utf-8")
            results = self.exchange(root, [
                call(1, "gaw_vfx_particles", recipe="orbit.json", output="orbit", time=0.25),
                call(2, "gaw_vfx_particles", preset="vortex", output="showcase",
                     preview_renderer="webgpu", preview_bloom=1.25),
                call(3, "gaw_vfx_particles", preset="vortex", output="invalid-bloom", preview_bloom=3),
            ])
            result = results[1]["result"]
            self.assertFalse(result.get("isError"), result)
            sample = result["structuredContent"]["report"]["sample"]["particles"][0]
            for actual, expected in zip(sample["position"], (0, 0, 1)):
                self.assertAlmostEqual(actual, expected, places=8)
            self.assertAlmostEqual(sample["size"], 0.15)
            self.assertAlmostEqual(sample["opacity"], 0.5)
            demo = results[2]["result"]
            self.assertFalse(demo.get("isError"), demo)
            report = demo["structuredContent"]["report"]
            self.assertGreater(report["particle_count"], 150)
            self.assertEqual(report["preview"], {"renderer": "webgpu", "bloom": 1.25})
            self.assertTrue(results[3]["result"]["isError"])
            self.assertFalse((root / "invalid-bloom").exists())

    def test_vfx_floor_bounces_then_settles_at_a_stable_time(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            layer = {
                "name": "floor", "duration": 0, "burst": 1, "position": [0, 1, 0],
                "velocity": [4, 0, 0], "gravity": [0, -8, 0], "drag": 0,
                "life": [2, 2], "color": ["#ffffff", "#3377ff"], "size": 0.025,
                "floor": {"height": 0, "restitution": 0.5, "friction": 0.5},
            }
            recipe = {"schema_version": 1, "seed": 123, "duration": 2, "emitters": [layer]}
            (root / "cast.json").write_text(json.dumps(recipe), encoding="utf-8")
            expected = [(2.0, 0.0), (2.5, 0.25), (3, 0.0)]
            replies = self.exchange(root, [
                call(i, "gaw_vfx_particles", recipe="cast.json", output=f"pose{i}", time=time)
                for i, time in enumerate((0.5, 0.75, 1.0))
            ])
            for i, (x, y) in enumerate(expected):
                result = replies[i]["result"]
                self.assertFalse(result.get("isError"), result)
                report = result["structuredContent"]["report"]
                actual = report["sample"]["particles"][0]["position"]
                self.assertAlmostEqual(x, actual[0], places=8)
                self.assertAlmostEqual(y, actual[1], places=8)
                self.assertGreater(report["floor_contacts"], 1)
            baked = json.loads((root / "pose0" / "particles.json").read_text())
            self.assertEqual(baked["particles"][0]["flight"][-1]["gravity_y"], 0)

    @unittest.skipUnless(NODE, "Node.js is needed for the browser compiler parity check")
    def test_vfx_timeline_births_match_mcp(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            recipe = {"schema_version": 1, "seed": 0xffffffff, "duration": 2, "emitters": [{
                "name": "moved", "start": 0.39, "duration": 0.72, "rate": 41, "burst": 3,
                "track": [[0, -0.6, 0.95, 0.2], [0.36, 0.14, 0.62, 0.1], [0.72, 0.55, 0.8, -0.2]],
                "inherit_motion": 0.42, "radius": 0.2, "velocity": [0.3, -0.9, 0.14],
                "speed": [0.2, 0.9], "drag": 0.6, "gravity": [0, -8, 0],
                "size": 0.16, "life": [0.7, 1.1], "color": ["#99ffff", "#443399"],
                "floor": {"height": 0.05, "restitution": 0.52, "friction": 0.23},
                "envelope": {"opacity": [[0, 0], [0.6, 0.9], [1, 0]]},
            }]}
            (root / "edited.json").write_text(json.dumps(recipe), encoding="utf-8")
            reply = self.exchange(root, [call(1, "gaw_vfx_particles", recipe="edited.json", output="mcp")])[1]["result"]
            self.assertFalse(reply.get("isError"), reply)
            source = """
const fs = require("node:fs"), vm = require("node:vm");
for (const script of process.argv.slice(1)) vm.runInThisContext(fs.readFileSync(script, "utf8"));
const {recipe, ...effect} = VfxBirths.compile(JSON.parse(fs.readFileSync(0, "utf8")));
process.stdout.write(JSON.stringify(effect));
"""
            actual = subprocess.run([NODE, "-e", source, SERVER.parent / "vfx_render.js",
                                     SERVER.parent / "vfx_births.js"], input=json.dumps(recipe),
                                    text=True, capture_output=True, check=True, timeout=20)
            mcp = json.loads((root / "mcp/particles.json").read_text(encoding="utf-8"))

            def compare(expected, candidate):
                if isinstance(expected, dict):
                    self.assertEqual(expected.keys(), candidate.keys())
                    for key in expected:
                        compare(expected[key], candidate[key])
                elif isinstance(expected, list):
                    self.assertEqual(len(expected), len(candidate))
                    for a, b in zip(expected, candidate):
                        compare(a, b)
                elif isinstance(expected, (int, float)):
                    self.assertAlmostEqual(expected, candidate, delta=1e-9)
                else:
                    self.assertEqual(expected, candidate)

            self.assertGreater(sum(p["floor_contacts"] for p in mcp["particles"]), 0)
            compare(mcp, json.loads(actual.stdout))

    def test_vfx_exports_optional_unity_mesh_and_isolated_namespace(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            replies = self.exchange(root, [
                call(1, "gaw_vfx_particles", preset="vortex", output="unity", unity_mesh=True, csharp_id="Ward_2"),
                call(2, "gaw_vfx_particles", preset="vortex", output="plain", unity_mesh=False),
                call(3, "gaw_vfx_particles", preset="vortex", output="invalid", unity_mesh=True, csharp_id="a.b"),
            ])
            result = replies[1]["result"]
            self.assertFalse(result.get("isError"), result)
            report = result["structuredContent"]["report"]
            unity = report["unity_mesh"]
            self.assertEqual(unity["namespace"], "GawVfx.Effect_Ward_2")
            self.assertEqual(unity["layer_count"], 8)
            self.assertEqual(unity["max_vertices_per_batch"], 65535)
            for filename in ("GawParticles.cs", unity["source"]):
                self.assertIn("namespace GawVfx.Effect_Ward_2", (root / "unity" / filename).read_text(encoding="utf-8"))
            self.assertEqual(set(unity["textures"]), {"spark", "glow", "ribbon", "ring"})
            for filename in unity["textures"].values():
                png_data = (root / "unity" / filename).read_bytes()
                self.assertEqual(png_data[:8], b"\x89PNG\r\n\x1a\n")
                self.assertEqual(struct.unpack_from(">IIBB", png_data, 16), (64, 64, 8, 6))
            self.assertNotIn("unity_mesh", replies[2]["result"]["structuredContent"]["report"])
            self.assertFalse((root / "plain" / unity["source"]).exists())
            self.assertTrue(replies[3]["result"]["isError"])
            self.assertFalse((root / "invalid").exists())

    def test_vfx_preview_stage_replays_camera_and_target(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            stage = {"view": "3q", "zoom": 1.5, "floor": -0.1, "softness": 0.2,
                     "target": {"x": 0.25, "z": -0.5, "height": 1.62, "radius": 0.37}}
            (root / "stage.json").write_text(json.dumps(stage), encoding="utf-8")
            (root / "invalid.json").write_text(json.dumps({**stage, "softness": 0}), encoding="utf-8")
            replies = self.exchange(root, [
                call(1, "gaw_vfx_particles", preset="vortex", output="stage", preview_stage="stage.json"),
                call(2, "gaw_vfx_particles", preset="vortex", output="flat"),
                call(3, "gaw_vfx_particles", preset="vortex", output="invalid", preview_stage="invalid.json"),
            ])
            result = replies[1]["result"]
            self.assertFalse(result.get("isError"), result)
            self.assertEqual(result["structuredContent"]["report"]["preview"],
                             {"renderer": "webgpu", "bloom": 0.7, "stage": stage})
            self.assertEqual((root / "stage/particles.json").read_bytes(), (root / "flat/particles.json").read_bytes())
            self.assertTrue(replies[3]["result"]["isError"])
            self.assertFalse((root / "invalid").exists())

    def test_vfx_flipbook_validates_options_before_rendering(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            replies = self.exchange(root, [
                call(1, "gaw_vfx_flipbook", preset="cast", fps=0, output="invalid"),
                call(2, "gaw_vfx_flipbook", preset="cast", fps=8, size=64, columns=4, output="flipbook"),
                call(3, "gaw_vfx_flipbook", preset="vortex", fps=8, size=64, view="3q", output="vortex-flipbook"),
            ], timeout=270)  # The two sequential Chromium bakes each have a 120-second limit.
            self.assertTrue(replies[1]["result"]["isError"])
            self.assertFalse((root / "invalid").exists())
            self.assertFalse(replies[2]["result"].get("isError"), replies[2]["result"])
            report = replies[2]["result"]["structuredContent"]["report"]
            self.assertEqual(report["frame_count"], 12)
            self.assertEqual(report["frame_duration_seconds"], 0.125)
            self.assertEqual(report["passes"][0]["blend"], "add")
            manifest = json.loads((root / "flipbook/pass-01-add.json").read_text())
            self.assertEqual(manifest["frames"][11], {"index": 11, "rect": [192, 128, 64, 64],
                                                       "time_seconds": 1.375})
            self.assertEqual(struct.unpack_from(">II", (root / "flipbook/pass-01-add.png").read_bytes(), 16),
                             (256, 192))
            vortex = replies[3]["result"]
            self.assertFalse(vortex.get("isError"), vortex)
            vortex_report = vortex["structuredContent"]["report"]
            self.assertEqual(vortex_report["view"], "3q")
            self.assertEqual(vortex_report["frame_count"], 23)
            self.assertIn("closing-wave", vortex_report["passes"][0]["emitters"])

    def test_vfx_capture_aligns_recordings_by_combat_outcome(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            for name, pre, hp in [("stock", 2, 5), ("candidate", 1, 4)]:
                capture = root / name
                capture.mkdir()
                ticks = [-999] * pre + [1, 12, 12, -999]
                csv = ["frame,seconds,native_tick,primary_hp"]
                for i, tick in enumerate(ticks):
                    seconds = i / 60 + (0.001 if i > 1 else 0)
                    csv.append(f"{i},{seconds:.6f},{tick},{10 if i <= pre else hp}")
                (capture / "frames.csv").write_text("\n".join(csv), encoding="utf-8")
                (capture / "complete.txt").write_text(
                    f"Captured {len(ticks)} native camera frames.\nTarget 16 HP 10 -> {hp}.", encoding="utf-8")
                (capture / "trace.txt").write_text(
                    "Caster release ATTACK animation frame 0, effect frame -999, capture time 0.017",
                    encoding="utf-8")
            replies = self.exchange(root, [
                call(1, "gaw_vfx_capture_review", stock="stock", candidate="candidate", output="review"),
                call(2, "gaw_vfx_capture_review", stock="stock", candidate="candidate", cue="chant", output="invalid"),
            ])
            result = replies[1]["result"]
            self.assertFalse(result.get("isError"), result)
            report = result["structuredContent"]["report"]
            self.assertEqual(report["anchor"], "hp_change")
            a, b = [row["cues"]["hp_change"] for row in report["takes"]]
            self.assertEqual((a["frame"], b["frame"]), (3, 2))
            self.assertEqual((a["native_tick"], b["native_tick"]), (12, 12))
            self.assertEqual((a["video_seconds"], b["video_seconds"]), (0.05, 2 / 60))
            self.assertNotEqual(a["recorded_seconds"], a["video_seconds"])
            self.assertTrue(report["comparison"]["cues"]["hp_change"]["native_tick_matches"])
            self.assertFalse(report["comparison"]["target_hp_matches"])
            self.assertIn("review/review.html", result["structuredContent"]["artifacts"])
            self.assertTrue(replies[2]["result"]["isError"])
            self.assertFalse((root / "invalid").exists())

    def test_vfx_cue_fit_uses_native_ticks_and_seeded_particle_deaths(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            stock = root / "stock"
            stock.mkdir()
            def write_frames(ticks):
                rows = ["frame,seconds,native_tick,primary_hp,primary_status"]
                rows.extend(f"{i},{i / 60:.6f},{tick},10,{int(i >= 2)}" for i, tick in enumerate(ticks))
                (stock / "frames.csv").write_text("\n".join(rows), encoding="utf-8")

            write_frames([-999, 1, 4, 4, 6, 8, 8, -999])
            (stock / "complete.txt").write_text("Captured 8 native camera frames.\n", encoding="utf-8")
            (stock / "capture.json").write_text('{"captureFPS": 60, "gameTPS": 15}', encoding="utf-8")
            recipe = {"schema_version": 1, "seed": 8, "duration": 3, "emitters": [
                {"name": "Open", "duration": 0, "burst": 2, "life": [1, 1], "size": .1,
                 "color": ["#ffffff", "#ffffff"]},
                {"name": "Close", "start": 1, "duration": 0, "burst": 1, "life": [1, 1], "size": .1,
                 "color": ["#ffffff", "#ffffff"]},
            ]}
            (root / "effect.json").write_text(json.dumps(recipe), encoding="utf-8")
            fit = dict(stock="stock", recipe="effect.json", fit_start="status_change", csharp_id="Ward")
            replies = self.exchange(root, [
                call(1, "gaw_vfx_capture_review", **fit, output="review"),
                call(2, "gaw_vfx_capture_review", **fit, fit_end="effect_start", output="backward"),
            ])
            reply = replies[1]["result"]
            self.assertFalse(reply.get("isError"), reply)
            data = reply["structuredContent"]["report"]["cue_fit"]
            self.assertEqual(data["tick_rate_source"], "gameTPS")
            self.assertEqual((data["start_tick"], data["end_tick_exclusive"]), (4, 8))
            self.assertEqual(data["stock_window_seconds"], 4 / 15)
            self.assertEqual(data["playback_rate"], 7.5)
            self.assertEqual(data["last_particle_death_seconds"], 2)
            self.assertEqual(data["active_by_tick"], [2, 2, 1, 1, 0])
            self.assertEqual(data["stock_frames_by_tick"], [2, None, 4, None, 6])
            self.assertIn("review/GawCueTiming.cs", reply["structuredContent"]["artifacts"])
            clock = (root / "review/GawCueTiming.cs").read_text(encoding="utf-8")
            self.assertIn("namespace GawVfx.Effect_Ward", clock)
            self.assertIn("SecondsPerTick = 0.5", clock)
            self.assertTrue(replies[2]["result"]["isError"])
            self.assertFalse((root / "backward").exists())

            write_frames([-999, 1, 4, 6, 1, 8, 8, -999])
            result = self.exchange(root, [call(3, "gaw_vfx_capture_review", **fit, output="reset")])[3]["result"]
            self.assertTrue(result["isError"])
            self.assertIn("Native ticks reset", result["content"][0]["text"])
            self.assertFalse((root / "reset").exists())

    def test_mcp_recovers_from_invalid_requests_and_enforces_tool_schemas(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            self.check_protocol(root)
            tools = self.check_tool_schema(root)
            search = tools["gaw_audio_library_search"]["inputSchema"]["properties"]
            self.assertEqual(search["category"]["type"], "string")
            tag = tools["gaw_audio_library_tag_ucs"]
            self.assertFalse(tag["annotations"]["readOnlyHint"])
            self.assertEqual(set(tag["inputSchema"]["required"]), {"catalog", "asset"})
            fields = tag["inputSchema"]["properties"]
            self.assertEqual(fields["cat_id"]["type"], "string")
            self.assertEqual(fields["clear"]["type"], "boolean")
            self.assertTrue(tools["gaw_audio_library_ucs_lookup"]["annotations"]["readOnlyHint"])
            (root / "a.glb").touch()
            replies = self.exchange(root, [
                call(1, "gaw_render", model="a.glb", output="a.png", yaw=10 ** 400),
                request(2, "ping"),
                call(3, "gaw_audio_library_ucs_lookup", query="WOODHndl"),
            ])
            self.assertIn("finite number", replies[1]["result"]["content"][0]["text"])
            self.assertEqual(replies[2]["result"], {})
            lookup = replies[3]["result"]
            self.assertFalse(lookup.get("isError"), lookup)
            self.assertEqual([row["cat_id"] for row in lookup["structuredContent"]["report"]["results"]], ["WOODHndl"])

    @unittest.skipUnless(NATIVE, "Set GAW_TEST_BIN to a built gaw executable")
    def test_smrpg_mcp_recovers_from_invalid_requests_and_enforces_tool_schemas(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            png(root / "sample.png", 6, [25, 50, 75, 255] * 2)
            catalog = root / "catalog.json"
            catalog.write_text(json.dumps({"game": "smrpg", "version": 1, "assets": [
                {"id": "sample", "name": "Sample", "kind": "Texture", "file": "sample.png"},
            ]}), encoding="utf-8")
            self.check_protocol(root, NATIVE, catalog)
            self.assertEqual(len(self.check_tool_schema(root, NATIVE, catalog)), 8)
            invalid = [
                ("smrpg_list_assets", {"query": 1}),
                ("smrpg_list_assets", {"kind": "Other"}),
                ("smrpg_list_assets", {"limit": 0}),
                ("smrpg_list_assets", {"offset": -1}),
                ("smrpg_list_assets", {"limit": 101}),
                ("smrpg_view_asset", {"asset": "sample", "yaw": "90"}),
                ("smrpg_inspect_asset", {"asset": "sample", "variant": None}),
                ("smrpg_prepare_paint", {"asset": "sample", "kit": "trial",
                                         "material": "wood", "fresh_uv": "false"}),
            ]
            replies = self.exchange(root, [
                *(call(i, name, **args) for i, (name, args) in enumerate(invalid)),
                request("null-args", "tools/call", name="smrpg_list_assets", arguments=None),
                request("defaults", "tools/call", name="smrpg_list_assets"),
            ], NATIVE, catalog=catalog)
            for ident in [*range(len(invalid)), "null-args"]:
                self.assertTrue(replies[ident]["result"]["isError"], replies[ident])
            self.assertEqual(replies["defaults"]["result"]["structuredContent"]["total"], 1)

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
    def test_smrpg_catalog_workflow_with_textured_and_untextured_assets(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            crate = runpy.run_path(str(FIXTURE))["model_bytes"]()
            doc_len = struct.unpack_from("<I", crate, 12)[0]
            doc = json.loads(crate[20:20 + doc_len])
            for key in ("images", "textures", "materials"):
                doc.pop(key, None)
            for mesh in doc["meshes"]:
                for primitive in mesh["primitives"]:
                    primitive.pop("material", None)
            geometry = json.dumps(doc).encode()
            geometry += b" " * (-len(geometry) % 4)
            bin_chunk = crate[20 + doc_len:]
            (root / "bare.glb").write_bytes(
                struct.pack("<4sIIII", b"glTF", 2, 20 + len(geometry) + len(bin_chunk),
                            len(geometry), 0x4E4F534A) + geometry + bin_chunk)
            stock = root / "sample.png"
            png(stock, 6, [25, 50, 75, 0, 25, 50, 75, 255])
            original = stock.read_bytes()
            (root / "broken.png").write_bytes(b"corrupt PNG")
            (root / "inbox").mkdir()
            png(root / "inbox/change.png", 6, [125, 150, 175, 255] * 2)
            png(root / "inbox/paint.png", 6, [150, 20, 80, 255] * 8192, 128, 64)
            catalog = root / "catalog.json"
            catalog.write_text(json.dumps({"game": "smrpg", "version": 1, "assets": [
                {"id": "sample", "name": "Sample", "kind": "Texture", "file": "sample.png"},
                {"id": "bare", "name": "Bare Model", "kind": "Item", "file": "bare.glb"},
                {"id": "broken", "name": "Broken", "kind": "Texture", "file": "broken.png"},
            ]}), encoding="utf-8")
            replies = self.exchange(root, [
                call(1, "smrpg_list_assets", kind="Texture", query="sample"),
                call(2, "smrpg_inspect_asset", asset="sample"),
                call(3, "smrpg_inspect_asset", asset="bare"),
                call(4, "smrpg_select_asset", asset="bare"),
                call(5, "smrpg_view_asset", asset="bare", size=128),
                call(6, "smrpg_retexture", asset="sample", png="change.png", output="changed"),
                call(7, "smrpg_prepare_paint", asset="sample", kit="paint", material="Copper", longest=128),
                call(8, "smrpg_apply_paint", asset="sample", kit="paint", png="paint.png", output="painted"),
                call(9, "smrpg_upscale", asset="sample", variant="changed", longest=4, output="large"),
                call(10, "smrpg_retexture", asset="sample", png="change.png", output="changed"),
                call(11, "smrpg_retexture", asset="sample", png="../sample.png", output="escaped"),
                call(12, "smrpg_apply_paint", asset="sample", kit="paint", png="change.png", output="bad-size"),
                call(13, "smrpg_inspect_asset", asset="sample", variant="large"),
                call(14, "smrpg_prepare_paint", asset="broken", kit="retry", material="Copper", longest=128),
            ], NATIVE, catalog=catalog)
            for ident in (10, 11, 12, 14):
                self.assertTrue(replies[ident]["result"]["isError"], replies[ident])
            data = {}
            for ident, response in replies.items():
                if ident not in (5, 10, 11, 12, 14):
                    self.assertFalse(response["result"].get("isError"), response)
                    data[ident] = response["result"]["structuredContent"]
            self.assertEqual(data[1]["total"], 1)
            self.assertEqual(data[2]["textures"][0]["dimensions"], [2, 1])
            self.assertEqual(data[3]["textures"], [])
            self.assertGreater(data[3]["triangles"], 0)
            self.assertEqual(data[4]["asset"], "bare")
            self.assertEqual(replies[5]["result"]["content"][1]["mimeType"], "image/png")
            self.assertEqual((Path(data[6]["file"]).read_bytes()), (root / "inbox/change.png").read_bytes())
            self.assertEqual((data[7]["width"], data[7]["height"]), (128, 64))
            self.assertEqual((data[8]["width"], data[8]["height"]), (128, 64))
            self.assertEqual((data[9]["width"], data[9]["height"]), (4, 2))
            self.assertEqual(data[13]["variants"], ["stock", "changed", "large", "painted"])
            self.assertEqual(stock.read_bytes(), original)
            self.assertFalse((root / "paint-kits/broken/retry").exists())
            (root / "broken.png").write_bytes(original)
            replies = self.exchange(root, [
                call(1, "smrpg_prepare_paint", asset="broken", kit="retry", material="Copper", longest=128),
            ], NATIVE, catalog=catalog)
            self.assertEqual(replies[1]["result"]["structuredContent"]["kit"], "retry")

    @unittest.skipUnless(NATIVE, "Set GAW_TEST_BIN to a built gaw executable")
    def test_smrpg_retexture_uses_the_image_index_when_names_repeat(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            fixture = runpy.run_path(str(FIXTURE))
            crate = fixture["model_bytes"]()
            doc_len = struct.unpack_from("<I", crate, 12)[0]
            doc = json.loads(crate[20:20 + doc_len])
            binary = crate[28 + doc_len:]
            extra = fixture["atlas"]()
            doc["images"].append({**doc["images"][0], "bufferView": len(doc["bufferViews"])})
            doc["bufferViews"].append({"buffer": 0, "byteOffset": len(binary), "byteLength": len(extra)})
            binary += extra
            doc["buffers"][0]["byteLength"] = len(binary)
            binary += bytes(-len(binary) % 4)
            encoded = json.dumps(doc).encode()
            encoded += b" " * (-len(encoded) % 4)
            model = (struct.pack("<4sIIII", b"glTF", 2, 28 + len(encoded) + len(binary),
                                 len(encoded), 0x4E4F534A)
                     + encoded + struct.pack("<II", len(binary), 0x004E4942) + binary)
            (root / "crate.glb").write_bytes(model)
            (root / "inbox").mkdir()
            edited = fixture["atlas"](edited=True)
            (root / "inbox/paint.png").write_bytes(edited)
            catalog = root / "catalog.json"
            catalog.write_text(json.dumps({"game": "smrpg", "version": 1, "assets": [
                {"id": "crate", "name": "Crate", "kind": "Item", "file": "crate.glb"},
            ]}), encoding="utf-8")
            replies = self.exchange(root, [
                call(1, "smrpg_retexture", asset="crate", image=1, png="paint.png", output="edited"),
            ], NATIVE, catalog=catalog)
            self.assertFalse(replies[1]["result"].get("isError"), replies[1])
            result = replies[1]["result"]["structuredContent"]
            self.assertEqual(result["image"], 1)
            out = Path(result["file"]).read_bytes()
            size = struct.unpack_from("<I", out, 12)[0]
            saved = json.loads(out[20:20 + size])
            images = []
            for image in saved["images"]:
                view = saved["bufferViews"][image["bufferView"]]
                offset = 28 + size + view.get("byteOffset", 0)
                images.append(out[offset:offset + view["byteLength"]])
            self.assertEqual(images, [extra, edited])
            self.assertEqual((root / "crate.glb").read_bytes(), model)

    @unittest.skipUnless(NATIVE, "Set GAW_TEST_BIN to a built gaw executable")
    def test_sprite_frames_scopes_the_image_referenced_by_the_manifest(self):
        with TemporaryDirectory() as folder:
            parent = Path(folder)
            root = parent / "project"
            root.mkdir()
            sheet = parent / "outside.png"
            png(sheet, 6, [25, 50, 75, 255] * 2)
            manifest = {
                "output": str(sheet), "clip": "Idle", "width": 2, "height": 1,
                "duration_seconds": 0.25, "frame_duration_seconds": 0.25,
                "frames": [{"index": 0, "rect": [0, 0, 2, 1], "time_seconds": 0}],
            }
            (root / "sheet.json").write_text(json.dumps(manifest), encoding="utf-8")
            replies = self.exchange(root, [
                call(1, "gaw_sprite_frames", manifest="sheet.json", output="idle.tres"),
                request(2, "ping"),
            ], NATIVE)
            self.assertTrue(replies[1]["result"].get("isError"), replies[1])
            self.assertFalse((root / "idle.tres").exists())
            self.assertEqual(replies[2]["result"], {})
            # Old absolute paths fall back to a copy beside a moved manifest.
            sheet.replace(root / sheet.name)
            replies = self.exchange(root, [
                call(1, "gaw_sprite_frames", manifest="sheet.json", output="idle.tres"),
            ], NATIVE)
            result = replies[1]["result"]["structuredContent"]
            self.assertEqual(result["report"]["textures"], [sheet.name])
            self.assertIn('path="outside.png"', (root / "idle.tres").read_text(encoding="utf-8"))

    @unittest.skipUnless(NATIVE, "Set GAW_TEST_BIN to a built gaw executable")
    def test_model_review_and_sprite_workflow_over_stdio(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            fixture = runpy.run_path(str(FIXTURE))
            crate = skinned_fixture(fixture["model_bytes"]())
            for name in ("before", "after"):
                (root / name).mkdir()
            (root / "before/crate.glb").write_bytes(crate)
            before, after = "before/crate.glb", "after/crate.glb"
            (root / "paint.png").write_bytes(fixture["atlas"](edited=True))
            replies = self.exchange(root, [
                call(1, "gaw_texture_usage", model=before),
                call(2, "gaw_extract_texture", model=before, image_index=0, output="extracted.png"),
                call(3, "gaw_swap_texture", model=before, image_index=0, png="paint.png", output=after),
                call(4, "gaw_compare", before=before, after=after, fail_on="textures"),
                call(5, "gaw_compare_tree", before="before", after="after", fail_on="textures"),
                call(6, "gaw_inventory", folder="after"),
                call(7, "gaw_report", model=after),
                call(8, "gaw_uv", model=after),
                call(9, "gaw_clips", model=after, clip="Fixture move"),
                call(10, "gaw_sprite_sheet", model=after, clip_index=0, frames=3,
                     columns=2, size=64, output="sheet.png"),
                call(11, "gaw_render", model=after, clip_index=0, size=96,
                     model_only=True, output="still.png"),
                call(12, "gaw_deform", before=before, after=after, steps=3),
                call(13, "gaw_extract_texture", model=before, image_index=4, output="invalid.png"),
                call(14, "gaw_report", model="missing.glb"),
            ], NATIVE)
            data = {}
            for ident in range(1, 13):
                response = replies[ident]["result"]
                self.assertFalse(response.get("isError"), response)
                data[ident] = response["structuredContent"]
            for ident in (13, 14):
                self.assertTrue(replies[ident]["result"]["isError"], replies[ident])
            self.assertEqual((root / "extracted.png").read_bytes(), fixture["atlas"]())
            self.assertEqual((root / before).read_bytes(), crate)
            self.assertTrue((root / "still.png").read_bytes().startswith(b"\x89PNG"))
            self.assertFalse((root / "invalid.png").exists())
            self.assertEqual([data[index]["exit_code"] for index in (4, 5)], [2, 2])
            self.assertEqual(data[7]["report"]["triangles"], 12)
            sheet = data[10]["report"]
            self.assertEqual(len(sheet["frames"]), 3)
            self.assertEqual((sheet["width"], sheet["height"]), (128, 128))
            (root / "sheet.json").write_text(json.dumps(sheet), encoding="utf-8")
            replies = self.exchange(root, [
                call(1, "gaw_sprite_frames", manifest="sheet.json", output="crate.tres"),
            ], NATIVE)
            animations = replies[1]["result"]["structuredContent"]["report"]["animations"]
            self.assertEqual(animations, [{"name": "Fixture move", "frames": 3, "fps": 3.0}])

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
    def test_hair_graft_and_macro_reports_preserve_the_rig(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            fixture = runpy.run_path(str(FIXTURE))["model_bytes"]()
            base = skinned_fixture(fixture)
            (root / "base.glb").write_bytes(base)
            (root / "donor.glb").write_bytes(fixture)
            (root / "gate.json").write_text(json.dumps({
                "reference": "base.glb", "defects": False,
                "rules": [{"id": "weights", "check": "deform", "kinds": ["weights"], "floor": 0}],
            }))
            replies = self.exchange(root, [
                call(1, "gaw_graft", model="base.glb", source="donor.glb", part="Crate",
                     stock="base.glb", output="graft.glb", steps=2),
                call(2, "gaw_defects", model="graft.glb", ref="base.glb", output="defects",
                     part="Crate", kinds="winding-flip,strand-direction-conflict", oblique_macros=True),
                call(3, "gaw_closelook", reference="base.glb", candidates=["graft.glb"],
                     output="macros", part="Crate", oblique_macros=True, cell=96),
                call(4, "gaw_gate", model="graft.glb", spec="gate.json", output="gate"),
                call(5, "gaw_closelook", reference="base.glb", candidates=["../outside.glb"],
                     output="bad-macros", oblique_macros=True),
            ], NATIVE, timeout=90)
            for index in (1, 2, 3, 4):
                self.assertFalse(replies[index]["result"].get("isError", False), replies[index])
            graft, defects, macros, gate = (replies[i]["result"]["structuredContent"] for i in range(1, 5))
            self.assertEqual(graft["report"]["deform_check"], "PASS")
            self.assertEqual(graft["report"]["clips_preserved"], 1)
            self.assertEqual((root / "base.glb").read_bytes(), base)
            self.assertIn("graft.glb.graft/compare.json", graft["artifacts"])
            self.assertIn("graft.glb.graft/deform/deform.json", graft["artifacts"])
            self.assertEqual(sum(v["name"].startswith("macro_") for v in defects["report"]["views"]), 5)
            self.assertIn("macros/closelook.png", macros["artifacts"])
            self.assertTrue(gate["report"]["pass"])
            self.assertTrue(replies[5]["result"]["isError"])
            self.assertFalse((root / "bad-macros").exists())

    @unittest.skipUnless(NATIVE and HAIR_PYTHON, "Set GAW_TEST_BIN and install NumPy, Pillow and SciPy")
    def test_card_atlas_and_hair_fit_gate_from_packaged_helpers(self):
        from PIL import Image

        with TemporaryDirectory() as folder:
            root = Path(folder)
            rows = [{"p": [0, y, 0], "n": [0, 0, 1], "a": [-.2, y, 0], "b": [.2, y, 0]}
                    for y in (0, .5, 1)]
            (root / "locks.json").write_text(json.dumps({
                "gaw_locks": 1, "cell": .05, "locks": [{"id": 0, "rows": rows}],
            }))
            (root / "visible.bin").write_bytes(struct.pack("<12f", 0, .2, 0, 0, .5, 0, 0, .8, 0, 2, .5, 0))
            Image.new("RGBA", (4096, 4096), (181, 127, 57, 255)).save(root / "atlas.png")
            replies = self.exchange(root, [
                call(1, "gaw_lockkit_cards", locks="locks.json", atlas="atlas.png", output="cards"),
                *[call(i, "gaw_hair_fit", model="cards/locks-hd.glb", visible="visible.bin",
                       output=f"fit-{i}", reach=.05, min_cover=100, sample_step=step)
                  for i, step in ((2, 1), (3, 2))],
            ], NATIVE, timeout=90)
            for index, reply in replies.items():
                self.assertFalse(reply["result"].get("isError", False), (index, reply))
            cards, full, sampled = (replies[i]["result"]["structuredContent"] for i in range(1, 4))
            self.assertEqual(cards["report"]["pointed_tips"], 1)
            self.assertEqual(cards["report"]["atlas_size"], 4096)
            self.assertEqual((root / "cards/locks-hd.png").read_bytes(), (root / "atlas.png").read_bytes())
            model = (root / "cards/locks-hd.glb").read_bytes()
            json_size = struct.unpack_from("<I", model, 12)[0]
            glb = json.loads(model[20:20 + json_size])
            uvs = glb["accessors"][2]
            view = glb["bufferViews"][uvs["bufferView"]]
            coords = list(struct.iter_unpack("<2f", model[28 + json_size + view["byteOffset"]:
                                                          28 + json_size + view["byteOffset"] + view["byteLength"]]))
            self.assertEqual(coords[:2], [(0, 0), (1, 0)])
            self.assertEqual(coords[-1], (.5, 1))
            self.assertEqual(sum(v == 1 for _, v in coords), 1)
            self.assertEqual((full["exit_code"], full["report"]["coverage_pct"]), (1, 75))
            self.assertEqual(full["report"]["worst_misses"][0]["source_sample"], 3)
            self.assertEqual((sampled["exit_code"], sampled["report"]["coverage_pct"]), (0, 100))
            self.assertEqual(sampled["report"]["probe_area_outside_pct"], full["report"]["probe_area_outside_pct"])
            self.assertIn("fit-2/hair-fit.png", full["artifacts"])

    @unittest.skipUnless(NATIVE and HAIR_PYTHON, "Set GAW_TEST_BIN and install NumPy, Pillow and SciPy")
    def test_local_warp_and_palette_guard_in_a_packaged_bake(self):
        from PIL import Image
        import numpy as np

        with TemporaryDirectory() as folder:
            root = Path(folder)
            (root / "crate.glb").write_bytes(runpy.run_path(str(FIXTURE))["model_bytes"]())
            reply = self.exchange(root, [
                call(1, "gaw_bake_guide", model="crate.glb", output="guide", size=256, views=["front"]),
            ], NATIVE)[1]["result"]
            self.assertFalse(reply.get("isError", False), reply)
            guide = np.array(Image.open(root / "guide/front-guide.png").convert("RGBA"))
            mask = np.any(np.asarray(Image.open(root / "guide/front-ids.png").convert("RGB")), axis=2)
            guide[105:145, 105:145] = [0, 255, 0, 255]
            painted = np.zeros_like(guide)
            moved = np.zeros(mask.shape, np.uint8)
            for y in range(len(mask)):
                shift = max(0, (y - 45) // 20)
                painted[y, shift:] = guide[y, :mask.shape[1] - shift]
                moved[y, shift:] = mask[y, :mask.shape[1] - shift] * 255
            Image.fromarray(painted).save(root / "painted.png")
            Image.fromarray(moved).save(root / "paint-mask.png")
            reply = self.exchange(root, [
                call(2, "gaw_bake_paint", model="crate.glb", output="bake", view_dir="guide",
                     paints={"front": "painted.png"}, paint_masks={"front": "paint-mask.png"},
                     mask_meshes=["Crate"], no_register=True, local_warp=True, warp_max=14,
                     palette_guard=True, palette_tol=8, flow_seams=True),
            ], NATIVE, timeout=60)[2]["result"]
            self.assertFalse(reply.get("isError", False), reply)
            result = reply["structuredContent"]
            view = result["report"]["views"][0]
            self.assertTrue(view["local_warp"]["applied"], view["local_warp"])
            self.assertGreater(view["local_warp"]["iou_after"], view["local_warp"]["iou_before"])
            self.assertGreater(view["palette_samples_with_rejected_taps"], 0)
            self.assertEqual(result["verification"]["alpha_changed"], 0)
            self.assertEqual(result["verification"]["texels_changed_outside_mask"], 0)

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
