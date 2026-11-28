"""Write a self-authored textured crate and a replacement atlas; Python standard library only."""
import argparse
import json
from pathlib import Path
import struct
import zlib

SIZE = 64
PAINT = (6, 6, 14, 14)


def png_chunk(tag, data):
    return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))


def atlas(edited=False):
    rows = bytearray()
    for y in range(SIZE):
        rows.append(0)
        for x in range(SIZE):
            shade = 12 if (x // 4 + y // 4) % 2 == 0 else 0
            rgb = (126 + x // 2 + shade, 82 + y // 2 + shade, 38 + shade)
            if edited and PAINT[0] <= x < PAINT[2] and PAINT[1] <= y < PAINT[3]:
                rgb = (33, 155, 184)
            rows.extend((*rgb, 255))
    return (b"\x89PNG\r\n\x1a\n" + png_chunk(b"IHDR", struct.pack(">IIBBBBB", SIZE, SIZE, 8, 6, 0, 0, 0))
            + png_chunk(b"IDAT", zlib.compress(rows)) + png_chunk(b"IEND", b""))


def model_bytes():
    corners = [(-1, -1, -1), (1, -1, -1), (1, 1, -1), (-1, 1, -1),
               (-1, -1, 1), (1, -1, 1), (1, 1, 1), (-1, 1, 1)]
    faces = [(4, 5, 6, 7), (1, 0, 3, 2), (0, 4, 7, 3), (5, 1, 2, 6), (3, 7, 6, 2), (0, 1, 5, 4)]
    coords = [coordinate for face in faces for vertex in face for coordinate in corners[vertex]]
    uvs = []
    triangles = []
    for face in range(len(faces)):
        left, top = 2 + 20 * (face % 3), 2 + 20 * (face // 3)
        uvs.extend(value / SIZE for x, y in ((left, top + 16), (left + 16, top + 16),
                                           (left + 16, top), (left, top)) for value in (x, y))
        triangles.extend(face * 4 + index for index in (0, 1, 2, 0, 2, 3))
    binary = bytearray()
    views = []
    for data, target in ((struct.pack("<72f", *coords), 34962), (struct.pack("<48f", *uvs), 34962),
                         (struct.pack("<36H", *triangles), 34963), (atlas(), None)):
        binary.extend(bytes(-len(binary) % 4))
        entry = {"buffer": 0, "byteOffset": len(binary), "byteLength": len(data)}
        if target is not None:
            entry["target"] = target
        views.append(entry)
        binary.extend(data)
    document = {
        "asset": {"version": "2.0", "generator": "GAW procedural portability fixture"}, "scene": 0,
        "scenes": [{"nodes": [0]}], "nodes": [{"name": "Crate", "mesh": 0}],
        "meshes": [{"name": "Crate", "primitives": [
            {"attributes": {"POSITION": 0, "TEXCOORD_0": 1}, "indices": 2, "material": 0}]}],
        "accessors": [{"bufferView": 0, "componentType": 5126, "count": 24, "type": "VEC3",
                       "min": [-1, -1, -1], "max": [1, 1, 1]},
                      {"bufferView": 1, "componentType": 5126, "count": 24, "type": "VEC2"},
                      {"bufferView": 2, "componentType": 5123, "count": 36, "type": "SCALAR"}],
        "materials": [{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}, "metallicFactor": 0}}],
        "textures": [{"source": 0}], "images": [{"name": "crate.png", "bufferView": 3, "mimeType": "image/png"}],
        "bufferViews": views, "buffers": [{"byteLength": len(binary)}],
    }
    encoded = json.dumps(document, separators=(",", ":")).encode()
    encoded += b" " * (-len(encoded) % 4)
    binary.extend(bytes(-len(binary) % 4))
    return (struct.pack("<4sIIII", b"glTF", 2, 28 + len(encoded) + len(binary), len(encoded), 0x4E4F534A)
            + encoded + struct.pack("<II", len(binary), 0x004E4942) + binary)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    out = parser.parse_args().directory
    out.mkdir()
    (out / "stock.glb").write_bytes(model_bytes())
    (out / "crate-paint.png").write_bytes(atlas(edited=True))


if __name__ == "__main__":
    main()
