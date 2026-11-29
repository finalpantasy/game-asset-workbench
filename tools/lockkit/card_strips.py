"""Build pointed hair cards from gaw locks measurements in glTF model space."""
import argparse
from dataclasses import dataclass
import io
import json
from pathlib import Path

import numpy as np
from PIL import Image

import glb_io as glb


ATLAS_SIZE = 4096


def unit(v):
    return v / np.maximum(np.linalg.norm(v, axis=-1, keepdims=True), 1e-12)


def sample_rows(lock, cell):
    rows = lock["rows"]
    p = np.asarray([r["p"] for r in rows], dtype=float)
    n = np.asarray([r["n"] for r in rows], dtype=float)
    x = np.asarray([r.get("x") or [r["a"], r["b"]] for r in rows], dtype=float)
    if not (np.isfinite(p).all() and np.isfinite(n).all() and np.isfinite(x).all()):
        raise ValueError(f"lock {lock['id']} contains non-finite row coordinates")
    # Measurement can jump between disconnected pieces of a card. Keep separate strips at these
    # breaks rather than bridging the gap with an oversized quad.
    delta = np.linalg.norm(np.diff(p, axis=0), axis=1)
    typical = np.median(delta[delta > 1e-8]) if (delta > 1e-8).any() else cell
    breaks = np.flatnonzero(delta > max(9 * cell, 6 * typical)) + 1
    for ids in np.split(np.arange(len(rows)), breaks):
        if len(ids) < 2:
            continue
        keep = np.r_[True, np.linalg.norm(np.diff(p[ids], axis=0), axis=1) > 1e-7]
        ids = ids[keep]
        if len(ids) < 2:
            continue
        s = np.r_[0.0, np.cumsum(np.linalg.norm(np.diff(p[ids], axis=0), axis=1))]
        if s[-1] < 2 * cell:
            continue
        count = max(5, int(np.ceil(s[-1] / (4 * cell))) + 1)
        distances = np.linspace(0, s[-1], count)
        def interp(v):
            flat = v[ids].reshape(len(ids), -1)
            columns = [np.interp(distances, s, c) for c in flat.T]
            return np.stack(columns, axis=1).reshape((count, *v.shape[1:]))

        yield unit(interp(n)), interp(x)


@dataclass
class Run:
    lock: int
    parent: int | None
    chart: int
    center: np.ndarray
    lateral: np.ndarray
    normal: np.ndarray


def measure_runs(doc, cell, max_width):
    for lock in doc["locks"]:
        if len(lock["rows"]) < 2:
            continue
        for normal, x in sample_rows(lock, cell):
            # Divide broad measurements using their sampled cross-section, so a wide curved cap
            # keeps its curvature. Use fixed lateral fractions down each new card.
            span = np.linalg.norm(np.diff(x, axis=1), axis=2).sum(axis=1)
            pieces = max(1, min(24, int(np.ceil(np.quantile(span, .80) / max_width))))
            def sample(f):
                q = f * (x.shape[1] - 1)
                i = min(int(q), x.shape[1] - 2)
                return x[:, i] + (x[:, i + 1] - x[:, i]) * (q - i)

            for i in range(pieces):
                lo = max(0, (i - .07) / pieces)
                hi = min(1, (i + 1.07) / pieces)
                left, right = sample(lo), sample(hi)
                yield Run(lock["id"], lock.get("parent"), lock.get("chart", 0), (left + right) * .5, right - left, normal)


def join_runs(runs, cell, max_width):
    """Match an end to one compatible root at a lock split or a chart boundary."""
    starts = np.array([r.center[0] for r in runs])
    start_tangent = unit(np.array([r.center[2] - r.center[0] for r in runs]))
    start_normal = np.array([r.normal[0] for r in runs])
    candidates = []
    reach = max(7 * cell, max_width * .40)
    for i, run in enumerate(runs):
        delta = starts - run.center[-1]
        distance = np.linalg.norm(delta, axis=1)
        t = unit(run.center[-1] - run.center[-3])
        ahead = delta @ t
        angle = start_tangent @ t
        normals_agree = start_normal @ run.normal[-1]
        near = (distance <= reach) & (ahead >= -.18 * distance) & (angle >= .62) & (normals_agree >= .60)
        for j in np.flatnonzero(near):
            other = runs[j]
            if i == j or other.lock == run.lock:
                continue
            if other.parent != run.lock and run.chart != other.chart and distance[j] > reach * .60:
                continue
            score = distance[j] + .20 * reach * (1 - angle[j])
            if other.parent == run.lock:
                score -= .24 * reach
            candidates.append((score, i, int(j)))

    next_run, incoming = {}, set()
    for _, i, j in sorted(candidates):
        if i in next_run or j in incoming:
            continue
        at = j
        while at in next_run and at != i:
            at = next_run[at]
        if at != i:
            next_run[i] = j
            incoming.add(j)

    for i, run in enumerate(runs):
        if i in incoming:
            continue
        centers, sides, normals, sources = [run.center], [run.lateral], [run.normal], [run.lock]
        while i in next_run:
            i = next_run[i]
            run = runs[i]
            side = run.lateral if sides[-1][-1] @ run.lateral[0] >= 0 else -run.lateral
            centers.append(run.center)
            sides.append(side)
            normals.append(run.normal)
            sources.append(run.lock)
        yield np.concatenate(centers), np.concatenate(sides), np.concatenate(normals), sources


def make_strips(doc, max_width):
    positions, normals, uvs, indices, strips = [], [], [], [], []
    cell = float(doc["cell"])
    if not np.isfinite(cell) or cell <= 0:
        raise ValueError("locks.json needs a positive cell size")
    runs = list(measure_runs(doc, cell, max_width))
    for center, lateral, measured_normal, source in join_runs(runs, cell, max_width):
        distinct = np.r_[True, np.linalg.norm(np.diff(center, axis=0), axis=1) > 1e-7]
        center, lateral, measured_normal = center[distinct], lateral[distinct], measured_normal[distinct]
        if len(center) < 3:
            continue
        # A small smooth along the joined run gives the quad rings a single tangent across a seam.
        c = center.copy()
        c[1:-1] = (center[:-2] + 6 * center[1:-1] + center[2:]) / 8
        tangent = unit(np.gradient(c, axis=0))
        width = np.linalg.norm(lateral, axis=1)
        narrow = width < cell * .08
        lateral[narrow] = unit(np.cross(tangent[narrow], measured_normal[narrow])) * (cell * .08)
        # Keep width through joins and use measured arclength for the final point taper and UV.
        dist = np.r_[0.0, np.cumsum(np.linalg.norm(np.diff(c, axis=0), axis=1))]
        if dist[-1] < 1e-7:
            continue
        tip = min(.26 * dist[-1], max(5 * cell, np.median(width) * .65))
        taper = np.sqrt(np.clip((dist[-1] - dist) / tip, 0, 1))
        half = lateral * taper[:, None] * .5
        n = unit(np.cross(lateral, tangent))
        flip = np.sum(n * measured_normal) < 0
        if flip:
            n = -n
        bad_n = np.linalg.norm(n, axis=1) < .5
        n[bad_n] = measured_normal[bad_n]
        n[np.linalg.norm(n, axis=1) < .5] = [0, 0, 1]
        pos = np.stack([c[:-1] - half[:-1], c[:-1] + half[:-1]], axis=1).reshape(-1, 3)
        pos = np.vstack([pos, c[-1]])
        n = np.vstack([np.repeat(n[:-1], 2, axis=0), n[-2]])
        v = dist / dist[-1]
        st = np.vstack([np.c_[np.tile([0., 1.], len(c) - 1), np.repeat(v[:-1], 2)], [.5, 1.]])
        tris = []
        for j in range(0, len(pos) - 3, 2):
            tris.extend([[j, j + 1, j + 2], [j + 1, j + 3, j + 2]])
        tris.append([len(pos) - 3, len(pos) - 2, len(pos) - 1])
        tris = np.asarray(tris, dtype=np.uint32)
        area = np.linalg.norm(np.cross(pos[tris[:, 1]] - pos[tris[:, 0]], pos[tris[:, 2]] - pos[tris[:, 0]]), axis=1)
        if area[-1] <= 1e-10:
            continue
        tris = tris[area > 1e-10]
        if flip:
            tris = tris[:, [0, 2, 1]]
        strips.append({"lock": source[0], "locks": source, "vertex_start": len(positions), "vertices": len(pos),
                       "triangle_start": len(indices), "triangles": len(tris), "length": round(float(dist[-1]), 6)})
        indices.extend(tris + len(positions))
        positions.extend(pos)
        normals.extend(n)
        uvs.extend(st)
    if not strips:
        raise ValueError("no measured lock yielded a nondegenerate card with a pointed tip")
    return (np.asarray(positions, dtype="<f4"), np.asarray(normals, dtype="<f4"),
            np.asarray(uvs, dtype="<f4"), np.asarray(indices, dtype="<u4"), strips)


def starter_atlas():
    """A neutral source sheet with layered fibers and a transparent border."""
    size = ATLAS_SIZE
    rng = np.random.default_rng(11)
    x = np.linspace(0, 1, size, dtype=np.float32)
    fibers = np.zeros((size, size), dtype=np.float32)
    for bands, gain, wiggle in [(28, .15, 3.2), (116, .09, 2.3), (420, .045, 1.5)]:
        profile = rng.standard_normal(bands)
        line = np.interp(x, np.linspace(0, 1, bands), profile)
        phase = np.rint(wiggle * np.sin(x * np.pi * 2) + wiggle * np.sin(x * np.pi * 5)).astype(int)
        ix = (np.arange(size)[None, :] + phase[:, None]).clip(0, size - 1)
        fibers += gain * line[ix].astype(np.float32)
    light = np.clip(.84 + fibers + np.sin(x[:, None] * np.pi) * .20, .4, 1.38)
    rgba = np.empty((size, size, 4), dtype=np.uint8)
    for channel, value in enumerate([153., 127., 99.]):
        rgba[:, :, channel] = np.rint(light * value).clip(0, 255).astype(np.uint8)
    rgba[:, :, 3] = np.rint(255 * np.clip(np.minimum(x, 1 - x) / .015, 0, 1)).astype(np.uint8)
    return Image.fromarray(rgba)


def write_card_glb(path, mesh, png):
    positions, normals, uvs, indices, _ = mesh
    arrays = [positions, normals, uvs, indices.reshape(-1)]
    chunks = [a.tobytes() for a in arrays] + [png]
    accessors = [{"bufferView": i, "componentType": 5126 if i < 3 else 5125,
                  "count": len(a), "type": t}
                 for i, (a, t) in enumerate(zip(arrays, ["VEC3", "VEC3", "VEC2", "SCALAR"]))]
    accessors[0].update(min=positions.min(axis=0).tolist(), max=positions.max(axis=0).tolist())
    doc = {
        "asset": {"version": "2.0", "generator": "GAW lockkit cards"},
        "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"name": "hair", "mesh": 0}],
        "meshes": [{"name": "hair", "extras": {"gaw_strand_uv": "v"},
                    "primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2},
                                    "indices": 3, "material": 0}]}],
        "bufferViews": [{"buffer": 0, "target": 34962 if i < 3 else 34963} for i in range(4)] + [{"buffer": 0}],
        "accessors": accessors,
        "images": [{"name": "hair_cards", "bufferView": 4, "mimeType": "image/png"}],
        "textures": [{"source": 0, "sampler": 0}],
        "samplers": [{"wrapS": 33071, "wrapT": 33071, "magFilter": 9729, "minFilter": 9987}],
        "materials": [{"name": "Hair cards", "alphaMode": "MASK", "alphaCutoff": .5, "doubleSided": True,
                       "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}, "metallicFactor": 0., "roughnessFactor": .8}}],
    }
    glb.save(path, doc, chunks)


def main(argv=None):
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("locks", type=Path)
    cli.add_argument("out_dir", type=Path)
    cli.add_argument("--mode", choices=["cards"], default="cards")
    cli.add_argument("--atlas", type=Path, help="reuse a 4096×4096 RGBA PNG with roots at the top")
    cli.add_argument("--max-width", type=float, help="split broad locks above this width in model units")
    args = cli.parse_args(argv)
    if args.out_dir.exists() and (not args.out_dir.is_dir() or any(args.out_dir.iterdir())):
        cli.error("choose a new or empty output directory")
    try:
        doc = json.loads(args.locks.read_text(encoding="utf-8"))
        if doc.get("gaw_locks") != 1:
            raise ValueError("expected gaw locks schema 1")
        width = float(args.max_width if args.max_width is not None else 48 * doc["cell"])
        if not np.isfinite(width) or width <= 0:
            raise ValueError("--max-width must be positive and finite")
        mesh = make_strips(doc, width)
        if args.atlas:
            with Image.open(args.atlas) as supplied:
                if supplied.format != "PNG" or supplied.size != (ATLAS_SIZE, ATLAS_SIZE) or supplied.mode != "RGBA":
                    raise ValueError("--atlas must be a 4096×4096 RGBA PNG")
                supplied.verify()
            png = args.atlas.read_bytes()
        else:
            stream = io.BytesIO()
            starter_atlas().save(stream, format="PNG")
            png = stream.getvalue()
        args.out_dir.mkdir(parents=True, exist_ok=True)
        # Reserve the output set. An existing file, including one from another run, is an error.
        png_path = args.out_dir / "locks-hd.png"
        with png_path.open("xb") as dest:
            dest.write(png)
        write_card_glb(args.out_dir / "locks-hd.glb", mesh, png)
        report = {"mode": "cards", "atlas_size": ATLAS_SIZE, "atlas": str(args.atlas) if args.atlas else "starter",
                  "measured_locks": len(doc["locks"]), "vertices": len(mesh[0]), "triangles": len(mesh[3]),
                  "pointed_tips": len(mesh[4]), "joined_runs": sum(len(s["locks"]) - 1 for s in mesh[4]),
                  "uv": {"root": 0, "tip": 1, "axis": "v"},
                  "max_width": width, "strips": mesh[4]}
        with (args.out_dir / "build.json").open("x", encoding="utf-8") as dest:
            json.dump(report, dest, indent=2)
        print(f"{len(mesh[4])} pointed cards, {len(mesh[3])} triangles, one {ATLAS_SIZE}² RGBA atlas")
    except (OSError, ValueError, KeyError) as e:
        cli.error(str(e))


if __name__ == "__main__":
    main()
