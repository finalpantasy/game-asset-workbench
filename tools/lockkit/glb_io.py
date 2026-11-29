"""Minimal GLB reader/writer (pure Python + numpy). Keeps every unchanged byte range intact.

Copied from experiments/claude-zidane-sections-v1/scripts/glb_io_v1.py so lockkit stands alone.
"""
import json
import struct

import numpy as np

CT = {5120: np.int8, 5121: np.uint8, 5122: np.int16, 5123: np.uint16, 5125: np.uint32, 5126: np.float32}
NC = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4, "MAT4": 16}


def load(path):
    b = open(path, "rb").read()
    magic, ver, _ = struct.unpack("<III", b[:12])
    assert magic == 0x46546C67 and ver == 2
    jl, _ = struct.unpack("<II", b[12:20])
    j = json.loads(b[20:20 + jl])
    o = 20 + jl
    bl, _ = struct.unpack("<II", b[o:o + 8])
    return j, bytearray(b[o + 8:o + 8 + bl])


def view_bytes(j, binbuf, vi):
    v = j["bufferViews"][vi]
    s = v.get("byteOffset", 0)
    return bytes(binbuf[s:s + v["byteLength"]])


def accessor(j, binbuf, ai, *, normalized=False):
    a = j["accessors"][ai]
    if "sparse" in a:
        raise ValueError(f"accessor {ai}: sparse values are not supported by lockkit")
    v = j["bufferViews"][a["bufferView"]]
    dt = np.dtype(CT[a["componentType"]]).newbyteorder("<")
    n = NC[a["type"]]
    off = a.get("byteOffset", 0)
    stride = v.get("byteStride", dt.itemsize * n)
    data = view_bytes(j, binbuf, a["bufferView"])
    arr = np.ndarray((a["count"], n), dtype=dt, buffer=data, offset=off,
                     strides=(stride, dt.itemsize)).copy()
    if normalized and a.get("normalized") and dt.kind in "iu":
        arr = np.maximum(arr.astype(np.float32) / np.iinfo(dt).max, -1)
    return arr if n > 1 else arr[:, 0]


def save(path, j, chunks):
    """chunks: list of bytes, one per bufferView in order; rebuilds offsets with 4-byte alignment."""
    out = bytearray()
    for i, c in enumerate(chunks):
        while len(out) % 4:
            out += b"\0"
        j["bufferViews"][i]["byteOffset"] = len(out)
        j["bufferViews"][i]["byteLength"] = len(c)
        out += c
    while len(out) % 4:
        out += b"\0"
    j["buffers"] = [{"byteLength": len(out)}]
    js = json.dumps(j, separators=(",", ":")).encode()
    while len(js) % 4:
        js += b" "
    total = 12 + 8 + len(js) + 8 + len(out)
    with open(path, "wb") as f:
        f.write(struct.pack("<III", 0x46546C67, 2, total))
        f.write(struct.pack("<II", len(js), 0x4E4F534A))
        f.write(js)
        f.write(struct.pack("<II", len(out), 0x004E4942))
        f.write(out)


def all_views(j, binbuf):
    return [view_bytes(j, binbuf, i) for i in range(len(j["bufferViews"]))]
