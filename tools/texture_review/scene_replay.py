"""Read registered capture evidence for the texture distance review."""

from __future__ import annotations

import hashlib
import json
from pathlib import Path, PurePosixPath, PureWindowsPath
import re

from PIL import Image


SCHEMA = 1
MAX_IMAGE_PIXELS = 64_000_000
REPLAY_HASH_RE = re.compile(r"^[0-9a-fA-F]{64}$")


def _canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"),
                      ensure_ascii=True, allow_nan=False)


def _sha256(path):
    digest = hashlib.sha256()
    with Path(path).open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def _safe_asset(root, relative):
    if not isinstance(relative, str) or not relative or "\\" in relative:
        raise ValueError("Capture image paths must be non-empty relative paths using forward slashes")
    posix = PurePosixPath(relative)
    windows = PureWindowsPath(relative)
    if posix.is_absolute() or windows.is_absolute() or windows.drive or any(
            part in {"", ".", ".."} for part in posix.parts):
        raise ValueError("Capture image path must stay inside the manifest directory")
    root = Path(root).resolve()
    path = (root / Path(*posix.parts)).resolve()
    try:
        path.relative_to(root)
    except ValueError as error:
        raise ValueError("Capture image path escapes the manifest directory") from error
    return path


def _read_manifest(path):
    path = Path(path).resolve()
    try:
        manifest = json.loads(path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as error:
        raise ValueError(f"Capture manifest JSON is invalid: {error}") from error
    if not isinstance(manifest, dict) or manifest.get("schema") != SCHEMA:
        raise ValueError(f"Capture manifest schema must be {SCHEMA}")
    return path, manifest


def _read_capture_image(root, capture, role, blockers):
    image_spec = capture.get("image")
    if isinstance(image_spec, str):
        relative = image_spec
        expected_hash = capture.get("image_sha256")
    elif isinstance(image_spec, dict):
        relative = image_spec.get("path")
        expected_hash = image_spec.get("sha256")
    else:
        blockers.append(f"captures.{role}.image.path is required")
        return None, None
    try:
        path = _safe_asset(root, relative)
        if not path.is_file():
            raise FileNotFoundError(path)
        actual_hash = _sha256(path)
        if expected_hash is not None and (not isinstance(expected_hash, str) or
                                          expected_hash.casefold() != actual_hash):
            blockers.append(f"captures.{role}.image SHA-256 does not match the file")
            return None, None
        with Image.open(path) as opened:
            if opened.width * opened.height > MAX_IMAGE_PIXELS:
                raise ValueError(f"{role} image exceeds {MAX_IMAGE_PIXELS:,} pixels")
            opened.load()
            image = opened.convert("RGB")
        declared = capture.get("dimensions")
        if isinstance(declared, list) and len(declared) == 2 and image.size != tuple(declared):
            blockers.append(f"captures.{role}.image dimensions {list(image.size)} differ from declared dimensions {declared}")
        return image, {"path": relative, "sha256": actual_hash, "dimensions": list(image.size)}
    except (OSError, ValueError) as error:
        blockers.append(f"captures.{role}.image could not be read: {error}")
        return None, None


def inspect_ffx_report(path):
    """Read a local FFX runtime ``battle-report.json`` and summarize capture records."""
    path = Path(path).resolve()
    try:
        raw = json.loads(path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as error:
        raise ValueError(f"FFX report JSON is invalid: {error}") from error
    if not isinstance(raw, dict):
        raise ValueError("FFX report root must be an object")
    summaries = []
    for role, section in raw.items():
        if not isinstance(section, dict) or not isinstance(section.get("frames"), dict):
            continue
        for frame_id, frame in section["frames"].items():
            if not isinstance(frame, dict):
                continue
            summaries.append({
                "role": role,
                "frame_id": frame_id,
                "image": frame.get("png"),
                "dimensions": frame.get("size"),
                "game_update": frame.get("game_update"),
                "camera": frame.get("camera"),
                "sha256": frame.get("sha256"),
            })
    if not summaries:
        raise ValueError("No FFX capture frame records found")
    header = {key: raw[key] for key in
              ("game", "asset", "save", "encounter", "actor", "slot", "package_sha256") if key in raw}
    return {"source": str(path), "metadata": header, "captures": summaries,
            "read_only": True,
            "interpretation": "Existing recorded fields only; no capture or gameplay claim is inferred."}
