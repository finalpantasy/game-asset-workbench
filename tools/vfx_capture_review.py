"""Index FFIX native capture cues and build a synchronized local review page."""

import argparse
from bisect import bisect_left
import csv
import io
import json
import math
import os
from pathlib import Path
import re
import shutil
from statistics import median
import subprocess
import sys
from tempfile import TemporaryDirectory


ROOT = Path(__file__).resolve().parent
MAX_TEXT_BYTES = 16 * 1024 * 1024
MAX_FRAMES = 36000
CASTER_CUE = re.compile(r"^Caster (prepare|chant|release) .+ capture time (\d+(?:\.\d+)?)\s*$", re.M)
TARGET_HP = re.compile(r"^Target (\d+) HP (\d+) -> (\d+)\.", re.M)
CUE_ORDER = ("hp_change", "status_change", "release", "effect_start", "prepare", "chant", "last_active_frame")
COMMON_RESOLUTIONS = ((960, 540), (1280, 720), (1920, 1080))


def capture_file(folder, name, optional=False):
    candidate = folder / name
    if optional and not candidate.exists():
        return None
    path = candidate.resolve(strict=True)
    if not path.is_relative_to(folder) or not path.is_file():
        raise ValueError(f"{folder.name}: {name} must be a file within the capture")
    return path


def read_capture_text(path):
    with path.open("rb") as stream:
        data = stream.read(MAX_TEXT_BYTES + 1)
    if len(data) > MAX_TEXT_BYTES:
        raise ValueError(f"{path.name} is too large to index")
    return data.decode("utf-8-sig")


def index_capture(folder):
    folder = folder.resolve(strict=True)
    completed = read_capture_text(capture_file(folder, "complete.txt"))
    count = re.search(r"^Captured (\d+) native camera frames\.", completed, re.M)
    if count is None or not 2 <= int(count[1]) <= MAX_FRAMES:
        raise ValueError(f"{folder.name}: invalid native completion receipt")
    csv_text = read_capture_text(capture_file(folder, "frames.csv"))
    reader = csv.DictReader(io.StringIO(csv_text, newline=""))
    columns = reader.fieldnames or []
    if len(set(columns)) != len(columns) or not {"frame", "seconds", "native_tick", "primary_hp"} <= set(columns):
        raise ValueError(f"{folder.name}: frames CSV needs frame, seconds, native_tick, and primary_hp")
    rows = list(reader)
    if len(rows) != int(count[1]):
        raise ValueError(f"{folder.name}: frame CSV and completion receipt disagree")
    seconds, ticks, hp, statuses = [], [], [], []
    for i, row in enumerate(rows):
        try:
            stamp = float(row["seconds"])
            if int(row["frame"]) != i or not math.isfinite(stamp) or stamp < 0 or (seconds and stamp <= seconds[-1]):
                raise ValueError("non-contiguous frame or non-increasing timestamp")
            tick, health = int(row["native_tick"]), int(row["primary_hp"])
            status = int(row["primary_status"]) if "primary_status" in columns else None
            if health < 0 or (status is not None and not 0 <= status < 2**64):
                raise ValueError("invalid HP or status")
        except (TypeError, ValueError) as error:
            raise ValueError(f"{folder.name}: invalid capture row {i + 1}: {error}") from None
        seconds.append(stamp)
        ticks.append(tick)
        hp.append(health)
        statuses.append(status)
    active = [i for i, tick in enumerate(ticks) if tick >= 0]
    if not active:
        raise ValueError(f"{folder.name}: capture has no native effect ticks")

    meta_path = capture_file(folder, "capture.json", optional=True)
    metadata = json.loads(read_capture_text(meta_path)) if meta_path else {}
    if not isinstance(metadata, dict):
        raise ValueError(f"{folder.name}: capture.json must be an object")
    fps = metadata.get("captureFPS")
    source = "capture metadata"
    if fps is None:
        delta = median(b - a for a, b in zip(seconds, seconds[1:]))
        fps = round(1 / delta) if delta >= 1 / 241 else 0
        source = "median frame interval"
    if type(fps) is not int or not 1 <= fps <= 240:
        raise ValueError(f"{folder.name}: capture FPS must be an integer from 1 to 240")

    def mark(i):
        return {"frame": i, "recorded_seconds": seconds[i], "video_seconds": i / fps,
                "native_tick": ticks[i] if ticks[i] >= 0 else None}

    cues = {"effect_start": mark(active[0]), "last_active_frame": mark(active[-1])}
    for key, values, display in (("hp_change", hp, int), ("status_change", statuses, hex)):
        if values[0] is None:
            continue
        first = next((i for i in range(active[0], len(rows))
                      if i > 0 and values[i] != values[i - 1]), None)
        if first is not None:
            cues[key] = {**mark(first), "before": display(values[first - 1]), "after": display(values[first])}

    trace_path = capture_file(folder, "trace.txt", optional=True)
    if trace_path:
        for label, stamp in CASTER_CUE.findall(read_capture_text(trace_path)):
            if label in cues:
                continue
            target = float(stamp)
            right = bisect_left(seconds, target)
            i = min((i for i in (right - 1, right) if 0 <= i < len(rows)),
                    key=lambda i: abs(seconds[i] - target))
            if abs(seconds[i] - target) <= max(.002, .55 / fps):
                cues[label] = mark(i)

    context = {key: metadata[key] for key in ("spell", "battle", "targets", "battleTPS")
               if type(metadata.get(key)) in (str, int)}
    target_hp = sorted([int(i), int(before), int(after)] for i, before, after in TARGET_HP.findall(completed))
    return {
        "label": folder.name, "frame_count": len(rows), "video_fps": fps, "fps_source": source,
        "video_seconds": len(rows) / fps, "context": context,
        "resolution": metadata.get("resolution"), "cues": cues, "target_hp": target_hp,
    }


def compare(stock, candidate):
    a, b = stock["cues"], candidate["cues"]
    cues = {}
    for name in CUE_ORDER:
        if name not in a or name not in b:
            continue
        today, prior = b[name], a[name]
        ticks = (prior["native_tick"], today["native_tick"])
        entry = {
            "video_seconds_delta": today["video_seconds"] - prior["video_seconds"],
            "recorded_seconds_delta": today["recorded_seconds"] - prior["recorded_seconds"],
            "native_tick_matches": ticks[0] == ticks[1] if None not in ticks else None,
        }
        if "before" in prior and "before" in today:
            entry["outcome_matches"] = (prior["before"], prior["after"]) == (today["before"], today["after"])
        cues[name] = entry
    fields = ("spell", "battle", "targets", "battleTPS")
    context = {key: stock["context"][key] == candidate["context"][key]
               for key in fields if key in stock["context"] and key in candidate["context"]}
    hp_a, hp_b = stock["target_hp"], candidate["target_hp"]
    return {"cues": cues, "context": context, "target_hp_matches": hp_a == hp_b if hp_a and hp_b else None}


def resolution_for(raw, take):
    dimensions = take["resolution"]
    if dimensions is None:
        matches = [pair for pair in COMMON_RESOLUTIONS
                   if raw.stat().st_size == pair[0] * pair[1] * 3 * take["frame_count"]]
        if len(matches) == 1:
            return matches[0]
        raise ValueError(f"{take['label']}: add the capture resolution to capture.json")
    if (not isinstance(dimensions, list) or len(dimensions) != 2 or
        any(type(side) is not int or not 16 <= side <= 4096 or side % 2 for side in dimensions)):
        raise ValueError(f"{take['label']}: use two even resolution values from 16 to 4096")
    if raw.stat().st_size != dimensions[0] * dimensions[1] * 3 * take["frame_count"]:
        raise ValueError(f"{take['label']}: camera.rgb does not match capture frames and resolution")
    return dimensions


def encode_video(source, take, output):
    raw = capture_file(source.resolve(strict=True), "camera.rgb")
    width, height = resolution_for(raw, take)
    ffmpeg = shutil.which("ffmpeg")
    if not ffmpeg:
        raise ValueError("Install FFmpeg or add it to PATH for --encode-video")
    argv = [ffmpeg, "-hide_banner", "-loglevel", "error", "-n", "-f", "rawvideo",
            "-pixel_format", "rgb24", "-video_size", f"{width}x{height}",
            "-framerate", str(take["video_fps"]), "-i", str(raw), "-vf", "vflip",
            "-an", "-c:v", "libx264", "-threads", "2", "-preset", "fast", "-crf", "17",
            "-pix_fmt", "yuv420p", "-movflags", "+faststart", str(output)]
    flags = subprocess.BELOW_NORMAL_PRIORITY_CLASS | subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0
    try:
        result = subprocess.run(argv, capture_output=True, encoding="utf-8", errors="replace",
                                creationflags=flags, timeout=150)
    except subprocess.TimeoutExpired:
        raise ValueError(f"{take['label']}: video encoding exceeded 150 seconds") from None
    if result.returncode:
        raise ValueError(f"{take['label']}: FFmpeg failed: {result.stderr.strip()[-400:]}")


def write_review(sources, output, cue, encode):
    if output.exists() or not output.parent.is_dir():
        raise ValueError("Use a new output folder with an existing parent")
    takes = [index_capture(folder) for folder in sources]
    anchors = [cue for cue in CUE_ORDER if all(cue in take["cues"] for take in takes)]
    if cue is not None and cue not in anchors:
        raise ValueError(f"Cue {cue} is missing from at least one take; available: {', '.join(anchors)}")
    report = {"schema_version": 1, "takes": takes, "anchor": cue or anchors[0], "available_anchors": anchors,
              "comparison": compare(*takes) if len(takes) > 1 else None}
    template = (ROOT / "vfx_capture_review.html").read_text(encoding="utf-8")
    with TemporaryDirectory(prefix="gaw-vfx-review-", dir=output.parent) as staging:
        stage = Path(staging)
        if encode:
            for source, take, name in zip(sources, takes, ("stock.mp4", "candidate.mp4")):
                encode_video(source, take, stage / name)
                take["video"] = name
        data = json.dumps(report, indent=2, allow_nan=False)
        (stage / "review.html").write_text(template.replace("<!-- CAPTURE_DATA -->", data.replace("<", "\\u003c")),
                                            encoding="utf-8")
        (stage / "capture-review.json").write_text(data + "\n", encoding="utf-8")
        output.mkdir()
        for artifact in stage.iterdir():
            artifact.rename(output / artifact.name)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--stock", type=Path, required=True)
    parser.add_argument("--candidate", type=Path)
    parser.add_argument("--out-dir", type=Path, required=True)
    parser.add_argument("--cue", choices=CUE_ORDER)
    parser.add_argument("--encode-video", action="store_true")
    args = parser.parse_args()
    try:
        sources = [args.stock] if args.candidate is None else [args.stock, args.candidate]
        write_review(sources, args.out_dir, args.cue, args.encode_video)
    except (OSError, ValueError, RecursionError) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
