"""Inspect and edit Music Workshop sessions without changing their sources."""

import argparse
import hashlib
import json
from pathlib import Path
from subprocess import TimeoutExpired
import sys
from tempfile import TemporaryDirectory

from audio_mix import (
    MAX_SECONDS, MAX_TRACKS, clip_span, fields, file_digest, normalize_session, read_session, sample,
    stage_stem, wav_layout,
)


def source_info(path, rate):
    layout = wav_layout(path) if path.suffix.lower() == ".wav" else None
    native_rate, channels, frames = layout or (None, None, None)
    return {"bytes": path.stat().st_size, "seconds": frames / native_rate if native_rate else None,
            "samples": frames if rate == native_rate else None, "channels": channels}


def load(path, root):
    return normalize_session(read_session(path, root), root)


def session_digest(session):
    return hashlib.sha256(json.dumps(session, sort_keys=True, allow_nan=False).encode("utf-8")).hexdigest()


def inspect(path, root):
    session, sources = load(path, root)
    cache = {}
    tracks = []
    rate = session["sample_rate"]
    for track, source in zip(session["tracks"], sources):
        if source not in cache:
            cache[source] = source_info(source, rate)
        tracks.append(cache[source])
    return {"session": session, "sources": tracks}


def validate_known(session, sources, decoded=None):
    rate = session["sample_rate"]
    ends = []
    for track, source in zip(session["tracks"], sources):
        known = decoded.get(source) if decoded else None
        if known is None:
            known = source_info(source, rate)["samples"]
        if known is None:
            known = track["out_sample"]
        if known is not None:
            _, left, right = clip_span(track, known, rate)
            ends.append(track["at_sample"] + right - left)
    loop = session["loop"]
    if loop and len(ends) == len(sources) and loop["end_sample"] > max(session.get("minimum_samples", 0), *ends):
        raise ValueError("The game loop ends after the arrangement")


def source_shape(source, rate, ffmpeg):
    info = source_info(source, rate)
    if info["samples"] is not None:
        return info["channels"], info["samples"]
    with TemporaryDirectory(prefix="gaw-timeline-") as tmp:
        _, channels, frames = stage_stem(argparse.Namespace(ffmpeg=ffmpeg), source, rate, Path(tmp) / "source.wav")
    return channels, frames


def edit(path, recipe, root, ffmpeg):
    return apply_edits(path, read_session(recipe, root), root, ffmpeg)


def apply_edits(path, recipe, root, ffmpeg):
    session, sources = load(path, root)
    recipe = fields(recipe, ("edits", "requires"), "Edit recipe")
    if "requires" in recipe:
        required = fields(recipe["requires"], ("session_sha256", "sources"), "Edit requirements")
        if required.get("session_sha256") != session_digest(session):
            raise ValueError("The session changed after the edit was proposed. Review it again.")
        by_name = {track["file"]: source for track, source in zip(session["tracks"], sources, strict=True)}
        for name, digest in fields(required.get("sources"), by_name, "Reviewed sources").items():
            if file_digest(by_name[name]) != digest:
                raise ValueError("A reviewed audio source changed. Review it again.")
    edits = recipe.get("edits")
    if not isinstance(edits, list) or not 1 <= len(edits) <= 128:
        raise ValueError("Supply 1–128 timeline edits")
    rate = session["sample_rate"]
    limit = MAX_SECONDS * rate
    tracks = session["tracks"]
    known = {}
    for entry in edits:
        if not isinstance(entry, dict) or not isinstance(entry.get("op"), str):
            raise ValueError("Each timeline edit needs an operation")
        action = entry["op"]
        keys = {"split": ("sample",), "trim": ("start_sample", "end_sample"),
                "move": ("at_sample",), "remove": (), "clip": ("settings",)}
        if action not in keys:
            raise ValueError("Use split, trim, move, remove, or clip")
        fields(entry, ("op", "track", *keys[action]), "Timeline edit")
        index = sample(entry.get("track"), len(tracks) - 1, "Zero-based clip index")
        track = tracks[index]
        if action == "move":
            track["at_sample"] = sample(entry.get("at_sample"), limit, "Placement")
            continue
        if action == "remove":
            if len(tracks) == 1:
                raise ValueError("Keep at least one clip in the published session")
            tracks.pop(index)
            sources.pop(index)
            continue
        if action == "clip":
            controls = fields(entry.get("settings"), ("name", "pan", "gain_db", "mute", "solo",
                                                       "fade_in_samples", "fade_out_samples", "eq"), "Clip controls")
            track.update(controls)
            tracks[index] = normalize_session({"schema_version": 1, "sample_rate": rate, "tracks": [track]}, root)[0]["tracks"][0]
            continue
        source = sources[index]
        if source not in known:
            known[source] = source_shape(source, rate, ffmpeg)[1]
        _, left, right = clip_span(track, known[source], rate)
        at = track["at_sample"]
        end = at + right - left
        if action == "split":
            point = sample(entry.get("sample"), limit, "Split sample")
            if not at < point < end or len(tracks) >= MAX_TRACKS:
                raise ValueError(f"Split inside a clip with room for up to {MAX_TRACKS} clips")
            cut = left + point - at
            tail = {**track, "at_sample": point, "window": {"start_sample": cut, "end_sample": right}}
            track["window"] = {"start_sample": left, "end_sample": cut}
            tracks.insert(index + 1, tail)
            sources.insert(index + 1, source)
        else:
            start = sample(entry.get("start_sample"), limit, "Trim start")
            stop = sample(entry.get("end_sample"), limit, "Trim end")
            if not at <= start < stop <= end:
                raise ValueError("Trim must retain at least one sample inside the clip")
            track["window"] = {"start_sample": left + start - at, "end_sample": left + stop - at}
            track["at_sample"] = start
    session, sources = normalize_session(session, root)
    validate_known(session, sources, known)
    return session


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="command", required=True)
    for command in ("inspect", "edit"):
        mode = modes.add_parser(command)
        mode.add_argument("--session", type=Path, required=True)
        mode.add_argument("--project-root", type=Path, default=Path.cwd())
        if command == "edit":
            mode.add_argument("--edits", type=Path, required=True)
            mode.add_argument("--output", type=Path, required=True)
            mode.add_argument("--ffmpeg", default="ffmpeg")
    args = parser.parse_args()
    try:
        root = args.project_root.resolve(strict=True)
        if args.command == "inspect":
            result = inspect(args.session, root)
        else:
            if not args.output.resolve().is_relative_to(root):
                raise ValueError("Choose a new output file inside the audio project")
            result = edit(args.session, args.edits, root, args.ffmpeg)
            payload = json.dumps(result, indent=2, allow_nan=False) + "\n"
            with args.output.open("x", encoding="utf-8") as stream:
                stream.write(payload)
        print(json.dumps(result, allow_nan=False))
    except (OSError, TypeError, ValueError, RecursionError, TimeoutExpired) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
