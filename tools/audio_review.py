"""Review an audio loop seam or rank renders against a reference set."""

import argparse
import csv
import json
import math
import os
import shutil
import subprocess
import sys
import wave
from pathlib import Path
from tempfile import TemporaryDirectory


AUDIO_EXTENSIONS = {".aif", ".aiff", ".flac", ".mp3", ".ogg", ".opus", ".wav"}
TIMEOUT_SECONDS = 600
FAD_MODEL = "encodec-emb"
AUDIO_FORMATS = "aiff,flac,mp3,ogg,wav"


def run(program, args, cwd):
    binary = shutil.which(program)
    if binary is None:
        raise ValueError(f"Could not find {program!r}. See docs/audio-review.md for setup")
    env = {**os.environ, "OMP_NUM_THREADS": "2", "MKL_NUM_THREADS": "2", "NO_COLOR": "1",
           "WANDB_MODE": "disabled", "OTEL_SDK_DISABLED": "true", "HF_HUB_DISABLE_TELEMETRY": "1"}
    options = {"creationflags": subprocess.BELOW_NORMAL_PRIORITY_CLASS} if os.name == "nt" else {}
    result = subprocess.run(
        [str(Path(binary).resolve()), *map(str, args)], cwd=cwd, env=env,
        stdin=subprocess.DEVNULL, capture_output=True, encoding="utf-8", errors="replace",
        timeout=TIMEOUT_SECONDS, **options,
    )
    if result.returncode:
        detail = (result.stderr.strip() or result.stdout.strip())[-1600:]
        raise ValueError(f"{program} exited with status {result.returncode}. {detail}")
    return result


def audio_file(path):
    if path.suffix.lower() not in AUDIO_EXTENSIONS or not path.is_file():
        raise ValueError(f"Expected a local audio file, got {path}")
    return path.resolve()


def loop_candidates(result, limit):
    pairs = []
    for line in result.stdout.splitlines():
        fields = line.split()
        if len(fields) != 5 or not (fields[0].isdigit() and fields[1].isdigit()):
            continue
        start, end = map(int, fields[:2])
        try:
            score = float(fields[4])
        except ValueError:
            continue
        if math.isfinite(score):
            pairs.append({"start_sample": start, "end_sample": end, "pymusiclooper_score": score})
    if not pairs:
        raise ValueError("PyMusicLooper returned no usable loop points. "
                         + result.stderr.strip()[-900:])
    return pairs[:limit]


def probe_audio(program, source, entries, workspace):
    result = run(program, ["-v", "error", "-protocol_whitelist", "file,pipe",
                           "-format_whitelist", AUDIO_FORMATS, "-select_streams", "a:0",
                           "-show_entries", entries, "-of", "json", source], workspace)
    return json.loads(result.stdout)


def tagged_pair(args, source, workspace):
    metadata = probe_audio(args.ffprobe, source, "stream_tags:format_tags", workspace)
    tables = [metadata.get("format", {}), *metadata.get("streams", [])]
    positions = {}
    for tag in ("loopstart", "loopend"):
        values = {value.strip() for row in tables for name, value in row.get("tags", {}).items()
                  if name.casefold() == tag}
        if len(values) != 1:
            raise ValueError(f"Expected one valid {tag} sample tag in the audio")
        value = values.pop()
        if not value.isdecimal():
            raise ValueError(f"Expected a decimal sample index for {tag}")
        positions[tag] = int(value)
    return {"start_sample": positions["loopstart"],
            "end_sample": positions["loopend"] + int(args.end_inclusive)}


def decode_pcm(program, source, output, sample_rate=None):
    rate = ["-ar", sample_rate] if sample_rate else []
    run(program, ["-nostdin", "-v", "error", "-protocol_whitelist", "file,pipe",
                  "-format_whitelist", AUDIO_FORMATS, "-threads", "2", "-i", source,
                  "-map", "0:a:0", *rate, "-c:a", "pcm_s24le", output], output.parent)


def selected_loop(args, source, workspace):
    if (args.start is None) != (args.end is None):
        raise ValueError("Pass both --start and --end")
    if args.tags and args.start is not None:
        raise ValueError("Use --tags or explicit points")
    if args.end_inclusive and not (args.tags or args.end is not None):
        raise ValueError("--end-inclusive requires tagged or explicit points")
    if args.tags:
        return tagged_pair(args, source, workspace)
    if args.start is not None:
        return {"start_sample": args.start, "end_sample": args.end + int(args.end_inclusive)}
    return None


def loop_options(parser):
    parser.add_argument("--start", type=int, help="Start sample frame, inclusive")
    parser.add_argument("--end", type=int, help="End sample frame, exclusive")
    parser.add_argument("--tags", action="store_true", help="Read LoopStart and LoopEnd audio tags")
    parser.add_argument("--end-inclusive", action="store_true",
                        help="Treat a supplied end as the last playable frame")
    parser.add_argument("--preview", type=Path, help="New WAV with up to two seconds on each side")


def sample_frames(raw, channels):
    stride = 3 * channels
    return [
        tuple(int.from_bytes(raw[i:i + 3], "little", signed=True) / 8388608
              for i in range(frame, frame + stride, 3))
        for frame in range(0, len(raw), stride)
    ]


def seam(wav, pair):
    start, end = pair["start_sample"], pair["end_sample"]
    rate, channels = wav.getframerate(), wav.getnchannels()
    if not 0 <= start < end <= wav.getnframes() or end - start < 2:
        raise ValueError(f"Loop [{start}, {end}) must contain at least two frames within the track")
    context = min(end - start, max(2, round(rate * 0.02)))
    wav.setpos(end - context)
    tail = sample_frames(wav.readframes(context), channels)
    wav.setpos(start)
    head = sample_frames(wav.readframes(context), channels)
    report = []
    for channel in range(channels):
        delta = abs(head[0][channel] - tail[-1][channel])
        rms = math.sqrt(sum((b[channel] - a[channel]) ** 2
                            for side in (tail, head) for a, b in zip(side, side[1:]))
                        / (2 * (context - 1)))
        report.append({"channel": channel + 1, "jump": delta, "nearby_step_rms": rms,
                       "jump_to_nearby_rms": delta / rms if rms else None})
    return {**pair, "start_seconds": start / rate, "end_seconds": end / rate,
            "channels": report}


def write_preview(wav, pair, path):
    start, end = pair["start_sample"], pair["end_sample"]
    count = min(wav.getframerate() * 2, end - start)
    wav.setpos(end - count)
    tail = wav.readframes(count)
    wav.setpos(start)
    head = wav.readframes(count)
    with path.open("xb") as stream, wave.open(stream, "wb") as preview:
        preview.setnchannels(wav.getnchannels())
        preview.setsampwidth(wav.getsampwidth())
        preview.setframerate(wav.getframerate())
        preview.writeframes(tail + head)


def loop(args, workspace):
    source = audio_file(args.audio)
    pair = selected_loop(args, source, workspace)
    if args.preview and (args.preview.suffix.lower() != ".wav" or args.preview.exists()):
        raise ValueError("Preview must be a new .wav file")
    decoded = workspace / "track.wav"
    decode_pcm(args.ffmpeg, source, decoded)
    if pair is not None:
        mode = "tagged_loop" if args.tags else "specified_loop"
        pairs = [pair]
    else:
        mode = "suggested_loops"
        result = run(args.pymusiclooper, ["export-points", "--path", decoded, "--fmt", "SAMPLES",
                                        "--alt-export-top", args.candidates], workspace)
        pairs = loop_candidates(result, args.candidates)
    with wave.open(str(decoded), "rb") as wav:
        reports = [seam(wav, pair) for pair in pairs]
        if args.preview:
            write_preview(wav, pairs[0], args.preview)
        return {"mode": mode,
                "audio": str(source), "sample_rate": wav.getframerate(),
                "total_samples": wav.getnframes(), "end_is_exclusive": True, "loops": reports,
                "preview": str(args.preview.resolve()) if args.preview else None}


def stage_set(source, stage):
    if not source.is_dir():
        raise ValueError(f"Expected a directory of audio files, got {source}")
    stage.mkdir()
    files = [p for p in sorted(source.iterdir())
             if p.is_file() and p.suffix.lower() in AUDIO_EXTENSIONS]
    if not files:
        raise ValueError(f"No supported audio files directly inside {source}")
    staged = {}
    for i, path in enumerate(files, start=1):
        name = f"{i:05d}{path.suffix.lower()}"
        shutil.copyfile(path, stage / name)
        staged[name] = path
    return staged


def scores_from_csv(csv_path, staged):
    if not csv_path.is_file():
        raise ValueError("FADtk did not write its individual-score CSV")
    scores = {}
    with csv_path.open(encoding="utf-8", newline="") as stream:
        for row in csv.reader(stream):
            if len(row) != 2:
                raise ValueError("Expected two columns in the FADtk score CSV")
            name = Path(row[0]).name
            if name not in staged or name in scores:
                raise ValueError(f"Unexpected or duplicate FADtk result for {name!r}")
            try:
                value = float(row[1])
            except ValueError as exc:
                raise ValueError(f"Invalid FADtk score for {staged[name].name}") from exc
            if not math.isfinite(value):
                raise ValueError(f"Non-finite FADtk score for {staged[name].name}")
            scores[name] = value
    missing = staged.keys() - scores.keys()
    if missing:
        names = ", ".join(str(staged[name].name) for name in sorted(missing))
        raise ValueError(f"FADtk omitted scores for {names}. Check the audio and embedding window count")
    ordered = sorted(scores, key=lambda name: (abs(scores[name]), name))
    return [{"file": str(staged[name]), "fad": scores[name]} for name in ordered]


def rank(args, workspace):
    reference, renders = args.reference.resolve(), args.renders.resolve()
    if reference == renders:
        raise ValueError("Use separate directories for the orchestra references and the renders")
    baseline_dir, eval_dir = workspace / "reference", workspace / "renders"
    baseline = stage_set(reference, baseline_dir)
    staged = stage_set(renders, eval_dir)
    csv_path = workspace / "scores.csv"
    result = run(args.fadtk, [FAD_MODEL, baseline_dir, eval_dir, csv_path, "--indiv", "--workers", "1"],
                 workspace)
    if not csv_path.is_file() and result.stderr.strip():
        raise ValueError("FADtk did not write scores. " + result.stderr.strip()[-1600:])
    return {"model": FAD_MODEL, "reference": str(reference), "reference_count": len(baseline),
            "ranking": scores_from_csv(csv_path, staged),
            "interpretation": "Relative acoustic similarity for listening review"}


def positive_integer(value):
    count = int(value)
    if count < 1:
        raise argparse.ArgumentTypeError("Expected a positive integer")
    return count


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(dest="action", required=True)
    loop_args = actions.add_parser("loop", help="Review a known loop or get PyMusicLooper suggestions")
    loop_args.add_argument("audio", type=Path)
    loop_options(loop_args)
    loop_args.add_argument("--candidates", type=positive_integer, default=5)
    loop_args.add_argument("--ffmpeg", default="ffmpeg")
    loop_args.add_argument("--ffprobe", default="ffprobe")
    loop_args.add_argument("--pymusiclooper", default="pymusiclooper")
    rank_args = actions.add_parser("rank", help="Rank renders by individual FAD against a reference set")
    rank_args.add_argument("reference", type=Path)
    rank_args.add_argument("renders", type=Path)
    rank_args.add_argument("--fadtk", default="fadtk")
    args = parser.parse_args(argv)
    try:
        with TemporaryDirectory(prefix="gaw-audio-") as path:
            review = loop if args.action == "loop" else rank
            print(json.dumps(review(args, Path(path)), indent=2, allow_nan=False))
    except (ValueError, OSError, EOFError, wave.Error, subprocess.TimeoutExpired) as exc:
        print(f"Audio review: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
