"""Blender step after cut_cards.py: weld, flatten each card's interior grid, triangulate, export.

Run: run_blender.ps1 finish_cards.py OUT_DIR [DISSOLVE_DEG]
Reads OUT_DIR/cut-raw.glb, writes OUT_DIR/cut-flat.glb (normals are redone by
`cut_cards.py normals OUT_DIR`, which writes OUT_DIR/locks-hd.glb).
"""
import json
import math
import os
import sys
import time

import bmesh
import bpy

args = sys.argv[sys.argv.index("--") + 1:]
out_dir = args[0]
deg = float(args[1]) if len(args) > 1 else 0.5
WELD = 1e-6

t0 = time.time()
bpy.ops.wm.read_factory_settings(use_empty=True)
bpy.ops.import_scene.gltf(filepath=os.path.join(out_dir, "cut-raw.glb"))
ob = next(o for o in bpy.data.objects if o.type == "MESH")
me = ob.data
bm = bmesh.new()
bm.from_mesh(me)
v0, f0 = len(bm.verts), len(bm.faces)
bmesh.ops.remove_doubles(bm, verts=bm.verts, dist=WELD)
v1 = len(bm.verts)
bmesh.ops.dissolve_limit(bm, angle_limit=math.radians(deg), use_dissolve_boundaries=False,
                         verts=bm.verts, edges=bm.edges, delimit={"UV"})
bmesh.ops.triangulate(bm, faces=bm.faces, quad_method="BEAUTY", ngon_method="BEAUTY")
bm.to_mesh(me)
bm.free()
tris = len(me.polygons)
bpy.ops.object.select_all(action="DESELECT")
ob.select_set(True)
bpy.context.view_layer.objects.active = ob
bpy.ops.export_scene.gltf(filepath=os.path.join(out_dir, "cut-flat.glb"), export_format="GLB", use_selection=True,
                          export_apply=True, export_normals=True, export_materials="NONE")
rep = {"raw_verts": v0, "raw_faces": f0, "welded_verts": v1, "final_verts": len(me.vertices), "final_tris": tris,
       "dissolve_deg": deg, "seconds": round(time.time() - t0, 1)}
json.dump(rep, open(os.path.join(out_dir, "finish.json"), "w"), indent=1)
print("[lk] finish", json.dumps(rep))
