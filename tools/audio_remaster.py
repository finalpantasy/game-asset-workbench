"""Profile a source and check the timing of a separately restored render."""

import argparse
import json
import math
import sys
import wave
from fractions import Fraction
from pathlib import Path
from subprocess import TimeoutExpired
from tempfile import TemporaryDirectory

try:
    import numpy as np
except ImportError:
    np = None

from audio_review import audio_file, decode_pcm, loop_options, probe_audio, seam, selected_loop, write_preview


LOSSY_CODECS = {"aac", "mp1", "mp2", "mp3", "opus", "vorbis"}
BANDS_HZ = (12000, 16000, 20000)
MAX_WINDOWS = 96
ALIGN_RATE = 8000
MAX_LAG_MS = 100
ACCEPT_LAG_MS = 1


def pcm_window(wav, start, count):
    wav.setpos(start)
    data = np.frombuffer(wav.readframes(count), dtype=np.uint8).reshape(-1, 3)
    signed = data[:, 2].view(np.int8).astype(np.int32)
    samples = data[:, 0] + (data[:, 1].astype(np.int32) << 8) + (signed << 16)
    return samples.reshape(-1, wav.getnchannels()) / 8388608.0


def estimate_spectrum(wav):
    rate, frames = wav.getframerate(), wav.getnframes()
    size = min(4096, frames)
    if size < 64:
        raise ValueError("At least 64 decoded samples are needed to profile bandwidth")
    taper = np.hanning(size)[:, None]
    points = np.linspace(0, frames - size, min(MAX_WINDOWS, math.ceil(frames / size)), dtype=int)
    powers = []
    for start in points:
        sample = pcm_window(wav, int(start), size)
        sample -= sample.mean(axis=0)
        transform = np.fft.rfft(sample * taper, axis=0)
        powers.append(np.sum(np.abs(transform) ** 2, axis=1))
    powers = np.array(powers)
    energies = powers.sum(axis=1)
    # Use active passages so silence and fades do not define the reported bandwidth.
    active = energies > max(float(energies.max()) * 1e-4, 1e-16)
    frequencies = np.fft.rfftfreq(size, 1 / rate)
    powers, energies = powers[active], energies[active]
    band_report = {}
    for frequency in BANDS_HZ:
        if len(energies) == 0 or frequency >= rate / 2:
            band_report[str(frequency)] = None
            continue
        fractions = powers[:, frequencies >= frequency].sum(axis=1) / energies
        band_report[str(frequency)] = float(np.percentile(10 * np.log10(np.maximum(fractions, 1e-15)), 90))
    rolloffs = [
        frequencies[np.searchsorted(np.cumsum(window), energy * 0.999)]
        for window, energy in zip(powers, energies)
    ]
    return {
        "sample_rate": rate,
        "sample_frames": frames,
        "channels": wav.getnchannels(),
        "nyquist_hz": rate / 2,
        "windows_sampled": len(points),
        "active_windows": len(energies),
        "p90_rolloff_99_9_hz": float(np.percentile(rolloffs, 90)) if rolloffs else None,
        "p90_band_fraction_db": band_report,
    }


def listening_trials(codec, spectrum, known_clean):
    if known_clean or not spectrum["active_windows"]:
        return []
    trials = []
    if codec in LOSSY_CODECS:
        trials.append({"tool": "Apollo", "reason": "Lossy source codec. Check for audible artifacts first."})
    high_band = spectrum["p90_band_fraction_db"]["16000"]
    if spectrum["nyquist_hz"] < 20000 or (high_band is not None and high_band < -45):
        trials.append({"tool": "AudioSR", "reason": "Limited measured upper band. Confirm missing detail by ear."})
    return trials


def profile(args, workspace):
    source = audio_file(args.audio)
    metadata = probe_audio(args.ffprobe, source, "stream=codec_name", workspace)
    streams = metadata.get("streams", [])
    if not streams:
        raise ValueError("No audio stream found")
    codec = streams[0]["codec_name"]
    decoded = workspace / "source.wav"
    decode_pcm(args.ffmpeg, source, decoded)
    with wave.open(str(decoded), "rb") as audio:
        spectrum = estimate_spectrum(audio)
    return {"audio": str(source), "codec": codec, "known_clean": args.known_clean, **spectrum,
            "listening_trials": listening_trials(codec, spectrum, args.known_clean)}


def map_frame(frame, source_rate, target_rate):
    return (frame * target_rate + source_rate // 2) // source_rate


def lag_measurement(expected, search, center, rate):
    size = len(expected)
    expected = expected - expected.mean()
    energy = float(expected @ expected)
    if energy < size * 1e-10:
        return {"state": "quiet_source"}
    sums = np.cumsum(np.r_[0.0, search])
    squared = np.cumsum(np.r_[0.0, search * search])
    local_energy = squared[size:] - squared[:-size] - (sums[size:] - sums[:-size]) ** 2 / size
    norm = np.sqrt(energy * np.maximum(local_energy, 1e-15))
    scores = np.clip(np.correlate(search, expected, mode="valid") / norm, -1, 1)
    best_index = int(scores.argmax())
    peak = float(scores[best_index])
    if peak < 0.55:
        return {"state": "low_correlation", "best_correlation": peak}
    # Repeated pitches can have several credible peaks. Prefer the nominal timing
    # only when it is already a strong match; otherwise report a tie.
    if scores[center] >= max(0.95, peak - 1e-6):
        best_index = center
    else:
        distinct = np.abs(np.arange(len(scores)) - best_index) >= round(rate * 0.005)
        if np.any(scores[distinct] >= peak - 0.015):
            return {"state": "ambiguous_lag", "best_correlation": peak}
    lag_ms = (best_index - center) * 1000 / rate
    return {"state": "matched", "correlation": float(scores[best_index]), "lag_ms": lag_ms}


def alignment(source, candidate, probes):
    rate = source.getframerate()
    available = min(source.getnframes(), candidate.getnframes())
    margin = round(MAX_LAG_MS * rate / 1000)
    size = min(round(0.35 * rate), available - 2 * margin)
    result = []
    for label, position in probes.items():
        if size < round(0.12 * rate):
            result.append({"probe": label, "state": "track_too_short"})
            continue
        start = min(max(round(position * rate) - size // 2, margin), available - size - margin)
        expected = pcm_window(source, start, size)
        search = pcm_window(candidate, start - margin, size + 2 * margin)
        channels = [
            {"channel": channel + 1, **lag_measurement(expected[:, channel], search[:, channel], margin, rate)}
            for channel in range(source.getnchannels())
        ]
        result.append({"probe": label, "window_start_seconds": start / rate, "channels": channels})
    return result


def compare(args, workspace):
    source, candidate = audio_file(args.source), audio_file(args.candidate)
    pair = selected_loop(args, source, workspace)
    if args.preview and (pair is None or args.preview.suffix.lower() != ".wav" or args.preview.exists()):
        raise ValueError("A preview needs loop points and a new .wav output")
    original, restored = workspace / "source.wav", workspace / "candidate.wav"
    decode_pcm(args.ffmpeg, source, original)
    decode_pcm(args.ffmpeg, candidate, restored)
    flags, loop_reports = [], None
    with wave.open(str(original), "rb") as a, wave.open(str(restored), "rb") as b:
        rate_a, rate_b = a.getframerate(), b.getframerate()
        expected_frames = map_frame(a.getnframes(), rate_a, rate_b)
        frames_b = b.getnframes()
        if abs(frames_b - expected_frames) > 1:
            flags.append("duration_changed")
        if a.getnchannels() != b.getnchannels():
            flags.append("channels_changed")
        report = {
            "source": str(source), "candidate": str(candidate),
            "source_rate": rate_a, "candidate_rate": rate_b,
            "source_channels": a.getnchannels(), "candidate_channels": b.getnchannels(),
            "expected_candidate_frames": expected_frames, "actual_candidate_frames": frames_b,
        }
        duration = Fraction(a.getnframes(), rate_a)
        probes = {"early": duration / 10, "middle": duration / 2, "late": duration * 9 / 10}
        if pair is not None:
            before = seam(a, pair)
            mapped = {name: map_frame(frame, rate_a, rate_b) for name, frame in pair.items()}
            loop_reports = {"source": before, "candidate_bounds": mapped, "candidate": None}
            if mapped["end_sample"] > frames_b or mapped["end_sample"] - mapped["start_sample"] < 2:
                flags.append("loop_unavailable")
            else:
                loop_reports["candidate"] = seam(b, mapped)
                if args.preview:
                    write_preview(b, mapped, args.preview)
            probes["loop_start"] = Fraction(pair["start_sample"], rate_a)
            probes["loop_end"] = Fraction(pair["end_sample"], rate_a)

    windows = []
    if "channels_changed" not in flags:
        low_rate = min(ALIGN_RATE, rate_a, rate_b)
        low_a, low_b = workspace / "source-align.wav", workspace / "candidate-align.wav"
        decode_pcm(args.ffmpeg, original, low_a, low_rate)
        decode_pcm(args.ffmpeg, restored, low_b, low_rate)
        with wave.open(str(low_a), "rb") as a, wave.open(str(low_b), "rb") as b:
            windows = alignment(a, b, probes)
        checks = [channel for window in windows for channel in window.get("channels", [window])]
        if any(check["state"] != "matched" for check in checks):
            flags.append("alignment_unverified")
        if any(abs(check.get("lag_ms", 0)) > ACCEPT_LAG_MS for check in checks):
            flags.append("timing_shifted")
    return {**report, "alignment": windows, "loop": loop_reports,
            "timing_verified": not flags, "findings": flags}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="mode", required=True)
    profile_args = modes.add_parser("profile", help="Measure bandwidth and suggest listening trials")
    profile_args.add_argument("audio", type=Path)
    profile_args.add_argument("--known-clean", action="store_true", help="The source master needs no restoration trial")
    compare_args = modes.add_parser("compare", help="Verify restored audio timing and inspect mapped loop samples")
    compare_args.add_argument("source", type=Path)
    compare_args.add_argument("candidate", type=Path)
    loop_options(compare_args)
    for mode in (profile_args, compare_args):
        mode.add_argument("--ffmpeg", default="ffmpeg")
        mode.add_argument("--ffprobe", default="ffprobe")
    args = parser.parse_args(argv)
    try:
        if np is None:
            raise ValueError("Install NumPy in the Python environment used to run audio_remaster.py")
        with TemporaryDirectory(prefix="gaw-remaster-") as scratch:
            action = profile if args.mode == "profile" else compare
            report = action(args, Path(scratch))
            print(json.dumps(report, indent=2, allow_nan=False))
        return 2 if args.mode == "compare" and not report["timing_verified"] else 0
    except (ValueError, OSError, EOFError, wave.Error, TimeoutExpired) as exc:
        print(f"Audio remaster review: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
