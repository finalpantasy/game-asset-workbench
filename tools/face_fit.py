"""Edit named head landmarks in Blender and bake their fit as a relative shape key."""

import argparse
import hashlib
import json
import math
import sys
from pathlib import Path

import bpy
import numpy as np
from mathutils import Vector


KEY_NAME = "GAW Face Fit"
COLLECTION_PROP = "gaw_face_fit_controls"
CONFIG_PROP = "gaw_face_fit_config"
LANDMARK_PROP = "gaw_face_fit_landmark"
SIGNATURE_PROP = "gaw_face_fit_basis"


def basis_points(head):
    keys = head.data.shape_keys
    if keys and not keys.use_relative:
        raise ValueError("Face Fit requires relative shape keys")
    vertices = keys.reference_key.data if keys else head.data.vertices
    points = np.empty(len(vertices) * 3, dtype=np.float32)
    vertices.foreach_get("co", points)
    return points.reshape(-1, 3).astype(np.float64)


def anchors(config, count):
    if not isinstance(config, dict) or set(config) != {"vertex_group", "radius", "landmarks", "pins"}:
        raise ValueError("Config requires vertex_group, radius, landmarks, and pins")
    radius = config["radius"]
    if type(radius) not in (int, float) or not math.isfinite(radius) or radius <= 0:
        raise ValueError("Radius must be a positive finite number in mesh-local units")
    moves, pins = config["landmarks"], config["pins"]
    if not isinstance(moves, dict) or not moves or not isinstance(pins, dict):
        raise ValueError("Landmarks and pins must be named vertex maps with at least one landmark")
    if moves.keys() & pins.keys():
        raise ValueError("Landmark and pin names must be distinct")
    named = moves | pins
    if any(not name.strip() for name in named):
        raise ValueError("Landmark and pin names cannot be empty")
    if any(type(index) is not int or not 0 <= index < count for index in named.values()):
        raise ValueError("Landmarks and pins must select valid vertex indices")
    if len(set(named.values())) != len(named):
        raise ValueError("Each landmark and pin must use a different vertex")
    return named


def mask_weights(head, name):
    if not isinstance(name, str) or name not in head.vertex_groups:
        raise ValueError("Select an existing vertex group as the editable face region")
    index = head.vertex_groups[name].index
    return np.fromiter(
        (next((item.weight for item in v.groups if item.group == index), 0.0)
         for v in head.data.vertices),
        dtype=np.float64,
        count=len(head.data.vertices),
    )


def kernel(points, stations, radius):
    distances = np.linalg.norm(points[:, None, :] - stations[None, :, :], axis=-1) / radius
    falloff = np.maximum(1 - distances, 0)
    # Compactly supported C2 Wendland kernel in three dimensions.
    return falloff**4 * (4 * distances + 1)


def prepare(head, config):
    if head.type != "MESH" or head.mode != "OBJECT" or head.data.users != 1 or head.data.library:
        raise ValueError("Select a local mesh with single-user data in Object Mode")
    basis = basis_points(head)
    named = anchors(config, len(basis))
    weights = mask_weights(head, config["vertex_group"])
    if any(weights[i] != 1.0 for i in config["landmarks"].values()):
        raise ValueError("Every movable landmark must have weight 1 in the editable vertex group")
    stations = basis[list(named.values())]
    matrix = kernel(stations, stations, config["radius"])
    if np.linalg.cond(matrix) > 1e8:
        raise ValueError("Landmarks or pins are coincident or too close for this support radius")
    return basis, named, weights, stations, matrix


def add_controls(head, config):
    basis, _, _, _, _ = prepare(head, config)
    keys = head.data.shape_keys
    if head.get(COLLECTION_PROP) or (keys and KEY_NAME in keys.key_blocks):
        raise ValueError("This mesh already has Face Fit controls or a key named " + KEY_NAME)
    collection = bpy.data.collections.new(f"{KEY_NAME} | {head.name}")
    bpy.context.scene.collection.children.link(collection)
    collection.hide_render = True
    collection[CONFIG_PROP] = json.dumps(config)
    collection[SIGNATURE_PROP] = hashlib.sha256(basis.tobytes()).hexdigest()
    collection["support_radius"] = float(config["radius"])
    head[COLLECTION_PROP] = collection
    for name, index in config["landmarks"].items():
        control = bpy.data.objects.new(f"Face | {name}", None)
        collection.objects.link(control)
        control.parent = head
        control.location = basis[index]
        control.empty_display_type = "SPHERE"
        control.empty_display_size = config["radius"] * 0.10
        control.show_in_front = True
        control.show_name = True
        control[LANDMARK_PROP] = name
    return collection


def controls_for(head, config, collection):
    controls = {obj.get(LANDMARK_PROP): obj for obj in collection.objects}
    if (controls.keys() != config["landmarks"].keys()
            or len(controls) != len(collection.objects)
            or any(obj.parent != head or obj.type != "EMPTY" for obj in controls.values())):
        raise ValueError("Keep one named Empty parented to the head for each movable landmark")
    return controls


def read_targets(path, expected):
    targets = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(targets, dict) or targets.keys() - expected.keys():
        raise ValueError("Targets must map existing movable landmark names to XYZ positions")
    for name, point in targets.items():
        if (not isinstance(point, list) or len(point) != 3
                or any(type(x) not in (int, float) or not math.isfinite(x) for x in point)):
            raise ValueError(f"{name}: expected three finite mesh-local coordinates")
    return targets


def fit(head, targets_path=None):
    collection = head.get(COLLECTION_PROP)
    if collection is None:
        raise ValueError("This mesh has no Face Fit controls")
    config = json.loads(collection[CONFIG_PROP])
    config["radius"] = collection["support_radius"]
    basis, named, weights, stations, matrix = prepare(head, config)
    if collection.get(SIGNATURE_PROP) != hashlib.sha256(basis.tobytes()).hexdigest():
        raise ValueError("The basis mesh changed after setup. Set up controls on the new basis mesh")
    controls = controls_for(head, config, collection)
    targets = read_targets(targets_path, controls) if targets_path else {}
    bpy.context.view_layer.update()
    requested = np.array([
        targets.get(name, tuple((controls[name].matrix_parent_inverse @ controls[name].matrix_basis).translation))
        if name in controls else basis[index]
        for name, index in named.items()
    ])
    differences = requested - stations
    coefficients = np.linalg.solve(matrix, differences)
    result = basis.copy()
    movable = np.flatnonzero(weights)
    for batch in np.array_split(movable, max(1, math.ceil(len(movable) / 4096))):
        shifts = kernel(basis[batch], stations, config["radius"]) @ coefficients
        result[batch] += shifts * weights[batch, None]
    result = result.astype(np.float32)
    if not np.isfinite(result).all():
        raise ValueError("The fit produced non-finite mesh coordinates")
    errors = np.linalg.norm(result[list(named.values())] - requested, axis=1)
    tolerance = max(config["radius"] * 1e-6, float(np.abs(basis).max()) * 3e-7)
    if float(errors.max()) > tolerance:
        raise ValueError("Could not reach the requested landmarks within mesh precision")
    result[list(named.values())] = requested
    errors = np.linalg.norm(result[list(named.values())] - requested, axis=1)

    keys = head.data.shape_keys
    if keys is None:
        head.shape_key_add(name="Basis", from_mix=False)
        keys = head.data.shape_keys
    key = keys.key_blocks.get(KEY_NAME)
    if key is None:
        key = head.shape_key_add(name=KEY_NAME, from_mix=False)
    key.relative_key = keys.reference_key
    key.data.foreach_set("co", result.ravel())
    key.value = 1.0
    head.data.update()

    for name, position in targets.items():
        control = controls[name]
        control.location = control.matrix_parent_inverse.inverted() @ Vector(position)
    return {
        "changed_vertices": int(np.count_nonzero(np.any(result != basis, axis=1))),
        "protected_vertices": int(np.count_nonzero(weights == 0)),
        "landmarks": {
            name: {"requested": requested[i].tolist(), "achieved": result[index].tolist()}
            for i, (name, index) in enumerate(named.items())
        },
        "max_landmark_error": float(errors.max()),
        "shape_key": key.name,
    }


def active_head(context):
    active = context.active_object
    if active and active.get(LANDMARK_PROP) is not None:
        active = active.parent
    return active


class GAW_OT_face_fit_update(bpy.types.Operator):
    bl_idname = "gaw.face_fit_update"
    bl_label = "Update Face Fit"
    bl_options = {"REGISTER", "UNDO"}

    @classmethod
    def poll(cls, context):
        head = active_head(context)
        return head is not None and head.type == "MESH" and head.get(COLLECTION_PROP) is not None

    def execute(self, context):
        try:
            report = fit(active_head(context))
        except (ValueError, np.linalg.LinAlgError) as exc:
            self.report({"ERROR"}, str(exc))
            return {"CANCELLED"}
        self.report({"INFO"}, f"Updated {report['changed_vertices']} vertices")
        return {"FINISHED"}


def draw_menu(self, context):
    self.layout.operator(GAW_OT_face_fit_update.bl_idname)


def register():
    if not hasattr(bpy.types, GAW_OT_face_fit_update.__name__):
        bpy.utils.register_class(GAW_OT_face_fit_update)
        bpy.types.VIEW3D_MT_object.append(draw_menu)


def cli(args):
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(required=True, dest="action")
    setup = actions.add_parser("setup", help="Add movable landmark controls to a copy of a scene")
    setup.add_argument("--config", type=Path, required=True)
    apply = actions.add_parser("fit", help="Rebuild the shape key from the saved controls")
    apply.add_argument("--targets", type=Path, help="Optional mesh-local XYZ targets by landmark name")
    for action in (setup, apply):
        action.add_argument("source", type=Path)
        action.add_argument("output", type=Path)
        action.add_argument("--object", required=True, help="Name of the head mesh object")
    args = parser.parse_args(args)
    output = args.output.resolve()
    if output.exists() or output.suffix.lower() != ".blend":
        parser.error("Output must be a new .blend file")
    bpy.ops.wm.open_mainfile(filepath=str(args.source.resolve()), use_scripts=False)
    head = bpy.context.scene.objects.get(args.object)
    if head is None:
        parser.error(f"Scene has no object named {args.object!r}")
    if args.action == "setup":
        collection = add_controls(head, json.loads(args.config.read_text(encoding="utf-8")))
        report = {"controls": len(collection.objects), "collection": collection.name}
    else:
        report = fit(head, args.targets)
    bpy.ops.wm.save_as_mainfile(filepath=str(output), compress=True)
    print(json.dumps(report, allow_nan=False))


if __name__ == "__main__":
    if "--" in sys.argv and bpy.app.background:
        cli(sys.argv[sys.argv.index("--") + 1:])
    else:
        register()
