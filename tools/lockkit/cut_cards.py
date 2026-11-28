"""Cut stock's alpha-tested hair cards to their painted outline: real geometry instead of a cutout.

Run (system Python with numpy, scipy, Pillow; no -I, scipy lives in the user site-packages):
    python cut_cards.py STOCK.glb MEASURE_DIR OUT_DIR [KEY=VALUE ...]
Then finish in Blender (weld, flatten the interiors, triangulate):
    run_blender.ps1 finish_cards.py OUT_DIR
Writes OUT_DIR/cut-raw.glb, OUT_DIR/locks-hd.png (stock's texture, upscaled, regraded, alpha solid)
and OUT_DIR/cut.json. finish_cards.py writes OUT_DIR/locks-hd.glb; assemble_locks.py takes OUT_DIR
as its BUILD_DIR like any lockkit build.

Each stock hair triangle (locks.json hair_tris) keeps its own plane, UVs and layer; only the part
where stock's alpha passes ALPHA_CUT stays. The outline is the ALPHA_CUT contour of the alpha map
blurred by ALPHA_BLUR texels, traced on a grid GRID cells per texel (marching squares, linear
crossings), so it comes out smooth instead of stair-stepped. Pieces are clipped exactly to their
triangle, so neighbors on the same card meet along the shared edge.
"""
import io
import json
import os
import sys

import numpy as np
from PIL import Image, ImageDraw, ImageFilter
from scipy.ndimage import distance_transform_edt, gaussian_filter

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import glb_io as g  # noqa: E402
import paint_locks as pl  # noqa: E402  (grade)

# ---- parameters ----
ALPHA_CUT = 0.5      # same cutoff stock's material uses
ALPHA_BLUR = 0.7     # texels; smooths the contour (0 = trace the raw bilinear alpha)
GRID = 2             # contour cells per texel
UPSCALE = 4          # new texture size / stock size
UPSCALER = "lanczos"  # "lanczos" (+ SHARPEN) or "esrgan" (local Real-ESRGAN via tools/texkit; set REALESRGAN_EXE)
ESRGAN_METHOD = "x4x4"  # texkit METHOD when UPSCALER is esrgan
ESRGAN_MODEL = "realesrgan-x4plus"
ESRGAN_GRAIN = 0.0   # texkit stroke grain along the strands after the model (it smooths strand lines away)
ESRGAN_GRAIN_LEN = 8.0  # grain stroke length, output pixels
SHARPEN = 120        # unsharp mask percent after the upscale (0 = off)
SHARPEN_RADIUS = 2.0
THICK = 0.04         # `normals` step: largest card thickness, model units (0 = flat cards like stock); texel is about 0.0066
WIDTH_RATIO = 0.6    # `normals` step: thickness capped at this times the lock's local half width (thin tips)
HW_R = 2             # texels: neighborhood for the local half width (halfwidth.npy, written by the cut step)
END_SLOPE = 1.0      # `normals` step: where stock's polygon edge cuts through solid hair (not the alpha outline), the
                     # card thins to 0 at that edge at this slope (thickness per unit of distance; 1 = 45 degree bevel)
END_DIST = 1.5       # texels inside the alpha outline at an open edge's midpoint for it to count as a polygon cut
FRINGE_A = 0.9       # texels below this alpha take the nearest solid texel's color
HUE_OUT = 35.0       # hair texels this far (degrees) off the hair's median hue are refilled too
TEX_STATS = {}
GRADE = 1            # 1 = regrade to the warm target (paint_locks.py parameters), 0 = stock colors
# grade for cut cards (build cut-b, 11-18): keeps stock's contrast (L spread 18 vs stock 17) instead of
# paint_locks' brighter, knee-flattened default, which read pale peach; shadows run orange, highlights gold
CUT_GRADE = {"TARGET_L": 60.0, "CONTRAST": 1.1, "KNEE_L": 80.0, "KNEE_SLOPE": 0.5, "TARGET_CHROMA": 58.0,
             "HI_KEEP": 0.7, "HUE_RAMP": 4.0}
EPS = 1e-9


def bilinear(A, x, y):
    """A sampled at continuous pixel coords (x right, y down; texel i covers [i, i+1))."""
    h, w = A.shape
    x = np.clip(x - 0.5, 0, w - 1)
    y = np.clip(y - 0.5, 0, h - 1)
    x0, y0 = np.floor(x).astype(int), np.floor(y).astype(int)
    x1, y1 = np.minimum(x0 + 1, w - 1), np.minimum(y0 + 1, h - 1)
    fx, fy = x - x0, y - y0
    return A[y0, x0] * (1 - fx) * (1 - fy) + A[y0, x1] * fx * (1 - fy) + A[y1, x0] * (1 - fx) * fy + A[y1, x1] * fx * fy


def clip_iso(poly):
    """Keep the part of polygon [(x, y, a)] where a >= ALPHA_CUT (a linear along edges)."""
    out = []
    n = len(poly)
    for i in range(n):
        p, q = poly[i], poly[(i + 1) % n]
        pin, qin = p[2] >= ALPHA_CUT, q[2] >= ALPHA_CUT
        if pin:
            out.append(p)
        if pin != qin:
            t = (ALPHA_CUT - p[2]) / (q[2] - p[2])
            out.append((p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t, ALPHA_CUT))
    return out


def clip_half(poly, a, b, c):
    """Keep the part where a*x + b*y + c >= 0."""
    out = []
    n = len(poly)
    for i in range(n):
        p, q = poly[i], poly[(i + 1) % n]
        dp, dq = a * p[0] + b * p[1] + c, a * q[0] + b * q[1] + c
        if dp >= 0:
            out.append(p)
        if (dp >= 0) != (dq >= 0):
            t = dp / (dp - dq)
            out.append((p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t, p[2]))
    return out


def cut_triangle(tp, A, s):
    """Triangle tp (3x2 pixel coords) cut to alpha >= ALPHA_CUT. Returns (verts Nx2, tris Mx3)."""
    lo, hi = np.floor(tp.min(0)), np.ceil(tp.max(0))
    nx, ny = int(round((hi[0] - lo[0]) / s)), int(round((hi[1] - lo[1]) / s))
    xs, ys = lo[0] + np.arange(nx + 1) * s, lo[1] + np.arange(ny + 1) * s
    X, Y = np.meshgrid(xs, ys)
    G = bilinear(A, X, Y)
    # half-planes of the triangle, oriented inward
    area = (tp[1, 0] - tp[0, 0]) * (tp[2, 1] - tp[0, 1]) - (tp[1, 1] - tp[0, 1]) * (tp[2, 0] - tp[0, 0])
    if abs(area) < 1e-9:
        return np.zeros((0, 2)), np.zeros((0, 3), int)
    sg = 1.0 if area > 0 else -1.0
    halves = []
    for k in range(3):
        p, q = tp[k], tp[(k + 1) % 3]
        a, b = -(q[1] - p[1]) * sg, (q[0] - p[0]) * sg
        halves.append((a, b, -(a * p[0] + b * p[1])))
    inside_t = np.ones_like(G, bool)
    for a, b, c in halves:
        inside_t &= a * X + b * Y + c >= -1e-9
    ina = G >= ALPHA_CUT
    c00, c10, c01, c11 = (slice(None, -1), slice(None, -1)), (slice(None, -1), slice(1, None)), (slice(1, None), slice(None, -1)), (slice(1, None), slice(1, None))
    all_a = ina[c00] & ina[c10] & ina[c01] & ina[c11]
    any_a = ina[c00] | ina[c10] | ina[c01] | ina[c11]
    all_t = inside_t[c00] & inside_t[c10] & inside_t[c01] & inside_t[c11]
    # cells whose box could touch the triangle
    cx0, cy0 = X[c00], Y[c00]
    touch = np.ones_like(all_a)
    for a, b, c in halves:  # some corner of the cell on the inner side of every edge
        best = np.maximum(a * cx0, a * (cx0 + s)) + np.maximum(b * cy0, b * (cy0 + s)) + c
        touch &= best >= -1e-9
    interior = all_a & all_t
    border = any_a & touch & ~interior
    verts, tris = [], []
    jj, ii = np.nonzero(interior)
    if len(jj):
        base = np.stack([X[jj, ii], Y[jj, ii]], 1)
        q0, q1, q2, q3 = base, base + [s, 0], base + [s, s], base + [0, s]
        k = len(q0)
        verts += [q0, q1, q2, q3]
        idx = np.arange(k)
        tris += [np.stack([idx, idx + k, idx + 2 * k], 1), np.stack([idx, idx + 2 * k, idx + 3 * k], 1)]
    nv = sum(len(v) for v in verts)
    extra_v, extra_t = [], []
    for j, i in zip(*np.nonzero(border)):
        x0, y0 = X[j, i], Y[j, i]
        poly = [(x0, y0, G[j, i]), (x0 + s, y0, G[j, i + 1]), (x0 + s, y0 + s, G[j + 1, i + 1]), (x0, y0 + s, G[j + 1, i])]
        poly = clip_iso(poly)
        for a, b, c in halves:
            if len(poly) < 3:
                break
            poly = clip_half(poly, a, b, c)
        if len(poly) < 3:
            continue
        b0 = nv + len(extra_v)
        extra_v += [(p[0], p[1]) for p in poly]
        extra_t += [(b0, b0 + m, b0 + m + 1) for m in range(1, len(poly) - 1)]
    if extra_v:
        verts.append(np.array(extra_v))
        tris.append(np.array(extra_t))
    if not verts:
        return np.zeros((0, 2)), np.zeros((0, 3), int)
    V = np.concatenate(verts)
    Tt = np.concatenate(tris).astype(np.int64)
    # weld within the triangle
    key = np.round(V * 1e5).astype(np.int64)
    _, first, inv = np.unique(key, axis=0, return_index=True, return_inverse=True)
    V, Tt = V[first], inv.reshape(-1)[Tt]
    Tt = Tt[(Tt[:, 0] != Tt[:, 1]) & (Tt[:, 1] != Tt[:, 2]) & (Tt[:, 0] != Tt[:, 2])]
    # winding: same orientation as the stock triangle in pixel space
    e1, e2 = V[Tt[:, 1]] - V[Tt[:, 0]], V[Tt[:, 2]] - V[Tt[:, 0]]
    sa = e1[:, 0] * e2[:, 1] - e1[:, 1] * e2[:, 0]
    Tt = Tt[np.abs(sa) > 1e-12]
    flip = (sa[np.abs(sa) > 1e-12] * sg) < 0
    Tt[flip] = Tt[flip][:, ::-1]
    return V, Tt


def bary(tp, V):
    a, b, c = tp
    v0, v1, v2 = b - a, c - a, V - a
    d = v0[0] * v1[1] - v1[0] * v0[1]
    l1 = (v2[:, 0] * v1[1] - v1[0] * v2[:, 1]) / d
    l2 = (v0[0] * v2[:, 1] - v2[:, 0] * v0[1]) / d
    return np.stack([1 - l1 - l2, l1, l2], 1)


def weld_open(P, I):
    """Topology on positions welded within 2e-6 (glTF splits points at UV seams): welded id per point,
    the open edges (an undirected welded edge used by exactly one triangle), the count of edges used by
    more than two, and the card (connected piece) of each welded id."""
    from scipy.sparse import coo_matrix
    from scipy.sparse.csgraph import connected_components
    from scipy.spatial import cKDTree
    n = len(P)
    pairs = cKDTree(P).query_pairs(2e-6, output_type="ndarray")
    _, wid = connected_components(coo_matrix((np.ones(len(pairs)), (pairs[:, 0], pairs[:, 1])), shape=(n, n)), directed=False)
    de = np.concatenate([I[:, [0, 1]], I[:, [1, 2]], I[:, [2, 0]]])
    we = np.sort(wid[de], 1)
    ok = we[:, 0] != we[:, 1]
    ue, inv, c = np.unique(we[ok], axis=0, return_inverse=True, return_counts=True)
    m = wid.max() + 1
    _, card = connected_components(coo_matrix((np.ones(len(ue)), (ue[:, 0], ue[:, 1])), shape=(m, m)), directed=False)
    return wid, de[ok][c[inv.reshape(-1)] == 1], int((c > 2).sum()), card


def solidify(P, N, UV, I, off, thick, wall_uv=None):
    """Back sheet at P + off (reversed winding) plus side walls on the open edges. The offsets are summed
    per welded point and scaled to `thick`, so the back stays one surface. Back and walls take the front's
    normals and UVs, the way stock's double-sided cards shade the same on both faces. No wall where both
    ends have zero thickness."""
    n = len(P)
    wid, open_e, nonmanifold, _ = weld_open(P, I)
    cnt = np.bincount(wid)
    offw = np.stack([np.bincount(wid, off[:, k]) for k in range(3)], 1)
    tw = np.bincount(wid, np.broadcast_to(thick, (n,))) / cnt  # per-point thickness, averaged over welded twins
    offw *= (tw / np.maximum(np.linalg.norm(offw, axis=1), EPS))[:, None]
    Pb = P + offw[wid]
    open_e = open_e[(tw[wid[open_e]] > 1e-7).any(1)]
    a, b = open_e[:, 0], open_e[:, 1]
    # walls get their own back points (third copy) whose UVs step inward by `wall_uv`, so a wall shows the
    # hair just inside the outline instead of one edge texel stretched across its width
    rims = np.concatenate([np.stack([a, b + 2 * n, b], 1), np.stack([a, a + 2 * n, b + 2 * n], 1)])
    P2 = np.concatenate([P, Pb, Pb])
    N2 = np.concatenate([N, N, N])
    UV2 = np.concatenate([UV, UV, UV + (0 if wall_uv is None else wall_uv)])
    I2 = np.concatenate([I, I[:, ::-1] + n, rims])
    t = np.linalg.norm(offw, axis=1)
    return P2, N2, UV2, I2, {"welded_points": int(cnt.size), "walled_edges": int(len(open_e)), "nonmanifold_edges": nonmanifold,
                             "thick_p5_50_95": np.percentile(t, [5, 50, 95]).round(5).tolist()}


def write_glb(path, P, N, UV, I):
    chunks = [P.astype(np.float32).tobytes(), N.astype(np.float32).tobytes(), UV.astype(np.float32).tobytes(),
              I.astype(np.uint32).tobytes()]
    j = {"asset": {"version": "2.0", "generator": "lockkit cut_cards"},
         "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"name": "HD_Cards", "mesh": 0}],
         "meshes": [{"name": "HD_Cards", "primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2}, "indices": 3, "mode": 4}]}],
         "buffers": [{"byteLength": 0}],
         "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 0, "target": 34962} for _ in range(3)]
         + [{"buffer": 0, "byteOffset": 0, "byteLength": 0, "target": 34963}],
         "accessors": [
             {"bufferView": 0, "componentType": 5126, "count": len(P), "type": "VEC3", "min": P.min(0).tolist(), "max": P.max(0).tolist()},
             {"bufferView": 1, "componentType": 5126, "count": len(N), "type": "VEC3"},
             {"bufferView": 2, "componentType": 5126, "count": len(UV), "type": "VEC2"},
             {"bufferView": 3, "componentType": 5125, "count": int(I.size), "type": "SCALAR"}]}
    g.save(path, j, chunks)


def texture(img, hair_mask, out_png):
    """Stock's texture: colors pushed into the cut-away texels (the new edge sits at alpha 0.5, so
    bilinear sampling there must not pull in junk), regraded warm, upscaled, alpha solid."""
    rgb, a = img[..., :3].copy(), img[..., 3]
    # sources for every other texel's color: solid hair texels on the hair's own hue. Fringe texels
    # (alpha under FRINGE_A) and stock's stray pink or green tip texels (hue more than HUE_OUT from the
    # hair median, chroma over 12) take the nearest source's color; the new edge and tips sit on them
    lab = pl.srgb_to_lab(rgb)
    hue = np.degrees(np.arctan2(lab[..., 2], lab[..., 1]))
    solid = hair_mask & (a >= FRINGE_A)
    off_hue = (np.abs((hue - np.median(hue[solid]) + 180) % 360 - 180) > HUE_OUT) & (np.hypot(lab[..., 1], lab[..., 2]) > 12)
    src = solid & ~off_hue
    hole = ~src
    _, (iy, ix) = distance_transform_edt(hole, return_indices=True)
    rgb = rgb[iy, ix]
    TEX_STATS.update({"off_hue_texels": int((solid & off_hue).sum()), "fringe_texels": int((hair_mask & (a >= ALPHA_CUT) & (a < FRINGE_A)).sum())})
    if GRADE:
        ref = rgb[hair_mask & ~hole]
        flat, stats = pl.grade(rgb.reshape(-1, 3), ref)
        rgb = flat.reshape(rgb.shape)
    else:
        stats = {}
    im = Image.fromarray((np.clip(rgb, 0, 1) * 255 + 0.5).astype(np.uint8), "RGB")
    im.save(out_png.replace(".png", "-512.png"))  # graded stock-size color, for trying other upscalers
    if UPSCALER == "esrgan":
        # local Real-ESRGAN through texkit (REALESRGAN_EXE); every texel is already filled above
        sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "texkit"))
        import upscale_sheets as us
        us.SIZE, us.METHOD, us.MODEL, us.GRAIN = im.width * UPSCALE, ESRGAN_METHOD, ESRGAN_MODEL, ESRGAN_GRAIN
        us.GRAIN_LEN, us.AMP_LO, us.AMP_HI = ESRGAN_GRAIN_LEN, 0.0, 1.0
        TEX_STATS["esrgan"] = {"method": ESRGAN_METHOD, "model": ESRGAN_MODEL, "grain": ESRGAN_GRAIN, "grain_len": ESRGAN_GRAIN_LEN}
        im = Image.fromarray(us.upscale_rgb(np.array(im), TEX_STATS["esrgan"]), "RGB")
    else:
        im = im.resize((im.width * UPSCALE, im.height * UPSCALE), Image.LANCZOS)
        if SHARPEN > 0:
            im = im.filter(ImageFilter.UnsharpMask(radius=SHARPEN_RADIUS, percent=int(SHARPEN), threshold=1))
    im.convert("RGBA").save(out_png)
    return stats


def renormal(out_dir):
    """cut-flat.glb (from finish_cards.py) -> locks-hd.glb with normals read back off cut-raw.glb: the
    nearest raw vertex in position + UV (UV keeps a vertex on its own layer where cards nearly touch)."""
    from scipy.spatial import cKDTree
    jr, br = g.load(os.path.join(out_dir, "cut-raw.glb"))
    prr = jr["meshes"][0]["primitives"][0]["attributes"]
    Pr, Nr, Ur = (g.accessor(jr, br, prr[k]).astype(np.float64) for k in ("POSITION", "NORMAL", "TEXCOORD_0"))
    jf, bf = g.load(os.path.join(out_dir, "cut-flat.glb"))
    pf = jf["meshes"][0]["primitives"][0]
    Pf = g.accessor(jf, bf, pf["attributes"]["POSITION"]).astype(np.float64)
    Uf = g.accessor(jf, bf, pf["attributes"]["TEXCOORD_0"]).astype(np.float64)
    If = g.accessor(jf, bf, pf["indices"]).astype(np.int64)
    k = 1.0  # UV weight vs model units (hair is ~1.5 across; UV spans 0..1)
    tree = cKDTree(np.hstack([Pr, Ur * k]))
    d, ix = tree.query(np.hstack([Pf, Uf * k]))
    Nf = Nr[ix]
    rep = {"thin_verts": int(len(Pf)), "thin_tris": int(len(If) // 3), "match_dist_p50_p99_max": np.percentile(d, [50, 99, 100]).round(6).tolist()}
    If = If.reshape(-1, 3)
    if THICK > 0:
        # each card grows THICK toward the head: "out" is away from the hair's center, read per vertex off
        # stock's normals, then each face's normal is signed to agree and summed (area-weighted) per point
        out = Nf * np.sign(((Pf - Pf.mean(0)) * Nf).sum(1) + EPS)[:, None]
        fn = np.cross(Pf[If[:, 1]] - Pf[If[:, 0]], Pf[If[:, 2]] - Pf[If[:, 0]])
        fn *= np.sign((fn * out[If].sum(1)).sum(1) + EPS)[:, None]
        acc = np.zeros_like(Pf)
        for c in range(3):
            np.add.at(acc, If[:, c], fn)
        # a lock is no thicker than WIDTH_RATIO times its own half width there, so pointed tips thin out
        # instead of ending in square stubs. Half width = the largest distance-to-outline within a few
        # texels of the point (halfwidth.npy, texels), times this mesh's model units per texel.
        hw_map = np.load(os.path.join(out_dir, "halfwidth.npy"))
        a3 = np.linalg.norm(np.cross(Pf[If[:, 1]] - Pf[If[:, 0]], Pf[If[:, 2]] - Pf[If[:, 0]]), axis=1).sum()
        uvp = Uf * [hw_map.shape[1], hw_map.shape[0]]
        e1, e2 = uvp[If[:, 1]] - uvp[If[:, 0]], uvp[If[:, 2]] - uvp[If[:, 0]]
        unit = np.sqrt(a3 / np.abs(e1[:, 0] * e2[:, 1] - e1[:, 1] * e2[:, 0]).sum())
        hw = bilinear(hw_map, uvp[:, 0], uvp[:, 1]) * unit
        t = np.minimum(THICK, WIDTH_RATIO * hw)
        rep["texel_units"] = round(float(unit), 5)
        # polygon cuts: open edges whose midpoint sits END_DIST texels or more inside the alpha outline are
        # stock's polygon edge cutting through solid hair, not a lock's own edge. At full thickness they end
        # in square blocks, so the card thins to 0 there: thickness <= END_SLOPE x distance to the nearest
        # polygon cut on the same card (cards are told apart so a neighbor's cut does not thin this one)
        if END_SLOPE > 0:
            from scipy.spatial import cKDTree
            raw = np.load(os.path.join(out_dir, "dist.npy"))
            wid, oe, _, card = weld_open(Pf, If)
            mid = (uvp[oe[:, 0]] + uvp[oe[:, 1]]) / 2
            cut = oe[bilinear(raw, mid[:, 0], mid[:, 1]) >= END_DIST]
            if len(cut):
                L = np.linalg.norm(Pf[cut[:, 0]] - Pf[cut[:, 1]], axis=1)
                k = np.maximum(np.ceil(L / (unit / 2)).astype(int), 1)  # samples every half texel along each cut
                e = np.repeat(np.arange(len(cut)), k + 1)
                f = np.concatenate([np.linspace(0, 1, x + 1) for x in k])
                S = Pf[cut[e, 0]] * (1 - f[:, None]) + Pf[cut[e, 1]] * f[:, None]
                far = 1e3 * (np.ptp(Pf, 0).max() + 1)  # puts each card in its own region of a 4D tree
                tree = cKDTree(np.hstack([S, far * card[wid[cut[e, 0]]][:, None]]))
                dcut = tree.query(np.hstack([Pf, far * card[wid][:, None]]))[0]
                t = np.minimum(t, END_SLOPE * dcut)
            rep["polygon_cuts"] = {"edges": int(len(cut)), "of_open": int(len(oe)), "thinned_verts": int((t < np.minimum(THICK, WIDTH_RATIO * hw) - 1e-9).sum())}
        # wall UVs: step inward (up the distance-to-outline gradient) by the wall's own height in texels
        dist = gaussian_filter(np.load(os.path.join(out_dir, "dist.npy")), 1.0)
        gy, gx = np.gradient(dist)
        g2 = np.stack([bilinear(gx, uvp[:, 0], uvp[:, 1]), bilinear(gy, uvp[:, 0], uvp[:, 1])], 1)
        g2 /= np.maximum(np.linalg.norm(g2, axis=1, keepdims=True), EPS)
        wall_uv = g2 * (t / unit)[:, None] / [hw_map.shape[1], hw_map.shape[0]]
        Pf, Nf, Uf, If, rep["thick"] = solidify(Pf, Nf, Uf, If, -acc, t, wall_uv)
    write_glb(os.path.join(out_dir, "locks-hd.glb"), Pf, Nf, Uf, If.reshape(-1))
    rep.update({"verts": int(len(Pf)), "tris": int(len(If))})
    json.dump(rep, open(os.path.join(out_dir, "renormal.json"), "w"), indent=1)
    print("[lk] renormal", json.dumps(rep))


def main():
    if sys.argv[1] == "normals":
        for kv in sys.argv[3:]:
            k, v = kv.split("=", 1)
            assert k in ("THICK", "WIDTH_RATIO", "END_SLOPE", "END_DIST"), f"normals takes THICK, WIDTH_RATIO, END_SLOPE, END_DIST, not {k}"
            globals()[k] = float(v)
        return renormal(sys.argv[2])
    stock, measure_dir, out_dir = sys.argv[1:4]
    for k, v in CUT_GRADE.items():
        setattr(pl, k, v)
    for kv in sys.argv[4:]:
        k, v = kv.split("=", 1)
        if k in globals() and k.isupper():
            globals()[k] = v if isinstance(globals()[k], str) else type(globals()[k])(float(v))
        elif hasattr(pl, k) and k.isupper():  # grade parameters live in paint_locks.py
            setattr(pl, k, type(getattr(pl, k))(float(v)))
        else:
            raise SystemExit(f"unknown parameter {k}")
    os.makedirs(out_dir, exist_ok=True)
    doc = json.load(open(os.path.join(measure_dir, "locks.json"), encoding="utf-8"))
    j, b = g.load(stock)
    pr = j["meshes"][doc["mesh"]]["primitives"][0]
    A_ = pr["attributes"]
    P = g.accessor(j, b, A_["POSITION"]).astype(np.float64)
    N = g.accessor(j, b, A_["NORMAL"]).astype(np.float64)
    UV = g.accessor(j, b, A_["TEXCOORD_0"]).astype(np.float64)
    T = g.accessor(j, b, pr["indices"]).reshape(-1, 3).astype(np.int64)
    hair = np.array(doc["hair_tris"], int)
    # stock doubles some cards (Zidane: 113 triangle pairs, same corners and UVs); the material is
    # double-sided anyway, and the twin would hide every outline edge from solidify, so keep one
    key = np.round(np.sort(P[T[hair]].reshape(len(hair), -1).reshape(len(hair), 3, 3), axis=1).reshape(len(hair), -1) * 1e5).astype(np.int64)
    _, first = np.unique(key, axis=0, return_index=True)
    dup_tris = int(len(hair) - len(first))
    hair = hair[np.sort(first)]
    mat = j["materials"][pr["material"]]
    tex = j["textures"][mat["pbrMetallicRoughness"]["baseColorTexture"]["index"]]
    img = np.asarray(Image.open(io.BytesIO(g.view_bytes(j, b, j["images"][tex["source"]]["bufferView"]))).convert("RGBA"), float) / 255
    H, W = img.shape[:2]
    A = gaussian_filter(img[..., 3], ALPHA_BLUR) if ALPHA_BLUR > 0 else img[..., 3]
    s = 1.0 / GRID
    outP, outN, outUV, outI = [], [], [], []
    nv = 0
    kept_tris = 0
    mask_im = Image.new("L", (W, H), 0)
    draw = ImageDraw.Draw(mask_im)
    for t in hair:
        tp = UV[T[t]] * [W, H]
        draw.polygon([tuple(p) for p in tp], fill=255)
        V, Tt = cut_triangle(tp, A, s)
        if len(Tt) == 0:
            continue
        kept_tris += 1
        bc = bary(tp, V)
        p3 = bc @ P[T[t]]
        n3 = bc @ N[T[t]]
        n3 /= np.maximum(np.linalg.norm(n3, axis=1, keepdims=True), EPS)
        outP.append(p3)
        outN.append(n3)
        outUV.append(V / [W, H])
        outI.append(Tt + nv)
        nv += len(V)
    Pc, Nc, UVc, Ic = (np.concatenate(x) for x in (outP, outN, outUV, outI))
    write_glb(os.path.join(out_dir, "cut-raw.glb"), Pc, Nc, UVc, Ic.reshape(-1))
    from scipy.ndimage import maximum_filter
    dist = distance_transform_edt(A >= ALPHA_CUT).astype(np.float32)
    np.save(os.path.join(out_dir, "dist.npy"), dist)
    np.save(os.path.join(out_dir, "halfwidth.npy"), maximum_filter(dist, size=2 * HW_R + 1))
    stats = texture(img, np.asarray(mask_im) > 0, os.path.join(out_dir, "locks-hd.png"))
    rep = {"stock_hair_tris": int(len(hair)), "duplicate_tris_dropped": dup_tris, "tris_with_hair": kept_tris, "raw_verts": int(len(Pc)), "raw_tris": int(len(Ic)),
           "texture": [W * UPSCALE, H * UPSCALE], "texture_fill": TEX_STATS, "grade": stats,
           "params": {k: v for k, v in globals().items() if k.isupper()},
           "grade_params": {k: getattr(pl, k) for k in ("TARGET_HUE", "TARGET_CHROMA", "TARGET_L", "CONTRAST", "KNEE_L", "KNEE_SLOPE",
                                                        "HUE_KEEP", "HI_L", "HI_FADE", "HI_KEEP", "HUE_RAMP", "HUE_RAMP_MAX")}}
    json.dump(rep, open(os.path.join(out_dir, "cut.json"), "w"), indent=1)
    print("[lk] cut", json.dumps({k: v for k, v in rep.items() if k != "params"}))


if __name__ == "__main__":
    main()
