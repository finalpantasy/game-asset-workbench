"""Give the head mesh's painted hair (the crown cap under the cards) the same color move as the cut cards.

Usage: python grade_cap.py MODEL.glb STOCK_SHEET.png HD_SHEET.png CUT_DIR OUT.png [KEY=VALUE ...]
  MODEL.glb     the assembled model (finds the head mesh's triangles and UVs)
  STOCK_SHEET   the stock-size sheet the head mesh uses (98_0 at 512): the mask is found on stock paint
  HD_SHEET      the sheet to grade (the 4096 texkit upscale of STOCK_SHEET); it may be any size
  CUT_DIR       the cut_cards build whose grade to copy (reads cut.json: grade stats and grade_params)
Then `gaw swap MODEL.glb --image 98_0 --png OUT.png --out NEW.glb`.

The mask: texels on the head mesh's largest UV island (the face and scalp; ISLANDS=all for every island)
whose stock color is hair, not skin. With ISLANDS=all a smaller island whose median texel is hair is
taken whole (Zidane's tail). The color test: hue at least HUE_LO..HUE_HI and lightness under L_HI..L_LO (smooth
steps). Regions under MIN_REGION texels are dropped (eyebrows, lash lines, mouth), the rest grows by GROW
texels and is blurred by BLUR. The grade is paint_locks.grade with cut_cards' CUT_GRADE and the cards'
own stock medians, so the cap takes exactly the cards' move. Texels outside the mask keep their bytes. Also writes OUT-mask.png, the stock-size weight (strand_paint.py takes it).
"""
import json
import os
import sys
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw
from scipy import ndimage as nd
from scipy.sparse import coo_matrix
from scipy.sparse.csgraph import connected_components

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import glb_io as g  # noqa: E402
import paint_locks as pl  # noqa: E402

MESH = "mesh1"       # the head mesh (face, scalp; FF9 Zidane overlays)
ISLANDS = "largest"  # "largest" UV island (face and scalp) or "all"
HUE_LO, HUE_HI = 62.0, 76.0   # Lab hue (degrees): skin sits near 50-65, painted hair near 75-90
L_HI, L_LO = 66.0, 54.0       # Lab L: full weight under L_LO, none over L_HI (lit skin runs 70-85)
CORE = 0.3           # weight that counts toward a region
CLOSE = 2            # closing iterations before regions are counted
MIN_REGION = 300     # texels; smaller regions are dropped (eyebrows, lash lines, mouth)
GROW = 3             # texels the kept regions grow by (soft edges reach the hairline)
DILATE_ISLAND = 3    # texels the island mask grows by (bilinear sampling at the island edge)
BLUR = 0.7           # Gaussian sigma (stock texels) on the final weight


def island_mask(UV, T, size):
    key = np.round(UV * 4096).astype(np.int64)
    _, uid = np.unique(key, axis=0, return_inverse=True)
    tv = uid.ravel()[T]
    n = len(T)
    A = coo_matrix((np.ones(3 * n), (np.repeat(np.arange(n), 3), tv.ravel())))
    _, lab = connected_components((A @ A.T).tocsr(), directed=False)
    order = np.argsort(-np.bincount(lab))
    if ISLANDS != "all":
        order = order[:1]
    out = []
    width, height = size
    for isl in order:
        m = Image.new("L", size)
        d = ImageDraw.Draw(m)
        pick = np.where(lab == isl)[0]
        for t in pick:
            d.polygon([(UV[v, 0] * width, UV[v, 1] * height) for v in T[t]], fill=1)
        out.append((nd.binary_dilation(np.array(m) > 0, iterations=DILATE_ISLAND), len(pick)))
    return out  # largest island first


def smooth(x, a, b):
    t = np.clip((x - a) / (b - a), 0, 1)
    return t * t * (3 - 2 * t)


def main():
    glb, stock_png, hd_png, cut_dir, out_png = sys.argv[1:6]
    out_png = Path(out_png)
    mask_png = out_png.with_name(out_png.stem + "-mask.png")
    cap_report = out_png.with_name(out_png.stem + "-cap.json")
    if out_png.suffix.lower() != ".png" or any(p.exists() or p.is_symlink() for p in (out_png, mask_png, cap_report)):
        raise SystemExit("Choose a new .png output path for the cap, mask and report")
    options = sys.argv[6:]
    if "--strand-mask" in options:
        globals()["ISLANDS"] = "all"
        options = [x for x in options if x != "--strand-mask"]
    for kv in options:
        k, v = kv.split("=", 1)
        assert k in globals() and k.isupper(), f"unknown parameter {k}"
        globals()[k] = v if isinstance(globals()[k], str) else type(globals()[k])(float(v))
    cut = json.load(open(os.path.join(cut_dir, "cut.json")))
    for k, v in cut["grade_params"].items():
        setattr(pl, k, v)
    gs = cut["grade"]
    # the cards' stock medians, from the move cut_cards recorded: hue = target - shift, chroma = target / scale
    hue = pl.TARGET_HUE - gs["hue_shift"]
    chroma = pl.TARGET_CHROMA / gs["chroma_scale"]
    ref = pl.lab_to_srgb(np.array([[gs["stock_L_median"], chroma * np.cos(np.radians(hue)), chroma * np.sin(np.radians(hue))]]))

    j, b = g.load(glb)
    mesh = next(m for m in j["meshes"] if m.get("name") == MESH)
    pr = mesh["primitives"][0]
    UV = g.accessor(j, b, pr["attributes"]["TEXCOORD_0"]).astype(float)
    T = g.accessor(j, b, pr["indices"]).reshape(-1, 3)

    with Image.open(stock_png) as image:
        stock = np.asarray(image.convert("RGB"), float) / 255
        isl = island_mask(UV, T, image.size)
    if not isl:
        raise SystemExit("The head mesh needs at least one UV triangle")
    lab = pl.srgb_to_lab(stock)
    h = np.degrees(np.arctan2(lab[..., 2], lab[..., 1]))
    hairy = smooth(h, HUE_LO, HUE_HI) * smooth(lab[..., 0], L_HI, L_LO)
    w = hairy * isl[0][0]
    whole = []
    for k, (on, nt) in enumerate(isl[1:], 1):
        # a smaller island whose typical texel is hair (Zidane's tail) is hair all over: its lighter
        # strokes would fail the darkness test and leave it patchy
        if np.median(hairy[on]) > 0.5:
            w = np.maximum(w, on.astype(float))
            whole.append(k)
    ntri = sum(nt for _, nt in isl)
    core = nd.binary_closing(w > CORE, iterations=CLOSE)
    cl, k = nd.label(core)
    sz = nd.sum(core, cl, range(1, k + 1))
    keep = np.isin(cl, 1 + np.where(sz >= MIN_REGION)[0])
    w = nd.gaussian_filter(w * nd.binary_dilation(keep, iterations=GROW), BLUR)
    Image.MAX_IMAGE_PIXELS = None
    with Image.open(hd_png) as hd:
        rgba = np.asarray(hd.convert("RGBA")).copy()
        wN = np.asarray(Image.fromarray(w.astype(np.float32), "F").resize(hd.size, Image.BILINEAR))
    sel = wN > 1e-3
    px = rgba[sel][:, :3].astype(float) / 255
    gr, _ = pl.grade(px, ref)
    ww = wN[sel][:, None]
    rgba[sel, :3] = np.clip((px * (1 - ww) + gr * ww) * 255 + 0.5, 0, 255).astype(np.uint8)
    rep = {"mesh": MESH, "island_tris": int(ntri), "whole_islands": whole, "regions_kept": [int(s) for s in sz if s >= MIN_REGION],
           "dropped_texels": int(sum(s for s in sz if s < MIN_REGION)), "stock_texels_over_half": int((w > 0.5).sum()),
           "changed_share": round(float(sel.mean()), 4), "ref_hue": round(hue, 2), "ref_chroma": round(chroma, 2),
           "params": {k: globals()[k] for k in ("ISLANDS", "HUE_LO", "HUE_HI", "L_HI", "L_LO", "MIN_REGION", "GROW", "BLUR")}}
    with mask_png.open("xb") as file:
        Image.fromarray((np.clip(w, 0, 1) * 255 + 0.5).astype(np.uint8), "L").save(file, format="PNG")
    with out_png.open("xb") as file:
        Image.fromarray(rgba, "RGBA").save(file, format="PNG")
    with cap_report.open("x", encoding="utf-8") as file:
        json.dump(rep, file, indent=1)
    print(json.dumps(rep))


if __name__ == "__main__":
    main()
