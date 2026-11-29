"""Measure attacks at intended sample positions and propose linked clip edits."""

import argparse
import json
from pathlib import Path
from statistics import median
from subprocess import TimeoutExpired
import sys
from tempfile import TemporaryDirectory

from audio_mix import MAX_SECONDS, fields, file_digest, mix_stems, numeric, read_session, sample
from audio_session import apply_edits, load, session_digest


FFT_SIZE = 512
HOP = 128


def review_targets(value, session):
    targets = fields(value, ("schema_version", "reference_track", "linked_tracks", "anchors", "radius_ms",
                             "tolerance_ms"), "Attack targets")
    if type(targets.get("schema_version")) is not int or targets["schema_version"] != 1:
        raise ValueError("Attack targets need schema_version 1")
    rate = session["sample_rate"]
    tracks = session["tracks"]
    ref = sample(targets.get("reference_track"), len(tracks) - 1, "Reference clip index")
    if tracks[ref]["mute"] or any(track["solo"] for track in tracks) and not tracks[ref]["solo"]:
        raise ValueError("Choose an audible reference clip")
    linked = targets.get("linked_tracks", [])
    if not isinstance(linked, list) or len(linked) >= len(tracks):
        raise ValueError("Use the indices of other clips recorded with the reference")
    indices = [ref, *(sample(index, len(tracks) - 1, "Linked clip index") for index in linked)]
    if len(set(indices)) != len(indices):
        raise ValueError("Choose each linked clip once")
    anchors = targets.get("anchors")
    if not isinstance(anchors, list) or not 1 <= len(anchors) <= 32:
        raise ValueError("Add 1 to 32 intended attack positions in samples")
    anchors = sorted(sample(point, rate * MAX_SECONDS - 1, "Intended attack") for point in anchors)
    if len(set(anchors)) != len(anchors):
        raise ValueError("Use distinct attack positions")
    radius = round(numeric(targets.get("radius_ms", 100), 15, 500, "Search radius (ms)") * rate / 1000)
    tolerance = round(numeric(targets.get("tolerance_ms", 5), 1, 30, "Timing tolerance (ms)") * rate / 1000)
    return indices, anchors, radius, tolerance


def attack_candidates(audio, rate, np, librosa):
    spectrum = np.max(np.abs(librosa.stft(audio.T, n_fft=FFT_SIZE, hop_length=HOP)), axis=0)
    if not np.max(spectrum):
        return []
    flux = librosa.onset.onset_strength(S=librosa.amplitude_to_db(spectrum, ref=np.max), sr=rate,
                                       hop_length=HOP, n_fft=FFT_SIZE)
    peaks = librosa.onset.onset_detect(onset_envelope=flux, sr=rate, hop_length=HOP)
    # Refine the spectral candidates against the local rise in stereo energy.
    power = np.max(np.square(audio, dtype=np.float64), axis=1)
    window = max(1, rate // 1000)
    energy = np.convolve(power, np.full(window, 1 / window), mode="same")
    points = set()
    for frame in peaks:
        peak = int(frame) * HOP
        lo, hi = max(0, peak - rate // 40), min(len(energy), peak + rate // 60)
        region = energy[lo:hi]
        floor = np.median(region[:max(1, len(region) // 4)])
        top = np.max(region)
        if top < max(1e-8, floor * 4):
            continue
        crossings = np.flatnonzero(region > max(floor * 4, top * .01, 1e-8))
        if len(crossings):
            points.add(lo + int(crossings[0]))
    return sorted(points)


def measure_anchors(path, rate, placement, anchors, radius, sf, np, librosa):
    rows = []
    padding = round(rate * .045)
    with sf.SoundFile(path) as stream:
        for target in anchors:
            local = target - placement
            start = max(0, local - radius - padding)
            end = min(stream.frames, local + radius + padding + 1)
            matches = []
            if end - start >= FFT_SIZE:
                stream.seek(start)
                audio = stream.read(end - start, dtype="float32", always_2d=True)
                offsets = attack_candidates(audio, rate, np, librosa)
                matches = [start + offset + placement for offset in offsets if abs(start + offset - local) <= radius]
            row = {"target_sample": target, "candidate_samples": matches}
            if len(matches) == 1:
                at = matches[0]
                row.update(status="measured", observed_sample=at, drift_samples=at - target)
            else:
                row["status"] = "ambiguous" if matches else "unobserved"
            rows.append(row)
    return rows


def linked_edits(indices, tracks, printed, paths, shift, limit, sf):
    edits = []
    for index, rendered, path in zip(indices, printed, paths, strict=True):
        track = tracks[index]
        start = track["at_sample"]
        length = rendered["clip_samples"]
        move = start + shift
        if move + length > limit or move + length <= 0:
            return [], {"track": index, "detail": "The correction would move a linked clip outside the arrangement."}
        if move < 0:
            with sf.SoundFile(path) as stream:
                leading = stream.read(-move, dtype="float32", always_2d=True)
            if leading.any():
                return [], {"track": index, "detail": "The correction would cut audio at the beginning of a linked clip."}
            edits.append({"op": "trim", "track": index, "start_sample": -shift, "end_sample": start + length})
        edits.append({"op": "move", "track": index, "at_sample": max(0, move)})
    return edits, None


def review(session_path, targets, root, ffmpeg):
    session, sources = load(session_path, root)
    indices, anchors, radius, tolerance = review_targets(targets, session)
    try:
        import librosa
        import numpy as np
        import soundfile as sf
    except ImportError as error:
        raise ValueError("Attack review needs librosa. Install it in the Python environment running GAW.") from error

    rate = session["sample_rate"]
    tracks = session["tracks"]
    group_sources = [sources[index] for index in indices]
    digests = {source: file_digest(source) for source in set(group_sources)}
    receipt = {"session_sha256": session_digest(session), "sample_rate": rate, "reference_track": indices[0],
               "tracks": [{"index": index, "name": tracks[index]["name"]} for index in indices],
               "radius_samples": radius, "tolerance_samples": tolerance}
    with TemporaryDirectory(prefix="gaw-audio-attack-") as folder:
        stage = Path(folder)
        clips = [{**tracks[index], "at_sample": 0, "mute": False, "solo": False, "pan": 0} for index in indices]
        printed, _, stems = mix_stems(argparse.Namespace(ffmpeg=ffmpeg), {"sample_rate": rate, "tracks": clips},
                                      group_sources, stage, stage / "mix.wav", stage / "prints", align_stems=False)
        paths = [stage / "prints" / Path(stem["file"]).name for stem in stems]
        observations = measure_anchors(paths[0], rate, tracks[indices[0]]["at_sample"], anchors, radius, sf, np, librosa)
        receipt.update(observations=observations, status="unresolved", proposal=None)
        if load(session_path, root)[0] != session or any(file_digest(path) != digest for path, digest in digests.items()):
            raise ValueError("The session or a source changed during the review. Run the review again.")
        if any(row["status"] != "measured" for row in observations):
            return receipt
        drifts = [row["drift_samples"] for row in observations]
        if all(abs(drift) <= tolerance for drift in drifts):
            return {**receipt, "status": "aligned"}
        displacement = -round(median(drifts))
        if any(abs(drift + displacement) > tolerance for drift in drifts):
            return {**receipt, "status": "variable"}
        edits, blocker = linked_edits(indices, tracks, printed, paths, displacement, rate * MAX_SECONDS, sf)
        if blocker is not None:
            return {**receipt, "status": "blocked", "blocker": blocker}
    proposal = {
        "edits": edits,
        "requires": {"session_sha256": receipt["session_sha256"],
                     "sources": {path.relative_to(root).as_posix(): digest for path, digest in digests.items()}},
    }
    try:
        apply_edits(session_path, proposal, root, ffmpeg)
    except ValueError as error:
        return {**receipt, "status": "blocked", "blocker": {"detail": str(error)}}
    return {**receipt, "status": "proposed", "displacement_samples": displacement, "proposal": proposal}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--session", type=Path, required=True)
    parser.add_argument("--targets", type=Path, required=True)
    parser.add_argument("--output", type=Path, help="New timeline edit recipe, written when a shift is proposed")
    parser.add_argument("--project-root", type=Path, default=Path.cwd())
    parser.add_argument("--ffmpeg", default="ffmpeg")
    args = parser.parse_args()
    try:
        root = args.project_root.resolve(strict=True)
        output = (root / args.output).resolve() if args.output is not None else None
        if output is not None and (not output.is_relative_to(root) or output.exists() or not output.parent.is_dir()):
            raise ValueError("Choose a new edit recipe filename inside the audio project")
        result = review(root / args.session, read_session(root / args.targets, root), root, args.ffmpeg)
        if output is not None and result["proposal"] is not None:
            with output.open("x", encoding="utf-8") as stream:
                stream.write(json.dumps(result["proposal"], indent=2, allow_nan=False) + "\n")
        print(json.dumps(result, allow_nan=False))
    except (OSError, ValueError, KeyError, TypeError, TimeoutExpired, RecursionError) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
