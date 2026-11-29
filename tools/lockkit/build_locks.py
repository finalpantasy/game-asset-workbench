"""Sweep solid hair locks along the centerlines `gaw locks` measured on stock card hair.

Run headless: run_blender.ps1 build_locks.py LOCKS.json OUT_DIR
Writes OUT_DIR/locks-hd.glb (one unskinned mesh in glTF model space), OUT_DIR/locks-hd.blend
and OUT_DIR/build.json (parameters and counts). Tune by changing the numbers below and
rerunning; nothing is hand-edited.
"""
import json
import math
import os
import random
import sys

# The flat-card build uses the same measurements and output names, without Blender.
if __name__ == "__main__":
    cli_args = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else sys.argv[1:]
    if "--mode" in cli_args:
        sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
        from card_strips import main as build_cards
        build_cards(cli_args)
        sys.exit(0)

import bmesh
import bpy
from mathutils import Vector

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from lk_common import g2b, load_locks, load_visible, reset_collection, reset_scene, say, script_args  # noqa: E402

# ---- parameters (model units are the GLB's; Zidane's hair is 1.475 across) ----
WIDTH_SCALE = 1.0     # visible width measured on the card, times this
SPLIT_W = 0.14        # spacing between strands across the flow (strand coordinate u, model units)
OVERLAP = 1.5         # strand width / spacing (over 1 closes the gaps; blades shingle over each other)
EDGE_PAD = 0.01       # how far a strand may reach past the visible edge of the stock cutout
U_JITTER = 0.3        # random shift of each strand line, as a share of the spacing
GAP_ROWS = 2          # rows a strand may miss (alpha specks) and still continue
FOLLOW = 0.0          # a strand leaving the cutout slides into a spike this many spacings away (0 = ends).
                      # 0.75 (build-f): coverage 0.816 -> 0.857 but silhouette IoU drops ~0.05 and the side band gets busier.
MIN_LEN = 0.1         # shorter strands are dropped (short ones read as floating chips)
FILL = True           # second pass: trace cutout the u-lines missed (spike tips, slivers) as extra strands
FILL_MIN = 3          # uncovered piece must be this many cells wide to count
FILL_MIN_ROWS = 8     # and last this many rows
FILL_LEAD = 12        # rows a fill strand starts early, under the mass, so it grows out of it
FILL_PAD = 0.003      # fill strand reach past the measured piece edge
FILL_MIN_LEN = 0.1    # shorter fill strands are dropped
MIN_RINGS = 4         # every strand gets at least this many rings, however short
FILL_ROOT_TAPER = 0.6 # fill strands start this much narrower, so they grow out from under the mass
JOIN_DIST = 0.06      # a strand end joins a strand start this close ahead of it (crosses chart seams)
JOIN_COS = 0.3        # ... if their directions agree at least this much (cosine)
JOIN_ALIGN = 0.5      # weight of direction agreement against distance when picking the join
JOIN_SMOOTH = 16      # smoothing passes over a joined strand
PROBE = 0.02          # an open end is a seam if stock's visible hair continues this far past it
PROBE_TOL = 0.006     # ... within this distance (same surface, not a layer underneath)
EXTEND = 0.015        # seam ends and seam roots reach this much further, to tuck under
SEAM_TIP_FLOOR = 0.0  # a seam end narrows only to this share of its width (real tips go to a point);
                      # blades: 0, a wide seam end reads as a blunt chip
KINK_DEG = 45.0       # a strand bending more than this over HOOK_WIN each side is cut in two; 0 = off
JUMP_MAX = 0.02      # consecutive measured rows farther apart than this split a strand (layer jump); 0 = off
HOOK_DEG = 30.0      # an end curling more than this (over HOOK_WIN) is trimmed; 0 = off
HOOK_WIN = 0.02       # model units each direction is measured over
HOOK_MAX = 0.3        # never trim more than this share of a strand's rows (per end)
ROOT_TAPER = 0.35     # width lost at the root (opens the parting), 0 = none
ROOT_LEN = 0.12       # share of a strand's length the root taper covers
THICK_RATIO = 0.12    # lock thickness / its width (0.45 = round tubes; low = flat blades)
THICK_MIN = 0.004     # thinnest a lock gets (before the tip taper)
THICK_MAX = 0.018     # thickest a lock gets
VARY_THICK = 0.3      # per-strand random thickness, +/- this share
VARY_LIFT = 0.25      # per-strand random shift along the surface normal, +/- this share of thickness
ALT_LIFT = 0.7        # neighboring u-lines sit this share of thickness above / below the card, so
                      # overlapping blades shingle instead of cutting through each other (0 = off)
INWARD = 0.0         # 0 = thickness centered on the card, 1 = the lock's outer face sits on the card
SMOOTH = 20           # smoothing passes on the measured rows (one row per 0.003) before resampling
TRI_BUDGET = 40000    # triangles for the whole hair; sets the ring spacing
STEP_MIN = 0.012      # closest ring spacing allowed
SIDES = 8             # points around a cross-section
SHAPE_N = 2.0         # superellipse exponent of the cross-section: 2 = ellipse (a lens when flat)
TIP_LEN = 0.30        # share of a leaf lock's length over which it narrows to a point
TIP_POWER = 1.0       # taper curve (1 = straight, lower = fuller tip)
MIN_WIDTH = 0.004     # narrower than this closes the lock with a single tip vertex
SUBDIV = 0            # subdivision levels applied after the sweep
SEED = 7              # tip stagger and palette
ATLAS = 2048          # hair texture size (one tile per strand; paint_locks.py fills it)
TILE_W = 64           # texels around each strand
TILE_PAD = 2          # gutter texels around each tile
COLLECTION = "GEN_Locks"


def lerp(a, b, t):
    return a + (b - a) * t


def arclen(rows):
    cum = [0.0]
    for i in range(1, len(rows)):
        cum.append(cum[-1] + (rows[i][0] - rows[i - 1][0]).length)
    return cum


def resample(rows, step, upto=None):
    """rows: list of (pos, across, normal, width) -> evenly spaced along the polyline, up to `upto`."""
    cum = arclen(rows)
    total = cum[-1] if upto is None else min(upto, cum[-1])
    if total < 1e-9:
        return [], 0.0
    n = max(MIN_RINGS, int(round(total / step)) + 1)
    out, j = [], 0
    for k in range(n):
        s = total * k / (n - 1)
        while j < len(cum) - 2 and cum[j + 1] < s:
            j += 1
        seg = cum[j + 1] - cum[j]
        t = 0.0 if seg < 1e-12 else (s - cum[j]) / seg
        a, b = rows[j], rows[j + 1]
        out.append((a[0].lerp(b[0], t), a[1].lerp(b[1], t), a[2].lerp(b[2], t).normalized(), lerp(a[3], b[3], t)))
    return out, total


def smooth(rows, passes):
    pts = [r[0].copy() for r in rows]
    acr = [r[1].copy() for r in rows]
    ws = [r[3] for r in rows]
    for _ in range(passes):
        pts = [pts[0]] + [(pts[i - 1] + pts[i] * 2 + pts[i + 1]) / 4 for i in range(1, len(pts) - 1)] + [pts[-1]]
        acr = [acr[0]] + [(acr[i - 1] + acr[i] * 2 + acr[i + 1]) / 4 for i in range(1, len(acr) - 1)] + [acr[-1]]
        ws = [ws[0]] + [(ws[i - 1] + ws[i] * 2 + ws[i + 1]) / 4 for i in range(1, len(ws) - 1)] + [ws[-1]]
    return [(pts[i], acr[i], rows[i][2], ws[i]) for i in range(len(rows))]


def section(theta):
    c, s = math.cos(theta), math.sin(theta)
    e = 2.0 / SHAPE_N
    return math.copysign(abs(c) ** e, c), math.copysign(abs(s) ** e, s)


def color(i):
    h = (i * 0.618034 + SEED * 0.1) % 1.0
    k = lambda n: max(0.0, min(1.0, abs((h * 6 + n) % 6 - 3) - 1))  # noqa: E731
    return (0.25 + 0.7 * k(0), 0.25 + 0.7 * k(4), 0.25 + 0.7 * k(2), 1.0)


def along(xs, f):
    """Point at share f (0..1) of the length of polyline xs."""
    cum = arclen([(x,) for x in xs])
    s = max(0.0, min(1.0, f)) * cum[-1]
    for i in range(1, len(xs)):
        if cum[i] >= s or i == len(xs) - 1:
            seg = cum[i] - cum[i - 1]
            t = 0.0 if seg < 1e-12 else (s - cum[i - 1]) / seg
            return xs[i - 1].lerp(xs[i], max(0.0, min(1.0, t)))
    return xs[0].copy()


def strands(doc, kd=None):
    """Measured runs -> swept strands: (rows, keep_length_share, leaf, color_id).

    Strands are lines of constant strand coordinate u (they run with the flow), SPLIT_W apart,
    over every chart. Each row, a strand sits on the run that contains its u, placed on that run's
    own surface points; its half-width is SPLIT_W * OVERLAP / 2 but never reaches past the run's
    edge by more than EDGE_PAD. A strand ends where its u leaves the visible hair, so it runs root
    to tip through a split and its tip follows the stock cutout."""
    rng = random.Random(SEED)
    cell = doc["cell"]
    charts = {}
    for l in doc["locks"]:
        for r in l["rows"]:
            charts.setdefault(l["chart"], {}).setdefault(round(r["v"] / cell), []).append(r)
    def scale(r):
        """Model units per unit of u on this run (u is only roughly in model units)."""
        xs = [Vector(x) for x in r["x"]]
        return sum((xs[i] - xs[i - 1]).length for i in range(1, len(xs))) / (r["u1"] - r["u0"])

    out = []
    covered = {}  # v -> [(u_lo, u_hi)] the u-line strands cover, for the fill pass
    for ci, rows_by_v in sorted(charts.items()):
        vs = sorted(rows_by_v)
        umin = min(r["u0"] for v in vs for r in rows_by_v[v])
        umax = max(r["u1"] for v in vs for r in rows_by_v[v])
        sc = sorted(scale(r) for v in vs for r in rows_by_v[v] if r["u1"] - r["u0"] > 4 * cell)
        s_chart = sc[len(sc) // 2] if sc else 1.0
        du = SPLIT_W / s_chart
        n_lines = max(1, int(math.ceil((umax - umin) / du)))
        off = (umax - umin - (n_lines - 1) * du) / 2
        for m in range(n_lines):
            u = umin + off + m * du + (rng.random() - 0.5) * U_JITTER * du
            seg, miss, last_v = [], 0, None
            segs = []
            for v in vs:
                hit = next((r for r in rows_by_v[v] if r["u0"] - cell / 2 <= u <= r["u1"] + cell / 2), None)
                if hit is None and seg and FOLLOW > 0:
                    # Slide into the nearest spike within reach and follow it to its tip.
                    near = min(rows_by_v[v], key=lambda r: min(abs(u - r["u0"]), abs(u - r["u1"])))
                    if min(abs(u - near["u0"]), abs(u - near["u1"])) <= FOLLOW * du:
                        u = min(max(u, near["u0"]), near["u1"])
                        hit = near
                if hit is None:
                    miss += 1
                    if miss > GAP_ROWS and seg:
                        segs.append(seg)
                        seg = []
                    continue
                if last_v is not None and v - last_v > GAP_ROWS + 1 and seg:
                    segs.append(seg)
                    seg = []
                miss, last_v = 0, v
                xs = [g2b(x) for x in hit["x"]]
                span = max(hit["u1"] - hit["u0"], 1e-9)
                f = (u - hit["u0"]) / span if hit["u1"] > hit["u0"] else 0.5
                c = along(xs, f)
                d = 0.5 * cell / span
                across = (along(xs, min(1.0, f + d)) - along(xs, max(0.0, f - d))).normalized()
                s_row = scale(hit) if hit["u1"] - hit["u0"] > 4 * cell else s_chart
                edge = (min(u - hit["u0"], hit["u1"] - u) + cell / 2) * s_row
                half = min(SPLIT_W * OVERLAP / 2, max(0.0, edge) + EDGE_PAD) * WIDTH_SCALE
                seg.append((c, across, g2b(hit["n"]), 2 * half))
                hw = (2 * half / WIDTH_SCALE - 2 * EDGE_PAD) / 2 / s_row  # covered half-width in u, pad not counted
                covered.setdefault(v, []).append((u - max(hw, cell / 2), u + max(hw, cell / 2)))
            if seg:
                segs.append(seg)
            for s in (p for s0 in segs for p in split_jumps(s0)):
                if len(s) >= 2 and arclen(s)[-1] >= MIN_LEN:
                    out.append({"rows": smooth(s, SMOOTH), "cid": ci * 64 + m, "fill": False})
        if FILL:
            out += [{"rows": r, "cid": c, "fill": True} for r, _, _, c in fill_strands(ci, vs, rows_by_v, covered, s_chart, scale, cell)]
        covered = {}
    return finish(out, kd)


def split_jumps(seg):
    """Cut a row sequence where consecutive rows jump apart (the u-line moved onto a run on another
    card layer); a blade swept across that jump zigzags."""
    if JUMP_MAX <= 0 or len(seg) < 2:
        return [seg]
    out, cur = [], [seg[0]]
    for a, b in zip(seg, seg[1:]):
        if (b[0] - a[0]).length > JUMP_MAX:
            out.append(cur)
            cur = []
        cur.append(b)
    out.append(cur)
    return out


def split_kinks(rows):
    """Cut a strand where it bends more than KINK_DEG over HOOK_WIN on either side (a blade swept
    through a kink folds). Each piece then gets its own ends."""
    if KINK_DEG <= 0 or len(rows) < 5:
        return [rows]
    cos_lim = math.cos(math.radians(KINK_DEG))
    p = [r[0] for r in rows]
    cum = arclen(rows)
    cuts, i = [], 1
    while i < len(p) - 1:
        a = next((k for k in range(i - 1, -1, -1) if cum[i] - cum[k] >= HOOK_WIN), None)
        b = next((k for k in range(i + 1, len(p)) if cum[k] - cum[i] >= HOOK_WIN), None)
        if a is not None and b is not None:
            if (p[i] - p[a]).normalized().dot((p[b] - p[i]).normalized()) < cos_lim:
                cuts.append(i)
                i = b  # one cut per kink
                continue
        i += 1
    out, s = [], 0
    for c in cuts:
        out.append(rows[s:c + 1])
        s = c
    out.append(rows[s:])
    return [o for o in out if len(o) >= 2]


def unhook(rows):
    """Trim curled ends. A measured run often hooks where its card folds at a chart edge; a tube
    hides that, a flat blade folds over it like paper. While the first HOOK_WIN of a strand points
    more than HOOK_DEG away from the next HOOK_WIN, drop its first row (same at the tip), never
    more than HOOK_MAX of the rows."""
    if HOOK_DEG <= 0:
        return rows
    cos_lim = math.cos(math.radians(HOOK_DEG))
    limit = int(len(rows) * HOOK_MAX)

    def trim(rs):
        cut = 0
        while cut < limit and len(rs) - cut > MIN_RINGS + 2:
            p = [r[0] for r in rs[cut:]]
            j = next((k for k in range(1, len(p)) if (p[k] - p[0]).length >= HOOK_WIN), None)
            if j is None:
                break
            m = next((k for k in range(j + 1, len(p)) if (p[k] - p[j]).length >= HOOK_WIN), None)
            if m is None:
                break
            if (p[j] - p[0]).normalized().dot((p[m] - p[j]).normalized()) >= cos_lim:
                break
            cut += 1
        return rs[cut:]
    rows = trim(list(rows))
    return list(reversed(trim(list(reversed(rows)))))


def end_dirs(rows):
    k = min(3, len(rows) - 1)
    return (rows[0][0], (rows[k][0] - rows[0][0]).normalized(),
            rows[-1][0], (rows[-1][0] - rows[-1 - k][0]).normalized())


def finish(raw, kd):
    """Join strands across chart seams, then taper only the ends that are real.

    A u-line stops where its chart stops, and a chart edge is a UV seam, not the end of the hair:
    stock carries on in the next chart. So an end is joined to the nearest start within JOIN_DIST
    that lies ahead of it and runs the same way. An end still open is probed: if stock's visible
    hair continues PROBE past it on the same surface, it is a seam end (kept wide and pushed
    EXTEND further to tuck under); otherwise it is a real tip (tapers to a point). Starts the
    same way: only real roots get the root taper."""
    from mathutils.kdtree import KDTree
    raw = [dict(s, rows=unhook(s["rows"])) for s in raw]
    raw = [s for s in raw if len(s["rows"]) >= 2 and arclen(s["rows"])[-1] >= (FILL_MIN_LEN if s["fill"] else MIN_LEN)]
    n = len(raw)
    info = [end_dirs(s["rows"]) for s in raw]
    ks = KDTree(n)
    for i, e in enumerate(info):
        ks.insert(e[0], i)
    ks.balance()
    nxt, has_prev = {}, set()
    joins = []
    for i, (p0, t0, p1, t1) in enumerate(info):
        if JOIN_DIST <= 0 or raw[i]["fill"]:
            continue
        for co, j, d in ks.find_range(p1, JOIN_DIST):
            if j == i or raw[j]["fill"]:
                continue
            ahead = t1.dot(co - p1)
            align = t1.dot(info[j][1])
            if ahead < -0.25 * d or align < JOIN_COS:
                continue
            joins.append((d - JOIN_ALIGN * align * JOIN_DIST, i, j))
    for _, i, j in sorted(joins):
        if i in nxt or j in has_prev:
            continue
        # no cycles: walk j's chain and make sure it does not come back to i
        k, ok = j, True
        while k in nxt:
            k = nxt[k]
            if k == i:
                ok = False
                break
        if ok and k != i:
            nxt[i] = j
            has_prev.add(j)
    out, stats = [], {"joined": len(nxt), "seam_ends": 0, "seam_roots": 0}
    for i in range(n):
        if i in has_prev:
            continue
        rows, k = list(raw[i]["rows"]), i
        while k in nxt:
            k = nxt[k]
            rows += raw[k]["rows"]
        if k != i:
            rows = unhook(smooth(rows, JOIN_SMOOTH))
        min_len = FILL_MIN_LEN if raw[i]["fill"] else MIN_LEN
        for piece in split_kinks(rows):
            if arclen(piece)[-1] < min_len:
                stats["kink_dropped"] = stats.get("kink_dropped", 0) + 1
                continue
            stats["pieces"] = stats.get("pieces", 0) + 1
            out.append(end_piece(piece, raw[i], kd, stats))
    say(f"joined {stats['joined']} strand ends across seams; open seam ends {stats['seam_ends']}, seam roots {stats['seam_roots']}; "
        f"pieces after kink cuts {stats.get('pieces', 0)}, short pieces dropped {stats.get('kink_dropped', 0)}")
    return out


def end_dirs_win(rows):
    """End points and directions measured over HOOK_WIN (three rows is too noisy for the probe)."""
    cum = arclen(rows)
    a = next((k for k in range(1, len(rows)) if cum[k] >= HOOK_WIN), len(rows) - 1)
    b = next((k for k in range(len(rows) - 2, -1, -1) if cum[-1] - cum[k] >= HOOK_WIN), 0)
    return (rows[0][0], (rows[a][0] - rows[0][0]).normalized(), rows[-1][0], (rows[-1][0] - rows[b][0]).normalized())


def end_piece(rows, src, kd, stats):
    """Probe both ends of one finished piece: seam ends extend and stay a little wide, real tips
    taper to a point, real roots get ROOT_TAPER."""
    rows = list(rows)
    p0, t0, p1, t1 = end_dirs_win(rows)

    def on_hair(p):
        return kd is not None and kd.find(p)[2] <= PROBE_TOL
    # One probe. A stricter test (two probes, PROBE_TOL 0.0035; build-k) pointed more ends but
    # brought back part of the seam shelf and scored a little lower, so build-j's test stays.
    seam_end = on_hair(p1 + t1 * PROBE)
    seam_root = src["fill"] or on_hair(p0 - t0 * PROBE)
    if seam_end and EXTEND > 0:
        a, nn, w = rows[-1][1], rows[-1][2], rows[-1][3]
        rows.append((p1 + t1 * EXTEND, a, nn, w))
    if seam_root and EXTEND > 0 and not src["fill"]:
        a, nn, w = rows[0][1], rows[0][2], rows[0][3]
        rows.insert(0, (p0 - t0 * EXTEND, a, nn, w))
    stats["seam_ends"] += seam_end
    stats["seam_roots"] += seam_root
    taper = ROOT_TAPER if not seam_root else 0.0
    if src["fill"]:
        taper = FILL_ROOT_TAPER
    if taper > 0:
        L = arclen(rows)
        rows = [(p, a, nn, w * (1 - taper * max(0.0, 1 - L[j] / (ROOT_LEN * L[-1])))) for j, (p, a, nn, w) in enumerate(rows)]
    return (rows, 1.0, SEAM_TIP_FLOOR if seam_end else 0.0, src["cid"])


def uncovered(r, ivs, cell):
    """Parts of run r's u span [u0, u1] that no strand covers, as (a, b) pairs."""
    a0, b0 = r["u0"] - cell / 2, r["u1"] + cell / 2
    out, cur = [], a0
    for a, b in sorted(i for i in ivs if i[1] > a0 and i[0] < b0):
        if a > cur:
            out.append((cur, min(a, b0)))
        cur = max(cur, b)
        if cur >= b0:
            break
    if cur < b0:
        out.append((cur, b0))
    return [(a, b) for a, b in out if b - a >= FILL_MIN * cell]


def fill_strands(ci, vs, rows_by_v, covered, s_chart, scale, cell):
    """Second pass: trace the visible cutout the u-lines missed (spike tips, slivers between
    strands) as their own strands. Each follows the center of its uncovered piece row by row
    (pieces link across rows by overlap), takes the piece's measured width, and starts FILL_LEAD
    rows earlier under the existing strands so it grows out of the mass instead of floating."""
    active, done = [], []
    for v in vs:
        nxt = []
        for r in rows_by_v[v]:
            for a, b in uncovered(r, covered.get(v, []), cell):
                link = next((f for f in active if v - f["v"] <= GAP_ROWS + 1 and max(a, f["a"]) <= min(b, f["b"]) + cell), None)
                if link is not None:
                    active.remove(link)
                else:
                    link = {"rows": [], "first": v, "u": (a + b) / 2}
                link.update(v=v, a=a, b=b)
                link["rows"].append((v, r, (a + b) / 2, b - a))
                nxt.append(link)
        done += [f for f in active if v - f["v"] > GAP_ROWS + 1]
        active = [f for f in active if v - f["v"] <= GAP_ROWS + 1] + nxt
    done += active
    out = []
    for k, f in enumerate(done):
        if len(f["rows"]) < FILL_MIN_ROWS:
            continue
        # Lead-in: walk back up the flow from the first row at the same u while it stays on visible hair.
        lead = []
        u0 = f["rows"][0][2]
        i0 = vs.index(f["first"])
        for v in reversed(vs[max(0, i0 - FILL_LEAD):i0]):
            r = next((r for r in rows_by_v[v] if r["u0"] - cell / 2 <= u0 <= r["u1"] + cell / 2), None)
            if r is None:
                break
            lead.append((v, r, u0, f["rows"][0][3] * 0.6))
        rows = list(reversed(lead)) + f["rows"]
        seg = []
        for v, r, u, wu in rows:
            xs = [g2b(x) for x in r["x"]]
            span = max(r["u1"] - r["u0"], 1e-9)
            fpos = (u - r["u0"]) / span if r["u1"] > r["u0"] else 0.5
            d = 0.5 * cell / span
            across = (along(xs, min(1.0, fpos + d)) - along(xs, max(0.0, fpos - d))).normalized()
            s_row = scale(r) if r["u1"] - r["u0"] > 4 * cell else s_chart
            w = min(SPLIT_W * OVERLAP, (wu + cell) * s_row + 2 * FILL_PAD) * WIDTH_SCALE
            seg.append((along(xs, fpos), across, g2b(r["n"]), w))
        for seg in split_jumps(seg):
            if len(seg) >= 2 and arclen(seg)[-1] >= FILL_MIN_LEN:
                out.append((smooth(seg, max(2, SMOOTH // 4)), 1.0, True, ci * 64 + 40 + k % 24))
    return out


def pack_tiles(lengths):
    """One atlas tile per strand: TILE_W texels around it, height in proportion to its length.
    Tiles stack in columns (first fit, longest first); texels per model unit along the strand
    shrink until every tile fits. Returns ([x0, y0, w, h] per strand, texels per unit)."""
    colw = TILE_W + 2 * TILE_PAD
    ncol = ATLAS // colw
    texel = ncol * ATLAS / max(sum(lengths), 1e-9) * 0.98
    order = sorted(range(len(lengths)), key=lambda i: -lengths[i])
    while True:
        tiles = [[0, 0, 0, 0] for _ in lengths]
        fill = [0] * ncol
        ok = True
        for i in order:
            if lengths[i] <= 0:
                continue
            h = max(2 * TILE_PAD + 4, int(math.ceil(lengths[i] * texel)) + 2 * TILE_PAD)
            c = next((c for c in range(ncol) if fill[c] + h <= ATLAS), None)
            if c is None:
                ok = False
                break
            tiles[i] = [c * colw, fill[c], colw, h]
            fill[c] += h
        if ok:
            return tiles, texel
        texel *= 0.96


def build(doc, out_dir, kd=None):
    lo, hi = g2b(doc["bounds"][0]), g2b(doc["bounds"][1])
    center = (lo + hi) / 2
    st = strands(doc, kd)
    total_len = sum(arclen(s[0])[-1] * s[1] for s in st)
    step = max(STEP_MIN, total_len * SIDES * 2 / TRI_BUDGET)
    bm = bmesh.new()
    col_layer = bm.loops.layers.float_color.new("lock_color")
    stats = {"strands": 0, "rings": 0, "tip_points": 0, "length": 0.0, "thick": []}
    vrng = random.Random(SEED + 1)
    uv_layer = bm.loops.layers.uv.new("UVMap")
    prepared = []
    for rows0, keep, leaf, cid in st:
        rows, total = resample(rows0, step, arclen(rows0)[-1] * keep)
        prepared.append((rows, total, leaf, cid))
    tiles, texel = pack_tiles([t if (t >= 1e-6 and len(r) >= 2) else 0.0 for r, t, _, _ in prepared])
    strand_info = []
    for si, (rows, total, leaf, cid) in enumerate(prepared):
        t_scale = 1 + VARY_THICK * (2 * vrng.random() - 1)  # breaks the uniform ribbed-tube look
        lift = VARY_LIFT * (2 * vrng.random() - 1)          # share of thickness to shift along the normal
        lift += ALT_LIFT * (1 if cid % 2 == 0 else -1)
        if total < 1e-6 or len(rows) < 2:
            continue
        n = len(rows)
        votes = sum(1 if r[2].dot(center - r[0]) > 0 else -1 for r in rows)
        inward_sign = 1.0 if votes >= 0 else -1.0
        tx, ty, tw, th = tiles[si]

        def uvp(i, kk, tx=tx, ty=ty, th=th, n=n):
            """Atlas UV of ring i at side position kk (0..SIDES): u runs around the strand, v root to tip."""
            px = tx + TILE_PAD + kk / SIDES * TILE_W
            py = ty + TILE_PAD + i / (n - 1) * (th - 2 * TILE_PAD)
            return (px / ATLAS, 1 - py / ATLAS)
        k_out = SIDES * (0.25 if inward_sign < 0 else 0.75)  # side position facing away from the head
        centers = []
        frames = []  # per ring: center, side * half width, up * half thickness (glTF); paint_locks projects with these
        rings = []
        # Ring frames first. The side axis must not flip between rings: the measured normals of
        # double-sided cards can flip row to row, and a flat blade turned 180 degrees mid-length folds
        # like paper. So each ring keeps the previous ring's sense, and the normals only pick the
        # whole strand's orientation by majority.
        frames_rt = []
        prev = None
        for i, (p, across, nrm, w) in enumerate(rows):
            t = (rows[min(i + 1, n - 1)][0] - rows[max(i - 1, 0)][0]).normalized()
            side = across - t * across.dot(t)
            if side.length < 1e-9:
                side = nrm.cross(t)
            side.normalize()
            if prev is not None and side.dot(prev) < 0:
                side = -side
            prev = side
            frames_rt.append((t, side))
        if sum(1 if fr[0].cross(fr[1]).dot(r[2]) >= 0 else -1 for fr, r in zip(frames_rt, rows)) < 0:
            frames_rt = [(t, -side) for t, side in frames_rt]
        for i, (p, across, nrm, w) in enumerate(rows):
            t, side = frames_rt[i]
            up = t.cross(side).normalized()
            s = total * i / (n - 1)
            if TIP_LEN > 0:  # leaf = the share of width the end keeps (0 real tip, SEAM_TIP_FLOOR seam end)
                f = max(0.0, min(1.0, (total - s) / (TIP_LEN * total))) ** TIP_POWER
                w = w * (leaf + (1 - leaf) * f)
            thick = min(max(THICK_MIN, min(THICK_MAX, THICK_RATIO * w)) * t_scale, max(w, 1e-4))
            c = p + up * (inward_sign * INWARD * thick / 2 + lift * thick)
            if i == n - 1 and w < MIN_WIDTH:
                rings.append([bm.verts.new(c)])
                stats["tip_points"] += 1
            else:
                ring = []
                for k in range(SIDES):
                    x, y = section(2 * math.pi * k / SIDES)
                    ring.append(bm.verts.new(c + side * (x * w / 2) + up * (y * thick / 2)))
                rings.append(ring)
            stats["thick"].append(thick)
            centers.append([round(c.x, 5), round(c.z, 5), round(-c.y, 5)])  # glTF model space
            sx, uy = side * (w / 2), up * (thick / 2)
            frames.append([[round(q.x, 6), round(q.z, 6), round(-q.y, 6)] for q in (c, sx, uy)])
        faces = []

        def put(f, uvs):
            for lp, uv in zip(f.loops, uvs):
                lp[uv_layer].uv = uv
            faces.append(f)
        for i, (a, b) in enumerate(zip(rings, rings[1:])):
            for k in range(SIDES):
                if len(b) == 1:
                    put(bm.faces.new((a[k], a[(k + 1) % SIDES], b[0])), (uvp(i, k), uvp(i, k + 1), uvp(i + 1, k + 0.5)))
                else:
                    put(bm.faces.new((a[k], a[(k + 1) % SIDES], b[(k + 1) % SIDES], b[k])),
                        (uvp(i, k), uvp(i, k + 1), uvp(i + 1, k + 1), uvp(i + 1, k)))
        put(bm.faces.new(list(reversed(rings[0]))), [uvp(0, k_out)] * SIDES)
        if len(rings[-1]) > 1:
            put(bm.faces.new(rings[-1]), [uvp(n - 1, k_out)] * SIDES)
        cc = color(cid)
        for f in faces:
            for lp in f.loops:
                lp[col_layer] = cc
        strand_info.append({"tile": [tx, ty, tw, th], "outward_y": -inward_sign, "length": round(total, 5),
                            "cid": cid, "center": centers, "frames": frames, "shape_n": SHAPE_N})
        stats["strands"] += 1
        stats["rings"] += len(rings)
        stats["length"] += total
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    col = reset_collection(COLLECTION)
    me = bpy.data.meshes.new("HD_Locks")
    bm.to_mesh(me)
    bm.free()
    ob = bpy.data.objects.new("HD_Locks", me)
    col.objects.link(ob)
    bpy.context.view_layer.objects.active = ob
    ob.select_set(True)
    if SUBDIV > 0:
        mod = ob.modifiers.new("Subdiv", "SUBSURF")
        mod.levels = SUBDIV
        mod.render_levels = SUBDIV
        bpy.ops.object.modifier_apply(modifier=mod.name)
    for p in me.polygons:
        p.use_smooth = True
    me.materials.append(bpy.data.materials.new("hd_locks"))
    os.makedirs(out_dir, exist_ok=True)
    if me.color_attributes:
        me.color_attributes.active_color = me.color_attributes[0]
    glb = os.path.join(out_dir, "locks-hd.glb")
    try:  # Blender 4.2+: export the per-strand colors even though no material uses them
        bpy.ops.export_scene.gltf(filepath=glb, export_format="GLB", use_selection=True, export_apply=True, export_vertex_color="ACTIVE")
    except TypeError:
        bpy.ops.export_scene.gltf(filepath=glb, export_format="GLB", use_selection=True, export_apply=True, export_colors=True)
    bpy.ops.wm.save_as_mainfile(filepath=os.path.join(out_dir, "locks-hd.blend"))
    th = sorted(stats["thick"])
    tris = sum(len(p.vertices) - 2 for p in me.polygons)
    report = {
        "params": {k: v for k, v in globals().items() if k.isupper()},
        "step": round(step, 5), "strands": stats["strands"], "measured_locks": len(doc["locks"]),
        "strand_mode": "u-lines per chart, " + ("blades" if THICK_RATIO < 0.25 else "tubes"),
        "rings": stats["rings"], "tip_points": stats["tip_points"], "total_length": round(stats["length"], 4),
        "verts": len(me.vertices), "triangles": tris, "thickness_median": round(th[len(th) // 2], 4) if th else 0,
    }
    report["atlas"] = {"size": ATLAS, "tile_w": TILE_W, "tile_pad": TILE_PAD, "sides": SIDES,
                       "texels_per_unit_along": round(texel, 2)}
    with open(os.path.join(out_dir, "build.json"), "w", encoding="utf-8") as f:
        json.dump(report, f, indent=1)
    with open(os.path.join(out_dir, "strands.json"), "w", encoding="utf-8") as f:
        json.dump({"atlas": report["atlas"], "strands": strand_info}, f)
    say(f"built {report['strands']} strands from {report['measured_locks']} measured locks; step {report['step']}, {tris} triangles, {report['verts']} verts, length {report['total_length']}, thickness median {report['thickness_median']}, pointed tips {report['tip_points']}")


if __name__ == "__main__":
    from mathutils.kdtree import KDTree
    a = script_args()
    for kv in a[2:]:  # KEY=VALUE overrides any parameter above, e.g. FILL=False SPLIT_W=0.12
        k, v = kv.split("=", 1)
        assert k in globals() and k.isupper(), f"unknown parameter {k}"
        globals()[k] = type(globals()[k])(eval(v)) if not isinstance(globals()[k], str) else v
        say(f"override {k} = {globals()[k]}")
    reset_scene()
    vis_path = os.path.join(os.path.dirname(os.path.abspath(a[0])), "visible.bin")
    kd = None
    if os.path.exists(vis_path):
        vis = load_visible(vis_path, 2)
        kd = KDTree(len(vis))
        for i, p in enumerate(vis):
            kd.insert(p, i)
        kd.balance()
    build(load_locks(a[0]), a[1], kd)
