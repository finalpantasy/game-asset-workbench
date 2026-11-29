"""Paint fine hair strands into an upscaled hair sheet: individual strands, not a regrade or a filter.

Usage: python strand_paint.py STOCK.glb LOCKS_DIR|MASK.png HD_SHEET.png OUT.png [KEY=VALUE ...]
  STOCK.glb     stock model (the hair mesh's triangles, UVs and its stock-size sheet with alpha)
  LOCKS_DIR     a `gaw locks` folder (locks.json: which mesh and triangles are hair), or
  MASK.png      a stock-size soft weight (grade_cap.py's OUT-mask.png) on mesh MESH: hair painted on a
                skin mesh (crown cap, tail). Strands fade out with the weight, so the hairline stays soft,
                and only gradients inside the mask set the flow (skin edges do not).
  HD_SHEET.png  the upscaled, regraded hair sheet to paint over (cut_cards' locks-hd.png, 4096)
Writes OUT.png (same size as HD_SHEET, with its alpha) and OUT-strands.json. Then `gaw swap`.

1. Flow: the direction of stock's own paint strokes (structure tensor of the stock sheet's lightness,
   two window sizes) plus the lock outline (distance-field tensor near the alpha edge, so strands run
   along a lock's edge and into its tip).
2. Base: HD_SHEET blurred along the flow (BASE_ALONG) and barely across it (BASE_ACROSS): keeps
   stock's lock-scale shading and dark gaps, drops the upscaler's mush.
3. Strands: STRANDS_PER_PX * hair area strands, each traced through the flow from a random seed in both
   directions (STEP pixels a step, LEN_MIN..LEN_MAX long, a slight WANDER), splatted about one pixel
   wide (WIDTH) with tapered ends (TAPER). Each strand carries one color gain: per-strand spread
   (GAIN_SD), its clump's gain (CLUMP_SD, anisotropic noise CLUMP_ALONG x CLUMP_ACROSS sampled at the
   seed), and a few dark (DARK_P, DARK_G) and light (LIGHT_P, LIGHT_G) strands. Strands go down in
   BATCHES, later over earlier, as one log-lightness layer whose mean over the hair is then set to 0 (no
   color shift). Darkening multiplies, losing blue faster (DARK_TINT, warmer); lightening moves each
   channel toward 1 at the same starting rate, so bright paint never clips into green-yellow.
4. Seams: where two hair triangles share an edge on the model but take their paint from places on the
   sheet more than SEAM_MIN apart, the smaller side takes the other side's strands continued across that edge
   (see `stitch`), over STITCH_D pixels. The paint matches on the edge, and no straight
   line or blurred band shows. A plain cross-fade double-exposes the two strand patterns into a soft
   band (11-19).
Only texels inside the hair triangles (dilated MASK_GROW) change. Fixed SEED. Runs at below-normal
priority.
"""
import ctypes
import io
import json
import os
import sys
import time

import numpy as np
from PIL import Image, ImageDraw
from scipy.ndimage import binary_dilation, distance_transform_edt, gaussian_filter, map_coordinates, zoom

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lockkit"))
import glb_io as g  # noqa: E402

WORK = 1024            # flow field resolution
TENSOR_S = 3.0         # structure tensor windows (WORK pixels): fine ...
TENSOR_L = 10.0        # ... and wide (fills where the fine one is incoherent)
EDGE_W = 2.0           # weight of the lock-outline tensor
EDGE_D = 6.0           # ... fading over this distance from the edge (WORK pixels)
BASE_ALONG = 6.0       # base blur along the flow (sigma, output pixels)
BASE_ACROSS = 1.2      # ... and across it
ANGLES = 12            # oriented filters computed for the base and clumps
STRANDS_PER_PX = 0.022 # strands per hair pixel (at 4096: about 4 strands deep)
STEP = 0.75            # trace step (output pixels)
LEN_MIN, LEN_MAX = 90.0, 340.0  # strand length (output pixels)
TAPER = 30.0           # fade-in and fade-out length at each end
OPACITY = 0.85
WIDTH = 0.45           # extra blur on each batch (sigma), so strands are about 1.2 px wide
WANDER = 0.06          # radians of slow per-strand wobble
GAIN_SD = 0.10         # log gain spread per strand
CLUMP_SD = 0.16        # log gain spread per clump
CLUMP_ALONG, CLUMP_ACROSS = 70.0, 7.0
DARK_P, DARK_G = 0.12, 0.58
LIGHT_P, LIGHT_G = 0.05, 1.28
DARK_TINT = (0.9, 1.0, 1.25)  # per-channel exponent on darkening (R, G, B)
BATCHES = 14
MASK_GROW = 6          # output pixels the hair mask grows by (strands may run that far past an edge)
SEED = 11
MESH = "mesh1"          # the mesh a MASK.png belongs to
STITCH_D = 28.0        # seam blend width (output pixels); 0 = off
EDGE_IN = 1.5          # how far inside the other side the crossing strand's color is read
SEAM_ALONG, SEAM_ACROSS = 30.0, 1.2  # stroke noise that picks which strands switch sides
SEAM_MIN = 6.0         # a shared edge whose two UV copies differ by more than this (output pixels) is a seam
FLOW_DEBUG = 0         # 1: also write OUT-flow.png (stock sheet with the flow drawn as ticks)
BELOW_NORMAL = 0x00004000


def oriented_filter(img, theta, along, across, rng=None):
    """Blur `img` (H, W[, C]) with an elongated Gaussian along per-pixel angle `theta`. ANGLES fixed
    angles in the frequency domain, each pixel blends the two nearest. With rng, filters white noise
    instead (unit variance)."""
    h, w = theta.shape
    fy = np.fft.fftfreq(h)[:, None].astype(np.float32)
    fx = np.fft.rfftfreq(w)[None, :].astype(np.float32)
    t = (theta % np.pi) / np.pi * ANGLES
    k0 = np.floor(t).astype(np.int32) % ANGLES
    f = (t - np.floor(t)).astype(np.float32)
    chans = [rng.standard_normal((h, w)).astype(np.float32)] if rng is not None else [img[..., c] for c in range(img.shape[2])]
    Fs = [np.fft.rfft2(c) for c in chans]
    out = np.zeros((h, w, len(chans)), np.float32)
    for k in range(ANGLES):
        a = np.pi * k / ANGLES
        al = fx * np.cos(a) + fy * np.sin(a)
        ac = -fx * np.sin(a) + fy * np.cos(a)
        gk = np.exp(-2 * np.pi ** 2 * (along ** 2 * al ** 2 + across ** 2 * ac ** 2)).astype(np.float32)
        wk = np.where(k0 == k, 1 - f, 0) + np.where((k0 + 1) % ANGLES == k, f, 0)
        for c, F in enumerate(Fs):
            r = np.fft.irfft2(F * gk, s=(h, w)).astype(np.float32)
            if rng is not None:
                r /= r.std()
            out[..., c] += wk * r
    if rng is not None:
        return out[..., 0] / np.sqrt((1 - f) ** 2 + f ** 2)
    return out


def seam_pairs(P, UV, T, tris, N):
    """Pairs of hair triangles that share an edge on the model (welded positions) but not on the sheet:
    (a0, a1, a2, b0, b1, b2) in output pixels, edge endpoints in the same model order, x2 the far corner."""
    _, pid = np.unique(np.round(P * 1e4).astype(np.int64), axis=0, return_inverse=True)
    pid = pid.ravel()
    seen, edges = set(), {}
    for t in tris:
        k = tuple(np.round(UV[T[t]] * N).astype(int).ravel())
        if k in seen:  # stock's doubled cards: same corners, same UVs
            continue
        seen.add(k)
        for e in range(3):
            v0, v1, v2 = T[t][e], T[t][(e + 1) % 3], T[t][(e + 2) % 3]
            if pid[v0] > pid[v1]:
                v0, v1 = v1, v0
            edges.setdefault((pid[v0], pid[v1]), []).append(UV[[v0, v1, v2]] * N)
    out = []
    for lst in edges.values():
        for i in range(len(lst)):
            for k in range(i + 1, len(lst)):
                A, B = lst[i], lst[k]
                if np.abs(A[:2] - B[:2]).max() > SEAM_MIN:
                    out.append((A, B))
    return out


def stitch(img, alpha, pairs, u, flow_at):
    """At each seam the side with less sheet area takes the other side's strands, continued across the
    shared edge: a texel follows its own flow back to the edge and takes the color the other side has
    there (EDGE_IN pixels inside it), so each strand keeps one color as it crosses. A mirror instead turns
    strands that meet the edge at an angle into V shapes (11-19). A texel switches where the seam weight
    (1 on the edge, 0 at STITCH_D) beats `u`, a 0..1 noise drawn as fine strokes along the flow, so the
    two patterns interleave instead of blurring. The sample must sit inside the other triangle on solid
    stock alpha."""
    N = img.shape[0]
    best = np.zeros(img.shape[:2], np.float32)
    src = np.zeros_like(img)
    for A, B in pairs:
        area = [abs((X[1, 0] - X[0, 0]) * (X[2, 1] - X[0, 1]) - (X[1, 1] - X[0, 1]) * (X[2, 0] - X[0, 0])) for X in (A, B)]
        S, O = (A, B) if area[0] < area[1] else (B, A)
        s0, s1, s2 = S
        o0, o1, o2 = O
        es, eo = s1 - s0, o1 - o0
        ls, lo = np.linalg.norm(es), np.linalg.norm(eo)
        if ls < 1 or lo < 1:
            continue
        ns = np.array([-es[1], es[0]]) / ls
        if np.dot(s2 - s0, ns) < 0:
            ns = -ns
        no = np.array([-eo[1], eo[0]]) / lo
        if np.dot(o2 - o0, no) < 0:
            no = -no
        lo_ = np.clip(np.floor(np.minimum.reduce([s0, s1, s2]) - 1).astype(int), 0, N - 1)
        hi_ = np.clip(np.ceil(np.maximum.reduce([s0, s1, s2]) + 1).astype(int), 0, N - 1)
        yy, xx = np.mgrid[lo_[1]:hi_[1] + 1, lo_[0]:hi_[0] + 1]
        x = np.stack([xx + 0.5, yy + 0.5], -1).reshape(-1, 2)
        t = (x - s0) @ es / ls ** 2
        d = (x - s0) @ ns
        try:
            bs = np.linalg.solve(np.array([s1 - s0, s2 - s0]).T, (x - s0).T).T
        except np.linalg.LinAlgError:
            continue
        ok = (bs[:, 0] >= -1 / ls) & (bs[:, 1] >= -0.02) & (bs.sum(1) <= 1 + 1 / ls) & (d >= -0.5) & (d < STITCH_D) & (t > -0.02) & (t < 1.02)
        if not ok.any():
            continue
        x, t, d = x[ok], t[ok], d[ok]
        fd = flow_at(x)
        den = fd @ ns
        den = np.where(np.abs(den) < 0.25, np.where(den < 0, -0.25, 0.25), den)
        th = np.clip(t - (np.maximum(d, 0) / den) * (fd @ es) / ls ** 2, 0, 1)  # where the strand meets the edge
        y = o0 + th[:, None] * eo + no * EDGE_IN
        try:
            bo = np.linalg.solve(np.array([o1 - o0, o2 - o0]).T, (y - o0).T).T
        except np.linalg.LinAlgError:
            continue
        in_o = (bo[:, 0] >= -0.02) & (bo[:, 1] >= -0.02) & (bo.sum(1) <= 1.02)
        q = [y[:, 1] - 0.5, y[:, 0] - 0.5]
        av = map_coordinates(alpha, q, order=1, mode="nearest")
        iy, ix = np.clip(x[:, 1].astype(int), 0, N - 1), np.clip(x[:, 0].astype(int), 0, N - 1)
        v = np.clip(d / STITCH_D, 0, 1)
        w = 1 - v * v * (3 - 2 * v)
        sel = (np.clip((w - u[iy, ix]) / 0.12 + 0.5, 0, 1) * in_o * np.clip((av - 0.3) / 0.4, 0, 1)).astype(np.float32)
        upd = sel > best[iy, ix]
        if not upd.any():
            continue
        iy, ix, sel, q = iy[upd], ix[upd], sel[upd], [q[0][upd], q[1][upd]]
        best[iy, ix] = sel
        src[iy, ix] = np.stack([map_coordinates(img[..., c], q, order=1, mode="nearest") for c in range(3)], 1)
    W = best[..., None]
    return img * (1 - W) + src * W, int((best > 0.01).sum())


def main():
    try:
        ctypes.windll.kernel32.SetPriorityClass(ctypes.windll.kernel32.GetCurrentProcess(), BELOW_NORMAL)
    except Exception:
        pass
    if "--cross-mesh" in sys.argv[1:]:
        from strand_surface import main as cross_mesh
        cross_mesh(sys.argv[1:])
        return
    stock, locks_dir, hd_png, out_png = sys.argv[1:5]
    for kv in sys.argv[5:]:
        k, v = kv.split("=", 1)
        assert k in globals() and k.isupper(), f"unknown parameter {k}"
        globals()[k] = v if isinstance(globals()[k], str) else type(globals()[k])(float(v))
    t0 = time.time()
    rng = np.random.default_rng(SEED)
    j, b = g.load(stock)
    mask_mode = locks_dir.lower().endswith(".png")
    if mask_mode:
        mi = next(i for i, m in enumerate(j["meshes"]) if m.get("name") == MESH)
        doc = {"mesh": mi, "hair_tris": list(range(g.accessor(j, b, j["meshes"][mi]["primitives"][0]["indices"]).size // 3))}
    else:
        doc = json.load(open(os.path.join(locks_dir, "locks.json"), encoding="utf-8"))
    pr = j["meshes"][doc["mesh"]]["primitives"][0]
    UV = g.accessor(j, b, pr["attributes"]["TEXCOORD_0"]).astype(np.float64)
    P = g.accessor(j, b, pr["attributes"]["POSITION"]).astype(np.float64)
    T = g.accessor(j, b, pr["indices"]).reshape(-1, 3)
    mat = j["materials"][pr["material"]]
    tex = j["textures"][mat["pbrMetallicRoughness"]["baseColorTexture"]["index"]]
    simg = np.asarray(Image.open(io.BytesIO(g.view_bytes(j, b, j["images"][tex["source"]]["bufferView"]))).convert("RGBA"), np.float32) / 255
    Image.MAX_IMAGE_PIXELS = None
    hd_rgba = np.asarray(Image.open(hd_png).convert("RGBA"))
    hd = hd_rgba[..., :3].astype(np.float32) / 255
    N = hd.shape[0]
    S = simg.shape[0]

    # hair mask: hair triangles at the stock alpha 0.5 contour
    tri = Image.new("L", (N, N))
    d = ImageDraw.Draw(tri)
    for t in doc["hair_tris"]:
        d.polygon([(UV[v, 0] * N, UV[v, 1] * N) for v in T[t]], fill=1)
    alpha = np.asarray(Image.fromarray(simg[..., 3]).resize((N, N), Image.BILINEAR))
    hair = (np.asarray(tri) > 0) & (alpha >= 0.5)
    if mask_mode:
        msk = np.asarray(Image.open(locks_dir).convert("L"), np.float32) / 255
        soft = np.asarray(Image.fromarray(msk).resize((N, N), Image.BILINEAR))
        hair &= soft > 0.5
        grow = soft > 0.02
        mw = zoom(msk, WORK / msk.shape[0], order=1) > 0.6
    else:
        grow = binary_dilation(hair, iterations=MASK_GROW)
        soft = grow.astype(np.float32)
        mw = True

    # 1. flow at WORK resolution
    sw = zoom(simg, (WORK / S, WORK / S, 1), order=3)
    luma = sw[..., :3] @ np.array([0.299, 0.587, 0.114], np.float32)
    gy, gx = np.gradient(gaussian_filter(luma, 0.8))
    aw = zoom(simg[..., 3], WORK / S, order=1) >= 0.5
    # only gradients well inside the paint count (stock's colors behind the cutout are junk), averaged
    # by normalized convolution so edges are not pulled toward zero
    inner = ((distance_transform_edt(aw) > 2.0) & mw).astype(np.float32)
    J = [np.zeros_like(luma) for _ in range(3)]
    for s, wt in ((TENSOR_S, 1.0), (TENSOR_L, 0.5)):
        nm = gaussian_filter(inner, s) + 1e-6
        for i, v in enumerate((gx * gx, gy * gy, gx * gy)):
            J[i] += wt * gaussian_filter(v * inner, s) / nm
    dist = distance_transform_edt(aw)
    dy, dx = np.gradient(gaussian_filter(dist, 1.0))
    ew = EDGE_W * np.exp(-dist / EDGE_D) * aw
    scale = np.median(J[0][aw] + J[1][aw]) + 1e-9
    for i, v in enumerate((dx * dx, dy * dy, dx * dy)):
        J[i] += scale * gaussian_filter(ew * v, 2.0)
    Jxx, Jyy, Jxy = J

    def flow_at(p):
        """Unit strand direction at output-pixel positions p (n, 2 as x, y)."""
        q = [p[:, 1] * WORK / N - 0.5, p[:, 0] * WORK / N - 0.5]
        a, c, bxy = (map_coordinates(M, q, order=1, mode="nearest") for M in (Jxx, Jyy, Jxy))
        th = 0.5 * np.arctan2(2 * bxy, a - c) + np.pi / 2
        return np.stack([np.cos(th), np.sin(th)], 1)

    if FLOW_DEBUG:  # stock sheet with the flow drawn as ticks, to check strands follow the paint
        dbg = Image.fromarray((np.clip(sw[..., :3], 0, 1) * 255).astype(np.uint8))
        dd = ImageDraw.Draw(dbg)
        th = 0.5 * np.arctan2(2 * Jxy, Jxx - Jyy) + np.pi / 2
        for y in range(6, WORK, 12):
            for x in range(6, WORK, 12):
                if aw[y, x]:
                    c, s_ = 5 * np.cos(th[y, x]), 5 * np.sin(th[y, x])
                    dd.line([(x - c, y - s_), (x + c, y + s_)], fill=(0, 90, 255))
        dbg.save(out_png.replace(".png", "-flow.png"))
    theta_full = zoom(0.5 * np.arctan2(2 * Jxy, Jxx - Jyy) + np.pi / 2, N / WORK, order=0)
    # 2. base
    base = oriented_filter(hd, theta_full, BASE_ALONG, BASE_ACROSS)
    clump = oriented_filter(None, theta_full, CLUMP_ALONG, CLUMP_ACROSS, rng=rng)
    from scipy.special import ndtr
    seam_u = ndtr(oriented_filter(None, theta_full, SEAM_ALONG, SEAM_ACROSS, rng=np.random.default_rng(SEED + 1))).astype(np.float32)
    del theta_full
    t1 = time.time()

    # 3. strands
    ys, xs = np.nonzero(hair)
    n_total = int(STRANDS_PER_PX * len(xs))
    G = np.zeros((N, N), np.float32)  # log lightness gain
    steps_half = int(LEN_MAX / 2 / STEP) + 1
    drawn_px = 0
    for bi in range(BATCHES):
        n = n_total // BATCHES
        pick = rng.integers(0, len(xs), n)
        seed = np.stack([xs[pick], ys[pick]], 1).astype(np.float64) + rng.random((n, 2))
        L = rng.uniform(LEN_MIN, LEN_MAX, n)
        lg = rng.normal(0, GAIN_SD, n) + CLUMP_SD * clump[seed[:, 1].astype(int), seed[:, 0].astype(int)]
        u = rng.random(n)
        lg = np.where(u < DARK_P, np.log(DARK_G) + rng.normal(0, 0.08, n), lg)
        lg = np.where(u > 1 - LIGHT_P, np.log(LIGHT_G) + rng.normal(0, 0.06, n), lg)
        lg = lg.astype(np.float32)
        ph = rng.uniform(0, 2 * np.pi, n)
        fr = rng.uniform(0.01, 0.03, n)
        d0 = flow_at(seed)
        rec = []
        for sgn in (1.0, -1.0):
            p = seed.copy()
            dprev = d0 * sgn
            alive = np.ones(n, bool)
            for k in range(steps_half):
                s_along = k * STEP
                half = L / 2
                # position along the whole strand, from its start: L/2 - s (backward) or L/2 + s (forward)
                pos = half + sgn * s_along
                w = OPACITY * np.clip(np.minimum(pos, L - pos) / TAPER, 0, 1) ** 0.8
                alive &= s_along <= half
                xi = np.floor(p[:, 0]).astype(np.int64)
                yi = np.floor(p[:, 1]).astype(np.int64)
                inside = (xi >= 0) & (yi >= 0) & (xi < N - 1) & (yi < N - 1)
                alive &= inside
                alive[alive] &= grow[yi[alive], xi[alive]]
                if not alive.any():
                    break
                if k > 0 or sgn > 0:  # the seed is splatted once
                    idx = np.nonzero(alive & (w > 0))[0]
                    rec.append((idx.astype(np.int32), (yi[idx] * N + xi[idx]), (p[idx, 0] - xi[idx]).astype(np.float32),
                                (p[idx, 1] - yi[idx]).astype(np.float32), w[idx].astype(np.float32)))
                    drawn_px += len(idx)
                dn = flow_at(p)
                flip = np.sum(dn * dprev, 1) < 0
                dn[flip] *= -1
                wob = WANDER * np.sin(ph + fr * k * STEP * sgn)
                cw, sw_ = np.cos(wob), np.sin(wob)
                dn = np.stack([dn[:, 0] * cw - dn[:, 1] * sw_, dn[:, 0] * sw_ + dn[:, 1] * cw], 1)
                p = p + STEP * dn * alive[:, None]
                dprev = dn
        idx, base_i, fx_, fy_, ww = (np.concatenate(r) for r in zip(*rec))
        del rec
        A = np.zeros(N * N, np.float32)
        Cl = np.zeros(N * N, np.float32)
        for off, wt in ((0, (1 - fx_) * (1 - fy_)), (1, fx_ * (1 - fy_)), (N, (1 - fx_) * fy_), (N + 1, fx_ * fy_)):
            tw = wt * ww
            A += np.bincount(base_i + off, tw, N * N).astype(np.float32)
            Cl += np.bincount(base_i + off, tw * lg[idx], N * N).astype(np.float32)
        A = A.reshape(N, N)
        Cl = Cl.reshape(N, N)
        if WIDTH > 0:
            A = gaussian_filter(A, WIDTH)
            Cl = gaussian_filter(Cl, WIDTH)
        a = np.clip(A, 0, 1)
        G = G * (1 - a) + Cl / np.maximum(A, 1e-6) * a
        print(f"[strand] batch {bi + 1}/{BATCHES} {time.time() - t0:.0f}s", flush=True)

    G -= G[hair].mean()  # strands add detail, not a color shift
    l = G[..., None]
    dark = base * np.exp(np.minimum(l, 0) * np.array(DARK_TINT, np.float32))
    k = base / (1 - base + 0.02)  # toward 1 at the multiply's starting rate
    out = np.clip(np.where(l < 0, dark, base + (1 - base) * (1 - np.exp(-np.maximum(l, 0) * k))), 0, 1)
    sf = soft[..., None]
    res = (hd * (1 - sf) + out * sf).astype(np.float32)
    seams, stitched = 0, 0
    if STITCH_D > 0:
        pairs = seam_pairs(P, UV, T, doc["hair_tris"], N)
        res, stitched = stitch(res, alpha, pairs, seam_u, flow_at)
        seams = len(pairs)
        res = hd * (1 - sf) + res * sf  # stitching never reaches past the hair
    Image.fromarray(np.dstack([(res * 255 + 0.5).astype(np.uint8), hd_rgba[..., 3]]), "RGBA").save(out_png)  # the sheet keeps its cutouts
    rep = {"size": N, "hair_px": int(hair.sum()), "strands": n_total, "splats": int(drawn_px), "seam_pairs": seams, "stitched_px": stitched,
           "seconds": {"flow_base": round(t1 - t0, 1), "total": round(time.time() - t0, 1)},
           "params": {k: v for k, v in globals().items() if k.isupper() and isinstance(v, (int, float))}}
    json.dump(rep, open(out_png.replace(".png", "-strands.json"), "w"), indent=1)
    print(json.dumps({k: v for k, v in rep.items() if k != "params"}))


if __name__ == "__main__":
    main()
