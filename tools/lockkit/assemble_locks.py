"""Put the built strands on the stock model, skinned like stock's hair, ready for `gaw fbx`.

Run (system Python with numpy, Pillow):
    python assemble_locks.py STOCK.glb MEASURE_DIR BUILD_DIR OUT.glb
- The measured hair triangles (locks.json hair_tris) leave the head mesh. Everything else in
  STOCK keeps its bytes, the overlay meshes and the blink sheet included.
- The strands (BUILD_DIR/locks-hd.glb, painted BUILD_DIR/locks-hd.png) become a new mesh,
  HAIR_NAME, after the head. Memoria reads one material per mesh and wires the blink by mesh
  index, so a separate mesh keeps the head at its stock index with its stock material.
- Weights: stock's hair is rigid on one joint (checked here: every hair vertex has the same
  joints and weights). Every strand vertex gets exactly those.
- Push-out: strand vertices that sit just behind the face, ears or neck move PUSH_GAP in front
  of the nearest non-hair surface (stock's cards sat on the skin; tubes have thickness).
Writes OUT.glb and OUT.report.json.
"""
import copy
import io
import json
import os
import sys

import numpy as np
from PIL import Image
from scipy.spatial import cKDTree

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import glb_io as g  # noqa: E402

HAIR_NAME = "mesh2"
IMAGE_NAME = "98_2"      # gaw fbx writes the texture as IMAGE_NAME.png
PUSH_GAP = 0.004         # model units in front of the skin
PUSH_DEPTH = 0.05        # only vertices at most this far behind the skin move
PUSH_REACH = 0.06        # ... and this close to it
SAMPLES = 6              # barycentric grid per skin triangle for the push-out surface


def skin_surface(j, b, skip_tris):
    """Points and outward normals on every non-hair, non-battle mesh (rest pose)."""
    pts, nrm = [], []
    for mi, m in enumerate(j["meshes"]):
        if m.get("name", "").startswith("battle_model"):
            continue
        for pr in m["primitives"]:
            P = g.accessor(j, b, pr["attributes"]["POSITION"]).astype(float)
            T = g.accessor(j, b, pr["indices"]).reshape(-1, 3).astype(np.int64)
            if mi in skip_tris:
                T = np.delete(T, skip_tris[mi], 0)
            a, c1, c2 = P[T[:, 0]], P[T[:, 1]], P[T[:, 2]]
            fn = np.cross(c1 - a, c2 - a)
            fn /= np.maximum(np.linalg.norm(fn, axis=1, keepdims=True), 1e-14)
            n = SAMPLES
            for i in range(n + 1):
                for k in range(n + 1 - i):
                    pts.append(a * (1 - (i + k) / n) + c1 * (i / n) + c2 * (k / n))
                    nrm.append(fn)
    pts, nrm = np.concatenate(pts), np.concatenate(nrm)
    # Make normals point away from the body's vertical axis (the stock meshes are double-sided).
    ax = np.c_[np.zeros(len(pts)), pts[:, 1], np.zeros(len(pts))]
    nrm *= np.sign(((pts - ax) * nrm).sum(1) + 1e-12)[:, None]
    return pts, nrm


def main():
    stock, measure_dir, build_dir, out = sys.argv[1:5]
    for kv in sys.argv[5:]:  # KEY=VALUE overrides any parameter above
        k, v = kv.split("=", 1)
        assert k in globals() and k.isupper(), f"unknown parameter {k}"
        globals()[k] = type(globals()[k])(float(v))
    doc = json.load(open(os.path.join(measure_dir, "locks.json"), encoding="utf-8"))
    j, b = g.load(stock)
    views = g.all_views(j, b)
    hm = doc["mesh"]
    head = j["meshes"][hm]["primitives"][0]
    A = head["attributes"]
    T = g.accessor(j, b, head["indices"]).reshape(-1, 3)
    hair = np.array(doc["hair_tris"], int)
    assert len(T) == doc["mesh_tris"], "head triangle count differs from the measurement"
    JO = g.accessor(j, b, A["JOINTS_0"])
    W = g.accessor(j, b, A["WEIGHTS_0"])
    hv = np.unique(T[hair])
    assert (JO[hv] == JO[hv[0]]).all() and np.allclose(W[hv], W[hv[0]]), "stock hair is not rigid on one joint set"
    rep = {"stock": stock, "build": build_dir, "head_tris_before": int(len(T)), "hair_tris_removed": int(len(hair)),
           "hair_joints": JO[hv[0]].tolist(), "hair_weights": W[hv[0]].tolist()}

    pts, nrm = skin_surface(j, b, {hm: hair})  # read before any accessor below points at new views

    # ---- head without its hair: a new index view, so nothing else that shares bytes changes
    keep = np.delete(T, hair, 0).reshape(-1).astype(np.uint32)
    views.append(keep.tobytes())
    j["bufferViews"].append({"buffer": 0, "byteOffset": 0, "byteLength": len(views[-1]), "target": 34963})
    acc = copy.deepcopy(j["accessors"][head["indices"]])
    acc.update(bufferView=len(j["bufferViews"]) - 1, componentType=5125, count=int(keep.size))
    acc.pop("byteOffset", None)
    acc.pop("min", None)
    acc.pop("max", None)
    j["accessors"].append(acc)
    head["indices"] = len(j["accessors"]) - 1

    # ---- strands
    cj, cb = g.load(os.path.join(build_dir, "locks-hd.glb"))
    cp = cj["meshes"][0]["primitives"][0]
    P = g.accessor(cj, cb, cp["attributes"]["POSITION"]).astype(np.float64)
    N = g.accessor(cj, cb, cp["attributes"]["NORMAL"]).astype(np.float32)
    UV = g.accessor(cj, cb, cp["attributes"]["TEXCOORD_0"]).astype(np.float32)
    TI = g.accessor(cj, cb, cp["indices"]).astype(np.uint32)

    kd = cKDTree(pts)
    X = P.copy()
    moved = np.zeros(len(X), bool)
    for _ in range(4):
        d, k = kd.query(X)
        depth = ((pts[k] - X) * nrm[k]).sum(1)  # > 0: behind the skin
        hit = (depth > -PUSH_GAP) & (depth < PUSH_DEPTH) & (d < PUSH_REACH)
        X[hit] += nrm[k][hit] * (depth[hit] + PUSH_GAP)[:, None]
        moved |= hit
    d, k = kd.query(X)
    depth = ((pts[k] - X) * nrm[k]).sum(1)
    rep["pushout"] = {"verts_moved": int(moved.sum()), "verts": int(len(X)),
                      "max_move": round(float(np.linalg.norm(X - P, axis=1).max()), 4),
                      "still_behind": int(((depth > 0.001) & (d < 0.03)).sum())}
    X = X.astype(np.float32)

    def add(arr, ctype, typ, target=None, minmax=False):
        arr = np.ascontiguousarray(arr)
        views.append(arr.tobytes())
        v = {"buffer": 0, "byteOffset": 0, "byteLength": len(views[-1])}
        if target:
            v["target"] = target
        j["bufferViews"].append(v)
        a = {"bufferView": len(j["bufferViews"]) - 1, "componentType": ctype,
             "count": int(arr.shape[0]), "type": typ}
        if minmax:
            a["min"], a["max"] = arr.min(0).tolist(), arr.max(0).tolist()
        j["accessors"].append(a)
        return len(j["accessors"]) - 1
    jct = j["accessors"][A["JOINTS_0"]]["componentType"]
    jdt = {5121: np.uint8, 5123: np.uint16}[jct]
    attrs = {
        "POSITION": add(X, 5126, "VEC3", 34962, True),
        "NORMAL": add(N, 5126, "VEC3", 34962),
        "TEXCOORD_0": add(UV, 5126, "VEC2", 34962),
        "JOINTS_0": add(np.tile(JO[hv[0]], (len(X), 1)).astype(jdt), jct, "VEC4", 34962),
        "WEIGHTS_0": add(np.tile(W[hv[0]], (len(X), 1)).astype(np.float32), 5126, "VEC4", 34962),
    }
    idx = add(TI, 5125, "SCALAR", 34963)

    png = open(os.path.join(build_dir, "locks-hd.png"), "rb").read()
    Image.open(io.BytesIO(png)).verify()
    views.append(png)
    j["bufferViews"].append({"buffer": 0, "byteOffset": 0, "byteLength": len(png)})
    j["images"].append({"name": IMAGE_NAME, "bufferView": len(j["bufferViews"]) - 1, "mimeType": "image/png"})
    j.setdefault("samplers", []).append({"magFilter": 9729, "minFilter": 9987, "wrapS": 33071, "wrapT": 33071})
    j["textures"].append({"source": len(j["images"]) - 1, "sampler": len(j["samplers"]) - 1})
    mat = copy.deepcopy(j["materials"][head["material"]])
    mat["name"] = f"{HAIR_NAME}_mat0"
    mat["pbrMetallicRoughness"]["baseColorTexture"] = {"index": len(j["textures"]) - 1}
    j["materials"].append(mat)
    j["meshes"].append({"name": HAIR_NAME, "primitives": [{"attributes": attrs, "indices": idx, "mode": 4,
                                                           "material": len(j["materials"]) - 1}]})

    # ---- node: a sibling of the head's node, same skin
    hn = next(i for i, n in enumerate(j["nodes"]) if n.get("mesh") == hm)
    node = {k: copy.deepcopy(v) for k, v in j["nodes"][hn].items() if k != "children"}
    node.update(name=HAIR_NAME, mesh=len(j["meshes"]) - 1)
    j["nodes"].append(node)
    ni = len(j["nodes"]) - 1
    parent = next((p for p in j["nodes"] if hn in p.get("children", [])), None)
    if parent is not None:
        parent["children"].append(ni)
    else:
        for sc in j["scenes"]:
            if hn in sc["nodes"]:
                sc["nodes"].append(ni)
    g.save(out, j, views)
    rep.update(out=out, strand_verts=int(len(X)), strand_tris=int(len(TI) // 3), head_tris_after=int(keep.size // 3),
               image=IMAGE_NAME, mesh=HAIR_NAME)
    json.dump(rep, open(out + ".report.json", "w"), indent=1)
    print("[lk] assembled", json.dumps(rep))


if __name__ == "__main__":
    main()
