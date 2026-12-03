"""Shared core for GAW lens: token-budgeted digests of game assets.

Every lens command follows one contract:
  * reads inputs read-only, writes only into --out-dir (new or empty folder, optional)
  * prints at most --budget lines to stdout: a headline, then ranked findings
  * writes the full detail to <out-dir>/report.json (and PNGs) for drill-down
  * exit 0 = ran (findings may exist), 1 = gate failed (--fail-on), 2 = usage / input error

Commands are modules named lens_<cmd>.py exposing:
  HELP = "one line"
  def add_args(p: argparse.ArgumentParser) -> None
  def run(args, rep: Report) -> None
"""
from __future__ import annotations

import json
import struct
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

import numpy as np

SEV_ORDER = {"error": 0, "warn": 1, "info": 2}


class LensError(Exception):
    """Input or usage problem: printed as one line, exit 2."""


# ---------------------------------------------------------------- report

@dataclass
class Finding:
    sev: str            # error | warn | info
    where: str          # mesh/material/image/face name or "file:x,y"
    what: str           # short plain statement
    metric: float | None = None
    box: list | None = None   # [x0, y0, x1, y1] in the named image/atlas pixel space, optional
    extra: dict = field(default_factory=dict)

    def line(self) -> str:
        m = "" if self.metric is None else f" ({_num(self.metric)})"
        b = "" if self.box is None else " box=" + ",".join(str(int(v)) for v in self.box)
        return f"[{self.sev}] {self.where}: {self.what}{m}{b}"


def _num(v: float) -> str:
    if isinstance(v, (int, np.integer)) or (isinstance(v, float) and v.is_integer() and abs(v) < 1e9):
        return str(int(v))
    return f"{v:.3g}"


class Report:
    def __init__(self, command: str, out_dir: Path | None, budget: int = 40):
        self.command = command
        self.out_dir = out_dir
        self.budget = budget
        self.headline: list[str] = []      # short "key=value" facts, printed first
        self.findings: list[Finding] = []
        self.data: dict[str, Any] = {}     # full detail, only in report.json
        self.files: list[str] = []         # written artifacts (relative to out_dir)

    # facts are compact key=value pairs joined on one or two lines
    def fact(self, key: str, value: Any) -> None:
        if isinstance(value, float):
            value = _num(value)
        self.headline.append(f"{key}={value}")

    def add(self, sev: str, where: str, what: str, metric=None, box=None, **extra) -> None:
        if sev not in SEV_ORDER:
            raise ValueError(sev)
        self.findings.append(Finding(sev, where, what, metric, box, extra))

    def path(self, name: str) -> Path:
        """Path for an output artifact; None-safe callers should check rep.out_dir first."""
        if self.out_dir is None:
            raise LensError("this output needs --out-dir")
        p = self.out_dir / name
        p.parent.mkdir(parents=True, exist_ok=True)
        self.files.append(name)
        return p

    def sorted_findings(self) -> list[Finding]:
        return sorted(self.findings, key=lambda f: (SEV_ORDER[f.sev], -(abs(f.metric) if f.metric is not None else 0)))

    def counts(self) -> dict[str, int]:
        c = {"error": 0, "warn": 0, "info": 0}
        for f in self.findings:
            c[f.sev] += 1
        return c

    def render_text(self) -> str:
        head = f"lens {self.command}: " + " ".join(self.headline) if self.headline else f"lens {self.command}"
        lines = [x.strip() for x in head.split(" | ")]   # "| name: ..." facts start their own line
        c = self.counts()
        lines.append(f"findings: {c['error']} error, {c['warn']} warn, {c['info']} info")
        room = max(self.budget - len(lines) - 2, 0)
        fs = self.sorted_findings()
        for f in fs[:room]:
            lines.append(f.line())
        if len(fs) > room:
            lines.append(f"... {len(fs) - room} more in report.json")
        if self.out_dir is not None:
            arts = [x for x in self.files if x != "report.json"]
            lines.append(f"out: {self.out_dir}" + (" [" + ", ".join(arts[:6]) + (" ..." if len(arts) > 6 else "") + "]" if arts else ""))
        return "\n".join(lines[: self.budget])

    def to_json(self) -> dict:
        return {
            "command": self.command,
            "headline": self.headline,
            "counts": self.counts(),
            "findings": [
                {k: v for k, v in {"sev": f.sev, "where": f.where, "what": f.what, "metric": f.metric,
                                   "box": f.box, **f.extra}.items() if v is not None and v != {}}
                for f in self.sorted_findings()
            ],
            "data": self.data,
            "files": self.files,
        }

    def write(self) -> None:
        if self.out_dir is None:
            return
        self.out_dir.mkdir(parents=True, exist_ok=True)
        if "report.json" not in self.files:
            self.files.append("report.json")
        (self.out_dir / "report.json").write_text(json.dumps(self.to_json(), indent=1, default=_jsonable), encoding="utf-8")


def _jsonable(o):
    if isinstance(o, np.generic):
        return o.item()
    if isinstance(o, np.ndarray):
        return o.tolist()
    if isinstance(o, Path):
        return str(o)
    raise TypeError(type(o))


def prepare_out_dir(p: str | None) -> Path | None:
    if not p:
        return None
    d = Path(p).resolve()
    if d.exists() and any(d.iterdir()):
        raise LensError(f"--out-dir must be new or empty: {d}")
    d.mkdir(parents=True, exist_ok=True)
    return d


def need_file(p: str, exts: tuple[str, ...] | None = None) -> Path:
    q = Path(p)
    if not q.is_file():
        raise LensError(f"not a file: {p}")
    if exts and q.suffix.lower() not in exts:
        raise LensError(f"expected {'/'.join(exts)}: {p}")
    return q


# ---------------------------------------------------------------- glTF / GLB

_CT = {5120: np.int8, 5121: np.uint8, 5122: np.int16, 5123: np.uint16, 5125: np.uint32, 5126: np.float32}
_NC = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4, "MAT2": 4, "MAT3": 9, "MAT4": 16}


class Gltf:
    """Minimal read-only glTF 2.0 reader (.glb or .gltf with external/data-URI buffers)."""

    def __init__(self, path: str | Path):
        self.path = Path(path)
        raw = self.path.read_bytes()
        self.bin: bytes | None = None
        if raw[:4] == b"glTF":
            _, _, total = struct.unpack_from("<III", raw, 0)
            off = 12
            self.json: dict = {}
            while off < min(total, len(raw)):
                clen, ctype = struct.unpack_from("<II", raw, off)
                chunk = raw[off + 8: off + 8 + clen]
                if ctype == 0x4E4F534A:
                    self.json = json.loads(chunk.decode("utf-8"))
                elif ctype == 0x004E4942:
                    self.bin = chunk
                off += 8 + clen
        else:
            self.json = json.loads(raw.decode("utf-8"))
        self._buffers: dict[int, bytes] = {}
        self._acc_cache: dict[int, np.ndarray] = {}

    def j(self, key: str) -> list:
        return self.json.get(key, [])

    def buffer(self, i: int) -> bytes:
        if i not in self._buffers:
            b = self.j("buffers")[i]
            uri = b.get("uri")
            if uri is None:
                if self.bin is None:
                    raise LensError("GLB buffer missing BIN chunk")
                self._buffers[i] = self.bin
            elif uri.startswith("data:"):
                import base64
                self._buffers[i] = base64.b64decode(uri.split(",", 1)[1])
            else:
                from urllib.parse import unquote
                self._buffers[i] = (self.path.parent / unquote(uri)).read_bytes()
        return self._buffers[i]

    def view_bytes(self, vi: int) -> bytes:
        v = self.j("bufferViews")[vi]
        buf = self.buffer(v["buffer"])
        o = v.get("byteOffset", 0)
        return buf[o: o + v["byteLength"]]

    def accessor(self, ai: int) -> np.ndarray:
        """Accessor as float32/int array of shape (count, ncomp); normalized ints become floats."""
        if ai in self._acc_cache:
            return self._acc_cache[ai]
        a = self.j("accessors")[ai]
        dt = np.dtype(_CT[a["componentType"]])
        nc = _NC[a["type"]]
        count = a["count"]
        if "bufferView" in a:
            v = self.j("bufferViews")[a["bufferView"]]
            buf = self.buffer(v["buffer"])
            base = v.get("byteOffset", 0) + a.get("byteOffset", 0)
            stride = v.get("byteStride") or dt.itemsize * nc
            if stride == dt.itemsize * nc:
                arr = np.frombuffer(buf, dtype=dt, count=count * nc, offset=base).reshape(count, nc)
            else:
                arr = np.lib.stride_tricks.as_strided(
                    np.frombuffer(buf, dtype=np.uint8, offset=base, count=stride * (count - 1) + dt.itemsize * nc).view(np.uint8),
                    shape=(count, nc * dt.itemsize), strides=(stride, 1)).copy().view(dt).reshape(count, nc)
        else:
            arr = np.zeros((count, nc), dt)
        sp = a.get("sparse")
        if sp:
            arr = arr.copy()
            idt = np.dtype(_CT[sp["indices"]["componentType"]])
            iv = self.j("bufferViews")[sp["indices"]["bufferView"]]
            idx = np.frombuffer(self.buffer(iv["buffer"]), idt, sp["count"], iv.get("byteOffset", 0) + sp["indices"].get("byteOffset", 0))
            vv = self.j("bufferViews")[sp["values"]["bufferView"]]
            vals = np.frombuffer(self.buffer(vv["buffer"]), dt, sp["count"] * nc, vv.get("byteOffset", 0) + sp["values"].get("byteOffset", 0)).reshape(-1, nc)
            arr[idx] = vals
        if a.get("normalized") and dt.kind in "iu":
            info = np.iinfo(dt)
            arr = np.maximum(arr.astype(np.float32) / info.max, -1.0)
        self._acc_cache[ai] = arr
        return arr

    # --- higher level
    def primitives(self):
        """Yield dicts: mesh index/name, prim index, material index, attributes (np arrays), indices (Nx3 tris or None)."""
        for mi, m in enumerate(self.j("meshes")):
            for pi, p in enumerate(m.get("primitives", [])):
                attrs = {k: self.accessor(v) for k, v in p.get("attributes", {}).items()}
                mode = p.get("mode", 4)
                idx = None
                n = len(attrs["POSITION"]) if "POSITION" in attrs else 0
                if "indices" in p:
                    flat = self.accessor(p["indices"]).reshape(-1).astype(np.int64)
                else:
                    flat = np.arange(n, dtype=np.int64)
                if mode == 4:
                    idx = flat[: len(flat) // 3 * 3].reshape(-1, 3)
                elif mode == 5 and len(flat) >= 3:   # strip
                    t = np.stack([flat[:-2], flat[1:-1], flat[2:]], 1)
                    t[1::2] = t[1::2][:, [1, 0, 2]]
                    idx = t
                elif mode == 6 and len(flat) >= 3:   # fan
                    idx = np.stack([np.full(len(flat) - 2, flat[0]), flat[1:-1], flat[2:]], 1)
                yield {"mesh": mi, "mesh_name": m.get("name", f"mesh{mi}"), "prim": pi,
                       "material": p.get("material"), "mode": mode, "attrs": attrs, "tris": idx}

    def node_world_matrices(self) -> dict[int, np.ndarray]:
        nodes = self.j("nodes")
        out: dict[int, np.ndarray] = {}

        def local(n):
            if "matrix" in n:
                return np.array(n["matrix"], np.float64).reshape(4, 4).T
            t = np.eye(4)
            t[:3, 3] = n.get("translation", [0, 0, 0])
            x, y, z, w = n.get("rotation", [0, 0, 0, 1])
            r = np.array([[1 - 2 * (y * y + z * z), 2 * (x * y - z * w), 2 * (x * z + y * w)],
                          [2 * (x * y + z * w), 1 - 2 * (x * x + z * z), 2 * (y * z - x * w)],
                          [2 * (x * z - y * w), 2 * (y * z + x * w), 1 - 2 * (x * x + y * y)]])
            s = np.diag(n.get("scale", [1, 1, 1]))
            m = np.eye(4)
            m[:3, :3] = r @ s
            return t @ m

        def walk(i, parent):
            w = parent @ local(nodes[i])
            out[i] = w
            for c in nodes[i].get("children", []):
                walk(c, w)

        scenes = self.j("scenes")
        sc = scenes[self.json.get("scene", 0)] if scenes else None
        if sc is not None and "nodes" not in sc:
            return {}           # legal empty scene: nothing is placed
        roots = sc["nodes"] if sc is not None else []
        if not roots:
            kids = {c for n in nodes for c in n.get("children", [])}
            roots = [i for i in range(len(nodes)) if i not in kids]
        for r in roots:
            walk(r, np.eye(4))
        return out

    def image_bytes(self, ii: int) -> tuple[bytes, str]:
        im = self.j("images")[ii]
        if "bufferView" in im:
            return self.view_bytes(im["bufferView"]), im.get("mimeType", "")
        uri = im.get("uri", "")
        if uri.startswith("data:"):
            import base64
            return base64.b64decode(uri.split(",", 1)[1]), uri[5:].split(";", 1)[0]
        from urllib.parse import unquote
        return (self.path.parent / unquote(uri)).read_bytes(), ""

    def image(self, ii: int):
        """PIL image for glTF image index (RGBA)."""
        from io import BytesIO
        from PIL import Image
        data, _ = self.image_bytes(ii)
        im = Image.open(BytesIO(data))
        if im.mode in ("I;16", "I;16B", "I;16L", "I", "F"):
            a = np.asarray(im, np.float64)
            den = 65535.0 if im.mode.startswith("I;16") else max(float(a.max()), 1.0)
            a = np.clip(a / den * 255 + 0.5, 0, 255).astype(np.uint8)
            im = Image.fromarray(a, "L")
        return im.convert("RGBA")

    def material_textures(self, mat_i: int) -> dict[str, dict]:
        """slot -> {"texture": ti, "image": ii, "texCoord": n} for a material."""
        m = self.j("materials")[mat_i]
        slots = {}
        pbr = m.get("pbrMetallicRoughness", {})
        for slot, info in [("baseColor", pbr.get("baseColorTexture")), ("metalRough", pbr.get("metallicRoughnessTexture")),
                           ("normal", m.get("normalTexture")), ("occlusion", m.get("occlusionTexture")),
                           ("emissive", m.get("emissiveTexture"))]:
            if info is None:
                continue
            ti = info["index"]
            tex = self.j("textures")[ti]
            src = tex.get("source")
            for ext in tex.get("extensions", {}).values():
                src = ext.get("source", src)
            kt = info.get("extensions", {}).get("KHR_texture_transform")
            slots[slot] = {"texture": ti, "image": src,
                           "texCoord": (kt or {}).get("texCoord", info.get("texCoord", 0)), "transform": kt}
        return slots


def apply_tex_transform(uv, t):
    """glTF KHR_texture_transform: uv' = T * R * S * uv (rotation counter-clockwise in UV space).
    `t` is the extension dict (or None: returns uv unchanged). uv is Nx2."""
    uv = np.asarray(uv, np.float64)
    if not t:
        return uv
    ox, oy = t.get("offset", [0, 0])
    sx, sy = t.get("scale", [1, 1])
    r = float(t.get("rotation", 0.0))
    c, s = np.cos(r), np.sin(r)
    u, v = uv[:, 0] * sx, uv[:, 1] * sy
    return np.stack([c * u + s * v + ox, -s * u + c * v + oy], 1)


apply_texture_transform = apply_tex_transform


def load_mesh_any(path: str | Path) -> Gltf:
    p = Path(path)
    if p.suffix.lower() in (".glb", ".gltf"):
        return Gltf(p)
    raise LensError(f"lens reads .glb/.gltf directly; export {p.name} as GLB or glTF first")
