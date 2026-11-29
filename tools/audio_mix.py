"""Edit and mix local stems, then bounce and meter a stereo master."""

import argparse
import hashlib
import json
import math
from pathlib import Path, PureWindowsPath
import re
import shutil
import struct
from subprocess import TimeoutExpired
import sys
from tempfile import TemporaryDirectory
import wave

from audio_review import AUDIO_FORMATS, audio_file, run, seam, write_preview


MAX_TRACKS = 64
MAX_SECONDS = 1800
MAX_PCM_BYTES = 4 * 1024**3
SAMPLE_RATES = (44100, 48000, 96000)
PEAK_MARGIN_DB = 0.02
LISTENING_MATCH_TOLERANCE_DB = 0.15
# The meter reports six decimal places. One 24-bit PCM step is 2**-23 full scale.
STEM_TOLERANCE_DBFS = round(-20 * math.log10(2 ** 23), 6)
ROOT = Path(__file__).resolve().parent


def fields(value, allowed, label):
    if not isinstance(value, dict) or value.keys() - set(allowed):
        raise ValueError(f"{label} contains unknown fields or is not an object")
    return value


def numeric(value, low, high, label):
    if type(value) not in (int, float) or not low <= value <= high:
        raise ValueError(f"{label} must be between {low} and {high}")
    return value


def sample(value, limit, label):
    if type(value) is not int or not 0 <= value <= limit:
        raise ValueError(f"{label} must be an integer sample frame from 0 to {limit}")
    return value


def flag(value, label):
    if type(value) is not bool:
        raise ValueError(f"{label} must be true or false")
    return value


def scoped_stem(value, root):
    if not isinstance(value, str) or not value or len(value) > 480 or any(ord(c) < 32 for c in value):
        raise ValueError("Enter a project-relative audio filename")
    path = Path(value)
    if path.is_absolute() or PureWindowsPath(value).drive or value.startswith(("/", "\\")):
        raise ValueError("Stem filenames must be relative to the project")
    resolved = (root / path).resolve()
    if not resolved.is_relative_to(root):
        raise ValueError("A stem resolves outside the audio project")
    return audio_file(resolved)


def read_session(path, root):
    if not path.resolve().is_relative_to(root):
        raise ValueError("Session must be inside the audio project")
    with path.open("rb") as stream:
        data = stream.read(131073)
    if len(data) > 131072:
        raise ValueError("The session exceeds 128 KiB")
    return json.loads(data)


def eq_settings(rows, rate, label):
    if not isinstance(rows, list) or len(rows) > 6:
        raise ValueError(f"{label} allows up to six EQ bands")
    bands = []
    for row in rows:
        fields(row, ("frequency_hz", "q", "gain_db"), label)
        bands.append({
            "frequency_hz": numeric(row.get("frequency_hz"), 20, rate / 2 - 1, f"{label} frequency"),
            "q": numeric(row.get("q", 1), 0.1, 20, f"{label} Q"),
            "gain_db": numeric(row.get("gain_db", 0), -24, 24, f"{label} gain"),
        })
    return bands


def normalize_session(spec, root):
    fields(spec, ("schema_version", "sample_rate", "tracks", "master", "loop", "minimum_samples"), "Session")
    if type(spec.get("schema_version")) is not int or spec["schema_version"] != 1:
        raise ValueError("Session needs schema_version 1")
    rate = spec.get("sample_rate", 48000)
    if type(rate) is not int or rate not in SAMPLE_RATES:
        raise ValueError("Sample rate must be 44100, 48000, or 96000")
    limit = rate * MAX_SECONDS
    if not isinstance(spec.get("tracks"), list) or not 1 <= len(spec["tracks"]) <= MAX_TRACKS:
        raise ValueError(f"Use 1–{MAX_TRACKS} stems")
    tracks, sources = [], []
    for i, entry in enumerate(spec["tracks"], 1):
        label = f"Stem {i}"
        fields(entry, ("file", "name", "in_sample", "out_sample", "at_sample", "fade_in_samples",
                       "fade_out_samples", "gain_db", "pan", "mute", "solo", "eq", "window"), label)
        source = scoped_stem(entry.get("file"), root)
        name = entry.get("name", source.stem[:80])
        if not isinstance(name, str) or not name.strip() or len(name) > 80 or any(ord(c) < 32 for c in name):
            raise ValueError(f"{label} needs a name of 1–80 characters")
        track = {"file": source.relative_to(root).as_posix(), "name": name}
        for key in ("in_sample", "at_sample", "fade_in_samples", "fade_out_samples"):
            track[key] = sample(entry.get(key, 0), limit, f"{label} {key}")
        end = entry.get("out_sample")
        track["out_sample"] = None if end is None else sample(end, limit, f"{label} out_sample")
        if entry.get("window") is not None:
            window = fields(entry["window"], ("start_sample", "end_sample"), f"{label} window")
            left = sample(window.get("start_sample", 0), limit, f"{label} window start")
            right = window.get("end_sample")
            if right is not None:
                right = sample(right, limit, f"{label} window end")
                if right <= left:
                    raise ValueError(f"{label} window end must follow its start")
            track["window"] = {"start_sample": left, "end_sample": right}
        track.update(gain_db=numeric(entry.get("gain_db", 0), -96, 24, f"{label} gain"),
                     pan=numeric(entry.get("pan", 0), -1, 1, f"{label} pan"),
                     mute=flag(entry.get("mute", False), f"{label} mute"),
                     solo=flag(entry.get("solo", False), f"{label} solo"),
                     eq=eq_settings(entry.get("eq", []), rate, f"{label} EQ"))
        tracks.append(track)
        sources.append(source)

    master = fields(spec.get("master", {}), ("target_lufs", "max_true_peak_db", "gain_db", "eq", "compressor"), "Master")
    target = master.get("target_lufs")
    comp = master.get("compressor")
    if comp is not None:
        fields(comp, ("threshold_db", "ratio", "attack_ms", "release_ms", "makeup_db"), "Compressor")
        comp = {
            "threshold_db": numeric(comp.get("threshold_db", -18), -60, 0, "Compressor threshold"),
            "ratio": numeric(comp.get("ratio", 2), 1, 20, "Compressor ratio"),
            "attack_ms": numeric(comp.get("attack_ms", 20), 0.01, 2000, "Compressor attack"),
            "release_ms": numeric(comp.get("release_ms", 200), 0.01, 9000, "Compressor release"),
            "makeup_db": numeric(comp.get("makeup_db", 0), 0, 24, "Compressor makeup gain"),
        }
    master = {
        "target_lufs": None if target is None else numeric(target, -35, -5, "Loudness target"),
        "max_true_peak_db": numeric(master.get("max_true_peak_db", -1), -12, 0, "True-peak ceiling"),
        "gain_db": numeric(master.get("gain_db", 0), -96, 24, "Master gain"),
        "eq": eq_settings(master.get("eq", []), rate, "Master EQ"),
        "compressor": comp,
    }
    loop = spec.get("loop")
    if loop is not None:
        fields(loop, ("start_sample", "end_sample"), "Loop")
        loop = {key: sample(loop.get(key), limit, f"Loop {key}") for key in ("start_sample", "end_sample")}
        if loop["end_sample"] - loop["start_sample"] < 2:
            raise ValueError("Loop requires at least two sample frames with an exclusive end")
    session = {"schema_version": 1, "sample_rate": rate, "tracks": tracks, "master": master, "loop": loop}
    if "minimum_samples" in spec:
        session["minimum_samples"] = sample(spec["minimum_samples"], limit, "Minimum session length")
    return session, sources


def ffmpeg(args, options, cwd):
    return run(args.ffmpeg, ["-nostdin", "-hide_banner", *options], cwd)


def input_audio(path):
    return ["-protocol_whitelist", "file,pipe", "-format_whitelist", AUDIO_FORMATS, "-threads", 2, "-i", path]


def mix_inputs(sources, workspace, prefix):
    if len(sources) <= 16:
        return [option for source in sources for option in input_audio(source)]
    # Keep long source paths and filtergraphs out of large Windows command lines.
    inputs, aliases, copied = [], {}, 0
    for source in sources:
        if source.is_relative_to(workspace):
            name = source.relative_to(workspace)
        else:
            if source not in aliases:
                name = Path(f"{prefix}-{len(aliases):02d}.wav")
                target = workspace / name
                try:
                    target.hardlink_to(source)
                except OSError:
                    copied += source.stat().st_size
                    if copied > MAX_PCM_BYTES:
                        raise ValueError("The copied mix inputs exceed the 4 GiB workspace budget")
                    shutil.copyfile(source, target)
                aliases[source] = name
            name = aliases[source]
        inputs.extend(input_audio(name))
    return inputs


def measure_audio(args, source, workspace):
    result = ffmpeg(args, ["-v", "info", *input_audio(source), "-map", "0:a:0", "-af",
                           "loudnorm=print_format=json", "-f", "null", "-"], workspace)
    match = re.search(r'\{[^{}]*"input_i"[^{}]*\}', result.stderr)
    if match is None:
        raise ValueError("FFmpeg returned no loudness measurement")
    measured = json.loads(match[0])

    def reading(key):
        value = float(measured[key])
        return value if math.isfinite(value) else None

    return {"integrated_lufs": reading("input_i"), "true_peak_dbtp": reading("input_tp"),
            "loudness_range_lu": reading("input_lra")}


def wav_details(path):
    with path.open("rb") as stream:
        header = stream.read(12)
        if header[:4] != b"RIFF" or header[8:] != b"WAVE":
            return None
        layout = None
        while len(header := stream.read(8)) == 8:
            kind, length = struct.unpack("<4sI", header)
            start = stream.tell()
            if kind == b"fmt " and length >= 16:
                fmt = stream.read(min(length, 40))
                if len(fmt) < 16:
                    return None
                tag, channels, rate, _, align, bits = struct.unpack_from("<HHIIHH", fmt)
                valid_bits = bits
                mask = {1: 4, 2: 3}.get(channels, 0)
                if tag == 0xfffe and len(fmt) == 40:
                    tag = int.from_bytes(fmt[24:28], "little")
                    valid_bits, mask = struct.unpack_from("<HI", fmt, 18)
                if (tag == 1 and bits in (8, 16, 24, 32) or tag == 3 and bits in (32, 64)) and align == channels * (bits // 8) and align > 0:
                    layout = (rate, channels, align, struct.pack("<HHIHHI", tag, channels, rate, bits, valid_bits, mask))
            if kind == b"data" and layout:
                rate, channels, align, fmt_key = layout
                if length % align == 0 and start + length <= path.stat().st_size:
                    return (rate, channels, length // align), start, length, fmt_key
                return None
            stream.seek(start + length + length % 2)
    return None


def wav_layout(path):
    details = wav_details(path)
    return details[0] if details else None


def wav_pcm_digest(path):
    details = wav_details(path)
    if details is None:
        return None
    _, offset, remaining, fmt_key = details
    digest = hashlib.sha256(fmt_key)
    with path.open("rb") as stream:
        stream.seek(offset)
        while remaining:
            chunk = stream.read(min(remaining, 1024**2))
            if not chunk:
                raise ValueError("The WAV changed while its audio was being read")
            digest.update(chunk)
            remaining -= len(chunk)
    return digest.hexdigest()


def stage_stem(args, source, rate, path):
    layout = wav_layout(source) if source.suffix.lower() == ".wav" else None
    if layout and layout[0] == rate:
        path = source
    else:
        limit = rate * MAX_SECONDS + 1
        ffmpeg(args, ["-v", "error", *input_audio(source), "-map", "0:a:0", "-af",
                      f"aresample={rate},atrim=end_sample={limit}", "-c:a", "pcm_f32le",
                      "-fs", limit * 8 + 4096, "-n", path], path.parent)
        layout = wav_layout(path)
    if layout is None:
        raise ValueError(f"Could not determine the decoded sample count for {source.name}")
    _, channels, length = layout
    if channels not in (1, 2):
        raise ValueError(f"{source.name} needs a mono or stereo audio stream")
    if not 0 < length <= rate * MAX_SECONDS:
        raise ValueError(f"{source.name} is empty or exceeds {MAX_SECONDS // 60} minutes")
    return path, channels, length


def eq_filters(bands):
    return [f"equalizer=f={b['frequency_hz']}:t=q:w={b['q']}:g={b['gain_db']}" for b in bands if b["gain_db"]]


def pan_filter(channels, pan):
    if channels == 1:
        angle = (pan + 1) * math.pi / 4
        left, right = math.cos(angle), math.sin(angle)
        return f"pan=stereo|c0={left:.12f}*c0|c1={right:.12f}*c0"
    left = math.cos(max(0, pan) * math.pi / 2)
    right = math.cos(max(0, -pan) * math.pi / 2)
    return f"pan=stereo|c0={left:.12f}*c0|c1={right:.12f}*c1"


def clip_span(track, frames, rate):
    start = track["in_sample"]
    end = frames if track["out_sample"] is None else track["out_sample"]
    name = track["name"]
    if not start < end <= frames:
        raise ValueError(f"{name}: trim must fit inside {frames} decoded sample frames")
    count = end - start
    if max(track["fade_in_samples"], track["fade_out_samples"]) > count:
        raise ValueError(f"{name}: fade exceeds the trimmed clip length")
    window = track.get("window", {})
    left, right = window.get("start_sample", 0), window.get("end_sample")
    right = count if right is None else right
    if not left < right <= count:
        raise ValueError(f"{name}: edit window must fit inside the {count}-sample clip")
    if track["at_sample"] + right - left > rate * MAX_SECONDS:
        raise ValueError(f"{name}: clip exceeds the {MAX_SECONDS // 60}-minute timeline")
    return end, left, right


def clip_filters(track, end, left, right):
    start = track["in_sample"]
    chain = ["aformat=sample_fmts=fltp", f"atrim=start_sample={start}:end_sample={end}",
             "asetpts=PTS-STARTPTS", *eq_filters(track["eq"])]
    if track["fade_in_samples"]:
        chain.append(f"afade=t=in:ss=0:ns={track['fade_in_samples']}")
    if track["fade_out_samples"]:
        fade = track["fade_out_samples"]
        chain.append(f"afade=t=out:ss={end - start - fade}:ns={fade}")
    if left or right != end - start:
        chain.extend([f"atrim=start_sample={left}:end_sample={right}", "asetpts=PTS-STARTPTS"])
    return chain


def track_filters(track, channels, end, left, right):
    return ",".join([*clip_filters(track, end, left, right), pan_filter(channels, track["pan"]),
                     f"volume={track['gain_db']}dB:precision=double"])


def mix_stems(args, session, sources, workspace, destination, stem_dir=None, *, align_stems=True):
    rate = session["sample_rate"]
    staged, inputs, filters, tracks, mix_labels = {}, [], [], [], []
    any_solo = any(t["solo"] for t in session["tracks"])
    pcm_bytes = 0
    for i, (track, source) in enumerate(zip(session["tracks"], sources)):
        if source not in staged:
            decoded = workspace / f"stem-{i}.wav"
            staged[source] = stage_stem(args, source, rate, decoded)
            if decoded.is_file():
                pcm_bytes += decoded.stat().st_size
            if pcm_bytes > MAX_PCM_BYTES:
                raise ValueError("Decoded stems exceed the 4 GiB workspace budget")
        decoded, channels, frames = staged[source]
        end, left, right = clip_span(track, frames, rate)
        count = right - left
        at_end = count + track["at_sample"]
        audible = not track["mute"] and (not any_solo or track["solo"])
        tracks.append({"name": track["name"], "source_samples": frames, "channels": channels,
                       "clip_samples": count, "at_sample": track["at_sample"], "end_sample": at_end, "audible": audible})
        if audible:
            index = len(mix_labels)
            inputs.append(decoded)
            filters.append(f"[{index}:a]{track_filters(track, channels, end, left, right)}[t{index}]")
            label = f"[t{index}]"
            if delay := track["at_sample"]:
                # Generate leading silence in blocks instead of buffering the delay in RAM.
                filters.append(f"anullsrc=r={rate}:cl=stereo,atrim=end_sample={delay}[s{index}]")
                filters.append(f"[s{index}]{label}concat=n=2:v=0:a=1[d{index}]")
                label = f"[d{index}]"
            mix_labels.append(label)
    if not mix_labels:
        raise ValueError("No audible stems. Check mute and solo.")
    length = max(session.get("minimum_samples", 0), *(track["end_sample"] for track in tracks))
    outputs = ["-map", "[mix]", "-c:a", "pcm_f32le", destination]
    printed = []
    if stem_dir is not None:
        indices = [i for i, track in enumerate(tracks) if track["audible"]]
        printed_samples = length * len(indices) if align_stems else sum(tracks[i]["end_sample"] for i in indices)
        if printed_samples * 8 > MAX_PCM_BYTES:
            raise ValueError("The stem delivery exceeds the 4 GiB workspace budget")
        stem_dir.mkdir()
        for i, (label, track_index) in enumerate(zip(mix_labels, indices, strict=True)):
            mix, stem = f"[mix{i}]", f"[stem{i}]"
            print_label = f"[print{i}]" if align_stems else stem
            filters.append(f"{label}asplit=2{mix}{print_label}")
            if align_stems:
                filters.append(f"{print_label}apad=whole_len={length}{stem}")
            mix_labels[i] = mix
            filename = f"{track_index + 1:02d}.wav"
            outputs.extend(["-map", stem, "-c:a", "pcm_f32le", stem_dir / filename])
            printed.append({"track": track_index, "name": tracks[track_index]["name"], "file": "stems/" + filename})
    mix = "".join(mix_labels)
    filters.append(f"{mix}amix=inputs={len(mix_labels)}:duration=longest:normalize=0,apad=whole_len={length}[mix]")
    graph = ";".join(filters)
    command = ["-v", "error", "-n", *mix_inputs(inputs, workspace, "mix-input"), "-filter_complex_threads", 2]
    if len(inputs) > 16:
        path = workspace / "mix-graph.txt"
        path.write_text(graph, encoding="ascii")
        try:
            ffmpeg(args, [*command, "-/filter_complex", path.name, *outputs], workspace)
        except ValueError as error:
            if "Unrecognized option '/filter_complex'" not in str(error):
                raise
            ffmpeg(args, [*command, "-filter_complex_script", path.name, *outputs], workspace)
    else:
        ffmpeg(args, [*command, "-filter_complex", graph, *outputs], workspace)
    return tracks, length, printed


def master_audio(args, settings, premaster, workspace, output):
    chain = eq_filters(settings["eq"])
    if settings["gain_db"]:
        chain.append(f"volume={settings['gain_db']}dB:precision=double")
    comp = settings["compressor"]
    if comp:
        threshold = 10 ** (comp["threshold_db"] / 20)
        makeup = 10 ** (comp["makeup_db"] / 20)
        chain.append(f"acompressor=threshold={threshold}:ratio={comp['ratio']}:attack={comp['attack_ms']}"
                     f":release={comp['release_ms']}:makeup={makeup}:detection=rms")
    premaster_levels = measure_audio(args, premaster, workspace)
    source = premaster
    shaped_levels = premaster_levels
    if chain:
        source = workspace / "master-shaped.wav"
        ffmpeg(args, ["-v", "error", *input_audio(premaster), "-map", "0:a:0", "-af", ",".join(chain),
                      "-c:a", "pcm_f32le", "-n", source], workspace)
        shaped_levels = measure_audio(args, source, workspace)
    loudness, peak = shaped_levels["integrated_lufs"], shaped_levels["true_peak_dbtp"]
    target, ceiling = settings["target_lufs"], settings["max_true_peak_db"]
    requested = target - loudness if target is not None and loudness is not None else 0
    gain = min(requested, ceiling - PEAK_MARGIN_DB - peak) if peak is not None else requested
    ffmpeg(args, ["-v", "error", *input_audio(source), "-map", "0:a:0", "-af", f"volume={gain}dB:precision=double",
                  "-c:a", "pcm_s24le", "-n", output], workspace)
    final = measure_audio(args, output, workspace)
    if final["true_peak_dbtp"] is not None and final["true_peak_dbtp"] > ceiling:
        raise ValueError("The delivered master exceeded the measured true-peak ceiling")
    delivered = final["integrated_lufs"]
    return premaster_levels, {
        "processed_levels": shaped_levels, "delivered_levels": final, "applied_gain_db": gain,
        "requested_gain_db": requested, "peak_limited": gain < requested, "target_lufs": target,
        "max_true_peak_db": ceiling, "loudness_delta_lu": delivered - target if delivered is not None and target is not None else None,
    }


def bounce_audio(args, session, sources, workspace, premaster, master, stem_dir=None):
    tracks, length, printed = mix_stems(args, session, sources, workspace, premaster, stem_dir)
    before, final = master_audio(args, session["master"], premaster, workspace, master)
    rate = session["sample_rate"]
    if wav_layout(master) != (rate, 2, length):
        raise ValueError("Master sample count, rate, or channels disagree with the session")
    loop = session["loop"]
    if loop and loop["end_sample"] > length:
        raise ValueError("The game loop ends after the arrangement")
    report = {"schema_version": 1, "sample_rate": rate, "sample_frames": length, "tracks": tracks,
              "premaster": before, "master": final, "loop": None}
    if printed:
        residual = workspace / "stem-residual.wav"
        check = recombination(args, premaster, [premaster.parent / row["file"] for row in printed], workspace, residual)
        if not check["passed"]:
            raise ValueError("The exported stems did not reconstruct the premaster")
        report["stem_delivery"] = {"reference": premaster.name, "stems": printed, "verification": check}
    return report


def render(args, root, output):
    if output.exists() or not output.parent.is_dir():
        raise ValueError("Choose a new output folder with an existing parent")
    spec = read_session(args.session, root) if args.session else {
        "schema_version": 1, "tracks": [{"file": source} for source in args.stem],
    }
    session, sources = normalize_session(spec, root)
    with TemporaryDirectory(prefix="gaw-mix-", dir=output.parent) as folder:
        workspace = Path(folder)
        ready = workspace / "ready"
        ready.mkdir()
        premaster, master = ready / "premaster.wav", ready / "master.wav"
        stem_dir = ready / "stems" if getattr(args, "export_stems", False) else None
        report = bounce_audio(args, session, sources, workspace, premaster, master, stem_dir)
        if session["loop"]:
            with wave.open(str(master), "rb") as audio:
                report["loop"] = seam(audio, session["loop"])
                write_preview(audio, session["loop"], ready / "loop-seam.wav")
        data = {"session": session, "report": report}
        template = (ROOT / "audio_mix.html").read_text(encoding="utf-8")
        (ready / "studio.html").write_text(template.replace("<!-- MIX_DATA -->",
            json.dumps(data, allow_nan=False).replace("<", "\\u003c")), encoding="utf-8")
        (ready / "mix-session.json").write_text(json.dumps(session, indent=2) + "\n", encoding="utf-8")
        (ready / "mix-report.json").write_text(json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8")
        ready.rename(output)


def comparison_range(start, end, sessions, length, rate):
    if start is not None or end is not None:
        start, end = sample(start, rate * MAX_SECONDS, "Comparison start"), sample(end, rate * MAX_SECONDS, "Comparison end")
        if not start < end <= length:
            raise ValueError("The comparison range must fit inside the longest arrangement")
        return {"start_sample": start, "end_sample": end, "source": "selected"}
    loop = sessions[0]["loop"]
    if loop is not None and loop == sessions[1]["loop"]:
        return {**loop, "source": "shared_loop"}
    return {"start_sample": 0, "end_sample": length, "source": "full_cue"}


def sample_stats(args, path, workspace):
    result = ffmpeg(args, ["-v", "info", *input_audio(path), "-map", "0:a:0",
                           "-af", "astats=measure_perchannel=none:measure_overall=Peak_level+RMS_level+Number_of_NaNs+Number_of_Infs",
                           "-f", "null", "-"], workspace)
    for metric in ("NaNs", "Infs"):
        count = re.search(r"Number of " + metric + r":\s*(\S+)", result.stderr)
        if count and float(count[1]):
            raise ValueError("The measured audio contains invalid samples")
    levels = []
    for metric in ("Peak", "RMS"):
        match = re.search(metric + r" level dB:\s*(\S+)", result.stderr)
        if match is None:
            raise ValueError(f"FFmpeg returned no {metric} measurement")
        value = float(match[1])
        if not (math.isfinite(value) or value == -math.inf):
            raise ValueError("The measured audio contains invalid samples")
        levels.append(value if math.isfinite(value) else None)
    return tuple(levels)


def comparison_level(args, path, workspace, method):
    if method == "integrated_lufs":
        return measure_audio(args, path, workspace)["integrated_lufs"]
    return sample_stats(args, path, workspace)[1]


def recombination(args, reference, stems, workspace, residual):
    layout = wav_layout(reference)
    if layout is None or layout[1] not in (1, 2) or layout[2] < 1:
        raise ValueError("Use an uncompressed mono or stereo WAV as the reference")
    rate, channels, frames = layout
    if not 1 <= len(stems) <= MAX_TRACKS:
        raise ValueError(f"Supply 1–{MAX_TRACKS} aligned WAV stems")
    if any(wav_layout(path) != layout for path in stems):
        raise ValueError("All stems must match the reference sample rate, channel count, and length")
    inputs = mix_inputs([reference, *stems], workspace, "null-input")
    stem_inputs = "".join(f"[{i}:a]" for i in range(1, len(stems) + 1))
    graph = (f"{stem_inputs}amix=inputs={len(stems)}:duration=longest:normalize=0,"
             "volume=-1[negative];[0:a][negative]amix=inputs=2:duration=first:normalize=0[null]")
    ffmpeg(args, ["-v", "error", "-n", *inputs, "-filter_complex_threads", 2, "-filter_complex", graph,
                  "-map", "[null]", "-c:a", "pcm_f32le", residual], workspace)
    if wav_layout(residual) != layout:
        raise ValueError("The residual did not preserve the reference format")
    peak, rms = sample_stats(args, residual, workspace)
    return {"sample_rate": rate, "channels": channels, "sample_frames": frames, "stems": len(stems),
            "peak_error_dbfs": peak, "rms_error_dbfs": rms, "tolerance_dbfs": STEM_TOLERANCE_DBFS,
            "passed": peak is None or peak <= STEM_TOLERANCE_DBFS, "sample_exact": peak is None}


def verify_stems(args, root, output):
    if output.exists() or not output.is_relative_to(root) or not output.parent.is_dir():
        raise ValueError("Choose a new verification folder inside the audio project")
    reference = audio_file(args.reference)
    if not reference.is_relative_to(root):
        raise ValueError("The reference must be inside the audio project")
    stems = [scoped_stem(file, root) for file in args.stem]
    with TemporaryDirectory(prefix="gaw-stem-null-", dir=output.parent) as folder:
        workspace = Path(folder)
        ready = workspace / "ready"
        ready.mkdir()
        report = recombination(args, reference, stems, workspace, ready / "residual.wav")
        report["reference"] = reference.relative_to(root).as_posix()
        report["files"] = [path.relative_to(root).as_posix() for path in stems]
        (ready / "stem-verification.json").write_text(json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8")
        ready.rename(output)
    return report


def match_comparison(args, excerpts, rate, frames, workspace):
    methods = ("integrated_lufs", "rms") if frames * 5 >= rate * 2 else ("rms",)
    for method in methods:
        original = [comparison_level(args, path, workspace, method) for path in excerpts]
        if any(value is None for value in original):
            continue
        target = min(original)
        matched_paths, levels = [], []
        for i, (path, level) in enumerate(zip(excerpts, original, strict=True)):
            gain = target - level
            final_path, final_level = path, level
            if gain:
                final_path = workspace / f"{method}-{i}.wav"
                ffmpeg(args, ["-v", "error", *input_audio(path), "-map", "0:a:0",
                              "-af", f"volume={gain}dB:precision=double", "-c:a", "pcm_s24le", "-n", final_path], workspace)
                final_level = comparison_level(args, final_path, workspace, method)
            matched_paths.append(final_path)
            levels.append({"before_db": level, "after_db": final_level, "gain_db": gain})
        a, b = (row["after_db"] for row in levels)
        if a is not None and b is not None and abs(a - b) <= LISTENING_MATCH_TOLERANCE_DB:
            return matched_paths, levels, {"method": method, "matched": True, "difference_db": abs(a - b)}
    levels = [{"before_db": value, "after_db": value, "gain_db": 0} for value in original]
    return excerpts, levels, {"method": "unavailable", "matched": False, "difference_db": None}


def file_digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def compare_sessions(args, root, output, *, revision=None, masters=None):
    if output.exists() or not output.is_relative_to(root) or not output.parent.is_dir():
        raise ValueError("Choose a new comparison folder inside the audio project")
    paths = (args.approved, args.candidate)
    sessions, sources = zip(*(normalize_session(read_session(path, root), root) for path in paths))
    rate = sessions[0]["sample_rate"]
    if rate != sessions[1]["sample_rate"]:
        raise ValueError("Both sessions must use the same sample rate to compare their timelines")
    if (args.start is None) != (args.end is None):
        raise ValueError("Specify both the comparison start and end samples")

    with TemporaryDirectory(prefix="gaw-compare-", dir=output.parent) as folder:
        workspace = Path(folder)
        names = ("approved", "candidate")
        bounces = []
        if masters is None:
            for name, session, media in zip(names, sessions, sources, strict=True):
                work = workspace / name
                work.mkdir()
                master = work / "master.wav"
                measurement = bounce_audio(args, session, media, work, work / "premaster.wav", master)
                bounces.append((master, measurement["sample_frames"]))
        else:
            for _, master in zip(names, masters, strict=True):
                master = master.resolve(strict=True)
                if not master.is_relative_to(root):
                    raise ValueError("Comparison masters must be inside the audio project")
                shape = wav_layout(master)
                if shape is None or shape[:2] != (rate, 2) or not 0 < shape[2] <= rate * MAX_SECONDS:
                    raise ValueError("Comparison masters must match the session rate and be stereo WAVs")
                bounces.append((master, shape[2]))

        window = comparison_range(args.start, args.end, sessions, max(length for _, length in bounces), rate)
        start, end = window["start_sample"], window["end_sample"]
        frames = end - start
        excerpts = []
        for i, (master, length) in enumerate(bounces):
            if start == 0 and end == length:
                excerpts.append(master)
                continue
            excerpt = workspace / f"excerpt-{i}.wav"
            ffmpeg(args, ["-v", "error", *input_audio(master), "-map", "0:a:0",
                          "-af", f"apad=whole_len={end},atrim=start_sample={start}:end_sample={end}",
                          "-c:a", "pcm_s24le", "-n", excerpt], workspace)
            excerpts.append(excerpt)

        previews, levels, match = match_comparison(args, excerpts, rate, frames, workspace)
        ready = workspace / "ready"
        ready.mkdir()
        report = {"schema_version": 1, "sample_rate": rate, "sample_frames": frames, "range": window, "match": match}
        for i, (name, preview, level) in enumerate(zip(names, previews, levels, strict=True)):
            if wav_layout(preview) != (rate, 2, frames):
                raise ValueError("The comparison bounce changed the audition sample count or rate")
            filename = f"{name}.wav"
            report[name] = {**level, "file": filename, "sha256": file_digest(preview),
                            "cue_frames": bounces[i][1], "loop": sessions[i]["loop"]}
            if name == "approved" or revision is None or masters is not None:
                report[name]["session"] = paths[i].resolve(strict=True).relative_to(root).as_posix()
            if preview.is_relative_to(workspace):
                preview.rename(ready / filename)
            else:
                shutil.copyfile(preview, ready / filename)
        if revision is not None:
            report["revision"] = revision
        (ready / "compare-report.json").write_text(json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8")
        template = (ROOT / "audio_compare.html").read_text(encoding="utf-8")
        data = {key: report[key] for key in ("sample_rate", "sample_frames", "range", "match")}
        if revision is not None and "markers" in revision:
            data["markers"] = revision["markers"]
        (ready / "comparison.html").write_text(template.replace("<!-- COMPARE_DATA -->",
            json.dumps(data, allow_nan=False)), encoding="utf-8")
        ready.rename(output)
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    bounce = commands.add_parser("render")
    source = bounce.add_mutually_exclusive_group(required=True)
    source.add_argument("--session", type=Path)
    source.add_argument("--stem", action="append")
    bounce.add_argument("--project-root", type=Path, default=Path.cwd())
    bounce.add_argument("--out-dir", type=Path, required=True)
    bounce.add_argument("--export-stems", action="store_true")
    meter = commands.add_parser("measure")
    meter.add_argument("audio", type=Path)
    comparison = commands.add_parser("compare")
    comparison.add_argument("--approved", type=Path, required=True)
    comparison.add_argument("--candidate", type=Path, required=True)
    comparison.add_argument("--project-root", type=Path, default=Path.cwd())
    comparison.add_argument("--out-dir", type=Path, required=True)
    comparison.add_argument("--start", type=int)
    comparison.add_argument("--end", type=int)
    verification = commands.add_parser("verify-stems")
    verification.add_argument("--reference", type=Path, required=True)
    verification.add_argument("--stem", action="append", required=True)
    verification.add_argument("--project-root", type=Path, default=Path.cwd())
    verification.add_argument("--out-dir", type=Path, required=True)
    for command in (bounce, meter, comparison, verification):
        command.add_argument("--ffmpeg", default="ffmpeg")
    args = parser.parse_args()
    try:
        if args.command == "render":
            render(args, args.project_root.resolve(strict=True), args.out_dir.resolve())
        elif args.command == "compare":
            report = compare_sessions(args, args.project_root.resolve(strict=True), args.out_dir.resolve())
            print(json.dumps(report, allow_nan=False))
        elif args.command == "verify-stems":
            report = verify_stems(args, args.project_root.resolve(strict=True), args.out_dir.resolve())
            print(json.dumps(report, allow_nan=False))
            return 0 if report["passed"] else 2
        else:
            source = audio_file(args.audio)
            with TemporaryDirectory(prefix="gaw-meter-") as folder:
                report = measure_audio(args, source, Path(folder))
            print(json.dumps(report, allow_nan=False))
    except (OSError, ValueError, RecursionError, TimeoutExpired) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
