"""Author and replay game sound cues using captured or sample-indexed events."""

import argparse
import hashlib
import json
from pathlib import Path
import re
from subprocess import TimeoutExpired
import sys
from tempfile import TemporaryDirectory

from audio_mix import (
    MAX_SECONDS, MAX_TRACKS, SAMPLE_RATES, compare_sessions, ffmpeg, fields, file_digest, input_audio,
    mix_stems, normalize_session, read_session, render, sample, wav_layout,
)
from vfx_capture_review import capture_file, encode_video, index_capture


PHASES = ("cast", "charge", "impact", "tail")
IDENTIFIER = re.compile(r"[A-Za-z0-9][A-Za-z0-9_-]{0,63}")
SHA256 = re.compile(r"[a-f0-9]{64}")
CAPTURE_INPUTS = ("complete.txt", "frames.csv", "capture.json", "trace.txt")
RENDER_VERSION = 1


def project_path(root, path, *, directory=False, new=False):
    resolved = (root / Path(path)).resolve(strict=not new)
    if not resolved.is_relative_to(root):
        raise ValueError("Cue paths must be inside the audio project")
    if new:
        if resolved.exists() or not resolved.parent.is_dir():
            raise ValueError("Choose a new cue path with an existing parent")
    elif not (resolved.is_dir() if directory else resolved.is_file()):
        raise ValueError("Select an existing cue folder" if directory else "Select an existing cue file")
    return resolved


def read_project_json(path, root):
    return read_session(project_path(root, path), root)


def save_json(path, data):
    payload = json.dumps(data, indent=2, ensure_ascii=False, allow_nan=False) + "\n"
    with path.open("x", encoding="utf-8") as stream:
        stream.write(payload)


def digest_json(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, allow_nan=False).encode("utf-8")).hexdigest()


def identifier(value, label):
    if not isinstance(value, str) or not IDENTIFIER.fullmatch(value):
        raise ValueError(f"{label} needs an ID of up to 64 letters, digits, underscores, or hyphens")
    return value


def capture_sample(frame, fps, rate):
    return (frame * rate + fps // 2) // fps


def timing_data(value):
    timing = fields(value, ("schema_version", "sample_rate", "duration_samples", "markers", "source"), "Cue timing")
    if type(timing.get("schema_version")) is not int or timing["schema_version"] != 1:
        raise ValueError("Cue timing needs schema_version 1")
    rate = timing.get("sample_rate")
    if type(rate) is not int or rate not in SAMPLE_RATES:
        raise ValueError("Cue sample rate must be 44100, 48000, or 96000")
    duration = sample(timing.get("duration_samples"), rate * MAX_SECONDS, "Cue duration")
    markers = fields(timing.get("markers"), PHASES, "Cue markers")
    if not markers or duration < 2:
        raise ValueError("Add at least one marker inside a cue of two samples or longer")
    for phase, at in markers.items():
        sample(at, duration - 1, f"{phase} marker")
    if "source" in timing:
        source = fields(timing["source"], ("type", "capture", "frame_rate", "frame_count",
                         "anchors", "capture_files", "context"), "Capture source")
        if source.get("type") != "ffix_capture" or not isinstance(source.get("capture"), str):
            raise ValueError("Use the FFIX importer to record source footage and anchors")
        fps = sample(source.get("frame_rate"), 240, "Capture frame rate")
        frames = sample(source.get("frame_count"), 36000, "Capture frame count")
        anchors = fields(source.get("anchors"), PHASES, "Capture anchors")
        hashes = fields(source.get("capture_files"), CAPTURE_INPUTS, "Capture file hashes")
        if not {"complete.txt", "frames.csv"} <= hashes.keys() or any(
            not isinstance(digest, str) or not SHA256.fullmatch(digest) for digest in hashes.values()
        ):
            raise ValueError("Use the original capture timing file hashes")
        if fps == 0 or frames < 2 or anchors.keys() != markers.keys() or capture_sample(frames, fps, rate) != duration:
            raise ValueError("Capture anchors, frame count, and timing disagree")
        for phase, anchor in anchors.items():
            row = fields(anchor, ("cue", "frame", "native_tick"), "Capture anchor")
            frame = sample(row.get("frame"), frames - 1, "Capture anchor frame")
            if not isinstance(row.get("cue"), str) or capture_sample(frame, fps, rate) != markers[phase]:
                raise ValueError(f"Capture frame does not match the {phase} marker")
            tick = row.get("native_tick")
            if tick is not None and (type(tick) is not int or tick < 0):
                raise ValueError("Use the recorded nonnegative native tick when available")
    return timing


def import_ffix(capture, root, rate, overrides=None):
    capture = project_path(root, capture, directory=True)
    overrides = fields(overrides if overrides is not None else {}, PHASES, "Capture marker choices")
    if type(rate) is not int or rate not in SAMPLE_RATES:
        raise ValueError("Cue sample rate must be 44100, 48000, or 96000")
    take = index_capture(capture)
    cues = take["cues"]
    defaults = {"cast": "prepare", "charge": "chant",
                "impact": "status_change" if "status_change" in cues else "hp_change", "tail": "last_active_frame"}
    anchors, markers = {}, {}
    fps, frames = take["video_fps"], take["frame_count"]
    for phase in PHASES:
        name = overrides.get(phase, defaults[phase])
        if phase in overrides and (not isinstance(name, str) or name not in cues):
            raise ValueError(f"Choose a recorded {phase} cue from {', '.join(cues)}")
        if name in cues:
            row = cues[name]
            markers[phase] = capture_sample(row["frame"], fps, rate)
            anchors[phase] = {"cue": name, "frame": row["frame"], "native_tick": row["native_tick"]}
    capture_files = {}
    for name in CAPTURE_INPUTS:
        path = capture_file(capture, name, optional=True)
        if path is not None:
            capture_files[name] = file_digest(path)
    return timing_data({
        "schema_version": 1, "sample_rate": rate, "duration_samples": capture_sample(frames, fps, rate), "markers": markers,
        "source": {"type": "ffix_capture", "capture": capture.relative_to(root).as_posix(), "frame_rate": fps,
                   "frame_count": frames, "anchors": anchors, "capture_files": capture_files, "context": take["context"]},
    })


def recipe_data(value):
    recipe = fields(value, ("schema_version", "id", "layers", "master"), "Cue recipe")
    if type(recipe.get("schema_version")) is not int or recipe["schema_version"] != 1:
        raise ValueError("Cue recipe needs schema_version 1")
    identifier(recipe.get("id"), "Cue")
    layers = recipe.get("layers")
    if not isinstance(layers, list) or not 1 <= len(layers) <= MAX_TRACKS:
        raise ValueError(f"Supply 1–{MAX_TRACKS} cue layers")
    layer_ids = set()
    for layer in layers:
        fields(layer, ("id", "phase", "offset_samples", "variants"), "Cue layer")
        layer_id = identifier(layer.get("id"), "Cue layer")
        if layer_id in layer_ids or layer.get("phase") not in PHASES:
            raise ValueError("Give each lane a distinct layer ID and a cast, charge, impact, or tail marker")
        layer_ids.add(layer_id)
        if type(layer.get("offset_samples", 0)) is not int:
            raise ValueError("Layer offset must be an integer number of samples")
        variants = layer.get("variants")
        if not isinstance(variants, list) or not 1 <= len(variants) <= 64:
            raise ValueError("Use 1–64 takes per layer")
        ids = set()
        for variant in variants:
            fields(variant, ("id", "clip"), "Cue variant")
            key = identifier(variant.get("id"), "Cue variant")
            if key in ids:
                raise ValueError("Give each take on a layer a distinct ID")
            ids.add(key)
            clip = fields(variant.get("clip"), ("file", "name", "in_sample", "out_sample", "fade_in_samples",
                          "fade_out_samples", "gain_db", "pan", "mute", "solo", "eq", "window"), "Cue variant clip")
            if not isinstance(clip.get("file"), str) or not clip["file"]:
                raise ValueError("Assign a project audio file to each take")
    return recipe


def plan_cue(recipe, timing, seed, root):
    recipe, timing = recipe_data(recipe), timing_data(timing)
    seed = sample(seed, 2**32 - 1, "Variation seed")
    rate = timing["sample_rate"]
    selection, clips = [], []
    for layer in recipe["layers"]:
        phase = layer["phase"]
        if phase not in timing["markers"]:
            raise ValueError(f"Add a {phase} marker before placing {layer['id']}")
        marker = timing["markers"][phase]
        position = sample(marker + layer.get("offset_samples", 0), rate * MAX_SECONDS - 1, f"{layer['id']} placement")
        # Hash IDs only, so a reordered recipe or revised recording retains its take choice.
        variant = min(layer["variants"], key=lambda item: digest_json([recipe["id"], layer["id"], seed, item["id"]]))
        clip = {"name": layer["id"], **variant["clip"], "at_sample": position}
        clips.append(clip)
        selection.append({"id": layer["id"], "phase": phase, "variant": variant["id"],
                          "marker_sample": marker, "start_sample": position})
    session, sources = normalize_session({
        "schema_version": 1, "sample_rate": rate, "tracks": clips, "minimum_samples": timing["duration_samples"],
        "master": recipe.get("master", {}),
    }, root)
    digests = {path: file_digest(path) for path in set(sources)}
    for row, clip, source in zip(selection, session["tracks"], sources, strict=True):
        row.update(file=clip["file"], source_sha256=digests[source])
    identity = {"renderer": RENDER_VERSION, "cue": recipe["id"], "timing": timing, "layers": selection, "session": session}
    return {**identity, "seed": seed, "fingerprint": digest_json(identity)}


def picture_inputs(timing, root):
    source = timing.get("source")
    if source is None:
        raise ValueError("Picture replay needs timing imported from an FFIX capture")
    capture = project_path(root, source["capture"], directory=True)
    anchors = {phase: anchor["cue"] for phase, anchor in source["anchors"].items()}
    if import_ffix(capture, root, timing["sample_rate"], anchors) != timing:
        raise ValueError("Reimport the capture because its timing or source files changed")
    return capture, capture_file(capture, "camera.rgb")


def render_picture(ffmpeg_name, capture, master, stage):
    picture = stage / "picture.mp4"
    encode_video(capture, index_capture(capture), picture)
    replay = stage / "replay.mp4"
    ffmpeg(argparse.Namespace(ffmpeg=ffmpeg_name), [
        "-v", "error", "-n", "-protocol_whitelist", "file,pipe", "-i", picture, *input_audio(master),
        "-map", "0:v:0", "-map", "1:a:0", "-c:v", "copy", "-c:a", "aac", "-b:a", "256k",
        "-movflags", "+faststart", replay,
    ], stage)
    picture.unlink()
    return {"file": replay.name, "sha256": file_digest(replay)}


def mixed_layers(plan, mix):
    return [
        {**row, "end_sample": track["end_sample"], "mixed": track["audible"]}
        for row, track in zip(plan["layers"], mix["tracks"], strict=True)
    ]


def cached_bundle(bundle, plan, root):
    expected = bundle / "cue-report.json"
    if expected.resolve(strict=True) != expected:
        raise ValueError("Use a regular cue cache folder")
    report = read_session(expected, root)
    if (not isinstance(report, dict) or report.get("bundle") != bundle.relative_to(root).as_posix()
        or report.get("fingerprint") != plan["fingerprint"] or report.get("session") != plan["session"]
        or report.get("timing") != plan["timing"]):
        raise ValueError("The existing cue cache report does not match this render")
    mix_path = bundle / "bounce/mix-report.json"
    if mix_path.resolve(strict=True) != mix_path:
        raise ValueError("Use a regular cue mix report")
    mix = read_session(mix_path, root)
    if report.get("layers") != mixed_layers(plan, mix) or report.get("sample_frames") != mix["sample_frames"]:
        raise ValueError("The existing cue cache report does not match this render")
    artifacts = {"mix-session.json": report.get("session_sha256"), "bounce/master.wav": report.get("master_sha256")}
    if plan.get("picture_sha256"):
        replay = report.get("replay")
        artifacts["replay.mp4"] = replay.get("sha256") if isinstance(replay, dict) else None
    for path, digest in artifacts.items():
        artifact = bundle / path
        if artifact.resolve(strict=True) != artifact or file_digest(artifact) != digest:
            raise ValueError("The existing cue cache artifact changed. Select a fresh cache folder.")
    return {**report, "status": "reused", "seed": plan["seed"]}


def verify_selected_sources(layers, root):
    for path, digest in {(row["file"], row["source_sha256"]) for row in layers}:
        if file_digest(project_path(root, path)) != digest:
            raise ValueError("A selected take changed during the render. Try the cue again.")


def render_cue(recipe, timing, seed, root, cache, ffmpeg_name, picture=False):
    cache = project_path(root, cache, directory=True)
    plan = plan_cue(recipe, timing, seed, root)
    capture = raw = None
    if picture:
        capture, raw = picture_inputs(plan["timing"], root)
        plan["picture_sha256"] = file_digest(raw)
        plan["fingerprint"] = digest_json([plan["fingerprint"], plan["picture_sha256"]])
    bundle = cache / plan["fingerprint"]
    if bundle.exists():
        return cached_bundle(bundle, plan, root)

    relative = bundle.relative_to(root).as_posix()
    with TemporaryDirectory(prefix="gaw-audio-cue-", dir=cache) as folder:
        stage = Path(folder) / "ready"
        stage.mkdir()
        session = stage / "mix-session.json"
        save_json(session, plan["session"])
        render(argparse.Namespace(session=session, ffmpeg=ffmpeg_name), root, stage / "bounce")
        mix = read_session(stage / "bounce/mix-report.json", root)
        master = stage / "bounce/master.wav"
        report = {**plan, "status": "rendered", "bundle": relative, "sample_frames": mix["sample_frames"],
                  "session_sha256": file_digest(session), "master_sha256": file_digest(master)}
        report["layers"] = mixed_layers(plan, mix)
        verify_selected_sources(report["layers"], root)
        if capture is not None:
            report["replay"] = render_picture(ffmpeg_name, capture, master, stage)
            if file_digest(raw) != plan["picture_sha256"]:
                raise ValueError("The recorded picture changed during rendering")
            picture_inputs(plan["timing"], root)
        save_json(stage / "cue-report.json", report)
        try:
            stage.rename(bundle)
        except OSError:
            if not bundle.is_dir():
                raise
            return cached_bundle(bundle, plan, root)
    return report


def export_events(recipe, timing, seed, root, output, ffmpeg_name):
    output = project_path(root, output, directory=True, new=True)
    plan = plan_cue(recipe, timing, seed, root)
    rate = plan["session"]["sample_rate"]
    # Keep the mixer edits and render every track from its event-relative origin.
    tracks = [{**track, "at_sample": 0} for track in plan["session"]["tracks"]]
    sources = [project_path(root, track["file"]) for track in tracks]
    with TemporaryDirectory(prefix="gaw-cue-events-", dir=output.parent) as folder:
        workspace = Path(folder)
        stage = workspace / "ready"
        stage.mkdir()
        report, _, stems = mix_stems(argparse.Namespace(ffmpeg=ffmpeg_name), {"tracks": tracks, "sample_rate": rate},
                                     sources, workspace, workspace / "premaster.wav", stage / "stems", align_stems=False)
        layers = []
        for stem in stems:
            index = stem["track"]
            row = plan["layers"][index]
            path = stage / stem["file"]
            frames = report[index]["clip_samples"]
            if wav_layout(path) != (rate, 2, frames):
                raise ValueError(f"{row['id']}: the printed event layer has the wrong sample layout")
            layers.append({**{key: row[key] for key in ("id", "phase", "variant", "source_sha256")},
                           "offset_samples": row["start_sample"] - row["marker_sample"],
                           "reference_start_sample": row["start_sample"], "sample_frames": frames,
                           "file": stem["file"], "sha256": file_digest(path)})
        verify_selected_sources(plan["layers"], root)
        manifest = {key: plan[key] for key in ("cue", "seed", "fingerprint")}
        manifest.update(schema_version=1, sample_rate=rate, channels=2, mix_stage="premaster", layers=layers)
        save_json(stage / "event-cue.json", manifest)
        stage.rename(output)
    return {**manifest, "bundle": output.relative_to(root).as_posix()}


def compare_cues(approved, candidate, timing, seed, root, cache, output, ffmpeg_name):
    output = project_path(root, output, directory=True, new=True)
    left, right = recipe_data(approved), recipe_data(candidate)
    if left["id"] != right["id"]:
        raise ValueError("Keep the same cue ID across the two versions")
    a = render_cue(left, timing, seed, root, cache, ffmpeg_name)
    b = render_cue(right, timing, seed, root, cache, ffmpeg_name)
    paths = [root / entry["bundle"] for entry in (a, b)]
    args = argparse.Namespace(approved=paths[0] / "mix-session.json", candidate=paths[1] / "mix-session.json",
                              ffmpeg=ffmpeg_name, start=None, end=None)
    receipt_keys = ("status", "bundle", "fingerprint", "layers", "master_sha256")
    return compare_sessions(args, root, output, masters=[path / "bounce/master.wav" for path in paths],
                            revision={"cue": left["id"], "markers": timing["markers"], "seed": seed,
                                      "timing": timing, "approved": {key: a[key] for key in receipt_keys},
                                      "candidate": {key: b[key] for key in receipt_keys}})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    importer = commands.add_parser("import-ffix")
    importer.add_argument("--capture", type=Path, required=True)
    importer.add_argument("--sample-rate", type=int, default=48000)
    importer.add_argument("--output", type=Path, required=True)
    for phase in PHASES:
        importer.add_argument("--" + phase)
    plan = commands.add_parser("plan")
    preview = commands.add_parser("render")
    events = commands.add_parser("export-events")
    events.add_argument("--out-dir", type=Path, required=True)
    events.add_argument("--ffmpeg", default="ffmpeg")
    comparison = commands.add_parser("compare")
    comparison.add_argument("--approved", type=Path, required=True)
    comparison.add_argument("--candidate", type=Path, required=True)
    comparison.add_argument("--out-dir", type=Path, required=True)
    preview.add_argument("--picture", action="store_true")
    for command in (plan, preview, events, comparison):
        command.add_argument("--timing", type=Path, required=True)
        command.add_argument("--seed", type=int, default=0)
    for command in (plan, preview, events):
        command.add_argument("--recipe", type=Path, required=True)
    for command in (preview, comparison):
        command.add_argument("--cache", type=Path, required=True)
        command.add_argument("--ffmpeg", default="ffmpeg")
    for command in (importer, plan, preview, events, comparison):
        command.add_argument("--project-root", type=Path, default=Path.cwd())
    args = parser.parse_args()
    try:
        root = args.project_root.resolve(strict=True)
        if args.command == "import-ffix":
            choices = {phase: getattr(args, phase) for phase in PHASES if getattr(args, phase) is not None}
            result = import_ffix(args.capture, root, args.sample_rate, choices)
            save_json(project_path(root, args.output, new=True), result)
        else:
            timing = read_project_json(args.timing, root)
            if args.command == "compare":
                result = compare_cues(read_project_json(args.approved, root), read_project_json(args.candidate, root),
                                      timing, args.seed, root, args.cache, args.out_dir, args.ffmpeg)
            else:
                recipe = read_project_json(args.recipe, root)
                if args.command == "plan":
                    result = plan_cue(recipe, timing, args.seed, root)
                elif args.command == "export-events":
                    result = export_events(recipe, timing, args.seed, root, args.out_dir, args.ffmpeg)
                else:
                    result = render_cue(recipe, timing, args.seed, root, args.cache, args.ffmpeg, args.picture)
        print(json.dumps(result, allow_nan=False))
    except (OSError, ValueError, KeyError, TypeError, RecursionError, TimeoutExpired) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
