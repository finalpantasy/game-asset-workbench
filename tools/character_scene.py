"""Assemble measured character references and supplied GLBs in a new Blender scene."""
import argparse
from hashlib import sha256
import json
import math
from pathlib import Path
import shutil
import struct
import sys
from tempfile import TemporaryDirectory

import bpy
from mathutils import Matrix, Vector

ROLES = ("face", "hair", "armor")
RIG_TOLERANCE = 1e-5
FRONT_BASIS = ((1, 0, 0), (0, 0, 1), (0, -1, 0))
SIDE_BASIS = ((0, 1, 0), (0, 0, 1), (1, 0, 0))


def arguments():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--references", type=Path, required=True)
    parser.add_argument("--body", type=Path, required=True)
    parser.add_argument("--out-dir", type=Path, required=True)
    for role in ROLES:
        parser.add_argument("--" + role, type=Path)
        parser.add_argument("--" + role + "-bone")
    return parser.parse_args(sys.argv[sys.argv.index("--") + 1:])


def embedded_glb(path):
    with path.open("rb") as stream:
        header = stream.read(20)
        if len(header) != 20:
            raise ValueError(f"{path.name} is not a GLB")
        magic, version, length, size, kind = struct.unpack("<4sIIII", header)
        if ((magic, version, kind) != (b"glTF", 2, 0x4E4F534A)
                or length != path.stat().st_size or not 0 < size <= length - 20):
            raise ValueError(f"{path.name} is not a GLB 2.0 file")
        doc = json.loads(stream.read(size))
    for entry in (*doc.get("images", []), *doc.get("buffers", [])):
        if "uri" in entry:
            raise ValueError(f"{path.name} must embed its buffers and images")


def calibration(folder):
    data = json.loads((folder / "reference-report.json").read_text(encoding="utf-8"))
    if data.get("schema_version") != 1:
        raise ValueError("Use a reference report exported from GAW References")
    reg = data["registration"]
    pixels, scale = reg["image_size"], float(reg["pixels_per_unit"])
    origin = tuple(map(float, reg["origin_px"]))
    height = float(data["height"])
    if (pixels != [768, 768] or len(origin) != 2
            or not all(0 <= v <= 768 for v in origin)
            or not math.isfinite(scale) or not math.isfinite(height) or height <= 0
            or scale <= 0 or not 0 < height * scale <= 768):
        raise ValueError("Invalid reference registration")
    sections = data["sections"]
    if not 1 <= len(sections) <= 32:
        raise ValueError("Invalid reference section count")
    for row in sections:
        values = [*row["x_bounds"], *row["y_bounds"], row["front_z"], row["side_z"]]
        if (len(row["x_bounds"]) != 2 or len(row["y_bounds"]) != 2
                or not all(type(v) in (int, float) and math.isfinite(v) for v in values)
                or row["x_bounds"][0] >= row["x_bounds"][1] or row["y_bounds"][0] >= row["y_bounds"][1]
                or not isinstance(row["name"], str) or not 1 <= len(row["name"]) <= 40
                or type(row["within_tolerance"]) is not bool):
            raise ValueError("Invalid section measurement")
    return height, scale, origin, sections


def collection(name):
    layer = bpy.data.collections.new(name)
    bpy.context.scene.collection.children.link(layer)
    return layer


def move_to(obj, layer):
    layer.objects.link(obj)
    for previous in list(obj.users_collection):
        if previous != layer:
            previous.objects.unlink(obj)


def import_glb(path):
    before = set(bpy.data.objects)
    settings = {"filepath": str(path)}
    if "disable_bone_shape" in bpy.ops.import_scene.gltf.get_rna_type().properties:
        settings["disable_bone_shape"] = True
    result = bpy.ops.import_scene.gltf(**settings)
    if "FINISHED" not in result:
        raise ValueError(f"Could not import {path.name}")
    bpy.context.view_layer.update()
    objects = [obj for obj in bpy.data.objects if obj not in before]
    meshes = [obj for obj in objects if obj.type == "MESH"]
    rigs = [obj for obj in objects if obj.type == "ARMATURE"]
    if not meshes:
        raise ValueError(f"{path.name} has no meshes")
    return objects, meshes, rigs


def skin_modifiers(mesh):
    return [modifier for modifier in mesh.modifiers if modifier.type == "ARMATURE"]


def compatible(source, body):
    if set(source.data.bones.keys()) != set(body.data.bones.keys()):
        return False
    for bone in source.data.bones:
        other = body.data.bones[bone.name]
        if (bone.parent and bone.parent.name) != (other.parent and other.parent.name):
            return False
        a = source.matrix_world @ bone.matrix_local
        b = body.matrix_world @ other.matrix_local
        if any(abs(x - y) > RIG_TOLERANCE for x_row, y_row in zip(a, b) for x, y in zip(x_row, y_row)):
            return False
    return True


def parent_keep_world(obj, parent):
    transform = obj.matrix_world.copy()
    obj.parent = parent
    obj.parent_type = "OBJECT"
    obj.matrix_parent_inverse = Matrix.Identity(4)
    obj.matrix_world = transform


def add_part(role, path, bone, rig):
    objects, meshes, rigs = import_glb(path)
    if bone and (rigs or bone not in rig.data.bones):
        raise ValueError(f"{role}: choose an existing body bone for a mesh without a rig")
    if not bone and (len(rigs) != 1 or not compatible(rigs[0], rig)):
        raise ValueError(f"{role}: supply a mesh with the body's rest rig or select a rigid bone")
    target = collection(role)
    for mesh in meshes:
        modifiers = skin_modifiers(mesh)
        if bone:
            if modifiers:
                raise ValueError(f"{role}: a rigid layer cannot carry another armature")
            group = mesh.vertex_groups.get(bone) or mesh.vertex_groups.new(name=bone)
            group.add(range(len(mesh.data.vertices)), 1.0, "REPLACE")
            modifier = mesh.modifiers.new("Shared rig", "ARMATURE")
        else:
            if len(modifiers) != 1 or modifiers[0].object != rigs[0]:
                raise ValueError(f"{role}: every skinned mesh must use its imported rig")
            modifier = modifiers[0]
        parent_keep_world(mesh, rig)
        modifier.object = rig
        move_to(mesh, target)
    for obj in objects:
        if obj.type != "MESH":
            bpy.data.objects.remove(obj, do_unlink=True)
    return {"objects": [mesh.name for mesh in meshes], "binding": "rigid" if bone else "weights",
            "bone": bone}


def world_meshes(objects):
    view = bpy.context.evaluated_depsgraph_get()
    for obj in objects:
        evaluated = obj.evaluated_get(view)
        mesh = evaluated.to_mesh()
        try:
            vertices = [evaluated.matrix_world @ vertex.co for vertex in mesh.vertices]
            mesh.calc_loop_triangles()
            yield vertices, [tuple(triangle.vertices) for triangle in mesh.loop_triangles]
        finally:
            evaluated.to_mesh_clear()


def bounds(meshes):
    points = [vertex for vertices, _ in meshes for vertex in vertices]
    if not points or not all(math.isfinite(x) for point in points for x in point):
        raise ValueError("Body has no finite rest geometry")
    low = Vector(min(point[axis] for point in points) for axis in range(3))
    high = Vector(max(point[axis] for point in points) for axis in range(3))
    return low, high


def fit_body(meshes, height):
    low, high = bounds(meshes)
    if high.z - low.z < 1e-6:
        raise ValueError("Body has no upright height")
    factor = height / (high.z - low.z)
    center = Vector(((low.x + high.x) / 2, (low.y + high.y) / 2, low.z))
    return Matrix.Translation(-center * factor) @ Matrix.Scale(factor, 4), factor


def cross_section(vertices, triangles, heights):
    spans = [[math.inf, -math.inf] for _ in heights]
    for triangle in triangles:
        points = [vertices[index] for index in triangle]
        lower = min(point.z for point in points)
        upper = max(point.z for point in points)
        for index, (z, axis) in enumerate(heights):
            if lower > z or upper < z:
                continue
            for a, b in zip(points, points[1:] + points[:1]):
                if min(a.z, b.z) <= z <= max(a.z, b.z):
                    mix = (z - a.z) / (b.z - a.z) if a.z != b.z else 0
                    value = a[axis] + (b[axis] - a[axis]) * mix
                    spans[index][0] = min(spans[index][0], value)
                    spans[index][1] = max(spans[index][1], value)
    return spans


def compare_sections(meshes, sections):
    heights = [pair for row in sections for pair in ((row["front_z"], 0), (row["side_z"], 1))]
    limits = [cross_section(vertices, triangles, heights) for vertices, triangles in meshes]
    spans = []
    for bounds in zip(*limits):
        low, high = min(pair[0] for pair in bounds), max(pair[1] for pair in bounds)
        spans.append(high - low if math.isfinite(low) and math.isfinite(high) else None)
    result = []
    for i, row in enumerate(sections):
        ref_width = row["x_bounds"][1] - row["x_bounds"][0]
        ref_depth = row["y_bounds"][1] - row["y_bounds"][0]
        width, depth = spans[2*i:2*i+2]
        result.append({
            "name": row["name"], "reference_width": ref_width, "reference_depth": ref_depth,
            "body_width": width, "body_depth": depth,
            "width_difference": width - ref_width if width is not None else None,
            "depth_difference": depth - ref_depth if depth is not None else None,
            "front_z": row["front_z"], "side_z": row["side_z"],
            "reference_within_tolerance": row["within_tolerance"],
        })
    return result


def add_references(folder, scale, origin):
    layer = collection("References")
    for view, basis in (("Front", FRONT_BASIS), ("Side", SIDE_BASIS)):
        path = folder / f"aligned-{view.lower()}.png"
        with path.open("rb") as stream:
            header = stream.read(24)
        if (len(header) != 24 or header[:8] != b"\x89PNG\r\n\x1a\n"
                or struct.unpack_from(">II", header, 16) != (768, 768)):
            raise ValueError(f"{path.name} must be a 768-pixel aligned PNG from GAW")
        image = bpy.data.images.load(str(path))
        image.pack()
        plane = bpy.data.objects.new(f"GAW {view}", None)
        layer.objects.link(plane)
        plane.empty_display_type = "IMAGE"
        plane.data = image
        plane.empty_display_size = 768 / scale
        plane.empty_image_offset = (-origin[0] / 768, -(768 - origin[1]) / 768)
        plane.rotation_euler = Matrix(basis).transposed().to_euler()
        plane.use_empty_image_alpha = True
        plane.empty_image_depth = "BACK"
        plane.show_empty_image_perspective = False
        plane.show_empty_image_only_axis_aligned = True


def add_guides(sections):
    layer = collection("Measurements")
    for row in sections:
        for view, (lo, hi), z in (
            ("Front", row["x_bounds"], row["front_z"]),
            ("Side", row["y_bounds"], row["side_z"]),
        ):
            name = f'{view} · {row["name"]}'
            curve = bpy.data.curves.new(name, "CURVE")
            curve.dimensions = "3D"
            line = curve.splines.new("POLY")
            line.points.add(1)
            for point, x in zip(line.points, (lo, hi)):
                point.co = (x, 0, z, 1) if view == "Front" else (0, x, z, 1)
            obj = bpy.data.objects.new(name, curve)
            layer.objects.link(obj)
            obj.hide_render = True
            obj.hide_select = True
            obj["reference_within_tolerance"] = row["within_tolerance"]


def set_opening_view(height):
    for screen in bpy.data.screens:
        for area in screen.areas:
            if area.type == "VIEW_3D":
                view = area.spaces.active.region_3d
                view.view_rotation = Matrix(FRONT_BASIS).transposed().to_quaternion()
                view.view_perspective = "ORTHO"
                view.view_location = (0, 0, height / 2)
                view.view_distance = height * 1.55


def mesh_signature(mesh):
    checksum = sha256()
    for vertex in mesh.data.vertices:
        checksum.update(struct.pack("<3f", *vertex.co))
        for entry in vertex.groups:
            checksum.update(struct.pack("<If", entry.group, entry.weight))
    shapes = mesh.data.shape_keys
    if shapes:
        for shape in shapes.key_blocks:
            checksum.update(shape.name.encode("utf-8") + b"\0")
            for point in shape.data:
                checksum.update(struct.pack("<3f", *point.co))
    return checksum.digest()


def validate_saved(path, rig_name, bone_names, layers, actions, signatures):
    bpy.ops.wm.open_mainfile(filepath=str(path), load_ui=False, use_scripts=False)
    rigs = [obj for obj in bpy.context.scene.objects if obj.type == "ARMATURE"]
    if len(rigs) != 1 or rigs[0].name != rig_name or list(rigs[0].data.bones.keys()) != bone_names:
        raise ValueError("Saved scene did not retain the shared rig")
    for action in actions:
        if action not in bpy.data.actions:
            raise ValueError("Saved scene lost a body action")
    for name, metadata in layers.items():
        objects = bpy.data.collections[name].objects
        expected = [objects[obj] for obj in metadata["objects"]]
        for mesh in expected:
            if mesh_signature(mesh) != signatures[mesh.name]:
                raise ValueError(f"Saved {name} layer changed mesh coordinates, weights, or shape keys")
            modifiers = skin_modifiers(mesh)
            if name != "Body" and (len(modifiers) != 1 or modifiers[0].object != rigs[0]):
                raise ValueError(f"Saved {name} layer lost its shared rig binding")
            if metadata["binding"] == "rigid":
                group = mesh.vertex_groups[metadata["bone"]]
                if any(abs(group.weight(vertex.index) - 1.0) > RIG_TOLERANCE for vertex in mesh.data.vertices):
                    raise ValueError(f"Saved {name} layer lost its rigid weights")
    if any(not bpy.data.objects[f"GAW {name}"].data.packed_file for name in ("Front", "Side")):
        raise ValueError("Saved scene lost a packed reference plane")
    return {"passed": True, "armatures": len(rigs), "packed_views": 2}


def build(args):
    height, pixels_per_unit, origin, sections = calibration(args.references)
    parts = [(role.title(), getattr(args, role), getattr(args, role + "_bone")) for role in ROLES]
    for role, path, bone in parts:
        if bone and path is None:
            raise ValueError(f"{role}: choose a GLB before setting a rigid bone")
    for path in [args.body, *(path for _, path, _ in parts if path is not None)]:
        embedded_glb(path)
    bpy.ops.wm.read_factory_settings(use_empty=True)
    body_objects, body_meshes, rigs = import_glb(args.body)
    if len(rigs) != 1 or not any(mod.object == rigs[0] for mesh in body_meshes for mod in skin_modifiers(mesh)):
        raise ValueError("Body GLB must have one rig and a skinned mesh")
    rig = rigs[0]
    rig.data.pose_position = "REST"
    bpy.context.view_layer.update()
    transform, factor = fit_body(list(world_meshes(body_meshes)), height)
    body = collection("Body")
    for obj in body_objects:
        move_to(obj, body)
    root = bpy.data.objects.new("GAW Character Fit", None)
    body.objects.link(root)
    for obj in body_objects:
        if obj.parent not in body_objects:
            parent_keep_world(obj, root)
    bpy.context.view_layer.update()
    actions = [action.name for action in bpy.data.actions]
    for action in bpy.data.actions:
        action.use_fake_user = True
    layers = {"Body": {"objects": [mesh.name for mesh in body_meshes], "binding": "weights", "bone": None}}
    for role, path, bone in parts:
        if path is not None:
            layers[role] = add_part(role, path, bone, rig)
    root.matrix_world = transform
    bpy.context.view_layer.update()
    add_references(args.references, pixels_per_unit, origin)
    add_guides(sections)
    bpy.ops.file.pack_all()
    set_opening_view(height)
    names = list(rig.data.bones.keys())
    rig_name = rig.name
    fitted = list(world_meshes(body_meshes))
    low, high = bounds(fitted)
    actual_height = high.z - low.z
    if not math.isclose(actual_height, height, rel_tol=1e-5, abs_tol=1e-7) or abs(low.z) > max(height * 1e-5, 1e-7):
        raise ValueError("The evaluated body did not reach the reference height and ground")
    measured = compare_sections(fitted, sections)
    report = {
        "schema_version": 1, "body_fit": {
            "height": actual_height, "reference_height": height, "uniform_scale": factor,
            "bounds": {"min": list(low), "max": list(high)},
        },
        "rig": {"name": rig_name, "bones": names, "actions": actions},
        "layers": layers, "sections": measured,
    }
    signatures = {name: mesh_signature(bpy.data.objects[name]) for layer in layers.values() for name in layer["objects"]}
    with TemporaryDirectory(dir=args.out_dir) as directory:
        temporary = Path(directory) / "character.blend"
        bpy.ops.wm.save_as_mainfile(filepath=str(temporary))
        report["readback"] = validate_saved(temporary, rig_name, names, layers, actions, signatures)
        with temporary.open("rb") as source, (args.out_dir / "character.blend").open("xb") as target:
            shutil.copyfileobj(source, target)
    with (args.out_dir / "character-scene.json").open("x", encoding="utf-8") as stream:
        json.dump(report, stream, indent=2, allow_nan=False)
    print("GAW character scene saved and reopened with one rig and two packed reference views.")


if __name__ == "__main__":
    build(arguments())
