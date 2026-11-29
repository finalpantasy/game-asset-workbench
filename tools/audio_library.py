"""Sync local audio libraries and arrange their assets in Music Workshop."""

import argparse
from contextlib import contextmanager
from datetime import datetime, timezone
from fractions import Fraction
import hashlib
from http import HTTPStatus
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import secrets
from subprocess import TimeoutExpired
import sys
from tempfile import NamedTemporaryFile, TemporaryDirectory
from threading import Lock
from urllib.parse import parse_qs, urlsplit
from xml.etree.ElementTree import ParseError
from zipfile import BadZipFile

import audio_aaf
import audio_attack
import audio_cues
import audio_dawproject
import audio_jsfx
import audio_native_effects
import audio_mix_review
import audio_reaper
import audio_ucs
from audio_mix import (
    MAX_SECONDS, MAX_TRACKS, SAMPLE_RATES, clip_span, compare_sessions, fields, file_digest, normalize_session, render, scoped_stem,
    wav_layout,
)
from audio_provenance import (
    DIGEST, FOLDER, KEY, asset_id, effective_ucs, read_json, relative_audio, saved_source, source_identity, stem_metadata,
)
from audio_session import apply_edits, inspect as inspect_session, load as load_session, source_shape, validate_known


HERE = Path(__file__).resolve().parent
FORMATS = {
    ".wav": "audio/wav", ".flac": "audio/flac", ".mp3": "audio/mpeg",
    ".ogg": "audio/ogg", ".opus": "audio/ogg", ".aif": "audio/aiff", ".aiff": "audio/aiff",
}
ASSET = re.compile(r"[a-f0-9]{32}")
DAWPROJECT_EXPORT = re.compile(r"[a-zA-Z0-9][a-zA-Z0-9_-]{0,72}\.dawproject")
AAF_EXPORT = re.compile(r"aaf-projects/[a-zA-Z0-9][a-zA-Z0-9_-]{0,72}\.aaf")
STEM_MANIFEST = "gaw-stems.json"
MAX_ROWS = 100000
MAX_COPY = 4 * 1024**3


def save_json(path, data):
    payload = json.dumps(data, indent=2, ensure_ascii=False, allow_nan=False) + "\n"
    path.write_text(payload, encoding="utf-8")


def update_json(path, data):
    if path.is_symlink():
        raise ValueError("Use a regular library configuration file")
    with NamedTemporaryFile(mode="w", encoding="utf-8", dir=path.parent, delete=False) as staging:
        pending = Path(staging.name)
        try:
            json.dump(data, staging, ensure_ascii=False, indent=2, allow_nan=False)
            staging.write("\n")
            staging.close()
            pending.replace(path)
        finally:
            pending.unlink(missing_ok=True)


def validate_ucs_overrides(data):
    overrides = data.get("ucs_overrides", {})
    if not isinstance(overrides, dict) or len(overrides) > MAX_ROWS:
        raise ValueError("Use a UCS correction map keyed by catalog asset ID")
    for identifier, cat_id in overrides.items():
        if (not ASSET.fullmatch(identifier) or not isinstance(cat_id, str)
            or audio_ucs.canonical_id(cat_id) != cat_id):
            raise ValueError("UCS corrections need a valid asset ID and canonical CatID")


def configuration(path, missing=False):
    if missing and not path.exists():
        return {"schema_version": 1, "libraries": []}
    data = read_json(path, 8 * 1024**2)
    if not isinstance(data, dict) or data.get("schema_version") != 1 or not isinstance(data.get("libraries"), list):
        raise ValueError("Use a version 1 audio library registry")
    seen = set()
    for spec in data["libraries"]:
        if not isinstance(spec, dict) or not isinstance(spec.get("id"), str) or not KEY.fullmatch(spec["id"]):
            raise ValueError("Library IDs use lowercase letters, digits, and hyphens")
        if (spec["id"] in seen or not isinstance(spec.get("label"), str) or not 1 <= len(spec["label"]) <= 80
            or not isinstance(spec.get("root"), str) or not Path(spec["root"]).is_absolute()):
            raise ValueError("Libraries need distinct IDs, labels, and absolute folders")
        seen.add(spec["id"])
    validate_ucs_overrides(data)
    return data


@contextmanager
def edit_registry(path):
    with path.with_name(path.name + ".lock").open("a+b") as guard:
        if os.name == "nt":
            import msvcrt
            guard.seek(0)
            msvcrt.locking(guard.fileno(), msvcrt.LK_LOCK, 1)
        else:
            import fcntl
            fcntl.flock(guard.fileno(), fcntl.LOCK_EX)
        yield


def register(path, key, label, directory):
    if (not isinstance(key, str) or not KEY.fullmatch(key) or not isinstance(label, str) or
        not 1 <= len(label.strip()) <= 80 or not str(directory).strip()):
        raise ValueError("Provide an existing folder, a label, and a lowercase library ID")
    directory = Path(directory).resolve(strict=True)
    if not directory.is_dir():
        raise ValueError("Register an existing audio directory")
    with edit_registry(path):
        config = configuration(path, missing=True)
        for spec in config["libraries"]:
            existing = Path(spec["root"]).resolve()
            if spec["id"] == key or directory.is_relative_to(existing) or existing.is_relative_to(directory):
                raise ValueError("The library ID or folder is already registered")
        config["libraries"].append({"id": key, "label": label.strip(), "root": str(directory)})
        update_json(path, config)
    return {"id": key, "label": label.strip()}


def manifest(root):
    path = root / STEM_MANIFEST
    if not path.exists():
        return {}
    if path.resolve(strict=True) != path or not path.is_file():
        raise ValueError(f"Use a regular {STEM_MANIFEST} file inside the library")
    spec = fields(read_json(path, 16 * 1024**2), ("schema_version", "stems"), "Stem manifest")
    rows = spec.get("stems")
    if spec.get("schema_version") != 1 or not isinstance(rows, list) or len(rows) > MAX_ROWS:
        raise ValueError(f"Use a version 1 {STEM_MANIFEST} with a stems array")
    stems, ids = {}, set()
    for row in rows:
        fields(row, ("id", "path", "origin", "mic"), "Stem manifest entry")
        relative = row.get("path")
        if not relative_audio(relative):
            raise ValueError("Stem manifest paths are library-relative audio filenames")
        stem = stem_metadata({key: value for key, value in row.items() if key != "path"})
        key = os.path.normcase(relative)
        if key in stems or stem["id"].casefold() in ids:
            raise ValueError("Stem manifest IDs and paths must be unique within the library")
        stems[key] = stem
        ids.add(stem["id"].casefold())
    return stems


def paths(root):
    # Directory aliases can leave a registered root on Windows and Unix.
    for directory, folders, files in os.walk(root, followlinks=False):
        where = Path(directory)
        folders[:] = sorted(name for name in folders if not (
            (where / name).is_symlink() or (where / name).is_junction()))
        for name in sorted(files):
            path = where / name
            if path.suffix.lower() in FORMATS and not path.is_symlink() and path.is_file():
                yield path


def scan(config, previous=None):
    old = {row["id"]: row for row in previous["assets"]} if previous else {}
    libraries, assets = [], []
    added = updated = skipped = 0
    for spec in config["libraries"]:
        key = spec["id"]
        root = Path(spec["root"]).resolve()
        online = root.is_dir()
        start_count = len(assets)
        if online:
            stems = manifest(root)
            for path in paths(root):
                if len(assets) >= MAX_ROWS:
                    raise ValueError(f"Limit the catalog to {MAX_ROWS} audio files")
                relative = path.relative_to(root).as_posix()
                if not relative_audio(relative):
                    skipped += 1
                    continue
                stem = stems.get(os.path.normcase(relative))
                identifier = asset_id(key, relative, stem)
                try:
                    stamp = path.stat()
                    if not stamp.st_size:
                        continue
                    prior = old.get(identifier)
                    if prior and (prior["size"], prior["mtime_ns"], prior["path"], prior.get("stem")) == (
                        stamp.st_size, stamp.st_mtime_ns, relative, stem
                    ):
                        assets.append(prior if "ucs" in prior else {**prior, "ucs": audio_ucs.detect(path)})
                        continue
                    info = wav_layout(path) if path.suffix.lower() == ".wav" else None
                    tag = audio_ucs.detect(path)
                except (OSError, ValueError):
                    skipped += 1
                    continue
                row = {"id": identifier, "library": key, "path": relative, "size": stamp.st_size,
                       "mtime_ns": stamp.st_mtime_ns, "seconds": info[2] / info[0] if info and info[0] else None,
                       "rate": info[0] if info else None, "channels": info[1] if info else None, "ucs": tag}
                if stem is not None:
                    row["stem"] = stem
                assets.append(row)
                added += prior is None
                updated += prior is not None
        else:
            assets.extend(row for row in old.values() if row["library"] == key)
        libraries.append({"id": key, "label": spec["label"], "online": online, "assets": len(assets) - start_count})
    current = {row["id"] for row in assets}
    if len(current) != len(assets):
        raise ValueError("The library contains multiple files for the same stem ID")
    report = {"libraries": libraries, "assets": len(assets), "added": added, "changed": updated,
              "removed": len(old.keys() - current), "skipped": skipped}
    overrides = {key: value for key, value in config.get("ucs_overrides", {}).items() if key in current}
    return {"schema_version": 1, "synced": datetime.now(timezone.utc).isoformat(), "libraries": libraries,
            "report": report, "assets": assets, "ucs_overrides": overrides}


def tag_ucs(path, catalog, identifier, cat_id):
    row = next((row for row in catalog["assets"] if row["id"] == identifier), None)
    if row is None:
        raise ValueError("Select an asset ID from the audio catalog")
    if cat_id is not None:
        cat_id = audio_ucs.canonical_id(cat_id)
        if cat_id is None:
            raise ValueError("Choose a valid UCS CatID")
    with edit_registry(path):
        config = configuration(path)
        if not any(spec["id"] == row["library"] for spec in config["libraries"]):
            raise ValueError("The asset belongs to a library outside the active registry")
        overrides = config.setdefault("ucs_overrides", {})
        if cat_id is None:
            overrides.pop(identifier, None)
        else:
            if identifier not in overrides and len(overrides) >= MAX_ROWS:
                raise ValueError(f"Limit the registry to {MAX_ROWS} UCS corrections")
            overrides[identifier] = cat_id
        update_json(path, config)
    return {"asset": identifier, "ucs": effective_ucs(row, overrides)}


def read_catalog(path):
    catalog = read_json(path)
    if (not isinstance(catalog, dict) or catalog.get("schema_version") != 1 or
        not isinstance(catalog.get("assets"), list) or len(catalog["assets"]) > MAX_ROWS):
        raise ValueError("Use a version 1 audio catalog from sync")
    ids = set()
    for row in catalog["assets"]:
        if not isinstance(row, dict) or not {"id", "library", "path", "size", "mtime_ns"} <= row.keys():
            raise ValueError("Invalid audio catalog row")
        identity = source_identity(row)
        identifier = identity["id"]
        if (identifier in ids or type(row["size"]) is not int or not 0 < row["size"]
            or type(row["mtime_ns"]) is not int or identity.get("ucs", {}).get("source") == "manual"):
            raise ValueError("Invalid audio catalog path or identity")
        ids.add(identifier)
    validate_ucs_overrides(catalog)
    return catalog


def search_terms(text, limit, offset):
    if not 1 <= limit <= 500 or not 0 <= offset <= MAX_ROWS or len(text) > 256:
        raise ValueError("Use up to 500 results per page and 256 characters of search text")
    return text.casefold().split()


def lookup_ucs(text="", category="", limit=100, offset=0):
    terms = search_terms(text, limit, offset)
    category = audio_ucs.category_filter(category)
    matches = [row for row in audio_ucs.taxonomy().values() if
               (not category or row["category"] == category) and
               all(term in audio_ucs.keywords(row["cat_id"]) for term in terms)]
    return {"version": audio_ucs.VERSION, "total": len(matches), "offset": offset,
            "results": matches[offset:offset + limit]}


def search(catalog, text="", key="", limit=100, offset=0, *, category="", overrides=None):
    terms = search_terms(text, limit, offset)
    category = audio_ucs.category_filter(category)
    if overrides is None:
        overrides = catalog.get("ucs_overrides", {})
    taxonomy = audio_ucs.taxonomy()
    labels = {row["id"]: row["label"] for row in catalog["libraries"]}
    matches = []
    for row in catalog["assets"]:
        if key and row["library"] != key:
            continue
        tag = effective_ucs(row, overrides)
        entry = taxonomy[tag["cat_id"].casefold()] if tag else None
        if category and category != (entry["category"] if entry else audio_ucs.UNCLASSIFIED):
            continue
        if terms:
            stem = row.get("stem", {})
            target = " ".join((row["path"], labels.get(row["library"], ""), stem.get("id", ""), stem.get("mic", ""))).casefold()
            ucs_keywords = audio_ucs.keywords(tag["cat_id"]) if tag else ""
            if not all(term in target or term in ucs_keywords for term in terms):
                continue
        matches.append((row, tag, entry))
    results = [{**row, "ucs": {**tag, "category": entry["category"], "subcategory": entry["subcategory"]}}
               if tag else row for row, tag, entry in matches[offset:offset + limit]]
    return {"total": len(matches), "offset": offset, "results": results,
            "libraries": catalog["libraries"], "ucs_categories": audio_ucs.categories()}


def accessible(config, row):
    directory = next((spec["root"] for spec in config["libraries"] if spec["id"] == row["library"]), None)
    if directory is None:
        raise ValueError("The asset belongs to a library outside the active registry")
    root = Path(directory).resolve(strict=True)
    path = (root / row["path"]).resolve(strict=True)
    if not path.is_relative_to(root) or path.suffix.lower() not in FORMATS or not path.is_file():
        raise ValueError("The asset is outside its registered library")
    stamp = path.stat()
    if (stamp.st_size, stamp.st_mtime_ns) != (row["size"], row["mtime_ns"]):
        raise ValueError("Audio changed on disk. Sync the library and try again.")
    return path


def requested_rows(catalog, layout, root):
    if not isinstance(layout, dict) or layout.keys() - {"clips", "master", "loop", "sample_rate", "minimum_samples"}:
        raise ValueError("Use a layout with clips and optional sample_rate, master, loop, and minimum_samples")
    clips = layout.get("clips")
    if not isinstance(clips, list) or not 1 <= len(clips) <= MAX_TRACKS:
        raise ValueError(f"Use between 1 and {MAX_TRACKS} clips")
    rows = {row["id"]: row for row in catalog["assets"]}
    selected = []
    for clip in clips:
        if not isinstance(clip, dict) or ("id" in clip) == ("file" in clip):
            raise ValueError("Each clip needs a catalog ID or a project-relative source file")
        if "id" in clip:
            if not isinstance(clip["id"], str) or clip["id"] not in rows:
                raise ValueError("Select audio IDs from the current catalog")
            selected.append((clip, rows[clip["id"]]))
        else:
            path = scoped_stem(clip["file"], root)
            selected.append(({**clip, "file": path.relative_to(root).as_posix()}, None))
    return selected


def plan_placement(catalog, ids, rate):
    if type(rate) is not int or rate not in SAMPLE_RATES:
        raise ValueError("Use a session rate of 44100, 48000, or 96000 Hz")
    if not isinstance(ids, list) or not 1 <= len(ids) <= MAX_TRACKS or any(
            not isinstance(identifier, str) or not ASSET.fullmatch(identifier) for identifier in ids):
        raise ValueError(f"Choose 1–{MAX_TRACKS} asset IDs from the catalog")
    rows = {row["id"]: row for row in catalog["assets"]}
    if len(set(ids)) != len(ids) or not all(identifier in rows for identifier in ids):
        raise ValueError("Choose distinct asset IDs from the current catalog")
    layout, missing = [], []
    for identifier in ids:
        origin = rows[identifier].get("stem", {}).get("origin")
        at = round(Fraction(origin["sample"] * rate, origin["rate"])) if origin else 0
        if origin is None:
            missing.append(identifier)
        layout.append({"id": identifier, "at_sample": at})
    preroll = max(0, -min(clip["at_sample"] for clip in layout))
    for clip in layout:
        clip["at_sample"] += preroll
        if clip["at_sample"] >= rate * MAX_SECONDS:
            raise ValueError("These recorded starts span more than the session timeline")
    return {"layout": {"sample_rate": rate, "clips": layout}, "preroll_samples": preroll,
            "missing_origin": missing}


def copy_source(source, output, size):
    digest = hashlib.sha256()
    remaining = size
    with source.open("rb") as stream, output.open("xb") as target:
        while chunk := stream.read(1024**2):
            remaining -= len(chunk)
            if remaining < 0:
                break
            digest.update(chunk)
            target.write(chunk)
    if remaining != 0:
        raise ValueError("Audio changed during import. Sync the library and try again.")
    return digest.hexdigest()


def arrange(config, catalog, layout, root, output, *, expected=None, revision=None):
    if output.exists() or not output.is_relative_to(root) or not output.parent.is_dir():
        raise ValueError("Choose a new output folder inside the audio project")
    selected = requested_rows(catalog, layout, root)
    unique = {row["id"]: row for _, row in selected if row is not None}
    if sum(row["size"] for row in unique.values()) > MAX_COPY:
        raise ValueError("The selected files exceed the 4 GiB import budget")
    with TemporaryDirectory(prefix="gaw-library-", dir=output.parent) as working:
        stage = Path(working)
        if unique:
            (stage / "stems").mkdir()
        files, imported = {}, []
        for index, row in enumerate(unique.values(), 1):
            source = accessible(config, row)
            name = re.sub(r"[^A-Za-z0-9_-]+", "-", source.stem).strip("-")[:48] or "audio"
            file = "stems/" + f"{index:02d}-{name}" + source.suffix.lower()
            digest = copy_source(source, stage / file, row["size"])
            accessible(config, row)
            if expected is not None and digest != expected[row["id"]]:
                raise ValueError("The selected export changed after review. Sync and review it again.")
            files[row["id"]] = file
            identity = source_identity(row, config.get("ucs_overrides", {}))
            imported.append({**identity, "copy": file, "sha256": digest})
        tracks = [clip if row is None else
                  {**{k: v for k, v in clip.items() if k != "id"},
                   "file": (stage.relative_to(root) / files[row["id"]]).as_posix()} for clip, row in selected]
        spec = {"schema_version": 1, "tracks": tracks,
                **{k: v for k, v in layout.items() if k != "clips"}}
        session, sources = normalize_session(spec, root)
        validate_known(session, sources)
        prefix = output.relative_to(root)
        for track, source in zip(session["tracks"], sources):
            if source.is_relative_to(stage):
                track["file"] = (prefix / source.relative_to(stage)).as_posix()
        report = {"clips": len(tracks), "copies": len(files), "sample_rate": session["sample_rate"],
                  "reused": len({clip["file"] for clip, row in selected if row is None}),
                  "sources": imported}
        if revision is not None:
            report["revision"] = revision
        save_json(stage / "mix-session.json", session)
        save_json(stage / "import-report.json", report)
        stage.rename(output)
    return report


def revision_digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, allow_nan=False).encode("utf-8")).hexdigest()


def compare_source(config, source, archived, current, track_indices, session, ffmpeg):
    if archived is None:
        return {"status": "unlinked", "detail": "This clip was added from a project file."}
    approved = {**archived, "sha256": file_digest(source)}
    result = {"approved": approved}
    if archived["sha256"] is not None and archived["sha256"] != approved["sha256"]:
        return {**result, "status": "conflict", "detail": "The saved copy differs from its import record."}
    if "transform" in archived:
        return {**result, "status": "conflict", "detail":
                "This source has printed processing or stretching. Rebuild the edit on a clean take before replacing it."}
    if current is None:
        return {**result, "status": "unavailable", "detail": "The linked export is missing from the catalog."}
    if current["size"] > MAX_COPY:
        return {**result, "status": "conflict", "detail": "The new export exceeds the 4 GiB import budget."}
    try:
        candidate = accessible(config, current)
        identity = source_identity(current, config.get("ucs_overrides", {}))
        result["candidate"] = {**identity, "size": current["size"], "sha256": file_digest(candidate)}
        accessible(config, current)
    except (OSError, ValueError):
        return {**result, "status": "unavailable", "detail": "Reconnect or sync the library and review again."}

    before, after = archived.get("stem", {}), current.get("stem", {})
    old_origin, new_origin = before.get("origin"), after.get("origin")
    if old_origin and (not new_origin or old_origin["sample"] * new_origin["rate"] != new_origin["sample"] * old_origin["rate"]):
        return {**result, "status": "conflict", "detail": "The timeline origin changed or is missing."}
    if before.get("mic") and before["mic"].strip().casefold() != after.get("mic", "").strip().casefold():
        return {**result, "status": "conflict", "detail": "The mic position changed or is missing."}
    if result["candidate"]["sha256"] == approved.get("library_sha256", approved["sha256"]) and after == before:
        return {**result, "status": "unchanged", "detail": "Audio matches the saved copy."}

    rate = session["sample_rate"]
    try:
        old_channels, old_frames = source_shape(source, rate, ffmpeg)
        new_channels, new_frames = source_shape(candidate, rate, ffmpeg)
        accessible(config, current)
        result.update(approved_frames=old_frames, candidate_frames=new_frames)
        if old_channels not in (1, 2) or old_channels != new_channels:
            raise ValueError("The replacement needs the same mono or stereo channel layout.")
        if not 0 < new_frames <= rate * MAX_SECONDS:
            raise ValueError("The new export is empty or exceeds the timeline limit.")
        ends = []
        for index in track_indices:
            track = session["tracks"][index]
            end, _, _ = clip_span(track, old_frames, rate)
            clip_span({**track, "out_sample": end}, new_frames, rate)
            ends.append(end)
    except (OSError, ValueError, TimeoutExpired) as error:
        return {**result, "status": "conflict", "detail": str(error)}
    detail = ("Source timing and room metadata match." if old_origin and before.get("mic") else
              "Check the take by ear. The approved export has incomplete timing or mic metadata.")
    return {**result, "status": "ready", "detail": detail, "source_ends": ends}


def review_revisions(config, catalog, path, root, ffmpeg):
    session, sources = load_session(path, root)
    base = path.resolve(strict=True).relative_to(root).as_posix()
    digest = revision_digest(session)
    by_id = {row["id"]: row for row in catalog["assets"]}
    by_path = {(row["library"], row["path"]): row for row in catalog["assets"]}
    groups = {}
    for index, source in enumerate(sources):
        groups.setdefault(source, []).append(index)
    items = []
    for source, indices in groups.items():
        archived = saved_source(source)
        current = None
        if archived is not None:
            current = by_id.get(archived["id"])
            if current is None and "stem" not in archived:
                current = by_path.get((archived["library"], archived["path"]))
        item = {"file": source.relative_to(root).as_posix(), "tracks": indices,
                "names": [session["tracks"][i]["name"] for i in indices],
                **compare_source(config, source, archived, current, indices, session, ffmpeg)}
        if item["status"] == "ready":
            # A category correction does not change which audio or edit was approved.
            audio_sources = {key: {k: v for k, v in item[key].items() if k != "ucs"}
                             for key in ("approved", "candidate")}
            item["approval"] = revision_digest({"base": base, "session": digest, "source": {**item, **audio_sources}})
        items.append(item)
    return session, {"base_session": base, "base_session_sha256": digest, "sample_rate": session["sample_rate"],
                     "sources": items}


def revise(config, catalog, path, approvals, root, output, ffmpeg):
    if (not isinstance(approvals, list) or not 1 <= len(approvals) <= MAX_TRACKS
        or not all(isinstance(value, str) and DIGEST.fullmatch(value) for value in approvals)
        or len(set(approvals)) != len(approvals)):
        raise ValueError("Select distinct approval IDs from the stem review")
    session, review = review_revisions(config, catalog, path, root, ffmpeg)
    changes = [item for item in review.pop("sources") if item.get("approval") in approvals]
    if len(changes) != len(approvals):
        raise ValueError("The session or selected exports changed. Review the updates again.")
    clips = session["tracks"]
    expected = {}
    for item in changes:
        candidate = item["candidate"]
        expected[candidate["id"]] = candidate["sha256"]
        for index, end in zip(item["tracks"], item["source_ends"], strict=True):
            track = clips[index].copy()
            track.pop("file")
            clips[index] = {**track, "id": candidate["id"], "out_sample": end}
    layout = {"clips": clips, **{key: session[key] for key in ("sample_rate", "master", "loop", "minimum_samples") if key in session}}
    return arrange(config, catalog, layout, root, output, expected=expected, revision={**review, "changes": changes})


def compare_stems(config, catalog, path, approvals, root, output, ffmpeg, start=None, end=None):
    if output.exists() or not output.is_relative_to(root) or not output.parent.is_dir():
        raise ValueError("Choose a new comparison folder inside the audio project")
    with TemporaryDirectory(prefix="gaw-stem-compare-", dir=output.parent) as folder:
        draft = Path(folder) / "candidate"
        prepared = revise(config, catalog, path, approvals, root, draft, ffmpeg)
        args = argparse.Namespace(approved=path, candidate=draft / "mix-session.json", ffmpeg=ffmpeg, start=start, end=end)
        return compare_sessions(args, root, output, revision=prepared["revision"])


def revision_path(root, name):
    if not isinstance(name, str) or not FOLDER.fullmatch(name):
        raise ValueError("Select a saved session")
    expected = root / "sessions" / name / "mix-session.json"
    resolved = expected.resolve(strict=True)
    if resolved != expected or not resolved.is_file():
        raise ValueError("Select a regular saved session")
    return resolved


def new_session_path(root, name):
    if not isinstance(name, str) or not FOLDER.fullmatch(name):
        raise ValueError("Session names use up to 64 letters, digits, underscores, or hyphens")
    project = root / "sessions"
    project.mkdir(exist_ok=True)
    if project.resolve() != project:
        raise ValueError("Use a regular sessions folder")
    return project / name


def revisions(root):
    parent = root / "sessions"
    if not parent.is_dir():
        return []
    if parent.resolve() != parent:
        raise ValueError("Use a regular sessions folder")
    results = []
    for path in parent.iterdir():
        if FOLDER.fullmatch(path.name) and path.is_dir():
            try:
                file = revision_path(root, path.name)
                modified = file.stat().st_mtime_ns
            except (OSError, ValueError):
                continue
            results.append((modified, path.name))
    return [name for _, name in sorted(results, reverse=True)[:200]]


def dawproject_exports(root):
    folder = root / "dawprojects"
    if not folder.is_dir() or folder.resolve() != folder:
        return []
    exports = []
    for path in folder.iterdir():
        if DAWPROJECT_EXPORT.fullmatch(path.name) and path.resolve() == path and path.is_file():
            try:
                exports.append((path.stat().st_mtime_ns, path.relative_to(root).as_posix()))
            except OSError:
                continue
    return [path for _, path in sorted(exports, reverse=True)[:200]]


def studio_folder(root, name):
    folder = root / name
    folder.mkdir(exist_ok=True)
    if folder.resolve() != folder:
        raise ValueError(f"Use a regular {name} folder")
    return folder


def cue_request(root, route, data):
    if route == "cue-open":
        return audio_cues.recipe_data(audio_cues.read_project_json(data["file"], root))
    if route == "cue-open-timing":
        return audio_cues.timing_data(audio_cues.read_project_json(data["file"], root))
    if route == "cue-import-ffix":
        timing = audio_cues.import_ffix(data["capture"], root, data["sample_rate"], data.get("anchors"))
        if data.get("output"):
            audio_cues.save_json(audio_cues.project_path(root, data["output"], new=True), timing)
        return timing
    if route in ("cue-save", "cue-save-timing"):
        value = audio_cues.recipe_data(data["recipe"]) if route == "cue-save" else audio_cues.timing_data(data["timing"])
        path = audio_cues.project_path(root, data["output"], new=True)
        audio_cues.save_json(path, value)
        return {"file": path.relative_to(root).as_posix()}
    recipe, timing, seed = data["recipe"], data["timing"], data.get("seed", 0)
    if route == "cue-plan":
        return audio_cues.plan_cue(recipe, timing, seed, root)
    if route == "cue-export-events":
        return audio_cues.export_events(recipe, timing, seed, root, data["output"], "ffmpeg")
    cache = studio_folder(root, "cue-renders")
    if route == "cue-render":
        return audio_cues.render_cue(recipe, timing, seed, root, cache, "ffmpeg", data.get("picture") is True)
    approved = audio_cues.read_project_json(data["approved"], root)
    name = secrets.token_hex(12)
    report = audio_cues.compare_cues(approved, recipe, timing, seed, root, cache,
                                    studio_folder(root, "comparisons") / name, "ffmpeg")
    return {"comparison": f"comparison/{name}/comparison.html", "matched": report["match"]["matched"]}


class Studio(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, args):
        self.config_path = args.config.resolve()
        self.catalog_path = args.catalog.resolve()
        self.root = args.project_root.resolve(strict=True)
        self.jsfx_host = audio_jsfx.host_path(getattr(args, "jsfx_host", None))
        self.jsfx_effects = audio_jsfx.effects_path(self.root, getattr(args, "jsfx_effects", None))
        self.projectconverter = {
            "lib": getattr(args, "projectconverter_lib", None), "java": getattr(args, "projectconverter_java", None),
        }
        self.catalog = (read_catalog(self.catalog_path) if self.catalog_path.exists()
                        else scan(configuration(self.config_path, missing=True)))
        self.token = secrets.token_urlsafe(24)
        self.modify = Lock()
        super().__init__(("127.0.0.1", args.port), Browser)

    def library(self):
        return configuration(self.config_path)


class Browser(BaseHTTPRequestHandler):
    def log_message(self, *_):
        return

    def send(self, status, data, content_type="application/json; charset=utf-8"):
        payload = data if isinstance(data, bytes) else json.dumps(data, ensure_ascii=False).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(payload)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Referrer-Policy", "no-referrer")
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(payload)

    def route(self):
        port = self.server.server_port
        resource = urlsplit(self.path)
        prefix = "/" + self.server.token + "/"
        if self.headers.get("Host") != f"127.0.0.1:{port}" or not resource.path.startswith(prefix):
            self.send(HTTPStatus.NOT_FOUND, {"error": "Studio URL not found"})
            return None, {}
        return resource.path[len(prefix):], parse_qs(resource.query)

    def stream(self, path, size, mime):
        start, end, status = 0, size - 1, HTTPStatus.OK
        if header := self.headers.get("Range"):
            match = re.fullmatch(r"bytes=(\d*)-(\d*)", header)
            if not match or not (match[1] or match[2]):
                return self.send(HTTPStatus.REQUESTED_RANGE_NOT_SATISFIABLE, {"error": "Use one byte range"})
            if match[1]:
                start = int(match[1])
                end = min(end, int(match[2])) if match[2] else end
            else:
                start = max(0, size - int(match[2]))
            if not 0 <= start <= end < size:
                return self.send(HTTPStatus.REQUESTED_RANGE_NOT_SATISFIABLE, {"error": "Byte range unavailable"})
            status = HTTPStatus.PARTIAL_CONTENT
        with path.open("rb") as stream:
            stream.seek(start)
            self.send_response(status)
            self.send_header("Content-Type", mime)
            self.send_header("Content-Length", str(end - start + 1))
            self.send_header("Accept-Ranges", "bytes")
            self.send_header("Cache-Control", "no-store")
            self.send_header("X-Content-Type-Options", "nosniff")
            if status == HTTPStatus.PARTIAL_CONTENT:
                self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
            self.end_headers()
            if self.command == "HEAD":
                return
            remaining = end - start + 1
            while remaining:
                chunk = stream.read(min(remaining, 256 * 1024))
                if not chunk:
                    return
                self.wfile.write(chunk)
                remaining -= len(chunk)

    def do_GET(self):
        try:
            route, query = self.route()
            if route is None:
                return
            if route == "":
                return self.send(HTTPStatus.OK, (HERE / "audio_library.html").read_bytes(), "text/html; charset=utf-8")
            if route == "cue-workshop":
                return self.send(HTTPStatus.OK, (HERE / "audio_cue_workshop.html").read_bytes(), "text/html; charset=utf-8")
            if route == "cue-workshop.js":
                return self.send(HTTPStatus.OK, (HERE / "audio_cue_workshop.js").read_bytes(),
                                 "text/javascript; charset=utf-8")
            if route == "studio.js":
                return self.send(HTTPStatus.OK, (HERE / "audio_library_studio.js").read_bytes(),
                                 "text/javascript; charset=utf-8")
            if route == "wavesurfer.js":
                return self.send(HTTPStatus.OK, (HERE / "vendor/wavesurfer-8.1.1.min.js").read_bytes(),
                                 "text/javascript; charset=utf-8")
            if route == "catalog":
                params = {key: query.get(key, [""])[0] for key in ("q", "library", "category", "offset")}
                config = self.server.library() if self.server.config_path.exists() else None
                overrides = config.get("ucs_overrides", {}) if config is not None else None
                return self.send(HTTPStatus.OK, search(self.server.catalog, params["q"], params["library"],
                                                       offset=int(params["offset"] or 0), category=params["category"],
                                                       overrides=overrides))
            if route == "ucs":
                text, category = (query.get(key, [""])[0] for key in ("q", "category"))
                offset = int(query.get("offset", ["0"])[0])
                return self.send(HTTPStatus.OK, lookup_ucs(text, category, limit=50, offset=offset))
            if route == "revisions":
                root = self.server.root
                jsfx = self.server.jsfx_host.is_file() and self.server.jsfx_effects.is_dir()
                return self.send(HTTPStatus.OK, {"sessions": revisions(root), "dawproject_exports": dawproject_exports(root),
                                                "jsfx": jsfx, "aaf": audio_aaf.available(),
                                                "native_effects": audio_native_effects.available(),
                                                "reaper": audio_reaper.available(**self.server.projectconverter)})
            if route == "jsfx-effects":
                result = audio_jsfx.list_effects(self.server.root, self.server.jsfx_host, self.server.jsfx_effects,
                                                 query.get("q", [""])[0])
                return self.send(HTTPStatus.OK, result)
            if route == "native-bundles":
                return self.send(HTTPStatus.OK, audio_native_effects.bundles(query=query.get("q", [""])[0]))
            if route == "open":
                root = self.server.root
                path = revision_path(root, query.get("name", [""])[0])
                result = inspect_session(path, root)
                result["session_sha256"] = revision_digest(result["session"])
                settings = path.parent / "effect-settings.json"
                if settings.is_file() and settings.resolve() == settings:
                    result["effect_settings"] = f"session/{path.parent.name}/effect-settings.json"
                    try:
                        recipe = read_json(settings, limit=128 * 1024)
                        if isinstance(recipe, dict) and "bundle" in recipe:
                            result["effect_kind"] = "native"
                    except (OSError, ValueError):
                        pass
                return self.send(HTTPStatus.OK, result)
            if route.startswith("dawprojects/") and DAWPROJECT_EXPORT.fullmatch(route.removeprefix("dawprojects/")):
                path = self.server.root / route
                if path.resolve(strict=True) != path or not path.is_file():
                    raise ValueError("Select a DAWproject export inside the project")
                return self.stream(path, path.stat().st_size, "application/zip")
            reaper = re.fullmatch(r"reaper-projects/[a-zA-Z0-9][a-zA-Z0-9_-]{0,72}/reaper-project\.zip", route)
            if reaper:
                path = self.server.root / route
                if path.resolve(strict=True) != path or not path.is_file():
                    raise ValueError("Select a REAPER export inside the project")
                return self.stream(path, path.stat().st_size, "application/zip")
            if AAF_EXPORT.fullmatch(route):
                path = self.server.root / route
                if path.resolve(strict=True) != path or not path.is_file():
                    raise ValueError("Select an AAF export inside the project")
                return self.stream(path, path.stat().st_size, "application/octet-stream")
            settings = re.fullmatch(r"session/([a-zA-Z0-9][a-zA-Z0-9_-]{0,63})/effect-settings\.json", route)
            if settings:
                session = revision_path(self.server.root, settings[1])
                path = session.parent / "effect-settings.json"
                if path.resolve(strict=True) != path or not path.is_file():
                    raise ValueError("Choose settings from a JSFX session revision")
                return self.stream(path, path.stat().st_size, "application/json")
            saved_media = re.fullmatch(r"media/([a-zA-Z0-9][a-zA-Z0-9_-]{0,63})/([0-9]{1,2})", route)
            if saved_media:
                root = self.server.root
                _, sources = load_session(revision_path(root, saved_media[1]), root)
                index = int(saved_media[2])
                if index >= len(sources):
                    raise ValueError("Select a clip in the saved session")
                path = sources[index]
                return self.stream(path, path.stat().st_size, FORMATS[path.suffix.lower()])
            if route.startswith("audio/") and ASSET.fullmatch(route[6:]):
                row = next((item for item in self.server.catalog["assets"] if item["id"] == route[6:]), None)
                if row is None:
                    raise ValueError("Sync the library before opening this asset")
                path = accessible(self.server.library(), row)
                if "sha256" in query:
                    expected = query["sha256"][0]
                    if not DIGEST.fullmatch(expected) or file_digest(path) != expected:
                        raise ValueError("The export changed after review. Sync and review it again.")
                    accessible(self.server.library(), row)
                return self.stream(path, row["size"], FORMATS[path.suffix.lower()])
            cue = re.fullmatch(r"cue-renders/([a-f0-9]{64})/(replay\.mp4|bounce/master\.wav|cue-report\.json)", route)
            if cue:
                expected = self.server.root / "cue-renders" / cue[1] / cue[2]
                path = expected.resolve(strict=True)
                if path != expected or not path.is_file():
                    raise ValueError("Cue artifact is outside the project")
                kind = {".wav": "audio/wav", ".mp4": "video/mp4", ".json": "application/json"}[path.suffix]
                return self.stream(path, path.stat().st_size, kind)
            review = re.fullmatch(r"comparison/([a-f0-9]{24})/(comparison\.html|approved\.wav|candidate\.wav)", route)
            if review:
                expected = self.server.root / "comparisons" / review[1] / review[2]
                path = expected.resolve(strict=True)
                if path != expected or not path.is_file():
                    raise ValueError("Comparison is outside the project")
                if path.suffix == ".html":
                    return self.send(HTTPStatus.OK, path.read_bytes(), "text/html; charset=utf-8")
                return self.stream(path, path.stat().st_size, "audio/wav")
            match = re.fullmatch(
                r"session/([a-zA-Z0-9][a-zA-Z0-9_-]{0,63})/"
                r"(studio\.html|premaster\.wav|master\.wav|loop-seam\.wav|stems/[0-9]{2}\.wav)", route,
            )
            if match:
                base = self.server.root / "sessions" / match[1] / "bounce"
                expected = base / match[2]
                path = expected.resolve(strict=True)
                if path != expected or not path.is_file():
                    raise ValueError("Bounce is outside the project")
                if path.suffix == ".html":
                    return self.send(HTTPStatus.OK, path.read_bytes(), "text/html; charset=utf-8")
                return self.stream(path, path.stat().st_size, "audio/wav")
            self.send(HTTPStatus.NOT_FOUND, {"error": "Studio route not found"})
        except (BrokenPipeError, ConnectionResetError):
            pass
        except (OSError, ValueError, KeyError, TypeError) as error:
            self.send(HTTPStatus.BAD_REQUEST, {"error": str(error)})

    do_HEAD = do_GET

    def receive_dawproject(self, count, name, reference):
        if self.headers.get("Content-Type") != "application/octet-stream" or not 0 < count <= MAX_COPY:
            raise ValueError("Choose a DAWproject archive up to 4 GiB")
        if not self.server.modify.acquire(blocking=False):
            return self.send(HTTPStatus.CONFLICT, {"error": "Another sync or render is running"})
        try:
            root = self.server.root
            original = audio_dawproject.project_path(root, reference, suffix=".dawproject") if reference else None
            destination = new_session_path(root, name)
            with TemporaryDirectory(prefix="gaw-dawproject-upload-", dir=root) as folder:
                archive = Path(folder) / "incoming.dawproject"
                self.connection.settimeout(30)
                with archive.open("xb") as stream:
                    remaining = count
                    while remaining:
                        block = self.rfile.read(min(remaining, 1024**2))
                        if not block:
                            raise ValueError("The DAWproject upload ended early")
                        stream.write(block)
                        remaining -= len(block)
                result = audio_dawproject.import_project(archive, root, destination, "ffmpeg", reference=original)
            return self.send(HTTPStatus.OK, result)
        finally:
            self.server.modify.release()

    def do_POST(self):
        try:
            route, query = self.route()
            if route is None:
                return
            if self.headers.get("Origin") != f"http://127.0.0.1:{self.server.server_port}":
                return self.send(HTTPStatus.FORBIDDEN, {"error": "Use the local Studio page"})
            count = int(self.headers.get("Content-Length", "0"))
            if route == "import-dawproject":
                return self.receive_dawproject(count, query.get("name", [""])[0], query.get("reference", [""])[0])
            if not 0 < count <= 128 * 1024:
                raise ValueError("Studio request is empty or too large")
            data = json.loads(self.rfile.read(count))
            if not isinstance(data, dict):
                raise ValueError("Use a JSON object")
            if not self.server.modify.acquire(blocking=False):
                return self.send(HTTPStatus.CONFLICT, {"error": "Another sync or render is running"})
            try:
                if route == "add":
                    register(self.server.config_path, data["id"], data["label"], data["directory"])
                if route in ("sync", "add"):
                    catalog = scan(self.server.library(), self.server.catalog)
                    update_json(self.server.catalog_path, catalog)
                    self.server.catalog = catalog
                    return self.send(HTTPStatus.OK, catalog["report"])
                if route == "tag-ucs":
                    result = tag_ucs(self.server.config_path, self.server.catalog, data["asset"], data["cat_id"])
                    return self.send(HTTPStatus.OK, result)
                if route == "place-stems":
                    return self.send(HTTPStatus.OK, plan_placement(self.server.catalog, data["assets"], data["sample_rate"]))
                if route in {"cue-open", "cue-open-timing", "cue-import-ffix", "cue-save", "cue-save-timing",
                             "cue-plan", "cue-render", "cue-compare", "cue-export-events"}:
                    return self.send(HTTPStatus.OK, cue_request(self.server.root, route, data))
                if route in ("review-attacks", "apply-attack-edit"):
                    root = self.server.root
                    path = revision_path(root, data["name"])
                    if route == "review-attacks":
                        return self.send(HTTPStatus.OK, audio_attack.review(path, data["targets"], root, "ffmpeg"))
                    recipe = data["proposal"]
                    if "requires" not in recipe or any(row["op"] not in ("trim", "move") for row in recipe["edits"]):
                        raise ValueError("Use the edit from an attack review")
                    return self.send(HTTPStatus.OK, apply_edits(path, recipe, root, "ffmpeg"))
                if route == "mix-review":
                    root = self.server.root
                    path = revision_path(root, data["name"])
                    report = audio_mix_review.review(path, root, "ffmpeg", start=data.get("start"), end=data.get("end"))
                    return self.send(HTTPStatus.OK, report)
                if route in ("jsfx-inspect", "jsfx-apply"):
                    root = self.server.root
                    host, effects = self.server.jsfx_host, self.server.jsfx_effects
                    if route == "jsfx-inspect":
                        result = audio_jsfx.inspect_effect(data["effect"], root, host, effects)
                    else:
                        session = revision_path(root, data["base"])
                        output = new_session_path(root, data["name"])
                        result = audio_jsfx.apply_effect(session, data["track"], data["recipe"], root, output,
                                                         host, effects, expected=data.get("session_sha256"))
                    return self.send(HTTPStatus.OK, result)
                if route == "native-inspect":
                    result = audio_native_effects.inspect_bundle(data["bundle"], data.get("effect_id"))
                    return self.send(HTTPStatus.OK, result)
                if route == "native-apply":
                    root = self.server.root
                    session = revision_path(root, data["base"])
                    output = new_session_path(root, data["name"])
                    result = audio_native_effects.apply_effect(session, data["track"], data["recipe"], root, output,
                                                              expected=data.get("session_sha256"))
                    return self.send(HTTPStatus.OK, result)
                if route in ("export-dawproject", "export-aaf"):
                    root = self.server.root
                    path = revision_path(root, data["name"])
                    name = f"{data['name']}-{secrets.token_hex(4)}"
                    if route == "export-aaf":
                        output = studio_folder(root, "aaf-projects") / (name + ".aaf")
                        result = audio_aaf.export_project(path, root, output, "ffmpeg")
                    else:
                        output = studio_folder(root, "dawprojects") / (name + ".dawproject")
                        result = audio_dawproject.export_project(path, root, output, "ffmpeg")
                    return self.send(HTTPStatus.OK, result)
                if route == "export-reaper":
                    root = self.server.root
                    path = revision_path(root, data["name"])
                    name = f"{data['name']}-{secrets.token_hex(4)}"
                    output = studio_folder(root, "reaper-projects") / name
                    result = audio_reaper.export_session(path, root, output, "ffmpeg", **self.server.projectconverter)
                    return self.send(HTTPStatus.OK, result)
                if route == "import-reaper":
                    root = self.server.root
                    output = new_session_path(root, data["name"])
                    result = audio_reaper.import_session(data["project"], root, output, "ffmpeg",
                                                         reference=data.get("reference"), **self.server.projectconverter)
                    return self.send(HTTPStatus.OK, result)
                if route == "review-stems":
                    root = self.server.root
                    path = revision_path(root, data["name"])
                    _, review = review_revisions(self.server.library(), self.server.catalog, path, root, "ffmpeg")
                    return self.send(HTTPStatus.OK, review)
                if route == "revise-stems":
                    root = self.server.root
                    path = revision_path(root, data["base"])
                    output = new_session_path(root, data["name"])
                    result = revise(self.server.library(), self.server.catalog, path, data["approvals"], root, output, "ffmpeg")
                    result["session"] = (output / "mix-session.json").relative_to(root).as_posix()
                    return self.send(HTTPStatus.OK, result)
                if route in ("compare-stems", "compare-sessions"):
                    root = self.server.root
                    path = revision_path(root, data["base"])
                    parent = studio_folder(root, "comparisons")
                    name = secrets.token_hex(12)
                    start, end = data.get("start"), data.get("end")
                    if route == "compare-stems":
                        report = compare_stems(self.server.library(), self.server.catalog, path, data["approvals"],
                                               root, parent / name, "ffmpeg", start, end)
                    else:
                        candidate = revision_path(root, data["candidate"])
                        args = argparse.Namespace(approved=path, candidate=candidate, ffmpeg="ffmpeg", start=start, end=end)
                        report = compare_sessions(args, root, parent / name)
                    return self.send(HTTPStatus.OK, {"comparison": f"comparison/{name}/comparison.html",
                                                    "matched": report["match"]["matched"]})
                if route == "arrange":
                    name = data["name"]
                    output = new_session_path(self.server.root, name)
                    result = arrange(self.server.library(), self.server.catalog, data["layout"], self.server.root, output)
                    result["session"] = (output / "mix-session.json").relative_to(self.server.root).as_posix()
                    if data.get("bounce") is True:
                        args = argparse.Namespace(session=output / "mix-session.json", ffmpeg="ffmpeg", stem=None,
                                                  export_stems=data.get("export_stems") is True)
                        try:
                            render(args, self.server.root, output / "bounce")
                            result["studio"] = f"session/{name}/studio.html"
                        except (OSError, ValueError, TimeoutExpired) as error:
                            result["render_error"] = str(error)
                    return self.send(HTTPStatus.OK, result)
                self.send(HTTPStatus.NOT_FOUND, {"error": "Studio route not found"})
            finally:
                self.server.modify.release()
        except (BrokenPipeError, ConnectionResetError):
            pass
        except (OSError, ValueError, TypeError, KeyError, TimeoutExpired, RecursionError, OverflowError, BadZipFile,
                ParseError) as error:
            self.send(HTTPStatus.BAD_REQUEST, {"error": str(error)})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    stem_commands = ("review-stems", "revise-stems", "compare-stems")
    for name in ("add", "sync", "search", "ucs", "tag-ucs", "arrange", "place-stems", *stem_commands, "serve"):
        cmd = commands.add_parser(name)
        if name not in ("search", "ucs", "place-stems"):
            cmd.add_argument("--config", type=Path, required=True)
        if name in ("search", "tag-ucs", "arrange", "place-stems", *stem_commands, "serve"):
            cmd.add_argument("--catalog", type=Path, required=True)
        if name in ("arrange", *stem_commands, "serve"):
            cmd.add_argument("--project-root", type=Path, default=Path.cwd())
        if name in ("sync", "arrange", "revise-stems", "compare-stems"):
            cmd.add_argument("--out-dir", type=Path, required=True)
        if name == "add":
            cmd.add_argument("--id", required=True)
            cmd.add_argument("--label", required=True)
            cmd.add_argument("--directory", type=Path, required=True)
        if name == "sync":
            cmd.add_argument("--previous", type=Path)
        if name == "search":
            cmd.add_argument("--config", type=Path, help="Read live UCS corrections from this registry")
            cmd.add_argument("--library", default="")
        if name in ("search", "ucs"):
            cmd.add_argument("--query", default="")
            cmd.add_argument("--category", default="")
            cmd.add_argument("--limit", type=int, default=100)
            cmd.add_argument("--offset", type=int, default=0)
        if name == "tag-ucs":
            cmd.add_argument("--asset", required=True)
            edit = cmd.add_mutually_exclusive_group(required=True)
            edit.add_argument("--cat-id")
            edit.add_argument("--clear", dest="cat_id", action="store_const", const=None)
        if name == "arrange":
            cmd.add_argument("--layout", type=Path, required=True)
        if name == "place-stems":
            cmd.add_argument("--asset", action="append", required=True)
            cmd.add_argument("--sample-rate", type=int, choices=SAMPLE_RATES, default=48000)
        if name in stem_commands:
            cmd.add_argument("--session", type=Path, required=True)
            cmd.add_argument("--ffmpeg", default="ffmpeg")
        if name in ("revise-stems", "compare-stems"):
            cmd.add_argument("--approval", action="append", required=True)
        if name == "compare-stems":
            cmd.add_argument("--start", type=int)
            cmd.add_argument("--end", type=int)
        if name == "serve":
            cmd.add_argument("--port", type=int, default=0)
            cmd.add_argument("--jsfx-host", type=Path, help="Path to the GAW JSFX host")
            cmd.add_argument("--jsfx-effects", type=Path, help="Local JSFX effects folder")
            audio_reaper.options(cmd)
    args = parser.parse_args()
    try:
        if args.command == "serve":
            with Studio(args) as server:
                print(f"http://127.0.0.1:{server.server_port}/{server.token}/", flush=True)
                server.serve_forever()
            return 0
        if args.command == "add":
            result = register(args.config, args.id, args.label, args.directory)
        elif args.command == "sync":
            previous = read_catalog(args.previous) if args.previous else None
            catalog = scan(configuration(args.config), previous)
            args.out_dir.mkdir()
            save_json(args.out_dir / "catalog.json", catalog)
            result = catalog["report"]
            save_json(args.out_dir / "sync-report.json", result)
        elif args.command == "search":
            config = configuration(args.config) if args.config is not None else None
            overrides = config.get("ucs_overrides", {}) if config is not None else None
            result = search(read_catalog(args.catalog), args.query, args.library, args.limit, args.offset,
                            category=args.category, overrides=overrides)
        elif args.command == "ucs":
            result = lookup_ucs(args.query, args.category, args.limit, args.offset)
        elif args.command == "tag-ucs":
            result = tag_ucs(args.config, read_catalog(args.catalog), args.asset, args.cat_id)
        elif args.command == "place-stems":
            result = plan_placement(read_catalog(args.catalog), args.asset, args.sample_rate)
        elif args.command in stem_commands:
            config = configuration(args.config)
            catalog = read_catalog(args.catalog)
            root = args.project_root.resolve(strict=True)
            if args.command == "review-stems":
                _, result = review_revisions(config, catalog, args.session, root, args.ffmpeg)
            elif args.command == "revise-stems":
                result = revise(config, catalog, args.session, args.approval, root, args.out_dir.resolve(), args.ffmpeg)
            else:
                result = compare_stems(config, catalog, args.session, args.approval, root,
                                       args.out_dir.resolve(), args.ffmpeg, args.start, args.end)
        else:
            result = arrange(configuration(args.config), read_catalog(args.catalog), read_json(args.layout, 128 * 1024),
                             args.project_root.resolve(strict=True), args.out_dir.resolve())
        print(json.dumps(result, ensure_ascii=True, allow_nan=False))
    except KeyboardInterrupt:
        return 0
    except (OSError, ValueError, KeyError, TypeError, TimeoutExpired, RecursionError) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
