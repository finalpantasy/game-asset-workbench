"""Export a sample-positioned AAF with embedded audio for Ardour and Logic Pro."""

import argparse
import importlib.util
import json
import os
from pathlib import Path
from subprocess import TimeoutExpired
import sys
from tempfile import TemporaryDirectory
import wave

from audio_dawproject import project_path
from audio_mix import MAX_PCM_BYTES, clip_span, ffmpeg, file_digest, input_audio, sample_stats, stage_stem, track_filters
from audio_session import load, session_digest


AUDIO_CHANNEL_COMBINER = "6b46dd7a-132d-4856-ab21-8b751d8462ec"


def available():
    return importlib.util.find_spec("aaf2") is not None


def print_clips(args, tracks, sources, rate, work):
    decoded, prints, omitted = {}, [], []
    peak = -240
    audio_bytes, decoded_bytes = 0, 0
    solo = any(track["solo"] for track in tracks)
    for index, (track, source) in enumerate(zip(tracks, sources, strict=True)):
        if track["mute"] or (solo and not track["solo"]):
            omitted.append(track["name"])
            continue
        if source not in decoded:
            target = work / f"source-{index}.wav"
            decoded[source] = stage_stem(args, source, rate, target)
            if target.is_file():
                decoded_bytes += target.stat().st_size
            if decoded_bytes > MAX_PCM_BYTES:
                raise ValueError("The decoded AAF sources exceed the 4 GiB workspace budget")
        stem, channels, length = decoded[source]
        end, left, right = clip_span(track, length, rate)
        frames = right - left
        audio_bytes += frames * 8
        if audio_bytes > MAX_PCM_BYTES:
            raise ValueError("The AAF stems exceed the 4 GiB workspace budget")
        path = work / f"clip-{index}.wav"
        ffmpeg(args, ["-v", "error", "-n", *input_audio(stem), "-map", "0:a:0", "-af",
                      track_filters(track, channels, end, left, right), "-c:a", "pcm_f32le", path], work)
        reading, _ = sample_stats(args, path, work)
        if reading is not None:
            peak = max(peak, reading)
        prints.append((track["name"], track["at_sample"], frames, path))
    if not prints:
        raise ValueError("No audible clips. Check mute and solo.")
    return prints, omitted, min(0, -.1 - peak)


def embed(aaf, args, target, title, prints, rate, offset, work):
    with aaf.open(target, "w") as handoff:
        composition = handoff.create.CompositionMob(title)
        composition.usage = "Usage_TopLevel"
        handoff.content.mobs.append(composition)
        operation = handoff.create.OperationDef(AUDIO_CHANNEL_COMBINER, "OperationDef_AudioChannelCombiner")
        operation.media_kind = "sound"
        operation.number_inputs = 2
        handoff.dictionary.register_def(operation)
        for index, (name, position, frames, source) in enumerate(prints, 1):
            left, right = [work / f"essence-{index}-{side}.wav" for side in ("L", "R")]
            graph = (f"[0:a]volume={offset:.12g}dB:precision=double,asplit=2[a][b];"
                     "[a]pan=mono|c0=c0[L];[b]pan=mono|c0=c1[R]")
            ffmpeg(args, ["-v", "error", "-n", *input_audio(source), "-filter_complex", graph,
                          "-map", "[L]", "-c:a", "pcm_s24le", left,
                          "-map", "[R]", "-c:a", "pcm_s24le", right], work)
            clip = handoff.create.OperationGroup(operation, length=frames, media_kind="sound")
            for side, file in (("L", left), ("R", right)):
                with wave.open(str(file), "rb") as wav:
                    if (wav.getframerate(), wav.getnchannels(), wav.getsampwidth(), wav.getnframes()) != (rate, 1, 3, frames):
                        raise ValueError(f"The printed AAF clip has an unexpected shape: {name}")
                master = handoff.create.MasterMob(f"{index:02d} {name} {side}")
                handoff.content.mobs.append(master)
                slot = master.import_audio_essence(str(file), rate)
                clip.segments.append(master.create_source_clip(slot.slot_id, start=0, length=frames))
            track = composition.create_sound_slot(rate)
            track.name = name
            if position:
                track.segment.components.append(handoff.create.Filler(media_kind="sound", length=position))
            track.segment.components.append(clip)
            track.segment.length = position + frames


def export_project(session, root, output, ffmpeg_name):
    if not available():
        raise ValueError("Install pyaaf2==1.7.1 in the Python environment running GAW")
    import aaf2

    session_path = project_path(root, session)
    destination = project_path(root, output, new=True, suffix=".aaf")
    spec, sources = load(session_path, root)
    hashes = {source: file_digest(source) for source in set(sources)}
    rate = spec["sample_rate"]
    args = argparse.Namespace(ffmpeg=ffmpeg_name)
    with TemporaryDirectory(prefix="gaw-aaf-", dir=destination.parent) as folder:
        work = Path(folder)
        printed, omitted, gain_offset = print_clips(args, spec["tracks"], sources, rate, work)
        target = work / "session.aaf"
        try:
            embed(aaf2, args, target, destination.stem, printed, rate, gain_offset, work)
            with aaf2.open(target, "r") as check:
                [timeline] = check.content.compositionmobs()
                if [slot.length for slot in timeline.slots] != [at + frames for _, at, frames, _ in printed]:
                    raise ValueError("AAF readback did not match the timeline")
        except (aaf2.exceptions.AAFError, wave.Error) as error:
            raise ValueError(f"Could not write the AAF: {error}") from error
        if load(session_path, root)[0] != spec or any(file_digest(path) != digest for path, digest in hashes.items()):
            raise ValueError("The session or a source changed during the AAF export")
        digest = file_digest(target)
        if os.name == "nt":
            target.rename(destination)
        else:
            os.link(target, destination)
    return {"file": destination.relative_to(root).as_posix(), "sha256": digest,
            "sample_rate": rate, "session_sha256": session_digest(spec), "loop": spec["loop"],
            "gain_offset_db": gain_offset, "omitted_tracks": omitted,
            "clips": [{"name": name, "at_sample": at, "samples": frames} for name, at, frames, _ in printed]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--session", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--project-root", type=Path, default=Path.cwd())
    parser.add_argument("--ffmpeg", default="ffmpeg")
    args = parser.parse_args()
    try:
        result = export_project(args.session, args.project_root.resolve(strict=True), args.output, args.ffmpeg)
        print(json.dumps(result, allow_nan=False))
    except (OSError, ValueError, TypeError, KeyError, TimeoutExpired, wave.Error) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
