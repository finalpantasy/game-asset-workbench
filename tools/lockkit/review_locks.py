"""Textured review sheet: stock against the assembled model, lit the way FF9 draws (unlit, texture only).

Run headless: run_blender.ps1 review_locks.py STOCK.glb MEASURE_DIR ASSEMBLED.glb OUT.png [close|body|tail]
Rows: stock, assembled. Columns: front, back, right, left, top, three-quarter, framed on the hair.
With `close`: four 720 px close-ups instead (bangs, side, back, three-quarter crown).
With `body`: four 720 px texture close-ups of the whole model (face, chest, belt, legs and boots).
With `tail`: four 720 px views of the tail (whole from the side and from above, root and tip close-ups).
Both models are shown unposed (armature and parents removed), the space the measurement used.
"""
import os
import sys

import bpy
import numpy as np
from mathutils import Matrix, Vector

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from lk_common import g2b, load_locks, load_visible, reset_scene, say, script_args  # noqa: E402
from score_locks import MARGIN, VIEW_PX, aim, import_glb, setup_render  # noqa: E402

ZOOM = 0.92   # frame size, share of the scorer's frame
CLOSE_PX = 720  # panel size for the "close" sheet (5th argument: close)


def unlit(mat):
    """Texture straight to the output, alpha cut at 0.5: FF9's field shader."""
    nt = mat.node_tree
    img = next((n for n in nt.nodes if n.type == "TEX_IMAGE"), None)
    if img is None:
        return
    out = next(n for n in nt.nodes if n.type == "OUTPUT_MATERIAL")
    emit = nt.nodes.new("ShaderNodeEmission")
    clear = nt.nodes.new("ShaderNodeBsdfTransparent")
    mix = nt.nodes.new("ShaderNodeMixShader")
    cut = nt.nodes.new("ShaderNodeMath")
    cut.operation = "GREATER_THAN"
    cut.inputs[1].default_value = 0.5
    nt.links.new(img.outputs["Color"], emit.inputs["Color"])
    nt.links.new(img.outputs["Alpha"], cut.inputs[0])
    nt.links.new(cut.outputs[0], mix.inputs[0])
    nt.links.new(clear.outputs[0], mix.inputs[1])
    nt.links.new(emit.outputs[0], mix.inputs[2])
    nt.links.new(mix.outputs[0], out.inputs["Surface"])


def prepare(objs):
    for o in objs:
        if o.type != "MESH":
            continue
        if o.name.startswith("battle_model") or o.name.startswith("Icosphere"):
            o.hide_render = True
        for m in list(o.modifiers):
            if m.type == "ARMATURE":
                o.modifiers.remove(m)
        o.parent = None
        o.matrix_world = Matrix.Identity(4)
        for s in o.material_slots:
            if s.material and s.material.use_nodes:
                unlit(s.material)


def main():
    stock_path, measure_dir, cand_path, out_png = script_args()[:4]
    doc = load_locks(os.path.join(measure_dir, "locks.json"))
    vis = load_visible(os.path.join(measure_dir, "visible.bin"), 7)
    reset_scene()
    stock = import_glb(stock_path)
    prepare(stock)
    cand = import_glb(cand_path)
    prepare(cand)
    sc = bpy.context.scene
    cam = setup_render()
    sc.view_settings.view_transform = "Standard"  # texture colors as painted
    lo = Vector([min(p[k] for p in vis) for k in range(3)])
    hi = Vector([max(p[k] for p in vis) for k in range(3)])
    center = (lo + hi) / 2
    size = max(hi - lo) * MARGIN * ZOOM
    fr = doc["frame"]
    up_b, front_b = g2b(fr["up"]).normalized(), g2b(fr["front"]).normalized()
    right_b = front_b.cross(up_b).normalized()
    # shots: (direction, center shift in hair sizes along up/right/front, frame share)
    shots = [(d, (0, 0, 0), 1.0) for d in (front_b, -front_b, right_b, -right_b, up_b, front_b + right_b + up_b * 0.6)]
    px = VIEW_PX
    if len(script_args()) > 4 and script_args()[4] == "close":
        px = CLOSE_PX
        shots = [(front_b, (-0.12, 0.12, 0), 0.42), (right_b, (-0.05, 0, 0.1), 0.5),
                 (-front_b, (-0.1, 0, 0), 0.5), (front_b + right_b + up_b * 0.6, (0.1, 0.1, 0), 0.45)]
    hs = max(hi - lo)
    if len(script_args()) > 4 and script_args()[4] == "body":
        # whole-body framing for texture review: face, chest, belt, legs/boots (heights are shares of the
        # model's height along `up`, measured on stock's visible meshes)
        px = CLOSE_PX
        P = np.array([tuple(o.matrix_world @ v.co) for o in stock if o.type == "MESH" and not o.hide_render
                      for v in o.data.vertices])
        U = np.array(up_b)
        hu = P @ U
        h0, h1 = hu.min(), hu.max()
        body = h1 - h0

        def at(f):
            # center of the vertices in a band around that height (the tail would pull a whole-body center aside)
            band = P[np.abs(hu - (h0 + f * body)) < 0.06 * body]
            c = np.median(band, axis=0)
            c += U * (h0 + f * body - c @ U)
            return Vector(c.tolist())
        shots = [(front_b, at(0.86), 0.12), (front_b, at(0.66), 0.2), (front_b + right_b * 0.4, at(0.5), 0.2),
                 (front_b + right_b * 0.5, at(0.12), 0.3)]
        center, hs = Vector(), 0.0
        size = body
    if len(script_args()) > 4 and script_args()[4] == "tail":
        # tail close-ups: the tail sticks out along the front axis in the rest pose (Zidane: straight back),
        # so its tip is the geometry farthest from the body's middle along that axis, either way
        px = CLOSE_PX
        P = np.array([tuple(o.matrix_world @ v.co) for o in stock if o.type == "MESH" and not o.hide_render
                      for v in o.data.vertices])
        U, F = np.array(up_b), np.array(front_b)
        body = np.ptp(P @ U)
        med = np.median(P, axis=0)
        reach = np.abs((P - med) @ F)
        tip = np.median(P[reach > np.quantile(reach, 0.995)], axis=0)
        span = abs((tip - med) @ F)

        def on(f):  # point a share f of the way from the tail root (body surface) to the tip
            root = tip - F * np.sign((tip - med) @ F) * span * 0.85
            return Vector((root + (tip - root) * f).tolist())
        shots = [(right_b, on(0.5), span / body), (right_b + up_b, on(0.5), span / body),
                 (right_b + up_b * 0.4, on(0.2), 0.3 * span / body), (right_b + up_b * 0.4, on(0.85), 0.3 * span / body)]
        center, hs = Vector(), 0.0
        size = body
    sc.render.resolution_x = sc.render.resolution_y = px
    tmp = out_png + "._tmp.png"
    rows = []
    for row in (stock, cand):
        for o in stock + cand:
            if o.type == "MESH" and not (o.name.startswith("battle_model") or o.name.startswith("Icosphere")):
                o.hide_render = o not in row
        imgs = []
        for d, shift, share in shots:
            if isinstance(shift, Vector):  # body shots carry their own center
                c = shift
            else:
                su, sr, sf = shift
                c = center + (up_b * su + right_b * sr + front_b * sf) * hs
            aim(cam, c, d, size * share, up_b, -front_b)
            sc.render.filepath = tmp
            bpy.ops.render.render(write_still=True)
            im = bpy.data.images.load(tmp, check_existing=False)
            imgs.append(np.array(im.pixels[:], dtype=np.float32).reshape(px, px, 4))
            bpy.data.images.remove(im)
        rows.append(np.concatenate(imgs, axis=1))
    sheet = np.concatenate(rows[::-1], axis=0)
    h, w = sheet.shape[:2]
    out = bpy.data.images.new("lk_review", w, h, alpha=True)
    out.pixels = sheet.ravel()
    out.filepath_raw = out_png
    out.file_format = "PNG"
    out.save()
    os.remove(tmp)
    say(f"wrote {out_png} ({w}x{h})")


if __name__ == "__main__":
    main()
