"""Run with Blender: -b --python-exit-code 1 --python tools/test_face_fit.py."""

import json
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

import bpy
import numpy as np

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import face_fit


def fixture(path):
    bpy.ops.wm.read_factory_settings(use_empty=True)
    points = [(x / 4, (x * x + z * z) / 40, z / 4)
              for z in range(-2, 3) for x in range(-2, 3)]
    points.append((0.0, 0.015, 0.0))  # Nearby detached geometry outside the face mask.
    faces = [(i, i + 1, i + 6, i + 5) for i in range(20) if i % 5 != 4]
    mesh = bpy.data.meshes.new("Fixture")
    mesh.from_pydata(points, [], faces)
    head = bpy.data.objects.new("Head", mesh)
    bpy.context.scene.collection.objects.link(head)
    head.location = (4.0, -3.0, 2.0)
    head.rotation_euler.z = 0.7
    head.scale = (1.5, 0.8, 2.0)
    group = head.vertex_groups.new(name="Face")
    group.add(list(range(25)), 1.0, "REPLACE")
    group.add([11], 0.4, "REPLACE")
    uv = mesh.uv_layers.new(name="Fixture UV")
    uv.uv[0].vector = (0.25, 0.75)
    head.shape_key_add(name="Basis")
    blink = head.shape_key_add(name="Blink")
    blink.data[17].co.z -= 0.08
    bpy.ops.wm.save_as_mainfile(filepath=str(path))


def exercise(root):
    source, controls, fitted, repeated = (root / (name + ".blend")
                                           for name in ("source", "controls", "fitted", "repeated"))
    config_path = root / "setup.json"
    targets_path = root / "targets.json"
    config = {"vertex_group": "Face", "radius": 0.43,
              "landmarks": {"nose": 12, "mouth": 7}, "pins": {"forehead": 17}}
    config_path.write_text(json.dumps(config), encoding="utf-8")
    fixture(source)
    face_fit.cli(["setup", str(source), str(controls), "--object", "Head", "--config", str(config_path)])
    head = bpy.data.objects["Head"]
    collection = head[face_fit.COLLECTION_PROP]
    names = {o[face_fit.LANDMARK_PROP]: o for o in collection.objects}
    assert set(names) == {"nose", "mouth"}
    assert face_fit.fit(head)["changed_vertices"] == 0
    names["nose"].location.y -= 0.12
    face_fit.register()
    face_fit.register()
    bpy.context.view_layer.objects.active = names["nose"]
    assert bpy.ops.gaw.face_fit_update() == {"FINISHED"}
    bpy.ops.wm.save_as_mainfile(filepath=str(controls))
    targets_path.write_text('{"mouth": [0.04, 0.025, -0.21]}', encoding="utf-8")
    face_fit.cli(["fit", str(controls), str(fitted), "--object", "Head", "--targets", str(targets_path)])
    face_fit.cli(["fit", str(fitted), str(repeated), "--object", "Head"])
    bpy.ops.wm.open_mainfile(filepath=str(repeated))

    head = bpy.data.objects["Head"]
    keys = head.data.shape_keys.key_blocks
    basis, result = keys["Basis"], keys[face_fit.KEY_NAME]
    assert list(keys.keys()) == ["Basis", "Blink", face_fit.KEY_NAME]
    assert abs(keys["Blink"].data[17].co.z - (basis.data[17].co.z - 0.08)) < 1e-6
    assert result.data[17].co == basis.data[17].co  # Explicit pin.
    assert result.data[25].co == basis.data[25].co  # Separate geometry.
    assert result.data[0].co == basis.data[0].co  # Outside the support radius.
    assert result.data[11].co != basis.data[11].co  # Weighted transition.
    np.testing.assert_allclose(result.data[12].co, (0, -0.12, 0), atol=1e-6)
    np.testing.assert_allclose(result.data[7].co, (0.04, 0.025, -0.21), atol=1e-6)
    np.testing.assert_allclose(head.data.uv_layers[0].uv[0].vector, (0.25, 0.75), atol=1e-6)
    assert len(head.data.polygons) == 16

    targets_path.write_text('{"forehead": [0, 0, 0]}', encoding="utf-8")
    try:
        face_fit.fit(head, targets_path)
    except ValueError as exc:
        assert "movable landmark names" in str(exc)
    else:
        raise AssertionError("The fit accepted a displacement for a protected pin")
    basis.data[1].co.x -= 0.05
    try:
        face_fit.fit(head)
    except ValueError as exc:
        assert "basis mesh changed" in str(exc)
    else:
        raise AssertionError("The fit accepted controls bound to a stale mesh")
    bpy.ops.wm.open_mainfile(filepath=str(source))
    assert list(bpy.data.objects["Head"].data.shape_keys.key_blocks.keys()) == ["Basis", "Blink"]
    print("PASS: saved named controls, local and JSON edits, pins, masked geometry, UVs, and existing keys")


if __name__ == "__main__":
    with TemporaryDirectory() as folder:
        exercise(Path(folder))
