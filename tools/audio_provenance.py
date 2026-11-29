"""Validate library source identities and read the records beside saved WAVs."""

import hashlib
import json
from pathlib import PurePosixPath
import re

from audio_mix import MAX_SECONDS, fields
from audio_review import AUDIO_EXTENSIONS
import audio_ucs


KEY = re.compile(r"[a-z][a-z0-9-]{0,39}")
FOLDER = re.compile(r"[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}")
DIGEST = re.compile(r"[a-f0-9]{64}")


def read_json(path, limit=64 * 1024**2):
    with path.open("rb") as stream:
        data = stream.read(limit + 1)
    if len(data) > limit:
        raise ValueError(f"{path.name} exceeds its size limit")
    return json.loads(data)


def asset_id(library, relative, stem=None):
    identity = relative if stem is None else "stem:" + stem["id"]
    return hashlib.sha256((library + "\0" + identity).encode("utf-8")).hexdigest()[:32]


def relative_audio(relative):
    if not isinstance(relative, str) or any(ord(c) < 32 for c in relative):
        return False
    path = PurePosixPath(relative)
    return (not path.is_absolute() and path.as_posix() == relative and "\\" not in relative
            and ":" not in relative and ".." not in path.parts and path.suffix.lower() in AUDIO_EXTENSIONS)


def stem_metadata(value):
    fields(value, ("id", "origin", "mic"), "Stem metadata")
    if not isinstance(value.get("id"), str) or not FOLDER.fullmatch(value["id"]):
        raise ValueError("Stem IDs use up to 64 letters, digits, underscores, or hyphens")
    if "origin" in value:
        origin = fields(value["origin"], ("sample", "rate"), "Stem origin")
        rate, sample = origin.get("rate"), origin.get("sample")
        if type(rate) is not int or not 8000 <= rate <= 384000 or type(sample) is not int or abs(sample) > rate * MAX_SECONDS:
            raise ValueError("Stem origin needs an integer sample and its sample rate")
    if "mic" in value:
        mic = value["mic"]
        if not isinstance(mic, str) or not mic.strip() or len(mic) > 80 or any(ord(c) < 32 for c in mic):
            raise ValueError("Stem mic position needs 1–80 characters")
    return value


def effective_ucs(row, overrides):
    if cat_id := overrides.get(row["id"]):
        return {"cat_id": cat_id, "source": "manual"}
    return row["ucs"] if "ucs" in row else audio_ucs.filename_tag(row["path"])


def source_identity(row, overrides=None):
    key, relative, identifier = row.get("library"), row.get("path"), row.get("id")
    stem = stem_metadata(row["stem"]) if "stem" in row else None
    if (not isinstance(key, str) or not KEY.fullmatch(key) or not relative_audio(relative)
        or identifier != asset_id(key, relative, stem)):
        raise ValueError("Invalid audio catalog path or identity")
    identity = {"id": identifier, "library": key, "path": relative}
    if stem is not None:
        identity["stem"] = stem
    tag = row.get("ucs") if overrides is None else effective_ucs(row, overrides)
    if tag is not None:
        fields(tag, ("cat_id", "source"), "UCS tag")
        cat_id = tag.get("cat_id")
        if (not isinstance(cat_id, str) or audio_ucs.canonical_id(cat_id) != cat_id
            or tag.get("source") not in ("filename", "metadata", "manual")):
            raise ValueError("Invalid UCS tag")
        identity["ucs"] = tag
    return identity


def source_lineage(row):
    identity = source_identity(row)
    if "library_sha256" in row:
        digest = row["library_sha256"]
        if not isinstance(digest, str) or not DIGEST.fullmatch(digest):
            raise ValueError("Invalid library source checksum")
        identity["library_sha256"] = digest
    if "transform" in row:
        if row["transform"] not in ("printed", "retimed"):
            raise ValueError("Unknown library source transform")
        identity["transform"] = row["transform"]
    return identity


def saved_source(source):
    if source.parent.name != "stems":
        return None
    report = source.parent.parent / "import-report.json"
    if not report.exists():
        return None
    if report.resolve(strict=True) != report or not report.is_file():
        raise ValueError("Use a regular import report beside the stems folder")
    data = read_json(report, 512 * 1024)
    rows = data.get("sources") if isinstance(data, dict) else None
    if not isinstance(rows, list) or any(not isinstance(row, dict) or "copy" not in row for row in rows):
        raise ValueError("The import report needs a list of copied sources")
    matches = [row for row in rows if row["copy"] == "stems/" + source.name]
    if len(matches) > 1:
        raise ValueError("The import report assigns two sources to this stem")
    if not matches:
        return None
    row = matches[0]
    return {**source_lineage(row), "sha256": row.get("sha256")}
