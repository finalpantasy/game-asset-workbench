"""Find low-mid hotspots and audible tails beyond a session's loop end."""

import argparse
from contextlib import ExitStack
import json
import math
from pathlib import Path
from statistics import median
from subprocess import TimeoutExpired
import sys
from tempfile import TemporaryDirectory

from audio_mix import file_digest, mix_stems, numeric, sample
from audio_session import load, session_digest


BAND_HZ = (150, 500)
REFERENCE_HZ = (60, 8000)
TAIL_FLOOR_DBFS = -60


def frames(stream, start, count, np):
    result = np.zeros((count, 2))
    if start < stream.frames:
        stream.seek(start)
        read = stream.read(count, always_2d=True)
        result[:len(read)] = read
    return result


def db_ratio(value):
    return 10 * math.log10(max(value, 1e-16))


def rms_dbfs(samples, np):
    return db_ratio(float(np.mean(np.square(samples))))


def spectrum(samples, np):
    return np.fft.rfft(samples * np.hanning(len(samples))[:, None], axis=0)


def band_power(values, span, rate, count, np):
    first, last = (math.ceil(f * count / rate) for f in span)
    band = values[first:last]
    return float(np.vdot(band, band).real)


def low_mid_passages(stream, start, end, rate, threshold, np):
    readings = []
    for at in range(start, end, rate // 2):
        count = min(rate // 2, end - at)
        if count < rate // 40:
            break
        audio = frames(stream, at, count, np)
        values = spectrum(audio, np)
        ref = band_power(values, REFERENCE_HZ, rate, count, np)
        band = band_power(values, BAND_HZ, rate, count, np)
        share = band / ref if ref else 0
        readings.append({"start_sample": at, "end_sample": at + count, "rms_dbfs": rms_dbfs(audio, np),
                         "band_share": share})
    if not readings:
        return None, []
    floor = max(-65, max(row["rms_dbfs"] for row in readings) - 36)
    active = [row for row in readings if row["rms_dbfs"] >= floor]
    if not active:
        return None, []
    reference = median(row["band_share"] for row in active)
    hotspots = []
    for row in active:
        excess = db_ratio(row["band_share"] / max(reference, .02))
        if row["band_share"] >= .25 and excess >= threshold:
            hotspots.append({**row, "excess_db": excess})
    strongest = sorted(hotspots, key=lambda row: -row["excess_db"])[:8]
    return reference, sorted(strongest, key=lambda row: row["start_sample"])


def contributors(window, master, stems, rate, np):
    start = window["start_sample"]
    count = window["end_sample"] - start
    mixed = frames(master, start, count, np)
    total = band_power(spectrum(mixed, np), BAND_HZ, rate, count, np)
    rows = []
    for index, name, stream in stems:
        residual = mixed - frames(stream, start, count, np)
        remaining = band_power(spectrum(residual, np), BAND_HZ, rate, count, np)
        change = db_ratio(total / max(remaining, 1e-16))
        if abs(change) >= .2:
            rows.append({"track": index, "name": name, "removal_db": change})
    return sorted(rows, key=lambda row: -abs(row["removal_db"]))[:4]


def loop_tails(loop, tracks, stems, rate, np):
    if not loop:
        return []
    end = loop["end_sample"]
    rows = []
    for index, name, stream in stems:
        track = tracks[index]
        if not track["at_sample"] < end < track["end_sample"]:
            continue
        before = max(loop["start_sample"], end - rate // 20)
        before_dbfs = rms_dbfs(frames(stream, before, end - before, np), np)
        after_dbfs = rms_dbfs(frames(stream, end, rate // 10, np), np)
        if min(before_dbfs, after_dbfs) >= TAIL_FLOOR_DBFS:
            rows.append({"track": index, "name": name, "loop_end_sample": end,
                         "start_sample": max(loop["start_sample"], end - rate // 2),
                         "end_sample": min(track["end_sample"], end + rate // 2),
                         "before_dbfs": before_dbfs, "after_dbfs": after_dbfs})
    return rows


def review(path, root, ffmpeg, *, start=None, end=None, threshold_db=3):
    session, sources = load(path, root)
    threshold_db = numeric(threshold_db, 1, 12, "Low-mid change threshold (dB)")
    try:
        import numpy as np
        import soundfile as sf
    except ImportError as error:
        raise ValueError("Mix review needs NumPy and soundfile in the Python environment running GAW.") from error
    rate = session["sample_rate"]
    source_hashes = {source: file_digest(source) for source in set(sources)}
    with TemporaryDirectory(prefix="gaw-mix-review-") as folder, ExitStack() as streams:
        stage = Path(folder)
        mix = stage / "premaster.wav"
        prints = stage / "stems"
        tracks, length, printed = mix_stems(argparse.Namespace(ffmpeg=ffmpeg), session, sources,
                                           stage, mix, prints, align_stems=False)
        start = 0 if start is None else sample(start, length - 1, "Review start")
        end = length if end is None else sample(end, length, "Review end")
        if end <= start:
            raise ValueError("The review end must follow the start")
        loop = session["loop"]
        if loop is not None and loop["end_sample"] > length:
            raise ValueError("The game loop ends after the arrangement")
        master = streams.enter_context(sf.SoundFile(mix))
        baseline, hotspots = low_mid_passages(master, start, end, rate, threshold_db, np)
        stems = [(row["track"], row["name"], streams.enter_context(sf.SoundFile(stage / row["file"]))) for row in printed]
        for window in hotspots:
            window["contributors"] = contributors(window, master, stems, rate, np)
        tails = loop_tails(loop, tracks, stems, rate, np)
    if load(path, root)[0] != session or any(file_digest(source) != digest for source, digest in source_hashes.items()):
        raise ValueError("The session or a source changed during mix review.")
    return {"session_sha256": session_digest(session), "sample_rate": rate, "stage": "premaster",
            "source_sha256": {source.relative_to(root).as_posix(): digest for source, digest in source_hashes.items()},
            "range": {"start_sample": start, "end_sample": end}, "band_hz": list(BAND_HZ),
            "reference_hz": list(REFERENCE_HZ), "threshold_db": threshold_db, "median_band_share": baseline,
            "hotspots": hotspots, "loop": loop, "loop_tails": tails}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--session", type=Path, required=True)
    parser.add_argument("--project-root", type=Path, default=Path.cwd())
    parser.add_argument("--ffmpeg", default="ffmpeg")
    parser.add_argument("--start", type=int)
    parser.add_argument("--end", type=int)
    parser.add_argument("--threshold-db", type=float, default=3)
    args = parser.parse_args()
    try:
        root = args.project_root.resolve(strict=True)
        report = review(root / args.session, root, args.ffmpeg, start=args.start, end=args.end,
                        threshold_db=args.threshold_db)
        print(json.dumps(report, allow_nan=False))
    except (OSError, ValueError, TypeError, KeyError, TimeoutExpired) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
