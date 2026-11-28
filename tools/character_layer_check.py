"""Review surface crossings between evaluated Blender character layers."""
from argparse import ArgumentParser
from dataclasses import dataclass
from hashlib import file_digest
import json
import math
from pathlib import Path
import struct
import sys
import zlib

import bpy
from mathutils import Matrix
from mathutils.bvhtree import BVHTree
import numpy as np


ROLES = ("Body", "Face", "Hair", "Armor")
FINDINGS_LIMIT = 80


def arguments():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("scene", type=Path)
    parser.add_argument("--out-dir", type=Path, required=True)
    parser.add_argument("--clip")
    parser.add_argument("--samples", type=int, default=5, choices=range(2, 25), metavar="2..24")
    return parser.parse_args(sys.argv[sys.argv.index("--") + 1:])


def checksum(path):
    with path.open("rb") as source:
        return file_digest(source, "sha256").hexdigest()


def scene_layers(scene):
    current = {obj.name for obj in bpy.context.view_layer.objects}
    layers = {}
    roles = {}
    for role in ROLES:
        collection = bpy.data.collections.get(role)
        if not collection:
            continue
        meshes = sorted((obj for obj in collection.all_objects if obj.type == "MESH" and obj.name in current),
                        key=lambda obj: obj.name)
        if not meshes:
            continue
        for obj in meshes:
            if obj.name in roles:
                raise ValueError(f"{obj.name} belongs to both {roles[obj.name]} and {role}")
            roles[obj.name] = role
        layers[role] = meshes
    if "Body" not in layers or len(layers) < 2:
        raise ValueError("Use a scene with a Body collection and at least one Face, Hair, or Armor layer")
    rigs = [obj for obj in scene.objects if obj.type == "ARMATURE" and obj.name in current]
    if len(rigs) != 1:
        raise ValueError("Layer review expects one shared armature in the active view layer")
    return layers, rigs[0]


def action_bindings(rig):
    for action in sorted(bpy.data.actions, key=lambda a: a.name):
        bindings = []
        for slot in action.slots:
            if slot.target_id_type != "OBJECT":
                continue
            curves = [curve for layer in action.layers for strip in layer.strips
                      for bag in strip.channelbags if bag.slot_handle == slot.handle
                      for curve in bag.fcurves]
            paths = {curve.data_path for curve in curves if not curve.mute and curve.data_path.startswith("pose.bones[")}
            if not paths:
                continue
            try:
                for path in paths:
                    rig.path_resolve(path)
            except ValueError:
                continue
            ranges = [curve.range() for curve in curves if not curve.mute and not curve.is_empty]
            if ranges:
                bindings.append((slot, min(r[0] for r in ranges), max(r[1] for r in ranges)))
        if len(bindings) > 1:
            bindings = [item for item in bindings if item[0].name_display == rig.name]
        if len(bindings) == 1:
            yield action.name, (action, *bindings[0])


@dataclass
class Mesh:
    name: str
    vertices: list
    triangles: list
    tree: BVHTree

    @classmethod
    def evaluated(cls, obj, depsgraph):
        evaluated = obj.evaluated_get(depsgraph)
        mesh = evaluated.to_mesh()
        try:
            mesh.calc_loop_triangles()
            world = evaluated.matrix_world
            vertices = [world @ vertex.co for vertex in mesh.vertices]
            triangles = [tuple(face.vertices) for face in mesh.loop_triangles]
        finally:
            evaluated.to_mesh_clear()
        if not triangles or not all(math.isfinite(c) for vertex in vertices for c in vertex):
            raise ValueError(f"{obj.name} needs finite evaluated mesh triangles")
        return cls(obj.name, vertices, triangles, BVHTree.FromPolygons(vertices, triangles, all_triangles=True))

    def topology(self):
        return len(self.vertices), self.triangles


def plane_cut(points, normal, anchor, epsilon):
    distances = [normal.dot(p - anchor) for p in points]
    if min(distances) >= -epsilon or max(distances) <= epsilon:
        return []
    ends = []
    for i, start in enumerate(points):
        d = distances[i]
        j = (i + 1) % 3
        e = distances[j]
        if d == 0:
            ends.append(start)
        elif (d < 0 < e) or (e < 0 < d):
            ends.append(start.lerp(points[j], d / (d - e)))
    return ends


def crossing(a, b, epsilon):
    na = (a[1] - a[0]).cross(a[2] - a[0]).normalized()
    nb = (b[1] - b[0]).cross(b[2] - b[0]).normalized()
    direction = na.cross(nb)
    if direction.length < 1e-6:
        return None
    ca = plane_cut(a, nb, b[0], epsilon)
    cb = plane_cut(b, na, a[0], epsilon)
    if len(ca) != 2 or len(cb) != 2:
        return None
    direction.normalize()
    first, second = (sorted(direction.dot(p - ca[0]) for p in line) for line in (ca, cb))
    start, end = max(first[0], second[0]), min(first[1], second[1])
    if end - start <= epsilon:
        return None
    return ca[0] + direction * start, ca[0] + direction * end


def evaluate(layers):
    bpy.context.view_layer.update()
    depsgraph = bpy.context.evaluated_depsgraph_get()
    return {role: [Mesh.evaluated(obj, depsgraph) for obj in objects]
            for role, objects in layers.items()}


def measure(meshes, frame, epsilon, rest=None, topology=None):
    rows, pairs, marks = [], set(), []
    for role, layer in meshes.items():
        if role == "Body":
            continue
        count = new = unclassified = 0
        for part in layer:
            for body in meshes["Body"]:
                comparable = topology is None or all(topology[obj.name] == obj.topology() for obj in (body, part))
                for body_id, part_id in sorted(body.tree.overlap(part.tree)):
                    a = [body.vertices[i] for i in body.triangles[body_id]]
                    b = [part.vertices[i] for i in part.triangles[part_id]]
                    segment = crossing(a, b, epsilon)
                    if not segment:
                        continue
                    identity = body.name, part.name, body_id, part_id
                    count += 1
                    category = "unclassified" if not comparable else (
                        "rest" if rest is None else ("existing" if identity in rest else "new"))
                    new += category == "new"
                    unclassified += category == "unclassified"
                    if rest is None:
                        pairs.add(identity)
                    if len(marks) < FINDINGS_LIMIT or category == "new":
                        marks.append({"layer": role, "body": body.name, "part": part.name,
                                      "body_triangle": body_id, "part_triangle": part_id,
                                      "kind": category, "segment": [list(point) for point in segment]})
                        if len(marks) > FINDINGS_LIMIT:
                            # Keep the first new findings ahead of existing contacts.
                            marks.sort(key=lambda mark: mark["kind"] != "new")
                            marks.pop()
        rows.append({"layer": role, "crossings": count, "new_crossings": new,
                     "unclassified_crossings": unclassified})
    marks.sort(key=lambda mark: mark["kind"] != "new")
    totals = {key: sum(row[key] for row in rows)
              for key in ("crossings", "new_crossings", "unclassified_crossings")}
    return {"frame": frame, "layers": rows, "findings": marks, **totals}, pairs


def paint_triangle(mask, points):
    low = np.maximum(np.floor(points.min(axis=0)).astype(int), 0)
    high = np.minimum(np.ceil(points.max(axis=0)).astype(int) + 1, mask.shape[::-1])
    x0, y0 = low
    x1, y1 = high
    if x1 <= x0 or y1 <= y0:
        return
    ys, xs = np.ogrid[y0:y1, x0:x1]
    edges = points[[1, 2, 0]] - points
    signs = [(xs + .5 - x) * dy - (ys + .5 - y) * dx for (x, y), (dx, dy) in zip(points, edges)]
    mask[y0:y1, x0:x1] |= np.logical_and.reduce([s > 0 for s in signs]) | np.logical_and.reduce([s < 0 for s in signs])


def png_chunk(name, data):
    data = name + data
    return struct.pack(">I", len(data) - 4) + data + struct.pack(">I", zlib.crc32(data))


def overlay(meshes, marks):
    size = 416
    colors = {"Body": (110, 132, 150), "Face": (83, 186, 183), "Hair": (193, 143, 84), "Armor": (134, 124, 181)}
    packed = [(role, np.asarray([tuple(v) for mesh in layer for v in mesh.vertices])) for role, layer in meshes.items()]
    points = np.concatenate([vertices for _, vertices in packed], axis=0)
    low, high = points.min(axis=0), points.max(axis=0)
    center = (low + high) / 2
    scale = (size - 46) / max((high - low).max(), 1e-8)
    canvas = np.full((size, size * 2 + 12, 3), [23, 29, 37], dtype=np.uint8)
    canvas[:, size:size+12] = [17, 21, 27]
    for horizontal, offset in [(0, 0), (1, size + 12)]:
        panel = canvas[:, offset:offset + size]
        def project(vertices):
            return (vertices[:, [horizontal, 2]] - center[[horizontal, 2]]) * [scale, -scale] + size / 2
        for role, layer in meshes.items():
            coverage = np.zeros((size, size), dtype=bool)
            for mesh in layer:
                coords = project(np.array([tuple(v) for v in mesh.vertices]))
                for a, b, c in mesh.triangles:
                    paint_triangle(coverage, coords[[a, b, c]])
            panel[coverage] = (panel[coverage].astype(np.uint16) * 2 + np.array(colors[role]) * 3) // 5
        for mark in reversed(marks):
            ends = project(np.array(mark["segment"]))
            color = [255, 111, 124] if mark["kind"] == "new" else [255, 209, 117]
            steps = max(1, math.ceil(np.linalg.norm(ends[1] - ends[0])))
            for x, y in np.linspace(*ends, steps + 1).round().astype(int):
                panel[max(0, y-1):y+2, max(0, x-1):x+2] = color
            x, y = ends.mean(axis=0).round().astype(int)
            panel[max(0, y-3):y+4, max(0, x-3):x+4] = color
    header = struct.pack(">IIBBBBB", canvas.shape[1], canvas.shape[0], 8, 2, 0, 0, 0)
    raw = b"".join(b"\0" + row.tobytes() for row in canvas)
    return b"\x89PNG\r\n\x1a\n" + png_chunk(b"IHDR", header) + png_chunk(b"IDAT", zlib.compress(raw)) + png_chunk(b"IEND", b"")


def review(args):
    original = checksum(args.scene)
    bpy.ops.wm.open_mainfile(filepath=str(args.scene), load_ui=False, use_scripts=False)
    scene = bpy.context.scene
    layers, rig = scene_layers(scene)
    actions = dict(action_bindings(rig))
    if args.clip is not None and args.clip not in actions:
        raise ValueError(f"Unknown or ambiguous body action {args.clip!r}. Available: {', '.join(actions) or '(none)'}")
    animation = rig.animation_data_create()
    animation.use_nla = False
    animation.action = None
    rig.data.pose_position = "REST"
    meshes = evaluate(layers)
    topology = {mesh.name: mesh.topology() for layer in meshes.values() for mesh in layer}
    vertices = [v for mesh in meshes["Body"] for v in mesh.vertices]
    extent = max(max(v[i] for v in vertices) - min(v[i] for v in vertices) for i in range(3))
    epsilon = max(1e-8, extent * 1e-6)
    initial, rest = measure(meshes, None, epsilon)
    poses = [initial]
    worst_meshes, worst = meshes, 0
    if args.clip is not None:
        action, slot, first, last = actions[args.clip]
        rig.data.pose_position = "POSE"
        for bone in rig.pose.bones:
            bone.matrix_basis = Matrix.Identity(4)
        animation.action = action
        animation.action_slot = slot
        frames = np.linspace(first, last, args.samples).tolist() if first != last else [float(first)]
        for frame in frames:
            whole = math.floor(frame)
            scene.frame_set(whole, subframe=frame - whole)
            meshes = evaluate(layers)
            finding, _ = measure(meshes, frame, epsilon, rest, topology)
            poses.append(finding)
            score = lambda pose: (pose["new_crossings"], pose["crossings"])
            if score(finding) > score(poses[worst]):
                worst_meshes, worst = meshes, len(poses) - 1
    if checksum(args.scene) != original:
        raise ValueError("The source Blender scene changed during review")
    report = {"schema_version": 1, "scene": args.scene.name, "rig": rig.name, "source_sha256": original,
              "available_clips": list(actions), "clip": args.clip, "tolerance": epsilon,
              "findings_per_pose_limit": FINDINGS_LIMIT, "poses": poses, "overlay_pose": worst}
    image = overlay(worst_meshes, poses[worst]["findings"])
    args.out_dir.mkdir()
    with (args.out_dir / "crossings.png").open("xb") as stream:
        stream.write(image)
    with (args.out_dir / "layer-check.json").open("x", encoding="utf-8") as stream:
        json.dump(report, stream, indent=2, allow_nan=False)


if __name__ == "__main__":
    review(arguments())
