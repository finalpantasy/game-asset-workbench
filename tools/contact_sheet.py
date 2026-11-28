"""Render labeled PNG pages from a GAW model inventory."""
import argparse
import json
import math
import os
from pathlib import Path
import subprocess
import sys
import tempfile

SIZE = 224
TILE_W, TILE_H = 240, 282
COLS, ROWS = 4, 4
BG, PANEL, TEXT, MUTED = "#181b21", "#282c34", "#f0f1f3", "#a8b1bd"


def gaw(exe, *args, timeout=None):
    flags = subprocess.CREATE_NO_WINDOW | subprocess.BELOW_NORMAL_PRIORITY_CLASS if os.name == "nt" else 0
    return subprocess.run([exe, *args], capture_output=True, encoding="utf-8", errors="replace",
                          timeout=timeout, creationflags=flags)


def shorten(draw, value, font, width):
    if draw.textlength(value, font=font) <= width:
        return value
    lo, hi = 0, len(value)
    while lo < hi:
        n = (lo + hi + 1) // 2
        if draw.textlength(value[:n] + "…", font=font) <= width:
            lo = n
        else:
            hi = n - 1
    return value[:lo] + "…"


def render_tile(exe, source, scratch, yaw, image_module):
    # The private worker path is reused only after removing the preceding worker's image.
    if scratch.exists():
        scratch.unlink()
    proc = gaw(exe, "render", source, "--model-only", "--size", str(SIZE),
               "--yaw", str(yaw), "--out", scratch, timeout=120)
    if proc.returncode:
        raise ValueError(proc.stderr.strip() or f"renderer exited {proc.returncode}")
    with image_module.open(scratch) as img:
        if img.size != (SIZE, SIZE):
            raise ValueError("unexpected renderer dimensions; this command requires gaw render --model-only")
        return img.convert("RGB")


def make_pages(exe, root, staging, entries, yaw):
    from PIL import Image, ImageDraw, ImageFont
    font, small = ImageFont.load_default(size=15), ImageFont.load_default(size=13)
    pages = []
    per_page = ROWS * COLS
    for start in range(0, len(entries), per_page):
        group = entries[start:start + per_page]
        width = min(len(group), COLS) * TILE_W
        height = math.ceil(len(group) / COLS) * TILE_H
        page = Image.new("RGB", (width, height), BG)
        draw = ImageDraw.Draw(page)
        name = f"sheet-{len(pages) + 1:03d}.png"
        for slot, item in enumerate(group):
            x, y = (slot % COLS) * TILE_W, (slot // COLS) * TILE_H
            ix, iy = x + 8, y + 8
            item.update(id=start + slot + 1, page=name, tile_rect=[x, y, TILE_W, TILE_H],
                        image_rect=[ix, iy, SIZE, SIZE])
            draw.rectangle((ix, iy, ix + SIZE - 1, iy + SIZE - 1), fill=PANEL)
            rel = Path(item["path"])
            if "error" not in item:
                try:
                    tile = render_tile(exe, root / rel, staging / "tile.png", yaw, Image)
                    page.paste(tile, (ix, iy))
                    item["status"] = "rendered"
                except subprocess.TimeoutExpired:
                    item.update(status="render_error", error="renderer timed out after 120 seconds")
                except (OSError, ValueError) as exc:
                    item.update(status="render_error", error=str(exc))
            if "error" in item:
                draw.text((ix + SIZE / 2, iy + SIZE / 2), "Preview unavailable",
                          anchor="mm", font=font, fill="#f3b4a7")
            title = f"{item['id']:03d}  {rel.stem}"
            detail = str(rel.parent) if rel.parent != Path(".") else (
                f"{item['triangles']:,} triangles" if "triangles" in item else rel.name)
            draw.text((ix, iy + SIZE + 4), shorten(draw, title, font, SIZE), font=font, fill=TEXT)
            draw.text((ix, iy + SIZE + 25), shorten(draw, detail, small, SIZE), font=small, fill=MUTED)
        page.save(staging / name)
        pages.append(name)
    return pages


def run(args):
    root, out = args.root.resolve(), args.out_dir.absolute()
    if not root.is_dir():
        raise ValueError(f"input is not a directory: {root}")
    if not math.isfinite(args.yaw):
        raise ValueError("--yaw needs a finite angle")
    if out.exists():
        raise ValueError(f"choose a new output directory: {out}")
    # Check the required font API before reserving the output directory.
    try:
        from PIL import ImageFont
        ImageFont.load_default(size=15)
    except (ImportError, TypeError) as exc:
        raise ValueError("contact-sheet needs Python 3 with Pillow 10.1 or newer") from exc
    result = gaw(args.gaw, "inventory", root, "--json", *(["--flat"] if args.flat else []))
    if result.returncode not in (0, 1) or not result.stdout.strip():
        raise ValueError(result.stderr.strip() or "GAW inventory did not return a report")
    inv = json.loads(result.stdout)
    entries = [{"path": f["path"], "triangles": f["triangles"]} for f in inv["files"]]
    scan_errors = []
    for err in inv["errors"]:
        if Path(err["path"]).suffix.lower() == ".glb":
            entries.append({**err, "status": "inventory_error"})
        else:
            scan_errors.append(err)
    entries.sort(key=lambda item: item["path"])
    with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
        staging = Path(tmp)
        pages = make_pages(args.gaw, root, staging, entries, args.yaw)
        manifest = {"version": 1, "root": str(root), "yaw_degrees": args.yaw, "pages": pages,
                    "models": entries, "scan_errors": scan_errors}
        payload = json.dumps(manifest, indent=2, ensure_ascii=False, allow_nan=False)
        (staging / "manifest.json").write_text(payload + "\n", encoding="utf-8")
        out.mkdir()
        published = []
        try:
            for name in [*pages, "manifest.json"]:
                (staging / name).rename(out / name)
                published.append(out / name)
        except OSError:
            for path in published:
                path.unlink()
            out.rmdir()
            raise
    failed = sum("error" in entry for entry in entries) + len(scan_errors)
    if args.json:
        print(payload)
    else:
        print(f"{len(entries)} models, {len(pages)} pages, {failed} errors. {out / 'manifest.json'}")
    return int(bool(failed))


def main():
    parser = argparse.ArgumentParser(prog="gaw contact-sheet", description=__doc__)
    parser.add_argument("--gaw", required=True, help=argparse.SUPPRESS)
    parser.add_argument("root", type=Path)
    parser.add_argument("--out-dir", type=Path, required=True)
    parser.add_argument("--flat", action="store_true", help="scan only the top folder")
    parser.add_argument("--yaw", type=float, default=30, help="degrees from the front (default 30)")
    parser.add_argument("--json", action="store_true", help="also print the manifest on stdout")
    args = parser.parse_args()
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8")
    try:
        return run(args)
    except (OSError, ValueError) as exc:
        print(f"contact-sheet: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
