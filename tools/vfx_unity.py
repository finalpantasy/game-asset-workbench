"""Build the optional legacy Unity mesh source and white-alpha shape textures."""

import math
import struct
import zlib


def smoothstep(low, high, value):
    t = min(1, max(0, (value - low) / (high - low)))
    return t * t * (3 - 2 * t)


def coverage(shape, u, v):
    edge = abs(2 * v - 1)
    if shape == "glow":
        return max(0, 1 - math.hypot(2 * u - 1, edge))
    if shape == "spark":
        cap = smoothstep(0, 0.12, min(u, 1 - u))
        return (1 - smoothstep(0.6, 1, edge)) * cap
    core = math.exp(-edge * edge * 37)
    aura = math.exp(-edge * edge * 5) * (1 - smoothstep(0.8, 1, edge))
    stripe = min(1, core * 0.7 + aura * 0.48)
    return stripe * (0.12 + 0.88 * u) if shape == "ribbon" else stripe


def shape_texture(shape):
    size = 64
    stride = size - 1
    rows = bytearray()
    for y in range(size):
        rows.append(0)
        for x in range(size):
            alpha = round(255 * coverage(shape, x / stride, y / stride))
            rows.extend((255, 255, 255, alpha))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    header = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) +
            chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


def mesh_export(root, layer_count, namespace):
    source = "GawUnityParticleMesh.cs"
    textures = {name: f"unity-{name}.png" for name in ("spark", "glow", "ribbon", "ring")}
    adapter = (root / "vfx_unity_mesh.cs").read_text(encoding="utf-8")
    files = {source: adapter.replace("namespace GawVfx", "namespace " + namespace, 1)}
    files.update({path: shape_texture(name) for name, path in textures.items()})
    report = {"source": source, "textures": textures, "namespace": namespace,
              "layer_count": layer_count, "max_vertices_per_batch": 65535}
    return files, report
