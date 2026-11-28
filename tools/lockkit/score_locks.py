"""Score swept locks against stock card hair, by numbers first, then one review sheet.

Run headless: run_blender.ps1 score_locks.py STOCK.glb MEASURE_DIR CANDIDATE.glb OUT_DIR
MEASURE_DIR is a `gaw locks` output (locks.json, visible.bin). Writes OUT_DIR/score.json and
OUT_DIR/sheet.png (rows: stock; candidate on the stock head with stock hair removed; candidate
colored by lock id. Columns: front, back, right, left, top, three-quarter).

Numbers (model units):
- coverage: share of stock's visible hair points within TOL of the candidate surface.
- stray: share of candidate surface samples farther than STRAY from any stock visible point.
- silhouette IoU on the three axis projections (front, side, top): stock visible points (dense,
  splatted) against the candidate's triangles rasterized exactly on one grid. Before 11-18 the
  candidate was splatted from vertices and face centers, which undercounted long faces; IoU from
  builds A-F is not comparable. OUT_DIR/sil-{front,side,top}.png: gray both, red stock missed,
  blue candidate extra.
- mesh: non-manifold edges, loose vertices, separate pieces, triangle count.
"""
import json
import math
import os
import random
import sys

import bmesh
import bpy
import numpy as np
from mathutils import Matrix, Vector
from mathutils.bvhtree import BVHTree
from mathutils.kdtree import KDTree

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from lk_common import g2b, load_locks, load_visible, reset_scene, say, script_args  # noqa: E402

# ---- parameters ----
TOL = 0.006          # coverage distance (two measure cells)
STRAY = 0.05         # candidate farther than this from stock's visible hair counts as stray
SAMPLE_STEP = 3      # every Nth stock visible point for coverage
GRID = 320           # silhouette grid, pixels across the hair's widest side
VIEW_PX = 360        # sheet panel size
MARGIN = 1.25        # camera frame around the hair bounds
HAIR_COLOR = (0.80, 0.45, 0.16, 1.0)  # flat color for the candidate row (linear)
ENGINE = "BLENDER_EEVEE"


def import_glb(path):
    before = set(bpy.data.objects)
    bpy.ops.import_scene.gltf(filepath=path)
    return [o for o in bpy.data.objects if o not in before]


def world_mesh(ob):
    dg = bpy.context.evaluated_depsgraph_get()
    me = ob.evaluated_get(dg).to_mesh()
    bm = bmesh.new()
    bm.from_mesh(me)
    bm.transform(ob.matrix_world)
    ob.evaluated_get(dg).to_mesh_clear()
    return bm


def mesh_checks(bm):
    nonman = sum(1 for e in bm.edges if not e.is_manifold)
    loose = sum(1 for v in bm.verts if not v.link_faces)
    tris = sum(len(f.verts) - 2 for f in bm.faces)
    seen, pieces = set(), 0
    for f in bm.faces:
        if f.index in seen:
            continue
        pieces += 1
        stack = [f]
        seen.add(f.index)
        while stack:
            g = stack.pop()
            for e in g.edges:
                for h in e.link_faces:
                    if h.index not in seen:
                        seen.add(h.index)
                        stack.append(h)
    return {"nonmanifold_edges": nonman, "loose_verts": loose, "pieces": pieces, "triangles": tris}


def surface_samples(bm):
    pts = [v.co.copy() for v in bm.verts]
    pts += [f.calc_center_median() for f in bm.faces]
    return pts


def masks(points, lo, hi, axes):
    a, b = axes
    span = max(hi[a] - lo[a], hi[b] - lo[b])
    s = (GRID - 1) / span
    w = int((hi[a] - lo[a]) * s) + 3
    h = int((hi[b] - lo[b]) * s) + 3
    m = np.zeros((h, w), bool)
    arr = np.array([(p[a], p[b]) for p in points]) if points else np.zeros((0, 2))
    if len(arr):
        x = np.clip(((arr[:, 0] - lo[a]) * s + 1).astype(int), 0, w - 1)
        y = np.clip(((arr[:, 1] - lo[b]) * s + 1).astype(int), 0, h - 1)
        m[y, x] = True
    d = m.copy()  # one-pixel dilation closes the gaps between samples
    d[1:, :] |= m[:-1, :]
    d[:-1, :] |= m[1:, :]
    d[:, 1:] |= m[:, :-1]
    d[:, :-1] |= m[:, 1:]
    return d


def raster_tris(tris, lo, hi, axes, shape):
    """Fill every grid pixel whose center lies inside a projected candidate triangle (exact, not splats)."""
    a, b = axes
    span = max(hi[a] - lo[a], hi[b] - lo[b])
    s = (GRID - 1) / span
    h, w = shape
    m = np.zeros(shape, bool)
    P = np.empty((len(tris), 3, 2))
    P[:, :, 0] = (tris[:, :, a] - lo[a]) * s + 1
    P[:, :, 1] = (tris[:, :, b] - lo[b]) * s + 1
    for t in P:
        x0, y0 = np.floor(t.min(0)).astype(int)
        x1, y1 = np.ceil(t.max(0)).astype(int)
        x0, y0, x1, y1 = max(x0, 0), max(y0, 0), min(x1, w - 1), min(y1, h - 1)
        if x1 < x0 or y1 < y0:
            continue
        xs, ys = np.meshgrid(np.arange(x0, x1 + 1), np.arange(y0, y1 + 1))
        (ax, ay), (bx, by), (cx, cy) = t
        den = (by - cy) * (ax - cx) + (cx - bx) * (ay - cy)
        if abs(den) < 1e-12:  # edge-on triangle: covers no area
            continue
        l1 = ((by - cy) * (xs - cx) + (cx - bx) * (ys - cy)) / den
        l2 = ((cy - ay) * (xs - cx) + (ax - cx) * (ys - cy)) / den
        inside = (l1 >= -0.05) & (l2 >= -0.05) & (l1 + l2 <= 1.05)
        m[y0:y1 + 1, x0:x1 + 1] |= inside
    return m


def save_mask_image(path, ms, mc):
    """Gray where both cover, red where stock hair is missed, blue where the candidate adds extra."""
    h, w = ms.shape
    img = np.zeros((h, w, 4), np.float32)
    img[..., 3] = 1
    img[..., :3] = 0.12
    img[ms & mc, :3] = 0.55
    img[ms & ~mc] = (0.9, 0.1, 0.1, 1)
    img[mc & ~ms] = (0.15, 0.35, 0.95, 1)
    im = bpy.data.images.new(os.path.basename(path), w, h, alpha=True)
    im.pixels = img.ravel()  # row 0 = lowest coordinate, Blender's bottom row: up stays up
    im.filepath_raw = path
    im.file_format = "PNG"
    im.save()
    bpy.data.images.remove(im)


def color_pieces(me, name):
    bm = bmesh.new()
    bm.from_mesh(me)
    layer = bm.loops.layers.float_color.new(name)
    seen = set()
    piece = 0
    for f0 in bm.faces:
        if f0.index in seen:
            continue
        h = (piece * 0.618034) % 1.0
        k = lambda n: max(0.0, min(1.0, abs((h * 6 + n) % 6 - 3) - 1))  # noqa: E731
        c = (0.2 + 0.75 * k(0), 0.2 + 0.75 * k(4), 0.2 + 0.75 * k(2), 1.0)
        stack = [f0]
        seen.add(f0.index)
        while stack:
            f = stack.pop()
            for lp in f.loops:
                lp[layer] = c
                for g in lp.edge.link_faces:
                    if g.index not in seen:
                        seen.add(g.index)
                        stack.append(g)
        piece += 1
    bm.to_mesh(me)
    bm.free()


def setup_render():
    sc = bpy.context.scene
    try:
        sc.render.engine = ENGINE
    except TypeError:
        sc.render.engine = "BLENDER_EEVEE_NEXT"
    sc.render.resolution_x = VIEW_PX
    sc.render.resolution_y = VIEW_PX
    sc.render.film_transparent = False
    sc.render.image_settings.file_format = "PNG"
    world = bpy.data.worlds.new("lk_world")
    world.use_nodes = True
    world.node_tree.nodes["Background"].inputs[0].default_value = (0.32, 0.33, 0.36, 1)
    world.node_tree.nodes["Background"].inputs[1].default_value = 1.0
    sc.world = world
    sun = bpy.data.objects.new("lk_sun", bpy.data.lights.new("lk_sun", "SUN"))
    sun.data.energy = 2.5
    sun.rotation_euler = (math.radians(50), 0, math.radians(30))
    sc.collection.objects.link(sun)
    cam = bpy.data.objects.new("lk_cam", bpy.data.cameras.new("lk_cam"))
    cam.data.type = "ORTHO"
    sc.collection.objects.link(cam)
    sc.camera = cam
    return cam


def aim(cam, center, direction, size, up_hint, alt_hint):
    d = Vector(direction).normalized()
    up = up_hint if abs(d.dot(up_hint)) < 0.95 else alt_hint
    z = d
    x = up.cross(z).normalized()
    y = z.cross(x)
    cam.matrix_world = Matrix((x, y, z)).transposed().to_4x4() @ Matrix.Identity(4)
    cam.location = center + d * (size * 4)
    cam.data.ortho_scale = size
    cam.data.clip_end = size * 10


def flat_material(name, rgba, attribute=None):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    bsdf = m.node_tree.nodes["Principled BSDF"]
    bsdf.inputs["Roughness"].default_value = 0.6
    if attribute:
        at = m.node_tree.nodes.new("ShaderNodeAttribute")
        at.attribute_name = attribute
        m.node_tree.links.new(at.outputs["Color"], bsdf.inputs["Base Color"])
    else:
        bsdf.inputs["Base Color"].default_value = rgba
    return m


def main():
    stock_path, measure_dir, cand_path, out_dir = script_args()[:4]
    os.makedirs(out_dir, exist_ok=True)
    doc = load_locks(os.path.join(measure_dir, "locks.json"))
    vis = load_visible(os.path.join(measure_dir, "visible.bin"))
    reset_scene()
    stock_objs = import_glb(stock_path)
    stock_mesh = next(o for o in stock_objs if o.type == "MESH" and o.name == doc["mesh_name"])
    for o in stock_objs:
        if o.type == "MESH" and (o.name.startswith("Icosphere") or o.name.startswith("battle_model")):
            o.hide_render = True
        # Unposed: the measurement used the raw mesh positions, so drop the skin and the parent.
        if o.type == "MESH":
            for m in list(o.modifiers):
                if m.type == "ARMATURE":
                    o.modifiers.remove(m)
            o.parent = None
            o.matrix_world = Matrix.Identity(4)
    # Stock head without its hair: delete the measured hair triangles (glTF order kept by the importer).
    order_ok = len(stock_mesh.data.polygons) == doc["mesh_tris"]
    nohair = stock_mesh.copy()
    nohair.data = stock_mesh.data.copy()
    nohair.name = "Stock_NoHair"
    stock_mesh.users_collection[0].objects.link(nohair)
    if order_ok:
        bm = bmesh.new()
        bm.from_mesh(nohair.data)
        bm.faces.ensure_lookup_table()
        hair = set(doc["hair_tris"])
        bmesh.ops.delete(bm, geom=[bm.faces[i] for i in hair], context="FACES")
        bm.to_mesh(nohair.data)
        bm.free()
    cand_objs = import_glb(cand_path)
    cand = next(o for o in cand_objs if o.type == "MESH")

    # ---- numbers ----
    cbm = world_mesh(cand)
    checks = mesh_checks(cbm)
    bvh = BVHTree.FromBMesh(cbm)
    sample = vis[::SAMPLE_STEP]
    d_cov = []
    inside = 0
    for p in sample:
        hit = bvh.find_nearest(p)
        if hit[0] is None:
            d_cov.append(1e9)
        elif (p - hit[0]).dot(hit[1]) < 0:  # inside the closed lock volume: covered
            d_cov.append(0.0)
            inside += 1
        else:
            d_cov.append(hit[3])
    d_cov.sort()
    kd = KDTree(len(vis))
    for i, p in enumerate(vis):
        kd.insert(p, i)
    kd.balance()
    csamp = surface_samples(cbm)
    random.seed(1)
    if len(csamp) > 120000:
        csamp = random.sample(csamp, 120000)
    d_str = sorted(kd.find(p)[2] for p in csamp)
    # Hair check on the deleted triangles: stock visible points should lie on the removed part.
    nh_bm = world_mesh(nohair)
    nh_bvh = BVHTree.FromBMesh(nh_bm)
    on_left = sum(1 for p in sample[::10] if (lambda h: h[0] is not None and h[3] < 1e-4)(nh_bvh.find_nearest(p)))
    lo = Vector([min(p[k] for p in vis) for k in range(3)])
    hi = Vector([max(p[k] for p in vis) for k in range(3)])
    clo = Vector([min(lo[k], min(p[k] for p in csamp)) for k in range(3)])
    chi = Vector([max(hi[k], max(p[k] for p in csamp)) for k in range(3)])
    sil = {}
    tris = np.array([[tuple(l.vert.co) for l in lt] for lt in cbm.calc_loop_triangles()], dtype=np.float64)
    for name, axes in (("front", (0, 2)), ("side", (1, 2)), ("top", (0, 1))):
        ms = masks(vis, clo, chi, axes)
        mc = raster_tris(tris, clo, chi, axes, ms.shape)
        save_mask_image(os.path.join(out_dir, f"sil-{name}.png"), ms, mc)
        inter, union = (ms & mc).sum(), (ms | mc).sum()
        sil[name] = {"iou": round(float(inter / max(union, 1)), 4), "stock_missed": round(float((ms & ~mc).sum() / max(ms.sum(), 1)), 4), "extra": round(float((mc & ~ms).sum() / max(mc.sum(), 1)), 4)}
    q = lambda a, f: a[min(len(a) - 1, int(f * (len(a) - 1)))]  # noqa: E731
    score = {
        "candidate": cand_path, "stock": stock_path, "measure": measure_dir,
        "coverage": round(sum(1 for d in d_cov if d <= TOL) / len(d_cov), 4),
        "inside": round(inside / len(d_cov), 4),
        "coverage_2tol": round(sum(1 for d in d_cov if d <= 2 * TOL) / len(d_cov), 4),
        "cover_dist_median": round(q(d_cov, 0.5), 5), "cover_dist_p95": round(q(d_cov, 0.95), 5),
        "stray": round(sum(1 for d in d_str if d > STRAY) / len(d_str), 4),
        "stray_dist_median": round(q(d_str, 0.5), 5), "stray_dist_p95": round(q(d_str, 0.95), 5),
        "silhouette": sil, "mesh": checks, "tol": TOL, "stray_limit": STRAY,
        "stock_polys_match": order_ok, "stock_points_left_on_hairless_head": on_left,
        "hair_bounds_blender": [list(lo), list(hi)],
    }
    with open(os.path.join(out_dir, "score.json"), "w", encoding="utf-8") as f:
        json.dump(score, f, indent=1)
    say(f"coverage {score['coverage']:.3f} (inside {score['inside']:.3f}, 2x tol {score['coverage_2tol']:.3f}, median {score['cover_dist_median']:.4f}, p95 {score['cover_dist_p95']:.4f}); stray {score['stray']:.3f} (median {score['stray_dist_median']:.4f}, p95 {score['stray_dist_p95']:.4f})")
    say("silhouette IoU " + ", ".join(f"{k} {v['iou']:.3f} (missed {v['stock_missed']:.3f}, extra {v['extra']:.3f})" for k, v in sil.items()))
    say(f"mesh {checks}; stock polys match {order_ok}; stock points left on hairless head {on_left} of {len(sample[::10])}")

    # ---- sheet ----
    cam = setup_render()
    center = (clo + chi) / 2
    size = max(chi - clo) * MARGIN
    fr = doc["frame"]
    up_b, front_b = g2b(fr["up"]).normalized(), g2b(fr["front"]).normalized()
    right_b = front_b.cross(up_b).normalized()
    views = [("front", front_b), ("back", -front_b), ("right", right_b), ("left", -right_b), ("top", up_b), ("3q", front_b + right_b + up_b * 0.6)]
    flat = flat_material("lk_flat", HAIR_COLOR)
    color_pieces(cand.data, "lk_id")  # one color per connected piece (= strand); glTF colors don't survive reliably
    ids = flat_material("lk_ids", None, attribute="lk_id")
    rows = []
    sc = bpy.context.scene
    tmp = os.path.join(out_dir, "_tmp.png")
    for row in ("stock", "candidate", "ids"):
        stock_mesh.hide_render = row != "stock"
        nohair.hide_render = row == "stock"
        cand.hide_render = row == "stock"
        if row != "stock":
            cand.data.materials.clear()
            cand.data.materials.append(flat if row == "candidate" else ids)
        imgs = []
        for _, d in views:
            aim(cam, center, d, size, up_b, -front_b)
            sc.render.filepath = tmp
            bpy.ops.render.render(write_still=True)
            im = bpy.data.images.load(tmp, check_existing=False)
            a = np.array(im.pixels[:], dtype=np.float32).reshape(VIEW_PX, VIEW_PX, 4)
            bpy.data.images.remove(im)
            imgs.append(a)
        rows.append(np.concatenate(imgs, axis=1))
    sheet = np.concatenate(rows[::-1], axis=0)  # Blender pixels start at the bottom row
    h, w = sheet.shape[:2]
    out = bpy.data.images.new("lk_sheet", w, h, alpha=True)
    out.pixels = sheet.ravel()
    out.filepath_raw = os.path.join(out_dir, "sheet.png")
    out.file_format = "PNG"
    out.save()
    os.remove(tmp)
    say(f"wrote {os.path.join(out_dir, 'sheet.png')} ({w}x{h}) and score.json")


if __name__ == "__main__":
    main()
