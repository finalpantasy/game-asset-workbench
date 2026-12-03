"""lens uv: UV layout audit for any GLB/glTF, no Blender needed.

Per atlas (image + UV set): islands, overlaps (stacked/mirrored within a mesh, texels shared between meshes),
folds, flipped islands, zero-area UV triangles, UVs outside 0..1 (and whether the sampler tiles), stretch and
area distortion, texel density per mesh, coverage, wasted paint, padding (mip bleed). `--probe X,Y` names the
mesh / material / triangle / island / 3D position that samples one atlas texel.

All geometry is vectorized numpy. Rasterization samples texel centers (x+0.5, y+0.5); glTF UV (0,0) is the
image's top-left texel, so atlas px = (u * W, v * H).
"""
from __future__ import annotations

import numpy as np

from lens_core import apply_tex_transform, Gltf, LensError, Report, load_mesh_any, need_file

HELP = "UV layout audit (GLB/glTF): islands, cross-mesh shared texels, stack/mirror, flips, out-of-range, stretch, density, padding, waste; --probe X,Y names a texel's owner"
DEFAULT_BUDGET = 40

CAP = 8                 # findings per category per atlas; the rest are counted and kept in report.json
WRAP = {10497: "repeat", 33648: "mirror", 33071: "clamp"}
PALETTE = np.array([(80, 200, 255), (120, 255, 120), (255, 200, 60), (200, 130, 255), (255, 140, 200),
                    (90, 255, 220), (255, 255, 140), (160, 180, 255), (255, 170, 110), (170, 255, 60)], np.uint8)


def add_args(p):
    p.add_argument("file", help=".glb or .gltf")
    p.add_argument("--uv", type=int, help="UV set to audit (default: each material's baseColor texCoord)")
    p.add_argument("--res", type=int, help="atlas long side in px (default: the image size, or 1024 without an image)")
    p.add_argument("--pad", type=float, default=4.0, help="flag islands whose texels are closer than this many px (default 4)")
    p.add_argument("--probe", help="X,Y atlas texel: print who samples it (mesh, material, triangle, island, 3D position)")
    p.add_argument("--atlas", help="limit to atlases whose label contains this text (image name) or equals its index")


# ---------------------------------------------------------------- loading

class Atlas:
    def __init__(self, key, label, W, H, img, wrap):
        self.key, self.label, self.W, self.H, self.img, self.wrap = key, label, W, H, img, wrap
        self.prims: list[dict] = []


def _mesh_xforms(g: Gltf) -> dict[int, np.ndarray]:
    """mesh index -> 4x4 of its first instancing node (identity for skinned meshes, per glTF spec)."""
    out: dict[int, np.ndarray] = {}
    mats = g.node_world_matrices()
    for i, n in enumerate(g.j("nodes")):
        if "mesh" in n and n["mesh"] not in out and (i in mats or "skin" in n):
            out[n["mesh"]] = np.eye(4) if "skin" in n else mats[i]
    return out


def load_atlases(g: Gltf, args, rep: Report) -> list[Atlas]:
    xf = _mesh_xforms(g)
    skinned = {n["mesh"] for n in g.j("nodes") if "mesh" in n and "skin" in n}
    nprims = {}
    for m_i, m in enumerate(g.j("meshes")):
        nprims[m_i] = len(m.get("primitives", []))
    atlases: dict[tuple, Atlas] = {}
    images = g.j("images")
    unplaced: set[int] = set()
    for pr in g.primitives():
        if pr["tris"] is None or pr["mode"] not in (4, 5, 6) or len(pr["tris"]) == 0:
            continue
        mat = pr["material"]
        img_i, tc, wrap, kt = None, 0, ("repeat", "repeat"), None
        if mat is not None:
            slots = g.material_textures(mat)
            slot = slots.get("baseColor") or next(iter(slots.values()), None)
            if slot is not None:
                img_i, tc, kt = slot["image"], slot["texCoord"], slot.get("transform")
                tex = g.j("textures")[slot["texture"]]
                if "sampler" in tex:
                    s = g.j("samplers")[tex["sampler"]]
                    wrap = (WRAP.get(s.get("wrapS", 10497), "repeat"), WRAP.get(s.get("wrapT", 10497), "repeat"))
        if args.uv is not None:
            tc = args.uv
        mlabel = pr["mesh_name"] + (f"/p{pr['prim']}" if nprims.get(pr["mesh"], 1) > 1 else "")
        uvk = f"TEXCOORD_{tc}"
        if uvk not in pr["attrs"]:
            rep.add("warn", mlabel, f"has no {uvk}; skipped (try --uv)")
            continue
        ktk = repr(sorted(kt.items())) if kt else ""
        key = (img_i if img_i is not None else f"m{mat}", tc, ktk)
        if key not in atlases:
            img = None
            if img_i is not None:
                try:
                    img = np.asarray(g.image(img_i), np.uint8)
                except Exception as e:  # noqa: BLE001
                    rep.add("warn", f"image{img_i}", f"cannot decode image: {e}")
            if img is not None:
                h0, w0 = img.shape[:2]
            else:
                h0 = w0 = 1024
            if args.res:
                s = args.res / max(w0, h0)
                W, H = max(1, round(w0 * s)), max(1, round(h0 * s))
            else:
                W, H = w0, h0
            if img is not None and (W, H) != (img.shape[1], img.shape[0]):
                ys = (np.arange(H) * img.shape[0] // H)
                xs = (np.arange(W) * img.shape[1] // W)
                img = img[ys][:, xs]
            if img_i is not None:
                from urllib.parse import unquote
                nm = images[img_i].get("name") or unquote(images[img_i].get("uri", "")).rsplit("/", 1)[-1] or f"image{img_i}"
            else:
                nm = f"untextured-mat{mat}"
            label = nm + (f"@uv{tc}" if tc else "") + ("~tt" if kt else "")
            atlases[key] = Atlas(key, label, W, H, img, wrap)
        P = pr["attrs"]["POSITION"].astype(np.float64)
        M = xf.get(pr["mesh"])
        if M is None:
            M = np.eye(4)
            if pr["mesh"] not in unplaced:
                unplaced.add(pr["mesh"])
                rep.add("info", pr["mesh_name"], "mesh not placed in any scene; UVs analyzed, 3D positions use identity")
        P = P @ M[:3, :3].T + M[:3, 3]
        atlases[key].prims.append({
            "mesh": pr["mesh"], "label": mlabel, "prim": pr["prim"], "material": mat,
            "mat_name": (g.j("materials")[mat].get("name", f"mat{mat}") if mat is not None else "none"),
            "P": P, "UV": apply_tex_transform(pr["attrs"][uvk].astype(np.float64), kt), "tris": pr["tris"].astype(np.int64),
            "skinned": pr["mesh"] in skinned,
            "has_normal": mat is not None and "normal" in g.material_textures(mat)})
    out = list(atlases.values())
    if args.atlas is not None:
        sel = args.atlas
        out = [a for k, a in enumerate(out) if sel == str(k) or sel.lower() in a.label.lower()]
        if not out:
            raise LensError(f"no atlas matches --atlas {sel!r}")
    if not out:
        raise LensError("no triangle primitives with UVs found")
    return out


# ---------------------------------------------------------------- geometry

def islands_of(P, UV, tris):
    """Island id per triangle: triangles sharing a vertex with the same position AND UV (welded) connect.
    Returns (tri_island, n_islands, welded vertex id per vertex)."""
    from scipy.sparse import coo_matrix
    from scipy.sparse.csgraph import connected_components
    diag = float(np.linalg.norm(np.ptp(P, 0))) or 1.0
    qp = np.round(P / (diag * 1e-5)).astype(np.int64)
    qu = np.round(UV / 1e-5).astype(np.int64)
    _, vid = np.unique(np.concatenate([qp, qu], 1), axis=0, return_inverse=True)
    vid = vid.reshape(-1)
    T, V = len(tris), int(vid.max()) + 1
    rows = np.repeat(np.arange(T), 3)
    cols = T + vid[tris].reshape(-1)
    A = coo_matrix((np.ones(len(rows), np.int8), (rows, cols)), shape=(T + V, T + V))
    _, lab = connected_components(A, directed=False)
    _, isl = np.unique(lab[:T], return_inverse=True)
    return isl.reshape(-1), int(isl.max()) + 1 if T else 0, vid


def tri_metrics(P3, UVp):
    """P3 (T,3,3) world, UVp (T,3,2) atlas px. Returns signed UV area px, 3D area, anisotropy s1/s2 (nan if degenerate)."""
    d1, d2 = UVp[:, 1] - UVp[:, 0], UVp[:, 2] - UVp[:, 0]
    suv = 0.5 * (d1[:, 0] * d2[:, 1] - d1[:, 1] * d2[:, 0])
    e1, e2 = P3[:, 1] - P3[:, 0], P3[:, 2] - P3[:, 0]
    n = np.cross(e1, e2)
    a3 = 0.5 * np.linalg.norm(n, axis=1)
    L1 = np.linalg.norm(e1, axis=1)
    ok = (a3 > 1e-12) & (L1 > 1e-12) & (np.abs(suv) > 1e-9)
    L1s = np.where(ok, L1, 1.0)
    xh = e1 / L1s[:, None]
    b = np.einsum("ij,ij->i", e2, xh)
    c = np.where(ok, 2 * a3 / L1s, 1.0)
    j00, j10 = d1[:, 0] / L1s, d1[:, 1] / L1s
    j01 = (d2[:, 0] - d1[:, 0] * b / L1s) / c
    j11 = (d2[:, 1] - d1[:, 1] * b / L1s) / c
    E = j00 ** 2 + j01 ** 2 + j10 ** 2 + j11 ** 2
    det = np.abs(j00 * j11 - j01 * j10)
    disc = np.sqrt(np.maximum(E * E - 4 * det * det, 0))
    s1 = np.sqrt((E + disc) / 2)
    s2 = np.where(s1 > 0, det / np.maximum(s1, 1e-30), 0)
    # capped at 50 so one sliver triangle cannot dominate an island's area-weighted mean
    aniso = np.where(ok & (s2 > 0), np.minimum(s1 / np.maximum(s2, 1e-30), 50.0), np.nan)
    return suv, a3, aniso


def _wrap_coords(x, n, mode):
    if mode == "repeat":
        return np.mod(x, n)
    if mode == "mirror":
        m = np.mod(x, 2 * n)
        return np.where(m < n, m, 2 * n - 1 - m)
    return x


def rasterize(T2, W, H, wrap, chunk=1 << 22):
    """Sample texel centers inside each triangle (T,3,2 px). Returns pix (int64 y*W+x), tri (int64),
    strict (bool: center more than 1e-3 px inside every edge, so islands that only touch do not count)."""
    T = len(T2)
    A, B, C = T2[:, 0], T2[:, 1], T2[:, 2]
    area2 = (B[:, 0] - A[:, 0]) * (C[:, 1] - A[:, 1]) - (B[:, 1] - A[:, 1]) * (C[:, 0] - A[:, 0])
    sgn = np.sign(area2)
    O = np.stack([A, B, C], 1)                       # edge k from O[k] to O[(k+1)%3]
    D = np.stack([B - A, C - B, A - C], 1)
    inv = sgn[:, None] / np.maximum(np.linalg.norm(D, axis=2), 1e-30)
    mn, mx = T2.min(1), T2.max(1)
    ix0, ix1 = np.ceil(mn[:, 0] - 0.5).astype(np.int64), np.floor(mx[:, 0] - 0.5).astype(np.int64)
    iy0, iy1 = np.ceil(mn[:, 1] - 0.5).astype(np.int64), np.floor(mx[:, 1] - 0.5).astype(np.int64)
    for (lo, hi, n, mode) in ((ix0, ix1, W, wrap[0]), (iy0, iy1, H, wrap[1])):
        if mode == "clamp":
            np.maximum(lo, 0, out=lo); np.minimum(hi, n - 1, out=hi)
        else:
            np.maximum(lo, -4 * n, out=lo); np.minimum(hi, 5 * n - 1, out=hi)
    nx = np.maximum(ix1 - ix0 + 1, 0)
    ny = np.maximum(iy1 - iy0 + 1, 0)
    cnt = np.where(np.abs(area2) > 1e-12, nx * ny, 0)
    cs = np.cumsum(cnt)
    out_p, out_t, out_s = [], [], []
    s = 0
    while s < T:
        base = cs[s - 1] if s else 0
        e = max(int(np.searchsorted(cs, base + chunk, "right")), s + 1)
        ids = np.arange(s, e)
        c = cnt[s:e]
        tot = int(c.sum())
        s = e
        if tot == 0:
            continue
        t = np.repeat(ids, c)
        off = np.arange(tot, dtype=np.int64) - np.repeat(cs[ids] - c - base, c)
        nxt = nx[t]
        x = ix0[t] + off % nxt
        y = iy0[t] + off // nxt
        px, py = x + 0.5, y + 0.5
        dmin = None
        for k in range(3):
            d = (D[t, k, 0] * (py - O[t, k, 1]) - D[t, k, 1] * (px - O[t, k, 0])) * inv[t, k]
            dmin = d if dmin is None else np.minimum(dmin, d)
        keep = dmin >= -1e-9
        x, y, t, dmin = x[keep], y[keep], t[keep], dmin[keep]
        x = _wrap_coords(x, W, wrap[0])
        y = _wrap_coords(y, H, wrap[1])
        out_p.append(y * W + x); out_t.append(t); out_s.append(dmin > 1e-3)
    if not out_p:
        z = np.zeros(0, np.int64)
        return z, z, np.zeros(0, bool)
    return np.concatenate(out_p), np.concatenate(out_t), np.concatenate(out_s)


def _group_boxes(keys, xs, ys):
    """Group by integer key: returns uniq keys, counts, [x0,y0,x1,y1] boxes (x1,y1 exclusive)."""
    o = np.argsort(keys, kind="stable")
    k, x, y = keys[o], xs[o], ys[o]
    start = np.flatnonzero(np.r_[True, k[1:] != k[:-1]])
    cnt = np.diff(np.r_[start, len(k)])
    box = np.stack([np.minimum.reduceat(x, start), np.minimum.reduceat(y, start),
                    np.maximum.reduceat(x, start) + 1, np.maximum.reduceat(y, start) + 1], 1)
    return k[start], cnt, box


def _uvbox(uvp):
    return [int(np.floor(uvp[:, 0].min())), int(np.floor(uvp[:, 1].min())),
            int(np.ceil(uvp[:, 0].max())), int(np.ceil(uvp[:, 1].max()))]


# ---------------------------------------------------------------- per-atlas analysis

def build(at: Atlas):
    """Concatenate prims into atlas-level triangle arrays and per-island tables."""
    W, H = at.W, at.H
    P3s, UVs, tprim, tloc, tisl, edges = [], [], [], [], [], []
    isl_prim, isl_local, dups = [], [], []
    ni = 0
    for k, pr in enumerate(at.prims):
        tris = pr["tris"]
        isl, n, vid = islands_of(pr["P"], pr["UV"], tris)
        ks = np.sort(vid[tris], 1)
        _, first_i = np.unique(ks, axis=0, return_index=True)
        dk = np.ones(len(tris), bool); dk[first_i] = False
        dups.append(dk)
        P3s.append(pr["P"][tris]); UVs.append(pr["UV"][tris] * [W, H])
        tprim.append(np.full(len(tris), k)); tloc.append(np.arange(len(tris))); tisl.append(isl + ni)
        isl_prim += [k] * n; isl_local += list(range(n))
        # island boundary edges (edge used once by its island) for drawing
        ev = vid[tris][:, [0, 1, 1, 2, 2, 0]].reshape(-1, 2)
        eu = (pr["UV"][tris] * [W, H])[:, [0, 1, 1, 2, 2, 0]].reshape(-1, 2, 2)
        ek = np.minimum(ev[:, 0], ev[:, 1]) * (int(vid.max()) + 1) + np.maximum(ev[:, 0], ev[:, 1])
        _, inv_, c = np.unique(ek, return_inverse=True, return_counts=True)
        edges.append((k, eu[c[inv_.reshape(-1)] == 1]))
        pr["n_islands"] = n
        ni += n
    at.P3 = np.concatenate(P3s); at.UVp = np.concatenate(UVs)
    at.tprim = np.concatenate(tprim); at.tloc = np.concatenate(tloc); at.tisl = np.concatenate(tisl)
    at.isl_prim = np.array(isl_prim, np.int64); at.isl_local = np.array(isl_local, np.int64)
    at.isl_mesh = np.array([at.prims[k]["mesh"] for k in isl_prim], np.int64)
    at.NI = ni
    at.dup = np.concatenate(dups)
    at.edges = edges
    at.suv, at.a3, at.aniso = tri_metrics(at.P3, at.UVp)


def iname(at, i):
    return f"{at.prims[at.isl_prim[i]]['label']} island {at.isl_local[i]}"


def analyze(at: Atlas, args, rep: Report):
    W, H, NI = at.W, at.H, at.NI
    L = at.label
    d = {"label": L, "res": [W, H], "wrap": at.wrap, "meshes": [p["label"] for p in at.prims], "islands": NI,
         "tris": int(len(at.tisl))}
    ti, suv, a3 = at.tisl, at.suv, at.a3
    auv = np.abs(suv)
    # ----- island tables
    i_auv = np.bincount(ti, auv, NI)
    i_a3 = np.bincount(ti, a3, NI)
    i_signed = np.bincount(ti, suv, NI)
    # glTF: v points down. Front faces are CCW in 3D; an unflipped mapping is CCW in (u, 1-v),
    # i.e. negative signed area in (u, v) px. Positive = flipped.
    flipped = suv > 1e-9
    i_flip = np.bincount(ti, np.where(flipped, auv, 0), NI) / np.maximum(i_auv, 1e-30)
    i_tris = np.bincount(ti, minlength=NI)
    pr_auv = np.bincount(at.tprim, auv, len(at.prims))
    pr_a3 = np.bincount(at.tprim, a3, len(at.prims))
    ratio = (i_auv / np.maximum(pr_auv[at.isl_prim], 1e-30)) / np.maximum(i_a3 / np.maximum(pr_a3[at.isl_prim], 1e-30), 1e-30)
    ok = ~np.isnan(at.aniso)
    w = np.where(ok, a3, 0)
    i_aniso = np.bincount(ti, np.where(ok, at.aniso, 0) * w, NI) / np.maximum(np.bincount(ti, w, NI), 1e-30)
    bmin = np.full((NI, 2), np.inf); bmax = np.full((NI, 2), -np.inf)
    flat_uv = at.UVp.reshape(-1, 2); flat_i = np.repeat(ti, 3)
    for ax in range(2):
        np.minimum.at(bmin[:, ax], flat_i, flat_uv[:, ax]); np.maximum.at(bmax[:, ax], flat_i, flat_uv[:, ax])
    ibox = np.c_[np.floor(bmin), np.ceil(bmax)].astype(np.int64)
    share = i_auv / max(float(auv.sum()), 1e-30)

    # ----- rasterize
    pix, tri, strict = rasterize(at.UVp, W, H, at.wrap)
    isl = ti[tri]
    NT = len(ti)
    key = pix * NT + tri
    key.sort()
    first = np.r_[True, (key[1:] // NT) != (key[:-1] // NT)]
    owner_tri = np.full(W * H, -1, np.int64)
    owner_tri[key[first] // NT] = key[first] % NT
    at.owner_tri = owner_tri
    covered = owner_tri >= 0
    isl_buf = np.where(covered, ti[np.maximum(owner_tri, 0)], -1).reshape(H, W)
    # distinct islands per texel (strict interior samples)
    st_ = strict & ~at.dup[tri]          # duplicate faces are reported once, not as folds/stacks
    k2, k2inv = np.unique(pix[st_] * NI + isl[st_], return_inverse=True)
    k2inv = k2inv.reshape(-1)
    fl_s = flipped[tri[st_]]
    k2f = np.bincount(k2inv, fl_s, len(k2))          # flipped layers per (texel, island)
    k2u = np.bincount(k2inv, ~fl_s, len(k2))         # unflipped layers
    kp, ki = k2 // NI, k2 % NI
    i_tex = np.bincount(ki, minlength=NI)
    new = np.r_[True, kp[1:] != kp[:-1]] if len(kp) else np.zeros(0, bool)
    grp = np.cumsum(new) - 1
    gcnt = np.bincount(grp) if len(grp) else np.zeros(0, np.int64)
    multi = (gcnt[grp] >= 2) & ~new if len(grp) else new
    fi = ki[new][grp]
    pa, pb, pp = fi[multi], ki[multi], kp[multi]
    ov_pix = kp[new][gcnt >= 2]
    kmesh = at.isl_mesh[ki] if len(ki) else ki
    starts = np.flatnonzero(new)
    cross_pix = np.zeros(0, np.int64)
    if len(starts):
        mmin = np.minimum.reduceat(kmesh, starts); mmax = np.maximum.reduceat(kmesh, starts)
        cross_pix = kp[new][mmax != mmin]
    ovmask = np.zeros(W * H, bool); ovmask[ov_pix] = True
    xmask = np.zeros(W * H, bool); xmask[cross_pix] = True
    at.ovmask, at.xmask, at.covered = ovmask.reshape(H, W), xmask.reshape(H, W), covered.reshape(H, W)

    ff = lambda sev, where, what, metric=None, box=None, **ex: rep.add(sev, f"{L} {where}", what, metric, box, atlas=L, **ex)  # noqa: E731

    # ----- overlaps between islands
    ov_rows = []
    if len(pa):
        uk, uc, ub = _group_boxes(pa * NI + pb, pp % W, pp // W)
        a_, b_ = uk // NI, uk % NI
        order = np.argsort(-uc, kind="stable")
        cross_n = same_n = 0
        for j in order:
            a, b, n, box = int(a_[j]), int(b_[j]), int(uc[j]), [int(v) for v in ub[j]]
            same = at.isl_mesh[a] == at.isl_mesh[b]
            mirrored = bool(np.sign(i_signed[a]) != np.sign(i_signed[b]))
            partial = n < 0.6 * max(min(i_tex[a], i_tex[b]), 1)
            row = {"a": iname(at, a), "b": iname(at, b), "texels": n, "box": box, "same_mesh": bool(same),
                   "mirrored": mirrored, "partial": bool(partial)}
            ov_rows.append(row)
            if not same:
                cross_n += 1
                if cross_n <= CAP:
                    ff("error", f"{iname(at, a)} x {iname(at, b)}",
                       f"{n} texels shared by two meshes: painting one paints the other; move one island", n, box)
            else:
                same_n += 1
                if same_n <= CAP:
                    kind = "mirrored" if mirrored else "same-orientation"
                    if partial:
                        ff("warn", f"{iname(at, a)} x {iname(at, b)}",
                           f"partial {kind} overlap inside one mesh ({n} texels, likely accidental)", n, box)
                    else:
                        ff("info", f"{iname(at, a)} x {iname(at, b)}",
                           f"stacked {kind} islands share {n} texels (intentional reuse; one paint shows twice)", n, box)
        if cross_n > CAP:
            ff("error", "cross-mesh", f"{cross_n - CAP} more shared-texel island pairs in report.json")
        if same_n > CAP:
            ff("info", "stacked", f"{same_n - CAP} more same-mesh stacked pairs in report.json")
    d["overlaps"] = ov_rows[:500]

    # ----- folds (an island overlapping itself)
    # same orientation twice = a real fold; opposite orientations = mirrored halves (front/back or left/right)
    # welded into one island at their shared seam, which is deliberate texture reuse.
    for kind, m_ in (("fold", (k2f >= 2) | (k2u >= 2)), ("mirror", (k2f >= 1) & (k2u >= 1) & (k2f < 2) & (k2u < 2))):
        if not m_.any():
            continue
        uk, uc, ub = _group_boxes(ki[m_], kp[m_] % W, kp[m_] // W)
        o = np.argsort(-uc, kind="stable")
        sev = "warn" if kind == "fold" else "info"
        for n_, j in enumerate(o):
            if n_ >= CAP:
                ff(sev, f"{kind}s", f"{len(o) - CAP} more islands of this kind in report.json"); break
            what = (f"island folds over itself on {int(uc[j])} texels (same-facing triangles stacked); unfold or split it"
                    if kind == "fold" else
                    f"mirrored halves of one island share {int(uc[j])} texels (deliberate reuse; one paint shows on both sides)")
            ff(sev, iname(at, int(uk[j])), what, int(uc[j]), [int(v) for v in ub[j]])
        d[kind + "s"] = [{"island": iname(at, int(a)), "texels": int(c), "box": [int(v) for v in b]} for a, c, b in zip(uk, uc, ub)][:500]
    for k, pr in enumerate(at.prims):
        nd = int((at.dup & (at.tprim == k)).sum())
        if nd:
            z = np.flatnonzero(at.dup & (at.tprim == k))
            ff("info", pr["label"], f"{nd} duplicate triangles (same 3 vertices, e.g. back-face copies); excluded from stack checks",
               nd, _uvbox(at.UVp[z].reshape(-1, 2)), tris=at.tloc[z][:50].tolist())

    # ----- flipped islands
    flips = np.flatnonzero(i_flip > 0.9)
    whole = [k for k, pr in enumerate(at.prims) if (at.isl_prim[flips] == k).sum() == pr["n_islands"] and pr["n_islands"] > 0]
    for k in whole:
        ff("warn", at.prims[k]["label"], "every island is flipped vs 3D winding: mesh or UV V axis mirrored on export (normal maps invert)")
    fl = [i for i in flips if at.isl_prim[i] not in whole]
    fl.sort(key=lambda i: -i_auv[i])
    for n_, i in enumerate(fl):
        if n_ >= CAP:
            ff("info", "flipped", f"{len(fl) - CAP} more flipped islands in report.json"); break
        nm_ = at.prims[at.isl_prim[i]]["has_normal"]
        ff("warn" if nm_ else "info", iname(at, i), f"flipped UV island (mirrored vs 3D facing; text reads backwards{', normal map inverts' if nm_ else ''}), {int(i_tris[i])} tris",
           round(float(share[i]) * 100, 2), ibox[i].tolist())
    d["flipped_islands"] = [iname(at, i) for i in flips][:500]

    # ----- zero-area UV triangles
    zero = (auv < 1e-4) & (a3 > 1e-12)
    for k, pr in enumerate(at.prims):
        z = np.flatnonzero(zero & (at.tprim == k))
        if len(z):
            ff("warn", pr["label"], f"{len(z)} triangles have zero UV area (sample one line of texels; smear)",
               len(z), _uvbox(at.UVp[z].reshape(-1, 2)), tris=at.tloc[z][:50].tolist())

    # ----- UVs outside 0..1
    oob = (bmin[:, 0] < -1e-3) | (bmin[:, 1] < -1e-3) | (bmax[:, 0] > W + 1e-3) | (bmax[:, 1] > H + 1e-3)
    oi = sorted(np.flatnonzero(oob), key=lambda i: -i_auv[i])
    tiles = all(m != "clamp" for m in at.wrap)
    for n_, i in enumerate(oi):
        if n_ >= CAP:
            ff("info" if tiles else "warn", "out-of-range", f"{len(oi) - CAP} more islands outside 0..1 in report.json"); break
        u0, v0 = bmin[i] / [W, H]; u1, v1 = bmax[i] / [W, H]
        rng = f"u {u0:.2f}..{u1:.2f} v {v0:.2f}..{v1:.2f}"
        if tiles:
            ff("info", iname(at, i), f"UVs outside 0..1 ({rng}); sampler wraps {'/'.join(at.wrap)} so this tiles, likely intentional",
               box=ibox[i].tolist())
        else:
            ff("warn", iname(at, i), f"UVs outside 0..1 ({rng}) with clamped sampler: samples smear the atlas edge",
               box=ibox[i].tolist())
    d["out_of_range"] = [iname(at, i) for i in oi][:500]

    # ----- distortion
    big = share >= 0.002
    worst = np.maximum(i_aniso, np.maximum(ratio, 1 / np.maximum(ratio, 1e-9)))
    bad = np.flatnonzero(big & ((i_aniso > 2) | (ratio > 2) | (ratio < 0.5)) & (i_a3 > 0))
    bad = bad[np.argsort(-worst[bad], kind="stable")]
    for n_, i in enumerate(bad):
        if n_ >= CAP:
            ff("warn", "distortion", f"{len(bad) - CAP} more distorted islands in report.json"); break
        parts = []
        if i_aniso[i] > 2:
            parts.append(f"stretched {i_aniso[i]:.1f}:1" + (" (sliver triangles)" if i_aniso[i] > 20 else ""))
        if ratio[i] > 2 or ratio[i] < 0.5:
            parts.append(f"{ratio[i]:.2f}x the mesh's texel area per 3D area ({'over' if ratio[i] > 1 else 'under'}-scaled)")
        ff("warn", iname(at, i), "; ".join(parts), round(float(worst[i]), 2), ibox[i].tolist())
    d["island_table"] = [{"island": iname(at, i), "tris": int(i_tris[i]), "share_pct": round(float(share[i]) * 100, 3),
                          "box": ibox[i].tolist(), "stretch": round(float(i_aniso[i]), 3), "area_ratio": round(float(ratio[i]), 3),
                          "flipped_frac": round(float(i_flip[i]), 3), "texels": int(i_tex[i])} for i in range(min(NI, 2000))]

    # ----- density per mesh
    dens = {}
    for k, pr in enumerate(at.prims):
        if pr_a3[k] > 0:
            dens[pr["label"]] = float(np.sqrt(pr_auv[k] / pr_a3[k]))
    d["density_px_per_unit"] = {k: round(v, 3) for k, v in dens.items()}

    # ----- coverage / waste
    tot = W * H
    cov_pct = covered.sum() / tot * 100
    d["covered_pct"] = round(float(cov_pct), 2)
    d["overlap_texels"] = int(ovmask.sum()); d["cross_mesh_texels"] = int(xmask.sum())
    if at.img is not None:
        import cv2
        painted = at.img[..., 3] > 0
        waste = painted & ~at.covered
        d["painted_pct"] = round(float(painted.mean() * 100), 2)
        d["wasted_pct_of_painted"] = round(float(waste.sum() / max(painted.sum(), 1) * 100), 2)
        r = max(int(np.ceil(args.pad)), 1)
        near = cv2.dilate(at.covered.astype(np.uint8), cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (2 * r + 1, 2 * r + 1))) > 0
        far = (waste & ~near).astype(np.uint8)
        # regions = connected unused painted texels, cut on a 4x4 grid so a ring or sprawl gets tight boxes
        n, lab = cv2.connectedComponents(far, connectivity=8)
        yy, xx = np.nonzero(lab)
        comps = []
        if len(yy):
            cell = (yy * 4 // H) * 4 + xx * 4 // W
            uk, uc, ub = _group_boxes(lab[yy, xx].astype(np.int64) * 16 + cell, xx, yy)
            keep = uc >= max(16, tot // 20000)
            o = np.argsort(-uc[keep], kind="stable")
            comps = [(int(c), [int(v) for v in b]) for c, b in zip(uc[keep][o], ub[keep][o])]
        for c, b in comps[:3]:
            ff("info", "unused paint", f"{c} painted texels (alpha>0) no triangle samples; free space or a missing mesh", c, b)
        d["wasted_regions"] = [b + [c] for c, b in comps[:200]]

    # ----- padding (texels of different islands within --pad px)
    pad = float(args.pad)
    R = int(np.floor(pad))
    ov_pairs = {(r_["a"], r_["b"]) for r_ in ov_rows}
    hits_k, hits_x, hits_y, hits_d = [], [], [], []
    for dy in range(0, R + 1):
        for dx in range(-R, R + 1):
            if (dy == 0 and dx <= 0) or dx * dx + dy * dy > pad * pad:
                continue
            a = isl_buf[0:H - dy, max(0, -dx):W - max(0, dx)]
            b = isl_buf[dy:H, max(0, dx):W - max(0, -dx)]
            m = (a >= 0) & (b >= 0) & (a != b)
            if not m.any():
                continue
            yy, xx = np.nonzero(m)
            av, bv = a[m], b[m]
            lo, hi = np.minimum(av, bv), np.maximum(av, bv)
            hits_k.append(lo * NI + hi)
            # box spans both texels of the close pair
            hits_x.append(np.r_[xx + max(0, -dx), xx + max(0, -dx) + dx]); hits_y.append(np.r_[yy, yy + dy])
            hits_k.append(lo * NI + hi)
            hits_d.append(np.full(2 * len(lo), np.hypot(dx, dy)))
    pad_rows = []
    if hits_k:
        hk = np.concatenate(hits_k); hx = np.concatenate(hits_x); hy = np.concatenate(hits_y); hd = np.concatenate(hits_d)
        uk, uc, ub = _group_boxes(hk, hx, hy)
        o = np.argsort(hk, kind="stable")
        st = np.flatnonzero(np.r_[True, hk[o][1:] != hk[o][:-1]])
        dmin = np.minimum.reduceat(hd[o], st)
        for j in np.lexsort((-uc, dmin)):
            a, b = int(uk[j] // NI), int(uk[j] % NI)
            if (iname(at, a), iname(at, b)) in ov_pairs or (iname(at, b), iname(at, a)) in ov_pairs:
                continue
            pad_rows.append({"a": iname(at, a), "b": iname(at, b), "gap_px": round(float(dmin[j]) - 1, 2),
                             "box": [int(v) for v in ub[j]], "cross_mesh": bool(at.isl_mesh[a] != at.isl_mesh[b])})
        for n_, r_ in enumerate(pad_rows):
            if n_ >= CAP:
                ff("warn", "padding", f"{len(pad_rows) - CAP} more island pairs under {pad:g}px apart in report.json"); break
            ff("warn", f"{r_['a']} x {r_['b']}",
               f"islands {r_['gap_px']:g}px apart (< {pad:g}px pad): mips bleed {'across meshes' if r_['cross_mesh'] else 'between islands'}",
               box=r_["box"])
    d["padding"] = pad_rows[:500]
    d["pad_pairs"] = len(pad_rows)
    return d


# ---------------------------------------------------------------- images

def _overview(at: Atlas, rep: Report, numbered, name):
    import cv2
    W, H = at.W, at.H
    s = 1024 / max(W, H)
    OW, OH = max(1, round(W * s)), max(1, round(H * s))
    ys = np.minimum((np.arange(OH) / s).astype(np.int64), H - 1)
    xs = np.minimum((np.arange(OW) / s).astype(np.int64), W - 1)
    if at.img is not None:
        im = at.img[ys][:, xs].astype(np.float32)
        a = im[..., 3:4] / 255
        base = (im[..., :3] * a + 40 * (1 - a)) * 0.35
    else:
        base = np.full((OH, OW, 3), 20, np.float32)
    ov = at.ovmask[ys][:, xs]; xm = at.xmask[ys][:, xs]
    base[ov & ~xm] = base[ov & ~xm] * 0.4 + np.array([255, 130, 0]) * 0.6
    base[xm] = base[xm] * 0.25 + np.array([255, 0, 0]) * 0.75
    img = np.ascontiguousarray(base.clip(0, 255).astype(np.uint8))
    for k, eu in at.edges:
        if not len(eu):
            continue
        col = tuple(int(c) for c in PALETTE[at.prims[k]["mesh"] % len(PALETTE)])
        pts = np.round(eu * s * 16).astype(np.int32)
        cv2.polylines(img, list(pts), False, col, 1, cv2.LINE_AA, 4)
    for num, box in numbered:
        x0, y0, x1, y1 = [int(round(v * s)) for v in box]
        x0, y0 = min(max(x0, 0), OW - 1), min(max(y0, 0), OH - 1)
        x1, y1 = min(max(x1, x0 + 1), OW - 1), min(max(y1, y0 + 1), OH - 1)
        cv2.rectangle(img, (x0 - 1, y0 - 1), (x1 + 1, y1 + 1), (255, 255, 0), 1)
        ty = y0 - 3 if y0 > 14 else min(y1 + 13, OH - 2)
        cv2.putText(img, str(num), (x0, ty), cv2.FONT_HERSHEY_SIMPLEX, 0.45, (0, 0, 0), 3, cv2.LINE_AA)
        cv2.putText(img, str(num), (x0, ty), cv2.FONT_HERSHEY_SIMPLEX, 0.45, (255, 255, 0), 1, cv2.LINE_AA)
    from PIL import Image
    Image.fromarray(img).save(rep.path(name))


def _owner_png(at: Atlas, rep: Report, name):
    from PIL import Image
    W, H = at.W, at.H
    pm = np.array([p["mesh"] for p in at.prims])
    o = at.owner_tri.reshape(H, W)
    out = np.zeros((H, W, 3), np.uint8)
    cov = o >= 0
    out[cov] = PALETTE[pm[at.tprim[o[cov]]] % len(PALETTE)]
    out[at.xmask] = (255, 0, 0)
    im = Image.fromarray(out)
    if max(W, H) > 1024:
        im = im.resize((round(W * 1024 / max(W, H)), round(H * 1024 / max(W, H))), Image.NEAREST)
    im.save(rep.path(name))
    return {at.prims[k]["label"]: PALETTE[pm[k] % len(PALETTE)].tolist() for k in range(len(at.prims))}


# ---------------------------------------------------------------- probe

def probe(at: Atlas, X: float, Y: float, rep: Report):
    W, H = at.W, at.H
    T2 = at.UVp
    px, py = X + 0.5, Y + 0.5
    shifts = [(0, 0)]
    if any(m != "clamp" for m in at.wrap):
        kx0, kx1 = int(np.floor(T2[..., 0].min() / W)), int(np.floor(T2[..., 0].max() / W))
        ky0, ky1 = int(np.floor(T2[..., 1].min() / H)), int(np.floor(T2[..., 1].max() / H))
        shifts = [(i, j) for i in range(max(kx0, -4), min(kx1, 4) + 1) for j in range(max(ky0, -4), min(ky1, 4) + 1)]
    A, B, C = T2[:, 0], T2[:, 1], T2[:, 2]
    area2 = (B[:, 0] - A[:, 0]) * (C[:, 1] - A[:, 1]) - (B[:, 1] - A[:, 1]) * (C[:, 0] - A[:, 0])
    good = np.abs(area2) > 1e-12
    hits = []
    for sx, sy in shifts:
        qx, qy = px + sx * W, py + sy * H
        if at.wrap[0] == "mirror" and sx % 2:
            qx = (sx + 1) * W - (X + 0.5)
        if at.wrap[1] == "mirror" and sy % 2:
            qy = (sy + 1) * H - (Y + 0.5)
        sa = np.where(good, area2, 1)
        wa = ((B[:, 0] - qx) * (C[:, 1] - qy) - (B[:, 1] - qy) * (C[:, 0] - qx)) / sa
        wb = ((C[:, 0] - qx) * (A[:, 1] - qy) - (C[:, 1] - qy) * (A[:, 0] - qx)) / sa
        wc = 1 - wa - wb
        inside = good & (wa >= -1e-9) & (wb >= -1e-9) & (wc >= -1e-9)
        for t in np.flatnonzero(inside):
            hits.append((int(t), np.array([wa[t], wb[t], wc[t]]), (sx, sy)))
    where = f"{at.label}:{int(X)},{int(Y)}"
    if at.img is not None and 0 <= X < W and 0 <= Y < H:
        rep.fact("rgba", ",".join(str(int(v)) for v in at.img[int(Y), int(X)]))
    rows = []
    for t, bc, sh in hits:
        pr = at.prims[at.tprim[t]]
        pos = bc @ at.P3[t]
        uv = (bc @ at.UVp[t]) / [W, H]
        isl = int(at.tisl[t])
        tile = "" if sh == (0, 0) else f" via tile {sh[0]},{sh[1]}"
        sp = "mesh-space bind pose" if pr["skinned"] else "world"
        rep.add("info", where, f"{pr['label']} material {pr['mat_name']} tri {int(at.tloc[t])} island {int(at.isl_local[isl])}"
                f"{tile}: pos=({pos[0]:.4g},{pos[1]:.4g},{pos[2]:.4g}) {sp}, uv=({uv[0]:.4f},{uv[1]:.4f})", box=[int(X), int(Y), int(X) + 1, int(Y) + 1])
        rows.append({"mesh": pr["label"], "material": pr["mat_name"], "tri": int(at.tloc[t]), "island": int(at.isl_local[isl]),
                     "pos": pos.tolist(), "uv": uv.tolist(), "bary": bc.tolist(), "tile": sh})
    if len({at.prims[at.tprim[t]]["mesh"] for t, _, _ in hits}) > 1:
        rep.add("error", where, "texel sampled by more than one mesh: painting it changes all of them")
    if not hits:
        c = T2.mean(1)
        dd = np.hypot(c[:, 0] - px, c[:, 1] - py)
        t = int(np.argmin(dd))
        rep.add("info", where, f"no triangle samples this texel; nearest is {at.prims[at.tprim[t]]['label']} tri {int(at.tloc[t])} "
                f"island {int(at.isl_local[at.tisl[t]])}, centroid {dd[t]:.1f}px away")
    rep.fact("owners", len(hits))
    return rows


# ---------------------------------------------------------------- run

def run(args, rep: Report):
    f = need_file(args.file, (".glb", ".gltf"))
    g = load_mesh_any(f)
    ats = load_atlases(g, args, rep)
    for at in ats:
        build(at)
    if args.probe:
        try:
            X, Y = (float(v) for v in args.probe.split(","))
        except ValueError:
            raise LensError("--probe wants X,Y atlas pixels, e.g. --probe 120,48") from None
        rep.fact("probe", f"{int(X)},{int(Y)}")
        rep.data["probe"] = {at.label: probe(at, X, Y, rep) for at in ats}
        return
    datas = [analyze(at, args, rep) for at in ats]
    # texel density spread across meshes (all atlases)
    dens = {}
    for d in datas:
        for k, v in d["density_px_per_unit"].items():
            dens[f"{d['label']} {k}"] = v
    spread = None
    if len(dens) >= 2:
        lo, hi = min(dens, key=dens.get), max(dens, key=dens.get)
        spread = dens[hi] / max(dens[lo], 1e-30)
        if spread >= 2:
            rep.add("warn", f"{hi} vs {lo}", f"texel density {dens[hi]:.3g} vs {dens[lo]:.3g} px/unit: {spread:.1f}x mismatch, "
                    "details look sharper on one mesh than the other", round(spread, 2))
    rep.fact("atlases", len(ats))
    rep.fact("meshes", sum(len(a.prims) for a in ats))
    rep.fact("tris", sum(d["tris"] for d in datas))
    rep.fact("islands", sum(d["islands"] for d in datas))
    rep.fact("covered%", ",".join(f"{d['covered_pct']:g}" for d in datas))
    rep.fact("shared_texels", sum(d["cross_mesh_texels"] for d in datas))
    rep.fact("stacked_texels", sum(d["overlap_texels"] - d["cross_mesh_texels"] for d in datas))
    if any("wasted_pct_of_painted" in d for d in datas):
        rep.fact("unused_paint%", ",".join(f"{d.get('wasted_pct_of_painted', 0):g}" for d in datas))
    if spread is not None:
        rep.fact("density_spread", f"{spread:.2f}x")
    rep.fact("px/unit", ",".join(f"{v:.3g}" for v in dens.values()) if len(dens) <= 4 else f"{min(dens.values()):.3g}..{max(dens.values()):.3g}")
    rep.data["atlases"] = datas
    rep.data["density_px_per_unit"] = dens
    # number boxed findings by their printed order, then draw them
    numbered: dict[str, list] = {a.label: [] for a in ats}
    for n, fnd in enumerate(rep.sorted_findings(), 1):
        if fnd.box is not None:
            fnd.where = f"#{n} {fnd.where}"
            lab = fnd.extra.get("atlas")
            if lab in numbered and (n <= rep.budget or fnd.sev != "info"):
                numbered[lab].append((n, fnd.box))
    if rep.out_dir is not None:
        legend = {}
        for at in ats:
            sfx = "" if len(ats) == 1 else "_" + "".join(c if c.isalnum() else "_" for c in at.label)
            _overview(at, rep, numbered[at.label], f"overview{sfx}.png")
            legend[at.label] = _owner_png(at, rep, f"owner{sfx}.png")
        rep.data["owner_colors"] = legend
        rep.data["legend"] = "overview: texture dimmed, island outlines colored per mesh, red = texels shared by meshes, orange = stacked inside one mesh, yellow numbered boxes = finding #n"
