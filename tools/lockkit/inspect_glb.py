"""Print what a GLB holds: objects, meshes, triangle counts, materials and their images."""
import sys
import bpy

args = sys.argv[sys.argv.index("--") + 1:]
bpy.ops.wm.read_factory_settings(use_empty=True)
bpy.ops.import_scene.gltf(filepath=args[0])
for ob in bpy.data.objects:
    line = f"[lk] obj {ob.name!r} type={ob.type} parent={ob.parent.name if ob.parent else None}"
    if ob.type == "MESH":
        me = ob.data
        me.calc_loop_triangles()
        mats = [m.name if m else None for m in me.materials]
        line += f" verts={len(me.vertices)} polys={len(me.polygons)} tris={len(me.loop_triangles)} uvs={[u.name for u in me.uv_layers]} mats={mats} groups={len(ob.vertex_groups)}"
        dims = ob.dimensions
        line += f" dims=({dims.x:.3f},{dims.y:.3f},{dims.z:.3f})"
    print(line)
for m in bpy.data.materials:
    imgs = [n.image.name for n in (m.node_tree.nodes if m.node_tree else []) if n.type == "TEX_IMAGE" and n.image]
    print(f"[lk] mat {m.name!r} blend={getattr(m, 'surface_render_method', '?')} images={imgs}")
for im in bpy.data.images:
    print(f"[lk] img {im.name!r} size={tuple(im.size)} packed={bool(im.packed_file)}")
for a in [o for o in bpy.data.objects if o.type == "ARMATURE"]:
    print(f"[lk] armature {a.name!r} bones={len(a.data.bones)}")
