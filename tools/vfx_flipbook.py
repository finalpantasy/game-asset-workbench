"""Bake an editable Particle Workshop recipe into transparent sprite sheets."""

import argparse
import base64
import html
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile

from vfx_particles import ROOT, compile_effect, preset, read_recipe


def chromium():
    configured = os.environ.get("GAW_CHROMIUM")
    if configured:
        return str(Path(configured).resolve(strict=True))
    for name in ("chromium", "chromium-browser", "google-chrome", "chrome", "msedge"):
        candidate = shutil.which(name)
        if candidate:
            return candidate
    for variable in ("ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"):
        directory = os.environ.get(variable)
        if not directory:
            continue
        for relative in ("Microsoft/Edge/Application/msedge.exe", "Google/Chrome/Application/chrome.exe"):
            candidate = Path(directory) / relative
            if candidate.is_file():
                return str(candidate)
    raise ValueError("Install Chromium, Chrome, or Edge, or set GAW_CHROMIUM to its executable")


def render(effect, options):
    js = (ROOT / "vfx_render.js").read_text(encoding="utf-8")
    data = json.dumps(effect, allow_nan=False).replace("<", "\\u003c")
    config = json.dumps(options, allow_nan=False)
    page = f"""<!doctype html><meta charset="utf-8"><pre id="output"></pre>
<script>{js}</script>
<script>
const output = document.getElementById("output");
try {{ output.textContent = JSON.stringify(VfxRender.bake({data}, {config})); }}
catch (error) {{ output.textContent = JSON.stringify({{error: error.message}}); }}
</script>"""
    with tempfile.TemporaryDirectory(prefix="gaw-vfx-") as directory:
        root = Path(directory)
        input_page = root / "bake.html"
        input_page.write_text(page, encoding="utf-8")
        argv = [chromium(), "--headless", "--disable-extensions", "--disable-background-networking",
                "--no-first-run", "--no-default-browser-check", "--disable-gpu",
                f"--user-data-dir={root / 'profile'}", "--dump-dom", input_page.as_uri()]
        if os.name == "nt":
            ownership = {"creationflags": subprocess.BELOW_NORMAL_PRIORITY_CLASS | subprocess.CREATE_NO_WINDOW}
        else:
            ownership = {"start_new_session": True}
        with subprocess.Popen(argv, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                              encoding="utf-8", errors="replace", **ownership) as child:
            try:
                output, errors = child.communicate(timeout=120)
            except subprocess.TimeoutExpired:
                if os.name == "nt":
                    subprocess.run(["taskkill", "/PID", str(child.pid), "/T", "/F"],
                                   capture_output=True, creationflags=subprocess.CREATE_NO_WINDOW)
                else:
                    os.killpg(child.pid, signal.SIGKILL)
                child.communicate()
                raise ValueError("The flipbook renderer exceeded two minutes") from None
        head = '<pre id="output">'
        if child.returncode != 0 or head not in output:
            raise ValueError(f"Chromium could not render the flipbook: {errors[-600:].strip()}")
        result = json.loads(html.unescape(output.split(head, 1)[1].split("</pre>", 1)[0]))
        if "error" in result:
            raise ValueError(result["error"])
        return result


def write_bundle(output, effect, options):
    if output.exists():
        raise ValueError("Choose a new export directory")
    baked = render(effect, options)
    files = {"effect.json": json_bytes(effect["recipe"])}
    for row in baked["images"]:
        manifest = row["manifest"]
        atlas = manifest["output"]
        files[atlas] = base64.b64decode(row["image"], validate=True)
        files[Path(atlas).with_suffix(".json").name] = json_bytes(manifest)
    files["flipbook.json"] = json_bytes(baked["report"])
    output.mkdir()
    for name, data in files.items():
        with (output / name).open("xb") as stream:
            stream.write(data)


def json_bytes(value):
    return (json.dumps(value, indent=2, allow_nan=False) + "\n").encode("utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--preset", choices=["sparks", "aura", "burst", "cast", "vortex"])
    source.add_argument("--recipe", type=Path)
    parser.add_argument("--out-dir", type=Path, required=True)
    parser.add_argument("--fps", type=int, default=24)
    parser.add_argument("--size", type=int, default=192)
    parser.add_argument("--columns", type=int, default=8)
    parser.add_argument("--view", choices=["xy", "zy", "xz", "3q"], default="xy")
    args = parser.parse_args()
    try:
        if not 1 <= args.fps <= 60 or not 16 <= args.size <= 512 or not 1 <= args.columns <= 32:
            raise ValueError("Choose 1–60 fps, a 16–512 px tile, and 1–32 columns")
        if not args.out_dir.parent.is_dir():
            raise ValueError("The export directory needs an existing parent")
        recipe = read_recipe(args.recipe) if args.recipe else preset(args.preset)
        effect = {**compile_effect(recipe), "recipe": recipe}
        options = {key: getattr(args, key) for key in ("fps", "size", "columns", "view")}
        write_bundle(args.out_dir, effect, options)
    except (ValueError, OSError, RecursionError) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
