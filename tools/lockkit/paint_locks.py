"""Paint the strand atlas from stock's hair colors, regraded warm, with shading baked in.

Run (system Python with numpy, scipy, Pillow; not Blender):
    python -I paint_locks.py STOCK.glb MEASURE_DIR BUILD_DIR
Reads MEASURE_DIR/locks.json (head mesh, hair triangles) and BUILD_DIR/strands.json (one atlas tile
per strand, its centerline in glTF space, which side faces away from the head). Writes
BUILD_DIR/locks-hd.png (the atlas) and BUILD_DIR/paint.json (numbers).

Per texel of a strand's tile (u around the strand, v root to tip):
- base color: stock's opaque hair paint nearest the centerline at v (inverse-distance mean of the
  K nearest opaque samples), so stock's lock light and dark run along each strand; smoothed along v.
- grade: hue, chroma and lightness medians moved to the warm target (memory zidane-hair-color-warm).
- shade: FF9 renders unlit, so the side facing away from the head is lit and the side against the
  head is dark, as paint.
- fibers: FIBERS bands around the strand, each with its own lightness, thin dark gaps between them,
  a slow wave so they are not ruler-straight.
- root shadow where a strand comes out from under others, and a soft sheen on the outer side.
Every number lives in the block below; tune and rerun.
"""
import json
import math
import os
import sys

import numpy as np
from PIL import Image
from scipy.ndimage import gaussian_filter1d
from scipy.spatial import cKDTree

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import glb_io as g  # noqa: E402

# ---- parameters ----
SAMPLES_PER_EDGE = 10    # barycentric grid on each stock hair triangle
ALPHA_CUT = 0.5          # stock texels under this alpha are not hair paint
K = 10                   # nearest stock samples averaged for a color
SMOOTH_ALONG = 0.015     # model units; smooths the sampled color along each strand
TARGET_HUE = 73.0        # warm orange-gold (LCh degrees), stock is about 89
TARGET_CHROMA = 55.0     # stock about 44
TARGET_L = 66.0          # median lightness
CONTRAST = 1.0           # lightness spread about the median, times this
KNEE_L = 74.0            # lightness above this is compressed by KNEE_SLOPE
KNEE_SLOPE = 0.35
HUE_KEEP = 0.4           # share of stock's hue spread kept around the target (stock highlights run green)
HI_L = 95.0              # lightness where chroma has faded to HI_KEEP
HI_FADE = 25.0           # lightness range of that fade
HI_KEEP = 0.45
HUE_RAMP = 0.0           # hue degrees added per 10 L above TARGET_L (cut cards: shadows orange, highlights gold, not peach)
HUE_RAMP_MAX = 15.0      # cap on that shift either way
SHADE_MIN = 0.58         # side against the head, as a share of the lit side
SHADE_POW = 0.8
FIBERS = 12              # bands around a strand
FIBER_VAR = 0.07         # lightness spread between fibers
GAP_DARK = 0.08         # darkening on the line between two fibers
GAP_WIDTH = 0.10         # of a fiber's width
WAVE_AMP = 0.015         # of the strand's circumference
WAVE_LEN = 0.25          # model units
ROOT_DARK = 0.30         # darkening at a strand's start
ROOT_FADE = 0.05         # model units it fades over
SHEEN = 0.07             # soft light band on the outer side (0 = off)
SHEEN_WIDTH = 0.35
SEED = 11
SHAPE_N = 1.6            # fallback when strands.json does not say (older builds)
# blades (strands.json has ring frames): per-texel projection of stock's paint, plus grooves
K_PROJ = 4               # nearest stock samples per texel
EXACT_NEAREST = 1        # 1 = read stock texels nearest (crisp grooves), 0 = bilinear (soft, reads as plastic)
EDGE_DARK = 0.25         # darkening at a blade's side edges (the groove between blades)
EDGE_W = 0.06            # of the half width, from the edge
OCC_DARK = 0.45          # darkening where another blade lies just over this one
OCC_DIST = 0.035         # how far above (model units) another blade still shades
OCC_FALL = 0.015         # shade falls off with that height
OCC_MIN = 0.001          # closer than this counts as touching, not covering
OCC_LAT = 0.012          # sideways reach of a covering point
OCC_COLS = 24            # occluder points around each blade per ring
OCC_STEP = 3             # occlusion grid, texels


# ---- color ----
def srgb_to_lab(c):
    c = np.where(c <= 0.04045, c / 12.92, ((c + 0.055) / 1.055) ** 2.4)
    M = np.array([[0.4124, 0.3576, 0.1805], [0.2126, 0.7152, 0.0722], [0.0193, 0.1192, 0.9505]])
    xyz = c @ M.T / np.array([0.95047, 1.0, 1.08883])
    f = np.where(xyz > 0.008856, np.cbrt(xyz), 7.787 * xyz + 16 / 116)
    return np.stack([116 * f[..., 1] - 16, 500 * (f[..., 0] - f[..., 1]), 200 * (f[..., 1] - f[..., 2])], -1)


def lab_to_srgb(lab):
    fy = (lab[..., 0] + 16) / 116
    fx, fz = fy + lab[..., 1] / 500, fy - lab[..., 2] / 200
    f = np.stack([fx, fy, fz], -1)
    xyz = np.where(f ** 3 > 0.008856, f ** 3, (f - 16 / 116) / 7.787) * np.array([0.95047, 1.0, 1.08883])
    Mi = np.array([[3.2406, -1.5372, -0.4986], [-0.9689, 1.8758, 0.0415], [0.0557, -0.2040, 1.0570]])
    c = np.clip(xyz @ Mi.T, 0, 1)
    return np.where(c <= 0.0031308, 12.92 * c, 1.055 * c ** (1 / 2.4) - 0.055)


def grade(rgb, ref):
    """Move ref's median hue, chroma and lightness to the targets; apply the same move to rgb."""
    lab, rl = srgb_to_lab(rgb), srgb_to_lab(ref)
    hue = lambda x: np.degrees(np.arctan2(x[..., 2], x[..., 1]))  # noqa: E731
    chroma = lambda x: np.hypot(x[..., 1], x[..., 2])  # noqa: E731
    dh = TARGET_HUE - np.median(hue(rl))
    cs = TARGET_CHROMA / max(np.median(chroma(rl)), 1e-6)
    lm = np.median(rl[..., 0])
    hm = np.median(hue(rl))
    h = np.radians(TARGET_HUE + ((hue(lab) - hm + 180) % 360 - 180) * HUE_KEEP)  # pull every hue toward the target
    L = TARGET_L + (lab[..., 0] - lm) * CONTRAST
    L = np.where(L > KNEE_L, KNEE_L + (L - KNEE_L) * KNEE_SLOPE, L)  # stock's near-white highlights stay gold
    c = chroma(lab) * cs * np.clip((HI_L - L) / HI_FADE, HI_KEEP, 1.0)  # bright texels lose chroma, not go lime
    h = h + np.radians(np.clip((L - TARGET_L) / 10 * HUE_RAMP, -HUE_RAMP_MAX, HUE_RAMP_MAX))
    out = np.stack([L, c * np.cos(h), c * np.sin(h)], -1)
    return lab_to_srgb(out), {"hue_shift": round(float(dh), 2), "chroma_scale": round(float(cs), 3), "stock_L_median": round(float(lm), 2)}


def sample_tex(img, uv):
    h, w = img.shape[:2]
    x = np.clip(uv[:, 0] * w - 0.5, 0, w - 1)
    y = np.clip(uv[:, 1] * h - 0.5, 0, h - 1)
    x0, y0 = np.floor(x).astype(int), np.floor(y).astype(int)
    x1, y1 = np.minimum(x0 + 1, w - 1), np.minimum(y0 + 1, h - 1)
    fx, fy = (x - x0)[:, None], (y - y0)[:, None]
    return (img[y0, x0] * (1 - fx) * (1 - fy) + img[y0, x1] * fx * (1 - fy) + img[y1, x0] * (1 - fx) * fy + img[y1, x1] * fx * fy)


def stock_samples(stock, doc):
    j, b = g.load(stock)
    mesh = j["meshes"][doc["mesh"]]
    pr = mesh["primitives"][0]
    A = pr["attributes"]
    P = g.accessor(j, b, A["POSITION"]).astype(float)
    UV = g.accessor(j, b, A["TEXCOORD_0"]).astype(float)
    T = g.accessor(j, b, pr["indices"]).reshape(-1, 3).astype(np.int64)[np.array(doc["hair_tris"])]
    mat = j["materials"][pr["material"]]
    tex = j["textures"][mat["pbrMetallicRoughness"]["baseColorTexture"]["index"]]
    import io
    img = np.asarray(Image.open(io.BytesIO(g.view_bytes(j, b, j["images"][tex["source"]]["bufferView"]))).convert("RGBA"), float) / 255
    n = SAMPLES_PER_EDGE
    bary = np.array([(i / n, k / n, 1 - i / n - k / n) for i in range(n + 1) for k in range(n + 1 - i)])
    pos = np.einsum("bk,tkd->tbd", bary, P[T]).reshape(-1, 3)
    uv = np.einsum("bk,tkd->tbd", bary, UV[T]).reshape(-1, 2)
    rgba = sample_tex(img, uv)
    keep = rgba[:, 3] >= ALPHA_CUT
    tri = np.repeat(np.arange(len(T)), len(bary))
    src = {"P": P, "UV": UV, "T": T, "img": img, "tri": tri[keep]}
    return pos[keep], rgba[keep, :3], int(keep.sum()), int(len(keep)), src


def exact_paint(Q, idx, src, fallback):
    """Stock's paint at points Q at full texture resolution: project each point onto the stock hair
    triangle its nearest opaque sample came from, read that spot's UV and sample the texture.
    Spots that land on cut-out (transparent) texels keep the fallback color."""
    t = src["tri"][idx]
    A, B, C = (src["P"][src["T"][t, k]] for k in range(3))
    e0, e1, d = B - A, C - A, Q - A
    d00, d01, d11 = (e0 * e0).sum(1), (e0 * e1).sum(1), (e1 * e1).sum(1)
    d20, d21 = (d * e0).sum(1), (d * e1).sum(1)
    den = np.maximum(d00 * d11 - d01 * d01, 1e-12)
    b1 = (d11 * d20 - d01 * d21) / den
    b2 = (d00 * d21 - d01 * d20) / den
    bc = np.clip(np.stack([1 - b1 - b2, b1, b2], 1), 0, None)
    bc /= np.maximum(bc.sum(1, keepdims=True), 1e-9)
    uv = sum(bc[:, k:k + 1] * src["UV"][src["T"][t, k]] for k in range(3))
    if EXACT_NEAREST:  # crisp texel edges (FF9 samples nearest); the along-flow smooth then removes the steps
        h, w = src["img"].shape[:2]
        rgba = src["img"][np.clip((uv[:, 1] * h).astype(int), 0, h - 1), np.clip((uv[:, 0] * w).astype(int), 0, w - 1)]
    else:
        rgba = sample_tex(src["img"], uv)
    ok = rgba[:, 3] >= ALPHA_CUT
    out = fallback.copy()
    out[ok] = rgba[ok, :3]
    return out, float(ok.mean())


def section_y(theta, shape_n=SHAPE_N):
    s = math.sin(theta)
    return math.copysign(abs(s) ** (2.0 / shape_n), s)


def section_xy(theta, shape_n):
    c, s = np.cos(theta), np.sin(theta)
    e = 2.0 / shape_n
    return np.sign(c) * np.abs(c) ** e, np.sign(s) * np.abs(s) ** e


def surface(st, v, u):
    """3D point, outward normal and across position x (-1..1) of every texel of a blade's tile.
    Rows v (0..1 root to tip) interpolate the ring frames; columns u (0..1) go around the section."""
    F = np.array(st["frames"], float)  # (rings, 3: center, side*half width, up*half thickness)
    f = v * (len(F) - 1)
    i0 = np.minimum(np.floor(f).astype(int), len(F) - 2)
    t = (f - i0)[:, None, None]
    G = F[i0] * (1 - t) + F[i0 + 1] * t                  # (rows, 3, 3)
    x, y = section_xy(2 * np.pi * u, st.get("shape_n", SHAPE_N))
    C, SX, UY = G[:, 0], G[:, 1], G[:, 2]
    P = C[:, None, :] + SX[:, None, :] * x[None, :, None] + UY[:, None, :] * y[None, :, None]
    a = np.maximum(np.linalg.norm(SX, axis=1), 1e-6)[:, None, None]
    b = np.maximum(np.linalg.norm(UY, axis=1), 1e-6)[:, None, None]
    N = (SX[:, None, :] / a) * (x[None, :, None] / a) + (UY[:, None, :] / b) * (y[None, :, None] / b)
    N /= np.maximum(np.linalg.norm(N, axis=2, keepdims=True), 1e-9)
    return P, N, np.broadcast_to(x[None, :], P.shape[:2])


def occluders(strands):
    """Points on every blade's surface (ring by OCC_COLS around), tagged with their strand, for occlusion."""
    pts, owner = [], []
    uu = np.arange(OCC_COLS) / OCC_COLS
    for si, st in enumerate(strands):
        if "frames" not in st:
            continue
        n = len(st["frames"])
        P, _, _ = surface(st, np.linspace(0, 1, max(2, n * 2)), uu)
        pts.append(P.reshape(-1, 3))
        owner.append(np.full(P.shape[0] * P.shape[1], si))
    if not pts:
        return None, None
    return cKDTree(np.concatenate(pts)), np.concatenate(owner)


def occlusion(st, tree, owner, v, u, P, N):
    """0..1 per texel: how close another blade lies over this texel, along its outward normal.
    Computed on a coarse grid (every OCC_STEP texels) and spread back."""
    if tree is None:
        return np.zeros(P.shape[:2])
    sid = st["_index"]
    rs = np.arange(0, P.shape[0], OCC_STEP)
    cs = np.arange(0, P.shape[1], OCC_STEP)
    Pc, Nc = P[rs][:, cs].reshape(-1, 3), N[rs][:, cs].reshape(-1, 3)
    hits = tree.query_ball_point(Pc, OCC_DIST)
    occ = np.zeros(len(Pc))
    for i, h in enumerate(hits):
        if not h:
            continue
        h = np.asarray(h)
        h = h[owner[h] != sid]
        if not len(h):
            continue
        dq = tree.data[h] - Pc[i]
        up = dq @ Nc[i]
        lat = np.linalg.norm(dq - up[:, None] * Nc[i], axis=1)
        ok = (up > OCC_MIN) & (lat < OCC_LAT)
        if ok.any():
            occ[i] = float(np.exp(-up[ok].min() / OCC_FALL))
    occ = occ.reshape(len(rs), len(cs))
    from scipy.ndimage import zoom
    full = zoom(occ, (P.shape[0] / len(rs), P.shape[1] / len(cs)), order=1)
    full = np.pad(full, ((0, max(0, P.shape[0] - full.shape[0])), (0, max(0, P.shape[1] - full.shape[1]))), mode="edge")
    return np.clip(full[:P.shape[0], :P.shape[1]], 0, 1)


def main():
    stock, measure_dir, build_dir = sys.argv[1:4]
    for kv in sys.argv[4:]:  # KEY=VALUE overrides any parameter above
        k, v = kv.split("=", 1)
        assert k in globals() and k.isupper(), f"unknown parameter {k}"
        globals()[k] = type(globals()[k])(float(v))
    doc = json.load(open(os.path.join(measure_dir, "locks.json"), encoding="utf-8"))
    sj = json.load(open(os.path.join(build_dir, "strands.json"), encoding="utf-8"))
    at = sj["atlas"]
    S, TW, PAD = at["size"], at["tile_w"], at["tile_pad"]
    pos, col, n_keep, n_all, src = stock_samples(stock, doc)
    exact_hits = []
    tree = cKDTree(pos)
    graded_ref, gstats = grade(col, col)
    rng = np.random.default_rng(SEED)
    atlas = np.zeros((S, S, 3))
    atlas[:] = np.median(graded_ref, 0)
    u = (np.arange(TW + 1) + 0.0) / TW                      # texel columns around the strand (last = first)
    theta = 2 * np.pi * u
    shape_n = next((st["shape_n"] for st in sj["strands"] if "shape_n" in st), SHAPE_N)
    ys = np.array([section_y(t, shape_n) for t in theta])
    for si, st in enumerate(sj["strands"]):
        st["_index"] = si
    occ_tree, occ_owner = occluders(sj["strands"])
    for st in sj["strands"]:
        tx, ty, tw, th = st["tile"]
        rows = th - 2 * PAD
        C = np.array(st["center"], float)
        L = st["length"]
        v = np.linspace(0, 1, rows)
        sig = SMOOTH_ALONG * rows / max(L, 1e-6)
        if "frames" in st:
            # Blades: every texel takes stock's paint at its own 3D point, so stock's grooves land where stock had them.
            P, Nn, xs = surface(st, v, u)
            Q = P.reshape(-1, 3)
            d, idx = tree.query(Q, k=K_PROJ)
            w = 1 / np.maximum(d, 1e-4)
            soft = (col[idx] * w[..., None]).sum(1) / w.sum(1)[:, None]
            base, hit = exact_paint(Q, idx[:, 0], src, soft)
            exact_hits.append(hit)
            base = base.reshape(rows, TW + 1, 3)
            if sig > 0.3:
                base = gaussian_filter1d(base, sig, axis=0, mode="nearest")
            base, _ = grade(base.reshape(-1, 3), col)
            base = base.reshape(rows, TW + 1, 3)
            occ = occlusion(st, occ_tree, occ_owner, v, u, P, Nn)
            edge = 1 - EDGE_DARK * np.exp(-((1 - np.abs(xs)) / EDGE_W) ** 2)
            base = base * (edge * (1 - OCC_DARK * occ))[..., None]
        else:
            f = v * (len(C) - 1)
            i0 = np.minimum(np.floor(f).astype(int), len(C) - 2)
            t = (f - i0)[:, None]
            q = C[i0] * (1 - t) + C[i0 + 1] * t
            d, idx = tree.query(q, k=K)
            w = 1 / np.maximum(d, 1e-4)
            base = (col[idx] * w[..., None]).sum(1) / w.sum(1)[:, None]
            if sig > 0.3:
                base = gaussian_filter1d(base, sig, axis=0, mode="nearest")
            base, _ = grade(base, col)
            base = np.broadcast_to(base[:, None, :], (rows, TW + 1, 3))
        # shading around the strand
        y_out = ys * st["outward_y"]
        shade = SHADE_MIN + (1 - SHADE_MIN) * ((y_out + 1) / 2) ** SHADE_POW
        # fibers
        vl = v * L
        phase = rng.uniform(0, 2 * np.pi)
        wave = WAVE_AMP * np.sin(2 * np.pi * vl / WAVE_LEN + phase)
        uu = (u[None, :] + wave[:, None]) % 1.0
        fid = np.floor(uu * FIBERS).astype(int) % FIBERS
        flight = 1 + rng.normal(0, FIBER_VAR, FIBERS)
        period, fphase = rng.uniform(0.08, 0.3, FIBERS), rng.uniform(0, 2 * np.pi, FIBERS)
        slow = 1 + 0.03 * np.sin(2 * np.pi * vl[:, None] / period[fid] + fphase[fid])  # each fiber drifts along
        fr = uu * FIBERS - np.floor(uu * FIBERS)
        gap = 1 - GAP_DARK * np.exp(-((np.minimum(fr, 1 - fr)) / GAP_WIDTH) ** 2)
        root = 1 - ROOT_DARK * np.exp(-vl / ROOT_FADE)
        blade = "frames" in st
        if blade:  # flat top keeps stock's paint as is; only the underside darkens; no extra fibers
            shade = SHADE_MIN + (1 - SHADE_MIN) * np.clip((y_out + 0.3) / 0.6, 0, 1)
            lum = shade[None, :] * root[:, None]
        else:
            lum = shade[None, :] * flight[fid] * slow * gap * root[:, None]
        tile = base * lum[..., None]
        if SHEEN > 0 and not blade:
            sheen = SHEEN * np.exp(-((y_out - 1) / SHEEN_WIDTH) ** 2)[None, :] * (0.6 + 0.4 * np.sin(2 * np.pi * vl / 0.35 + phase))[:, None]
            tile = tile + sheen[..., None]
        tile = np.clip(tile, 0, 1)
        tile = np.pad(tile, ((PAD, PAD), (PAD, PAD - 1), (0, 0)), mode="edge")  # gutter; TW+1 columns -> tw wide
        atlas[ty:ty + th, tx:tx + tw] = tile[:th, :tw]
    out = os.path.join(build_dir, "locks-hd.png")
    rgba = np.concatenate([atlas, np.ones((S, S, 1))], -1)
    Image.fromarray((rgba * 255 + 0.5).astype(np.uint8), "RGBA").save(out)
    med = np.median(srgb_to_lab(atlas.reshape(-1, 3)), 0)
    rep = {"stock_samples_opaque": n_keep, "stock_samples": n_all, "grade": gstats, "strands": len(sj["strands"]),
           "exact_paint_share": round(float(np.mean(exact_hits)), 3) if exact_hits else None,
           "atlas_lab_median": [round(float(x), 1) for x in med],
           "atlas_hue_median": round(float(np.degrees(np.arctan2(med[2], med[1]))), 1)}
    json.dump(rep, open(os.path.join(build_dir, "paint.json"), "w"), indent=1)
    print("[lk] painted", out, json.dumps(rep))


if __name__ == "__main__":
    main()
