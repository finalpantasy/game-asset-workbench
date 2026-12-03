"""Tests for lens uv. Run: py -3.14 -B tests/test_uv.py  (or with pytest when available)."""
import io, json, os, struct, subprocess, sys, tempfile, time
from pathlib import Path
import numpy as np
from PIL import Image

HERE = Path(__file__).resolve().parent.parent
LENS = HERE / "lens.py"
REPEAT, CLAMP = 10497, 33071


def lens(*a):
    binary = os.environ.get("GAW_TEST_BIN")
    command = ([binary, "lens", "uv", "--python", sys.executable] if binary
               else [sys.executable, "-B", str(LENS), "uv"])
    r = subprocess.run([*command, *map(str, a)], capture_output=True, text=True, timeout=120)
    return r.returncode, r.stdout, r.stderr


# ---------------------------------------------------------------- tiny GLB writer

def write_glb(path, meshes, image=None, wrap=REPEAT):
    """meshes: list of (name, P (n,3), UV (n,2), tris (m,3)); all use material 0 (textured by `image` RGBA uint8)."""
    blob = bytearray()
    views, accs = [], []

    def add(arr, comp, typ, target=None):
        while len(blob) % 4:
            blob.append(0)
        b = arr.tobytes()
        v = {"buffer": 0, "byteOffset": len(blob), "byteLength": len(b)}
        if target:
            v["target"] = target
        views.append(v)
        blob.extend(b)
        a = {"bufferView": len(views) - 1, "componentType": comp, "count": int(len(arr)), "type": typ}
        if typ == "VEC3":
            a["min"] = arr.min(0).tolist(); a["max"] = arr.max(0).tolist()
        accs.append(a)
        return len(accs) - 1

    gm, nodes = [], []
    for name, P, UV, T in meshes:
        pa = add(np.asarray(P, np.float32), 5126, "VEC3", 34962)
        ta = add(np.asarray(UV, np.float32), 5126, "VEC2", 34962)
        ia = add(np.asarray(T, np.uint32).reshape(-1), 5125, "SCALAR", 34963)
        gm.append({"name": name, "primitives": [{"attributes": {"POSITION": pa, "TEXCOORD_0": ta}, "indices": ia, "material": 0}]})
        nodes.append({"mesh": len(gm) - 1, "name": name})
    j = {"asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": list(range(len(nodes)))}], "nodes": nodes,
         "meshes": gm, "materials": [{"name": "atlas_mat", "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}]}
    if image is not None:
        bio = io.BytesIO(); Image.fromarray(image, "RGBA").save(bio, "PNG")
        while len(blob) % 4:
            blob.append(0)
        views.append({"buffer": 0, "byteOffset": len(blob), "byteLength": len(bio.getvalue())})
        blob.extend(bio.getvalue())
        j["images"] = [{"name": "atlas", "bufferView": len(views) - 1, "mimeType": "image/png"}]
        j["samplers"] = [{"wrapS": wrap, "wrapT": wrap}]
        j["textures"] = [{"source": 0, "sampler": 0}]
    else:
        del j["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]
    while len(blob) % 4:
        blob.append(0)
    j["bufferViews"] = views; j["accessors"] = accs; j["buffers"] = [{"byteLength": len(blob)}]
    js = json.dumps(j).encode()
    js += b" " * (-len(js) % 4)
    out = struct.pack("<III", 0x46546C67, 2, 12 + 8 + len(js) + 8 + len(blob))
    out += struct.pack("<II", len(js), 0x4E4F534A) + js + struct.pack("<II", len(blob), 0x004E4942) + bytes(blob)
    Path(path).write_bytes(out)


def quad(off, size, uv0, uv1, mirror_u=False):
    """3D quad in the z=0 plane (CCW seen from +z) at `off` with (w,h) `size`, mapped to the UV rect uv0..uv1
    unflipped (3D +y = up in the image), or u-mirrored."""
    w, h = size
    P = np.array([[0, 0, 0], [w, 0, 0], [w, h, 0], [0, h, 0]], float) + off
    s = np.array([[0, 0], [1, 0], [1, 1], [0, 1]], float)
    u = uv0[0] + (1 - s[:, 0] if mirror_u else s[:, 0]) * (uv1[0] - uv0[0])
    v = uv1[1] - s[:, 1] * (uv1[1] - uv0[1])
    return P, np.c_[u, v], np.array([[0, 1, 2], [0, 2, 3]])


def merge(*parts):
    Ps, UVs, Ts, n = [], [], [], 0
    for P, UV, T in parts:
        Ps.append(P); UVs.append(UV); Ts.append(T + n); n += len(P)
    return np.concatenate(Ps), np.concatenate(UVs), np.concatenate(Ts)


def scene(path, wrap=REPEAT):
    a = merge(quad([0, 0, 0], (1, 1), (0.125, 0.125), (0.375, 0.375)),                 # A island 0 (overlaps B0)
              quad([2, 0, 0], (1, 1), (0.625, 0.125), (0.875, 0.375), mirror_u=True),  # A island 1 flipped
              quad([4, 0, 0], (1, 1), (1.125, 0.625), (1.375, 0.875)))                 # A island 2 outside 0..1
    b = merge(quad([0, 5, 0], (1, 1), (0.25, 0.25), (0.5, 0.5)),                       # B island 0 overlaps A0
              quad([2, 5, 0], (1, 1), (0.625, 0.625), (0.875, 0.6875)),                # B island 1 stretched 4:1
              quad([4, 5, 0], (1, 14 / 64), (0.625, 178 / 256), (0.875, 0.75)))        # B island 2, 2 px from B1
    cP, cU, cT = quad([0, 9, 0], (1, 1), (0.875, 0.875), (0.9375, 0.9375))            # C: 16 px/unit vs 64
    cP = np.r_[cP, [[3, 9, 0], [4, 9, 0], [3, 10, 0]]]
    cU = np.r_[cU, [[0.05, 0.9], [0.1, 0.9], [0.15, 0.9]]]                             # zero-area UV triangle
    cT = np.r_[cT, [[4, 5, 6]]]
    img = np.zeros((256, 256, 4), np.uint8)
    img[..., :3] = 128
    img[32:96, 32:96, 3] = 255
    img[0:64, 240:256, 3] = 255                                                        # painted, never sampled
    write_glb(path, [("mesh_a", *a), ("mesh_b", *b), ("mesh_c", cP, cU, cT)], img, wrap)


def findings(out_dir):
    return json.loads((Path(out_dir) / "report.json").read_text())["findings"]


def pick(fs, *words, sev=None):
    hits = [f for f in fs if all(w in (f["where"] + " " + f["what"]) for w in words) and (sev is None or f["sev"] == sev)]
    assert hits, (words, [f["where"] + ": " + f["what"] for f in fs])
    return hits[0]


def near(box, want, tol=1):
    return box is not None and all(abs(a - b) <= tol for a, b in zip(box, want))


def test_synthetic_layout():
    t = Path(tempfile.mkdtemp())
    scene(t / "s.glb")
    rc, out, err = lens(t / "s.glb", "--out-dir", t / "o")
    assert rc == 0, err
    assert len(out.splitlines()) <= 40
    fs = findings(t / "o")
    f = pick(fs, "mesh_a island 0", "mesh_b island 0", "shared by two meshes", sev="error")
    assert f["box"] == [64, 64, 96, 96] and f["metric"] == 1024, f
    f = pick(fs, "mesh_a island 1", "flipped UV island")
    assert near(f["box"], [160, 32, 224, 96]), f
    f = pick(fs, "mesh_a island 2", "outside 0..1", "repeat", sev="info")
    assert near(f["box"], [288, 160, 352, 224]), f
    f = pick(fs, "mesh_b island 1", "stretched 4.0:1", sev="warn")
    assert near(f["box"], [160, 160, 224, 176]), f
    f = pick(fs, "mesh_b island 1", "mesh_b island 2", "2px apart", sev="warn")
    assert near(f["box"], [160, 175, 224, 179]), f
    f = pick(fs, "mesh_c", "zero UV area", sev="warn")
    assert near(f["box"], [12, 230, 39, 231], 1), f
    pick(fs, "texel density", "mismatch", sev="warn")
    f = pick(fs, "unused paint", sev="info")
    assert f["box"] == [240, 0, 256, 64] and f["metric"] == 1024, f
    # no false positives: only the planted cross-mesh pair, nothing flags mesh_a island 0 as flipped
    assert sum(1 for x in fs if x["sev"] == "error") == 1
    assert not any("mesh_a island 0" in x["where"] and "flipped" in x["what"] for x in fs)
    rep = json.loads((t / "o" / "report.json").read_text())
    at = rep["data"]["atlases"][0]
    assert at["cross_mesh_texels"] == 1024 and at["islands"] == 8, at["islands"]
    d = rep["data"]["density_px_per_unit"]
    assert abs(d["atlas mesh_a"] - 64) < 0.01, d
    for n in ("overview.png", "owner.png"):
        im = Image.open(t / "o" / n)
        assert max(im.size) <= 1024
    own = np.asarray(Image.open(t / "o" / "owner.png"))
    assert own.shape[:2] == (256, 256) and tuple(own[80, 80]) == (255, 0, 0) and own[10, 10].sum() == 0
    assert tuple(own[40, 40]) != tuple(own[100, 100])          # mesh_a vs mesh_b colors


def test_clamped_out_of_range_is_warn():
    t = Path(tempfile.mkdtemp())
    scene(t / "s.glb", wrap=CLAMP)
    rc, out, err = lens(t / "s.glb", "--out-dir", t / "o")
    assert rc == 0, err
    pick(findings(t / "o"), "mesh_a island 2", "clamped", sev="warn")


def test_probe():
    t = Path(tempfile.mkdtemp())
    scene(t / "s.glb")
    rc, out, err = lens(t / "s.glb", "--probe", "80,80", "--out-dir", t / "o")
    assert rc == 0, err
    assert "owners=2" in out and "mesh_a" in out and "mesh_b" in out and "[error]" in out, out
    rc, out, err = lens(t / "s.glb", "--probe", "40,40", "--json")
    j = json.loads(out)
    assert any("owners=1" == h for h in j["headline"]), j
    f = j["findings"][0]
    assert "mesh_a" in f["what"] and "island 0" in f["what"]
    assert "pos=(0.1328,0.8672,0)" in f["what"], f["what"]
    rc, out, err = lens(t / "s.glb", "--probe", "5,5")
    assert "owners=0" in out and "no triangle samples" in out


def test_mirror_stack_and_fold():
    t = Path(tempfile.mkdtemp())
    # two separate islands in one mesh: same UV rect, second is the 3D mirror (x -> -x, winding kept outward)
    P1, U1, T1 = quad([0, 0, 0], (1, 1), (0.25, 0.25), (0.5, 0.5))
    P2, U2, T2 = quad([0, 0, 0], (1, 1), (0.25, 0.25), (0.5, 0.5))
    P2 = P2 * [-1, 1, 1] + [-0.5, 0, 0]
    T2 = T2[:, ::-1]
    # one island that folds: two triangles share vertex O (same position + UV), same UVs, same facing
    O = [0, 0, 5]
    P3 = np.array([O, [1, 0, 5], [0, 1, 5], [1, 0, 6], [0, 1, 6]], float)
    U3 = np.array([[0.625, 0.375], [0.875, 0.375], [0.625, 0.125], [0.875, 0.375], [0.625, 0.125]])
    T3 = np.array([[0, 1, 2], [0, 3, 4]])
    m = merge((P1, U1, T1), (P2, U2, T2), (P3, U3, T3))
    img = np.full((128, 128, 4), 255, np.uint8)
    write_glb(t / "m.glb", [("body", *m)], img)
    rc, out, err = lens(t / "m.glb", "--out-dir", t / "o")
    assert rc == 0, err
    fs = findings(t / "o")
    f = pick(fs, "body island 0", "body island 1", "stacked mirrored", sev="info")
    assert f["box"] == [32, 32, 64, 64], f
    f = pick(fs, "body island 2", "folds over itself", sev="warn")
    assert near(f["box"], [80, 16, 112, 48], 1), f
    assert not any(x["sev"] == "error" for x in fs)


def test_50k_triangles_at_2048():
    t = Path(tempfile.mkdtemp())
    n = 160
    g = np.linspace(0, 1, n + 1)
    xx, yy = np.meshgrid(g, g)
    P = np.c_[xx.ravel(), yy.ravel(), np.sin(xx.ravel() * 6) * 0.1]
    UV = np.c_[xx.ravel(), 1 - yy.ravel()] * 0.98 + 0.01
    i = np.arange(n)[:, None] * (n + 1) + np.arange(n)[None, :]
    i = i.ravel()
    T = np.r_[np.c_[i, i + 1, i + n + 2], np.c_[i, i + n + 2, i + n + 1]]
    write_glb(t / "g.glb", [("grid", P, UV, T)], np.full((2048, 2048, 4), 200, np.uint8))
    t0 = time.time()
    rc, out, err = lens(t / "g.glb", "--out-dir", t / "o")
    dt = time.time() - t0
    assert rc == 0, err
    assert "tris=51200" in out and "islands=1" in out, out
    rep = json.loads((t / "o" / "report.json").read_text())
    assert rep["data"]["atlases"][0]["overlap_texels"] == 0
    assert 94 < rep["data"]["atlases"][0]["covered_pct"] < 97
    print(f"  50k tris @2048: {dt:.2f}s")


if __name__ == "__main__":
    for k, v in list(globals().items()):
        if k.startswith("test_"):
            v(); print("ok", k)
    print("all passed")
