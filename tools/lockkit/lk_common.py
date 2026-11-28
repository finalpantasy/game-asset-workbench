"""Shared helpers for lockkit's Blender scripts (run inside Blender's Python)."""
import json
import struct
import sys

import bpy
from mathutils import Vector


def script_args():
    return sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []


def g2b(p):
    """glTF model space (Y up) to Blender space (Z up), as the glTF importer converts."""
    return Vector((p[0], -p[2], p[1]))


def load_locks(path):
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def load_visible(path, step=1):
    data = open(path, "rb").read()
    n = len(data) // 12
    pts = []
    for i in range(0, n, step):
        x, y, z = struct.unpack_from("<3f", data, i * 12)
        pts.append(Vector((x, -z, y)))
    return pts


def reset_scene():
    bpy.ops.wm.read_factory_settings(use_empty=True)


def reset_collection(name):
    col = bpy.data.collections.get(name)
    if col:
        for ob in list(col.objects):
            bpy.data.objects.remove(ob, do_unlink=True)
    else:
        col = bpy.data.collections.new(name)
        bpy.context.scene.collection.children.link(col)
    return col


def say(msg):
    print(f"[lk] {msg}", flush=True)
