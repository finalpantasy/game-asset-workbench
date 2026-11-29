"""Paint the same 3D strand field on separate card and scalp atlases."""
import argparse
import copy
import io
import json
import os
import tempfile
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw
from scipy.ndimage import binary_dilation, map_coordinates
from scipy.spatial import cKDTree

import glb_io as glb


def unit(v):
    return v / np.maximum(np.linalg.norm(v, axis=-1, keepdims=True), 1e-8)


def embedded_sheet(doc, buf, name):
    matches = [m for m in doc["meshes"] if m.get("name") == name]
    if len(matches) != 1 or len(matches[0]["primitives"]) != 1:
        raise ValueError(f"{name}: expected one named mesh with one primitive")
    pr = matches[0]["primitives"][0]
    attrs = pr["attributes"]
    p = glb.accessor(doc, buf, attrs["POSITION"]).astype(np.float32)
    uv = glb.accessor(doc, buf, attrs["TEXCOORD_0"], normalized=True).astype(np.float32)
    tris = glb.accessor(doc, buf, pr["indices"]).reshape(-1, 3) if "indices" in pr else np.arange(len(p)).reshape(-1, 3)
    mat = doc["materials"][pr["material"]]
    texture = mat["pbrMetallicRoughness"]["baseColorTexture"]
    if texture.get("texCoord", 0) != 0 or texture.get("extensions"):
        raise ValueError(f"{name}: expected untransformed TEXCOORD_0")
    image = doc["textures"][texture["index"]]["source"]
    if not np.isfinite(p).all() or not np.isfinite(uv).all() or (tris >= len(p)).any():
        raise ValueError(f"{name}: invalid geometry")
    return pr, p, uv, tris, image


def raster_uv(p, uv, tris, active):
    """Rasterize eligible texel centers into their bind-pose surface positions."""
    h, w = active.shape
    coverage = np.zeros((h, w), bool)
    world = np.zeros((h, w, 3), np.float32)
    for ti in tris:
        a, b, c = uv[ti] * [w, h] - .5
        v, z = b - a, c - a
        det = v[0] * z[1] - v[1] * z[0]
        if abs(det) < 1e-10:
            continue
        xx, yy = np.ceil(np.min([a, b, c], axis=0)).astype(int).clip(0)
        ex, ey = np.floor(np.max([a, b, c], axis=0)).astype(int) + 1
        ex, ey = min(w, ex), min(h, ey)
        if ex <= xx or ey <= yy:
            continue
        y, x = np.nonzero(active[yy:ey, xx:ex] & ~coverage[yy:ey, xx:ex])
        if not len(x):
            continue
        x, y = x + xx, y + yy
        dx, dy = x - a[0], y - a[1]
        u = (dx * z[1] - dy * z[0]) / det
        t = (v[0] * dy - v[1] * dx) / det
        hits = (u >= -1e-6) & (t >= -1e-6) & (u + t <= 1 + 1e-6)
        x, y, u, t = x[hits], y[hits], u[hits], t[hits]
        coverage[y, x] = True
        first, second, third = p[ti]
        world[y, x] = first + u[:, None] * (second - first) + t[:, None] * (third - first)
    return world, coverage


class StrandField:
    """A line field fitted to measured lock centerlines and their lateral samples."""
    def __init__(self, doc, surfaces):
        pts, tangents = [], []
        for lock in doc["locks"]:
            rows = lock["rows"]
            if len(rows) < 2:
                continue
            p = np.asarray([r.get("x") or [r["a"], r["p"], r["b"]] for r in rows], np.float32)
            p = p[:, np.linspace(0, p.shape[1] - 1, 3).astype(int)]
            t = np.gradient(p, axis=0)
            good = np.linalg.norm(t, axis=-1) > 1e-7
            pts.extend(p[good][::2])
            tangents.extend(unit(t[good][::2]))
        if not pts:
            raise ValueError("locks.json contains no usable guide directions")
        pts = np.asarray(pts)
        tangents = np.asarray(tangents)
        self.up = unit(np.asarray(doc["frame"]["up"], np.float32))
        self.span = float(np.ptp(pts, axis=0).max())
        if not np.isfinite(pts).all() or not np.isfinite(self.up).all() or self.span <= 0:
            raise ValueError("locks.json contains an invalid head frame")
        self.step = self.span * .0048
        self.grid_step = self.span / 64
        all_pos = np.concatenate([pts, *surfaces])
        padding = 11 * self.step
        self.origin = all_pos.min(0) - padding
        extent = all_pos.max(0) + padding - self.origin
        axes = [np.arange(int(np.ceil(s / self.grid_step)) + 1, dtype=np.float32) for s in extent]
        shape = tuple(len(a) for a in axes)
        if np.prod(shape, dtype=np.int64) > 4_000_000:
            raise ValueError("guide field and target meshes are far apart; align the measurements with the model")
        grid_points = np.stack(np.meshgrid(*axes, indexing="ij"), axis=-1).reshape(-1, 3) * self.grid_step + self.origin
        tree = cKDTree(pts)
        field = np.empty((len(grid_points), 3), np.float32)
        # Store the direction as a line tensor. This keeps flickering signs at the part and across
        # guide-chart boundaries from cancelling when sampled anywhere in the shared volume.
        for start in range(0, len(grid_points), 65536):
            batch = grid_points[start:start + 65536]
            k = min(8, len(pts))
            dist, ids = tree.query(batch, k=list(range(1, k + 1)))
            vec = tangents[ids]
            base = vec[:, :1, :]
            vec = vec * np.where((vec * base).sum(2, keepdims=True) >= 0, 1, -1)
            weights = np.exp(-((dist - dist[:, :1]) / (self.span * .025)) ** 2)
            v = unit((vec * weights[..., None]).sum(1))
            far = np.clip((dist[:, 0] / self.span - .08) / .18, 0, 1)[:, None]
            up = np.where((v @ self.up)[:, None] > 0, self.up, -self.up)
            field[start:start + len(batch)] = unit(v * (1 - far) + up * far)
        self.tensors = [(field[:, a] * field[:, b]).reshape(shape)
                        for a, b in ((0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 2))]
        rng = np.random.default_rng(87)
        self.noise_steps = [self.span / 220, self.span / 68]
        self.noise = [rng.random(tuple((extent / step).astype(int) + 2), dtype=np.float32)
                      for step in self.noise_steps]

    def tangent(self, p, prev=None):
        coords = ((p - self.origin) / self.grid_step).T
        a, b, c, d, e, f = (map_coordinates(t, coords, order=1, mode="nearest") for t in self.tensors)
        mat = np.stack([a, b, c, b, d, e, c, e, f], axis=-1).reshape(-1, 3, 3)
        if prev is None:
            strongest = np.argmax(np.stack([a, d, f], axis=1), axis=1)
            prev = mat[np.arange(len(p)), strongest]
        next_dir = unit((mat @ prev[..., None])[..., 0])
        return np.where(np.linalg.norm(next_dir, axis=1, keepdims=True) > .5, next_dir, prev)

    def signal(self, p):
        # Line integral convolution at two scales. Using the same volume, directions, and noise
        # on both sheets gives the same stroke at two UVs that meet at the same physical point.
        def noise(q):
            return sum(amplitude * (map_coordinates(vol, ((q - self.origin) / step).T, order=1, mode="nearest") - .5)
                       for vol, step, amplitude in zip(self.noise, self.noise_steps, [3., 1.6]))
        out = noise(p)
        direction = self.tangent(p)
        weight = 1.0
        for sign in [-1, 1]:
            v = direction * sign
            q = p.copy()
            for j, gain in enumerate([.97, .90, .80, .68, .55, .42, .29, .18, .09]):
                q += v * self.step
                out += gain * noise(q)
                weight += gain
                if j in (2, 5):
                    v = self.tangent(q, v)
        return out / weight


def scalp_curve(p, uv, tris, mask, frame, span):
    world, valid = raster_uv(p, uv, tris, np.ones(mask.shape, bool))
    pts = []
    for a, b in [(np.s_[:, :-1], np.s_[:, 1:]), (np.s_[:-1, :], np.s_[1:, :])]:
        a_mask, b_mask = mask[a], mask[b]
        crossing = ((a_mask >= .5) != (b_mask >= .5)) & valid[a] & valid[b]
        x, y = world[a][crossing], world[b][crossing]
        # Adjacent texels on different UV islands need not be adjacent on the face.
        close = np.linalg.norm(y - x, axis=1) < .045 * span
        f = (.5 - a_mask[crossing]) / (b_mask[crossing] - a_mask[crossing])
        pts.extend((x + f[:, None] * (y - x))[close])
    if not pts:
        raise ValueError("the cap mask has no usable boundary on the head mesh")
    points = np.asarray(pts)
    rel = points - np.asarray(frame["face_center"])
    front = unit(np.asarray(frame["front"]))
    up = unit(np.asarray(frame["up"]))
    forehead = (rel @ front > -.10 * span) & (rel @ up > -.12 * span)
    if forehead.sum() < 4:
        raise ValueError("the cap mask has no usable forehead curve in the locks head frame")
    return points[forehead]


def seal_hairline(card_p, card_t, curve, gap, span):
    # Weld coincident vertices for selection so both faces of two-sided cards move together.
    _, src, welded = np.unique(np.rint(card_p / (span * 1e-5)).astype(np.int64), axis=0,
                               return_index=True, return_inverse=True)
    welded = welded.reshape(-1)
    p = card_p[src].copy()
    t = welded[card_t]
    _, one = np.unique(np.sort(t, axis=1), axis=0, return_index=True)
    unique_t = t[one]
    normals = unit(np.cross(p[unique_t[:, 1]] - p[unique_t[:, 0]], p[unique_t[:, 2]] - p[unique_t[:, 0]]))
    edges = {}
    uses = [[] for _ in p]
    for i, (a, b, c) in enumerate(unique_t):
        for x in (a, b, c):
            uses[x].append(i)
        for x, y in ((a, b), (b, c), (c, a)):
            if x != y:
                edges.setdefault((min(x, y), max(x, y)), []).append(i)
    rim = set()
    for verts, faces in edges.items():
        # Cut cards can be closed by a thin wall. Its sharp bend marks the rim in that case.
        if len(faces) == 1 or (len(faces) == 2 and abs(np.dot(normals[faces[0]], normals[faces[1]])) < .62):
            rim.update(verts)
    vert = np.array(sorted(rim), dtype=int)
    distances, hit = cKDTree(curve).query(p[vert])
    moved = np.zeros(len(p), bool)
    rejected = 0
    for j in np.argsort(distances):
        if not 1e-6 < distances[j] <= gap:
            continue
        v = vert[j]
        ft = unique_t[uses[v]]
        old = p[v].copy()
        before = np.cross(p[ft[:, 1]] - p[ft[:, 0]], p[ft[:, 2]] - p[ft[:, 0]])
        p[v] = curve[hit[j]]
        after = np.cross(p[ft[:, 1]] - p[ft[:, 0]], p[ft[:, 2]] - p[ft[:, 0]])
        area = np.linalg.norm(before, axis=1)
        active = area > span ** 2 * 1e-9
        if np.any((np.linalg.norm(after, axis=1) < .20 * area) & active) or np.any(((before * after).sum(1) <= 0) & active):
            p[v] = old
            rejected += 1
        else:
            moved[v] = True
    result = card_p.copy()
    result[moved[welded]] = p[welded[moved[welded]]]
    return result, {"rim_vertices": len(vert), "curve_samples": len(curve), "moved": int(moved[welded].sum()),
                    "rejected_to_avoid_fold": rejected, "max_move": float(np.linalg.norm(result - card_p, axis=-1).max())}


def append_view(doc, chunks, data, target=None):
    view = {"buffer": 0}
    if target:
        view["target"] = target
    chunks.append(data)
    doc["bufferViews"].append(view)
    return len(chunks) - 1


def update_positions(doc, chunks, primitive, p):
    old = doc["accessors"][primitive["attributes"]["POSITION"]]
    new = copy.deepcopy(old)
    for k in ("sparse", "byteOffset", "normalized"):
        new.pop(k, None)
    new.update(bufferView=append_view(doc, chunks, p.astype("<f4").tobytes(), 34962),
               componentType=5126, min=p.min(0).tolist(), max=p.max(0).tolist())
    primitive["attributes"]["POSITION"] = len(doc["accessors"])
    doc["accessors"].append(new)


def protected_uvs(doc, buf, image, selected):
    """Yield the triangles of other meshes that share the painted atlas."""
    for mesh in doc["meshes"]:
        if mesh.get("name") in selected:
            continue
        for pr in mesh["primitives"]:
            mat = pr.get("material")
            if mat is None:
                continue
            base = doc["materials"][mat].get("pbrMetallicRoughness", {}).get("baseColorTexture")
            if not base or doc["textures"][base["index"]].get("source") != image:
                continue
            if base.get("extensions"):
                raise ValueError("cannot protect a shared atlas sampled with a texture transform")
            uv = glb.accessor(doc, buf, pr["attributes"][f"TEXCOORD_{base.get('texCoord', 0)}"], normalized=True)
            tris = glb.accessor(doc, buf, pr["indices"]) if "indices" in pr else np.arange(len(uv))
            yield from uv[tris.reshape(-1, 3)]


def paint_sheet(doc, buf, chunks, sheet, mask, field, strength, protect_blink, alpha_cutoff, selected):
    _, p, uv, tris, image_idx = sheet
    image = doc["images"][image_idx]
    rgba = np.asarray(Image.open(io.BytesIO(glb.view_bytes(doc, buf, image["bufferView"]))).convert("RGBA")).copy()
    h, w = rgba.shape[:2]
    safe = rgba[..., 3] >= max(1, int(np.ceil(alpha_cutoff * 255)))
    if mask is not None:
        mask = np.asarray(Image.fromarray(mask).resize((w, h), Image.Resampling.BILINEAR))
        safe &= mask > .02
    if protect_blink:
        for x0, y0, x1, y1 in [(224, 216, 272, 248), (200, 184, 248, 216), (32, 116, 80, 148)]:
            safe[int(y0 * h / 512):int(np.ceil(y1 * h / 512)), int(x0 * w / 512):int(np.ceil(x1 * w / 512))] = False
    other_uv = list(protected_uvs(doc, buf, image_idx, selected))
    protected = 0
    if other_uv:
        occupied = Image.new("1", (w, h))
        draw = ImageDraw.Draw(occupied)
        for uv_tri in other_uv:
            draw.polygon([tuple(p) for p in uv_tri * [w, h]], fill=1)
        keep = binary_dilation(np.asarray(occupied), iterations=2)
        protected = int((safe & keep).sum())
        safe &= ~keep
    world, covered = raster_uv(p, uv, tris, safe)
    y, x = np.nonzero(covered)
    if not len(x):
        raise ValueError(f"{image.get('name', image_idx)}: no eligible hair texels")
    changed = 0
    for i in range(0, len(x), 65536):
        rows, cols = y[i:i + 65536], x[i:i + 65536]
        g = field.signal(world[rows, cols]) * strength
        if mask is not None:
            g *= mask[rows, cols]
        old = rgba[rows, cols, :3]
        gain = g[:, None]
        base = old.astype(np.float32)
        rgb = np.rint(base + np.where(gain < 0, base, 255 - base) * gain).clip(0, 255).astype(np.uint8)
        changed += int(np.any(rgb != old, axis=1).sum())
        rgba[rows, cols, :3] = rgb
    stream = io.BytesIO()
    Image.fromarray(rgba).save(stream, format="PNG")
    image["bufferView"] = append_view(doc, chunks, stream.getvalue())
    image["mimeType"] = "image/png"
    return {"image": image.get("name", str(image_idx)), "size": [w, h], "paintable_texels": len(x),
            "changed_rgb_texels": changed, "protected_shared_texels": protected}


def main(argv):
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--cross-mesh", required=True, type=Path, metavar="MODEL.glb")
    cli.add_argument("--locks", required=True, type=Path)
    cli.add_argument("--cap-mask", required=True, type=Path)
    cli.add_argument("--out", required=True, type=Path)
    cli.add_argument("--card-mesh", default="mesh2")
    cli.add_argument("--cap-mesh", default="mesh1")
    cli.add_argument("--strength", type=float, default=.22)
    cli.add_argument("--seal-hairline", action="store_true")
    cli.add_argument("--seal-max-gap", type=float, help="maximum snap distance in model units (default 3.5%% of measured hair span)")
    args = cli.parse_args(argv)
    report_path = args.out.with_suffix(".strands.json")
    if args.out.suffix.lower() != ".glb" or any(p.exists() or p.is_symlink() for p in (args.out, report_path)):
        cli.error("choose a new .glb output path and report")
    if not 0 < args.strength <= 1 or (args.seal_max_gap is not None and (not np.isfinite(args.seal_max_gap) or args.seal_max_gap <= 0)):
        cli.error("strength must be in (0, 1] and the maximum gap must be finite and positive")
    try:
        doc, buf = glb.load(args.cross_mesh)
        locks = json.loads(args.locks.read_text(encoding="utf-8"))
        if locks.get("gaw_locks") != 1:
            raise ValueError("expected gaw locks schema 1")
        card = embedded_sheet(doc, buf, args.card_mesh)
        cap = embedded_sheet(doc, buf, args.cap_mesh)
        if card[-1] == cap[-1]:
            raise ValueError("the selected meshes need separate embedded atlases")
        mask = np.asarray(Image.open(args.cap_mask).convert("L"), np.float32) / 255
        chunks = glb.all_views(doc, buf)
        report = {"mode": "cross-mesh", "guide_locks": len(locks["locks"]), "hairline": None}
        field = StrandField(locks, [card[1], cap[1]])
        if args.seal_hairline:
            gap = args.seal_max_gap or field.span * .035
            curve = scalp_curve(*cap[1:4], mask, locks["frame"], field.span)
            p, data = seal_hairline(card[1], card[3], curve, gap, field.span)
            report["hairline"] = {**data, "tolerance": gap}
            if data["moved"]:
                update_positions(doc, chunks, card[0], p)
                card = (card[0], p, *card[2:])

        zidane = any(n.get("extras", {}).get("ff9_geo") == "GEO_MAIN_F0_ZDN" for n in doc["nodes"])
        results = []
        for sheet, allowed in [(card, None), (cap, mask)]:
            mat = doc["materials"][sheet[0]["material"]]
            cutoff = mat.get("alphaCutoff", .5) if mat.get("alphaMode") == "MASK" else 0.
            protect = zidane and doc["images"][sheet[-1]].get("name", "").removesuffix(".png") == "98_0"
            results.append(paint_sheet(doc, buf, chunks, sheet, allowed, field, args.strength, protect, cutoff,
                                       (args.card_mesh, args.cap_mesh)))
        report["sheets"] = results
        with tempfile.TemporaryDirectory(dir=args.out.parent) as stage:
            staged = Path(stage) / args.out.name
            glb.save(staged, doc, chunks)
            with report_path.open("x", encoding="utf-8") as f:
                json.dump(report, f, indent=2)
            os.link(staged, args.out)
        print(json.dumps(report))
    except (OSError, KeyError, ValueError, IndexError) as e:
        cli.error(str(e))
