"""Review registered material captures across camera distance and angle.

The review compares paired PNG captures and never launches the game or edits
source assets. ``measured_capture`` manifests need replay and camera metadata.
``offline_simulation`` manifests must describe the projection or mip simulation;
their findings are not evidence of runtime appearance.

Schema 1 samples declare ``material_id``, ``region_id``, half-open ``bounds``
inside ``framing.crop_bounds``, ``distance`` (value and unit), ``angle``
(``yaw_deg`` and ``pitch_deg``), ``scale.screen_pixels_per_source_texel``,
``camera`` (id, aim, zoom), and ``framing`` (coordinate_space
``registered_png``, viewport, crop_bounds). Each sample has ``stock`` and
``candidate`` PNG references. Measured captures also carry the replay metadata
used by ``scene_replay``; offline captures use a root ``simulation`` object
with method, description, and limitations. Set ``sequence_id`` and consecutive
``sequence_index`` values to check movement shimmer.
"""
from __future__ import annotations

import argparse
import json
import math
from pathlib import Path, PurePosixPath
import sys

import numpy as np
from PIL import Image, ImageChops, ImageDraw, ImageFont

import scene_replay
import scene_flicker


SCHEMA = 1
EVIDENCE_CLASSES = {"measured_capture", "offline_simulation"}
MAX_IMAGE_PIXELS = scene_replay.MAX_IMAGE_PIXELS
MEASURED_FIELDS = (
    "build", "renderer", "scene", "camera", "input_replay_sha256",
    "fps", "dimensions", "state",
)
DEFAULT_THRESHOLDS = {
    "min_reference_detail_energy": 3.0,
    "min_detail_retention_ratio": 0.68,
    "detail_edge_threshold": 9.0,
    "noise_min_excess_energy": 13.0,
    "noise_min_energy_ratio": 1.45,
    "noise_min_fraction": 0.14,
    "noise_edge_delta": 12.0,
    "noise_edge_threshold": 18.0,
    "aliasing_periodicity_score": 0.68,
    "shimmer_tolerance": 16,
    "min_shimmer_pixels": 8,
}


def _finite(value):
    return type(value) in (int, float) and math.isfinite(value)


def _text(value):
    return isinstance(value, str) and bool(value.strip())


def _json_equal(left, right):
    try:
        return json.dumps(left, sort_keys=True, separators=(",", ":"), allow_nan=False) == json.dumps(
            right, sort_keys=True, separators=(",", ":"), allow_nan=False)
    except (TypeError, ValueError):
        return left == right


def _rect(value, width, height, label):
    if (not isinstance(value, list) or len(value) != 4 or
            any(type(item) is not int for item in value)):
        raise ValueError(f"{label} must be four integer pixel coordinates [left, top, right, bottom]")
    left, top, right, bottom = value
    if not (0 <= left < right <= width and 0 <= top < bottom <= height):
        raise ValueError(f"{label} must be a non-empty half-open rectangle inside the image")
    return [left, top, right, bottom]


def _validate_distance_sample(sample, index, evidence_class):
    """Validate explicit camera/framing scale and return sample-local blockers."""
    blockers = []
    label = f"samples[{index}]"
    if not isinstance(sample, dict):
        return [f"{label} must be an object"]
    if not _text(sample.get("id")):
        blockers.append(f"{label}.id must be a non-empty string")
    for key in ("material_id", "region_id"):
        if not _text(sample.get(key)):
            blockers.append(f"{label}.{key} must be a non-empty string")
    distance = sample.get("distance")
    if (not isinstance(distance, dict) or not _finite(distance.get("value")) or
            distance.get("value", 0) <= 0 or not _text(distance.get("unit"))):
        blockers.append(f"{label}.distance must provide a positive value and unit")
    angle = sample.get("angle")
    if (not isinstance(angle, dict) or not _finite(angle.get("yaw_deg")) or
            not _finite(angle.get("pitch_deg"))):
        blockers.append(f"{label}.angle must provide finite yaw_deg and pitch_deg")
    scale = sample.get("scale")
    if (not isinstance(scale, dict) or
            not _finite(scale.get("screen_pixels_per_source_texel")) or
            scale.get("screen_pixels_per_source_texel", 0) <= 0):
        blockers.append(f"{label}.scale.screen_pixels_per_source_texel must be positive and finite")
    camera = sample.get("camera")
    if (not isinstance(camera, dict) or not _text(camera.get("id")) or
            not camera.get("aim") or not _finite(camera.get("zoom")) or camera.get("zoom", 0) <= 0):
        blockers.append(f"{label}.camera must include id, aim, and positive zoom")
    framing = sample.get("framing")
    if not isinstance(framing, dict):
        blockers.append(f"{label}.framing must describe the registered viewport and crop")
    else:
        if framing.get("coordinate_space") != "registered_png":
            blockers.append(f"{label}.framing.coordinate_space must be registered_png")
        viewport = framing.get("viewport")
        if (not isinstance(viewport, list) or len(viewport) != 2 or
                any(type(item) is not int or item <= 0 for item in viewport)):
            blockers.append(f"{label}.framing.viewport must be [width, height] positive integers")
        crop = framing.get("crop_bounds")
        if (not isinstance(crop, list) or len(crop) != 4 or
                any(type(item) is not int for item in crop)):
            blockers.append(f"{label}.framing.crop_bounds must be half-open integer pixel bounds")
        elif isinstance(viewport, list) and len(viewport) == 2:
            try:
                _rect(crop, viewport[0], viewport[1], f"{label}.framing.crop_bounds")
            except ValueError as error:
                blockers.append(str(error))
    if not _text(sample.get("view", sample.get("id"))):
        blockers.append(f"{label}.view must be a non-empty string when supplied")
    if "sequence_id" in sample:
        if not _text(sample.get("sequence_id")):
            blockers.append(f"{label}.sequence_id must be a non-empty string")
        if type(sample.get("sequence_index")) is not int or sample.get("sequence_index", -1) < 0:
            blockers.append(f"{label}.sequence_index must be a non-negative integer")
        if evidence_class == "offline_simulation":
            if not _finite(sample.get("frame_duration_ms")) or sample.get("frame_duration_ms", 0) <= 0:
                blockers.append(f"{label}.frame_duration_ms is required for offline motion samples")
    elif "sequence_index" in sample:
        blockers.append(f"{label}.sequence_id is required when sequence_index is set")
    if "sequence_loop" in sample and type(sample["sequence_loop"]) is not bool:
        blockers.append(f"{label}.sequence_loop must be a boolean")
    return blockers


def _validate_measured_capture(capture, sample, role, index):
    blockers = []
    label = f"samples[{index}].{role}"
    if not isinstance(capture, dict):
        return [f"{label} must be an object"]
    for field in (*MEASURED_FIELDS, "image"):
        if field not in capture or capture[field] in (None, ""):
            blockers.append(f"{label}.{field} is required")
    for field in ("build", "renderer", "scene"):
        if not _text(capture.get(field)):
            blockers.append(f"{label}.{field} must be a non-empty string")
    if not scene_replay.REPLAY_HASH_RE.fullmatch(str(capture.get("input_replay_sha256", ""))):
        blockers.append(f"{label}.input_replay_sha256 must be a 64-character SHA-256")
    if not _finite(capture.get("fps")) or capture.get("fps", 0) <= 0:
        blockers.append(f"{label}.fps must be a positive finite number")
    dimensions = capture.get("dimensions")
    if (not isinstance(dimensions, list) or len(dimensions) != 2 or
            any(type(item) is not int or item <= 0 for item in dimensions)):
        blockers.append(f"{label}.dimensions must be [width, height] positive integers")
    state = capture.get("state")
    if not isinstance(state, dict) or not state:
        blockers.append(f"{label}.state must be a non-empty object")
    try:
        scene_replay._canonical(state)
    except (TypeError, ValueError):
        blockers.append(f"{label}.state must contain finite JSON values")
    camera = capture.get("camera")
    if not isinstance(camera, dict):
        blockers.append(f"{label}.camera must include id, aim, and zoom")
    else:
        if not _text(camera.get("id")) or not camera.get("aim"):
            blockers.append(f"{label}.camera.id and camera.aim are required")
        if not _finite(camera.get("zoom")) or camera.get("zoom", 0) <= 0:
            blockers.append(f"{label}.camera.zoom must be positive and finite")
        if isinstance(sample.get("camera"), dict) and not _json_equal(camera, sample["camera"]):
            blockers.append(f"{label}.camera differs from the sample camera")
    if ("frame" in capture) == ("time_seconds" in capture):
        blockers.append(f"{label} must supply exactly one of frame or time_seconds")
    elif "frame" in capture and (type(capture["frame"]) is not int or capture["frame"] < 0):
        blockers.append(f"{label}.frame must be a non-negative integer")
    elif "time_seconds" in capture and (not _finite(capture["time_seconds"]) or capture["time_seconds"] < 0):
        blockers.append(f"{label}.time_seconds must be a non-negative finite number")
    image_spec = capture.get("image")
    image_hash = image_spec.get("sha256") if isinstance(image_spec, dict) else capture.get("image_sha256")
    if not isinstance(image_hash, str) or not scene_replay.REPLAY_HASH_RE.fullmatch(image_hash):
        blockers.append(f"{label}.image must include a 64-character SHA-256")
    return blockers


def _pair_reasons(stock, candidate, stock_image, candidate_image, evidence_class, sample):
    reasons = []
    if stock_image is None or candidate_image is None:
        return ["Both registered PNG captures must be readable"]
    if stock_image.size != candidate_image.size:
        reasons.append("Stock and candidate PNG dimensions differ")
    if not isinstance(stock, dict) or not isinstance(candidate, dict):
        return reasons + ["Both stock and candidate capture records must be objects"]
    if evidence_class == "measured_capture":
        for field in ("renderer", "scene", "camera", "input_replay_sha256", "fps", "dimensions", "state"):
            if field in stock and field in candidate and not _json_equal(stock[field], candidate[field]):
                reasons.append(f"stock and candidate {field} differ")
        frame_keys = [key for key in ("frame", "time_seconds") if key in stock or key in candidate]
        if len(frame_keys) != 1 or frame_keys[0] not in stock or frame_keys[0] not in candidate:
            reasons.append("stock and candidate must identify the same frame or time field")
        elif stock[frame_keys[0]] != candidate[frame_keys[0]]:
            reasons.append(f"stock and candidate {frame_keys[0]} differ")
    elif evidence_class == "offline_simulation":
        fields = ("camera", "framing", "scale", "distance", "angle", "state", "frame", "time_seconds")
        for field in fields:
            left_present, right_present = field in stock, field in candidate
            if left_present != right_present:
                reasons.append(f"offline stock and candidate {field} metadata is incomplete")
            elif left_present and not _json_equal(stock[field], candidate[field]):
                reasons.append(f"offline stock and candidate {field} metadata differs")
            elif left_present and field in sample and not _json_equal(stock[field], sample[field]):
                reasons.append(f"offline capture {field} metadata differs from the registered sample")
    return reasons


def _edge_strength(image):
    gray = np.asarray(image.convert("L"), dtype=np.int16)
    horizontal = np.zeros(gray.shape, dtype=np.float32)
    vertical = np.zeros(gray.shape, dtype=np.float32)
    if gray.shape[1] > 1:
        horizontal[:, 1:] = np.abs(gray[:, 1:] - gray[:, :-1])
        horizontal[:, 0] = horizontal[:, 1]
    if gray.shape[0] > 1:
        vertical[1:, :] = np.abs(gray[1:, :] - gray[:-1, :])
        vertical[0, :] = vertical[1, :]
    return np.maximum(horizontal, vertical), gray


def _periodicity(gray):
    if min(gray.shape) < 3:
        return 0.0
    adjacent = (np.abs(gray[:, 1:] - gray[:, :-1]).mean() +
                np.abs(gray[1:, :] - gray[:-1, :]).mean()) / 2.0
    two_step = (np.abs(gray[:, 2:] - gray[:, :-2]).mean() +
                np.abs(gray[2:, :] - gray[:-2, :]).mean()) / 2.0
    if adjacent < 1.0:
        return 0.0
    return float(max(0.0, min(1.0, 1.0 - two_step / adjacent)))


def _global_bounds(mask, offset):
    box = Image.fromarray((mask.astype(np.uint8) * 255), mode="L").getbbox()
    if box is None:
        return None
    return [box[0] + offset[0], box[1] + offset[1], box[2] + offset[0], box[3] + offset[1]]


def _analyze_pair(sample, stock_image, candidate_image, thresholds):
    bounds = sample["bounds"]
    left, top, right, bottom = bounds
    stock_crop = stock_image.crop(bounds)
    candidate_crop = candidate_image.crop(bounds)
    stock_edges, stock_gray = _edge_strength(stock_crop)
    candidate_edges, candidate_gray = _edge_strength(candidate_crop)
    stock_energy = float(stock_edges.mean())
    candidate_energy = float(candidate_edges.mean())
    retention = candidate_energy / stock_energy if stock_energy > 0 else None
    detail_status = "inconclusive"
    detail_mask = np.zeros(stock_edges.shape, dtype=bool)
    if stock_energy >= thresholds["min_reference_detail_energy"]:
        detail_mask = ((stock_edges >= thresholds["detail_edge_threshold"]) &
                       (candidate_edges < stock_edges * thresholds["min_detail_retention_ratio"]))
        loss_fraction = float(detail_mask.mean())
        detail_status = "flagged" if (retention is not None and
            retention < thresholds["min_detail_retention_ratio"] and loss_fraction >= 0.08) else "clear"
    else:
        loss_fraction = 0.0
    detail_bounds = _global_bounds(detail_mask, (left, top)) if detail_status == "flagged" else None

    extra_edge = ((candidate_edges >= thresholds["noise_edge_threshold"]) &
                  (candidate_edges > stock_edges + thresholds["noise_edge_delta"]))
    noise_fraction = float(extra_edge.mean())
    noise_excess = candidate_energy - stock_energy
    noise_ratio = candidate_energy / max(stock_energy, 1.0)
    alias_score = _periodicity(candidate_gray)
    noise_status = "flagged" if (
        noise_excess >= thresholds["noise_min_excess_energy"] and
        noise_ratio >= thresholds["noise_min_energy_ratio"] and
        noise_fraction >= thresholds["noise_min_fraction"]
    ) else "clear"
    noise_bounds = _global_bounds(extra_edge, (left, top)) if noise_status == "flagged" else None
    return {
        "detail": {
            "status": detail_status,
            "stock_high_frequency_energy": stock_energy,
            "candidate_high_frequency_energy": candidate_energy,
            "retention_ratio": retention,
            "lost_detail_pixel_fraction": loss_fraction,
            "bounds": detail_bounds,
        },
        "pattern": {
            "status": noise_status,
            "stock_high_frequency_energy": stock_energy,
            "candidate_high_frequency_energy": candidate_energy,
            "excess_energy": noise_excess,
            "energy_ratio": noise_ratio,
            "extra_high_frequency_fraction": noise_fraction,
            "periodicity_score": alias_score,
            "aliasing_like": alias_score >= thresholds["aliasing_periodicity_score"],
            "bounds": noise_bounds,
        },
        "thresholds": {
            "min_reference_detail_energy": thresholds["min_reference_detail_energy"],
            "min_detail_retention_ratio": thresholds["min_detail_retention_ratio"],
            "noise_min_excess_energy": thresholds["noise_min_excess_energy"],
            "noise_min_energy_ratio": thresholds["noise_min_energy_ratio"],
            "noise_min_fraction": thresholds["noise_min_fraction"],
        },
    }


def _sample_row(sample, index, evidence_class, root, thresholds):
    safe_sample = sample if isinstance(sample, dict) else {}
    row = {
        "id": safe_sample.get("id", f"sample-{index + 1}"),
        "view": safe_sample.get("view", safe_sample.get("id", f"sample-{index + 1}")),
        "material_id": safe_sample.get("material_id"),
        "region_id": safe_sample.get("region_id"),
        "sequence_id": safe_sample.get("sequence_id"),
        "sequence_index": safe_sample.get("sequence_index"),
        "distance": safe_sample.get("distance"),
        "angle": safe_sample.get("angle"),
        "scale": safe_sample.get("scale"),
        "camera": safe_sample.get("camera"),
        "framing": safe_sample.get("framing"),
        "bounds": safe_sample.get("bounds"),
        "evidence_class": evidence_class,
        "checks": [],
    }
    blockers = _validate_distance_sample(sample, index, evidence_class)
    if not isinstance(sample, dict):
        row["checks"] = [{"name": "registered_pair", "status": "blocked", "reasons": blockers}]
        row["captures"] = {"stock": None, "candidate": None}
        row["_images"] = {"stock": None, "candidate": None}
        row["_sample"] = {}
        return row
    stock_record, candidate_record = sample.get("stock"), sample.get("candidate")
    if evidence_class == "measured_capture":
        blockers.extend(_validate_measured_capture(stock_record, sample, "stock", index))
        blockers.extend(_validate_measured_capture(candidate_record, sample, "candidate", index))
    elif not isinstance(stock_record, dict) or not isinstance(candidate_record, dict):
        blockers.append(f"samples[{index}] needs stock and candidate capture objects")

    images, sources = {}, {}
    for role, capture in (("stock", stock_record), ("candidate", candidate_record)):
        if not isinstance(capture, dict):
            images[role] = None
            sources[role] = None
            continue
        image_spec = capture.get("image")
        relative = image_spec.get("path") if isinstance(image_spec, dict) else image_spec
        if not isinstance(relative, str) or PurePosixPath(relative).suffix.casefold() != ".png":
            blockers.append(f"samples[{index}].{role}.image must reference a PNG file")
            images[role] = None
            sources[role] = None
            continue
        image, source = scene_replay._read_capture_image(root, capture, role, blockers)
        images[role], sources[role] = image, source
        if image is not None:
            viewport = sample.get("framing", {}).get("viewport") if isinstance(sample.get("framing"), dict) else None
            if viewport != list(image.size):
                blockers.append(f"samples[{index}].{role} decoded PNG dimensions do not match framing.viewport")
        if image is not None and evidence_class == "offline_simulation":
            declared = capture.get("dimensions")
            if declared is not None and declared != list(image.size):
                blockers.append(f"samples[{index}].{role}.dimensions differ from PNG dimensions")

    pair_reasons = _pair_reasons(stock_record or {}, candidate_record or {},
                                 images["stock"], images["candidate"], evidence_class, sample)
    blockers.extend(pair_reasons)
    row["captures"] = sources
    row["capture_metadata"] = {
        role: {key: capture[key] for key in ("build", "renderer", "scene", "frame", "time_seconds",
                                              "fps", "input_replay_sha256", "state") if key in capture}
        for role, capture in (("stock", stock_record), ("candidate", candidate_record))
        if isinstance(capture, dict)
    }
    row["checks"] = [{"name": "registered_pair", "status": "blocked" if blockers else "passed",
                       **({"reasons": sorted(set(blockers))} if blockers else {})}]
    if not blockers and images["stock"] is not None and images["candidate"] is not None:
        try:
            row["bounds"] = _rect(sample.get("bounds"), *images["stock"].size, f"samples[{index}].bounds")
            crop_bounds = sample["framing"]["crop_bounds"]
            if (row["bounds"][0] < crop_bounds[0] or row["bounds"][1] < crop_bounds[1] or
                    row["bounds"][2] > crop_bounds[2] or row["bounds"][3] > crop_bounds[3]):
                raise ValueError(f"samples[{index}].bounds must stay inside framing.crop_bounds in registered PNG coordinates")
        except ValueError as error:
            blockers.append(str(error))
            row["checks"][0] = {"name": "registered_pair", "status": "blocked", "reasons": [str(error)]}
        else:
            row["metrics"] = _analyze_pair(sample, images["stock"], images["candidate"], thresholds)
            row["checks"].append({"name": "fine_detail", "status": row["metrics"]["detail"]["status"]})
            row["checks"].append({"name": "patterned_noise", "status": row["metrics"]["pattern"]["status"]})
    row["_images"] = images
    row["_sample"] = sample
    return row


def _sequence_checks(rows, thresholds):
    groups = {}
    for row in rows:
        sample = row["_sample"]
        sequence_id = sample.get("sequence_id") if isinstance(sample, dict) else None
        if sequence_id:
            groups.setdefault(sequence_id, []).append(row)
    checks, findings = [], []
    for sequence_id, group in sorted(groups.items()):
        group.sort(key=lambda row: row["_sample"].get("sequence_index", -1))
        base = group[0]["_sample"]
        status = "inconclusive"
        reasons = []
        if len(group) < 2:
            reasons.append("A motion sequence needs at least two registered frames")
        indices = [row["_sample"].get("sequence_index") for row in group]
        if any(type(value) is not int for value in indices) or indices != list(range(indices[0], indices[0] + len(indices))):
            reasons.append("sequence_index values must be unique and consecutive")
        if any(row["checks"][0]["status"] != "passed" for row in group):
            reasons.append("Every motion frame needs a comparable stock/candidate pair")
        if any(row.get("material_id") != group[0].get("material_id") or
               row.get("region_id") != group[0].get("region_id") for row in group):
            reasons.append("A motion sequence must track one material and region")
        if reasons:
            checks.append({"name": f"movement_shimmer:{sequence_id}", "status": "blocked", "reasons": reasons})
            continue
        sizes = {row["_images"]["stock"].size for row in group}
        if len(sizes) != 1:
            checks.append({"name": f"movement_shimmer:{sequence_id}", "status": "blocked",
                           "reasons": ["Motion frames must share registered dimensions"]})
            continue
        loop_values = {row["_sample"].get("sequence_loop", False) for row in group}
        if len(loop_values) != 1:
            checks.append({"name": f"movement_shimmer:{sequence_id}", "status": "blocked",
                           "reasons": ["sequence_loop must match across motion frames"]})
            continue
        stock_frames = [row["_images"]["stock"] for row in group]
        candidate_frames = [row["_images"]["candidate"] for row in group]
        durations = []
        for row in group:
            sample = row["_sample"]
            if "frame_duration_ms" in sample:
                durations.append(float(sample["frame_duration_ms"]))
            elif evidence_class_from_row(row) == "measured_capture":
                durations.append(1000.0 / float(sample["stock"]["fps"]))
            else:
                durations.append(1000.0 / 30.0)
        union = [min(row["bounds"][0] for row in group), min(row["bounds"][1] for row in group),
                 max(row["bounds"][2] for row in group), max(row["bounds"][3] for row in group)]
        region_mask = Image.new("L", stock_frames[0].size, 0)
        draw = ImageDraw.Draw(region_mask)
        draw.rectangle((union[0], union[1], union[2] - 1, union[3] - 1), fill=255)
        manifest = {"frames": stock_frames, "loop": next(iter(loop_values)), "durations_ms": durations}
        candidate_manifest = {"frames": candidate_frames, "loop": next(iter(loop_values)), "durations_ms": durations}
        flicker = scene_flicker.flicker(
            manifest, candidate_manifest, mask=region_mask,
            stock_tolerance=8, tolerance=thresholds["shimmer_tolerance"])
        transition_findings = 0
        for transition in flicker["transitions"]:
            count = transition["flicker_pixels"]
            bounds = transition["bounds"]
            if count >= thresholds["min_shimmer_pixels"] and transition["compared_pixels"] >= thresholds["min_shimmer_pixels"] and bounds:
                transition_findings += 1
                start, stop = transition["from"], transition["to"]
                findings.append({
                    "kind": "movement_shimmer",
                    "bounds": bounds,
                    "size": list(stock_frames[0].size),
                    "view": f"{sequence_id}:{indices[start]}->{indices[stop]}",
                    "sequence_id": sequence_id,
                    "sample_ids": [group[start]["id"], group[stop]["id"]],
                    "material_id": base.get("material_id"),
                    "region_id": base.get("region_id"),
                    "evidence_class": evidence_class_from_row(group[start]),
                    "metrics": {"flicker_pixels": count,
                                "compared_pixels": transition["compared_pixels"],
                                "p95_delta": transition["p95"],
                                "tolerance": thresholds["shimmer_tolerance"]},
                })
        if transition_findings:
            status = "flagged"
        elif any(transition["compared_pixels"] < thresholds["min_shimmer_pixels"]
                 for transition in flicker["transitions"]):
            status = "inconclusive"
            reasons.append("Too few stock-stable pixels to judge shimmer")
        else:
            status = "clear"
        checks.append({"name": f"movement_shimmer:{sequence_id}", "status": status,
                       "metrics": {"transitions": flicker["transitions"],
                                   "loop": flicker["loop"],
                                   "stock_stability_tolerance": flicker["stock_tolerance"],
                                   "candidate_delta_tolerance": flicker["tolerance"]},
                       **({"reasons": reasons} if reasons else {})})
    return checks, findings


def evidence_class_from_row(row):
    return row.get("evidence_class", "offline_simulation")


def _finding(kind, bounds, row, metrics, **extra):
    return {
        "kind": kind,
        "bounds": bounds,
        "size": list(row["_images"]["stock"].size),
        "view": row.get("view"),
        "sample_id": row.get("id"),
        "material_id": row.get("material_id"),
        "region_id": row.get("region_id"),
        "evidence_class": row["evidence_class"],
        "metrics": metrics,
        **extra,
    }


def _contact_sheet(rows, output, evidence_class, simulation):
    valid = [row for row in rows if row.get("metrics") and
             row["_images"].get("stock") is not None and row["_images"].get("candidate") is not None]
    if not valid:
        return None
    panel_width, panel_height, label_height, gap = 440, 280, 62, 14
    banner_height = 44
    width = gap + 3 * panel_width + 4 * gap
    height = banner_height + gap + len(valid) * (label_height + panel_height + gap)
    sheet = Image.new("RGB", (width, height), (28, 31, 36))
    draw = ImageDraw.Draw(sheet)
    font = ImageFont.load_default()
    if evidence_class == "offline_simulation":
        banner = "OFFLINE SIMULATION — NOT IN-GAME FOOTAGE"
        sub = f"{simulation.get('method')}: {simulation.get('description')}"
    else:
        banner = "DECLARED RECORDED CAPTURE — PROVENANCE NOT INDEPENDENTLY VERIFIED"
        sub = "Registered stock/candidate crops; camera metadata is recorded in report.json"
    draw.text((gap, 6), banner, fill=(255, 218, 139) if evidence_class == "offline_simulation" else (180, 220, 255), font=font)
    draw.text((gap, 24), sub[:180], fill=(205, 210, 215), font=font)
    for row_index, row in enumerate(valid):
        top = banner_height + gap + row_index * (label_height + panel_height + gap)
        sample = row["_sample"]
        distance = sample.get("distance", {})
        angle = sample.get("angle", {})
        scale = sample.get("scale", {})
        detail = row["metrics"]["detail"]["status"]
        pattern = row["metrics"]["pattern"]["status"]
        title = (f"{row['id']} | {row['material_id']} / {row['region_id']} | "
                 f"distance {distance.get('value')} {distance.get('unit')} | "
                 f"yaw {angle.get('yaw_deg')}°, pitch {angle.get('pitch_deg')}° | "
                 f"{scale.get('screen_pixels_per_source_texel')} px/texel")
        draw.text((gap, top), title[:200], fill=(240, 240, 240), font=font)
        draw.text((gap, top + 17), f"fine detail: {detail}    patterned noise: {pattern}",
                  fill=(245, 150, 130) if "flagged" in (detail, pattern) else (170, 205, 170), font=font)
        box = row["bounds"]
        crop_stock = row["_images"]["stock"].crop(box)
        crop_candidate = row["_images"]["candidate"].crop(box)
        diff = ImageChops.difference(crop_stock, crop_candidate).convert("RGB")
        diff = Image.eval(diff, lambda pixel: min(255, pixel * 3))
        for column, (label, panel) in enumerate((
                ("STOCK REGION", crop_stock), ("CANDIDATE REGION", crop_candidate), ("DIFFERENCE ×3", diff))):
            x = gap + column * (panel_width + gap)
            draw.text((x, top + 36), label, fill=(220, 220, 220), font=font)
            ratio = min(panel_width / panel.width, panel_height / panel.height)
            if ratio >= 1:
                size = (max(1, int(panel.width * min(ratio, 4))),
                        max(1, int(panel.height * min(ratio, 4))))
                preview = panel.resize(size, Image.Resampling.NEAREST)
            else:
                preview = panel.resize((max(1, round(panel.width * ratio)),
                                        max(1, round(panel.height * ratio))), Image.Resampling.LANCZOS)
            sheet.paste(preview, (x, top + label_height))
        # Source-coordinate bounds make the crops traceable to the registered capture.
        draw.text((width - 150, top + 17), f"bounds {box}", fill=(195, 200, 205), font=font)
    sheet.save(output, format="PNG", optimize=True)
    return output


def _thresholds(manifest, overrides):
    values = dict(DEFAULT_THRESHOLDS)
    spec = manifest.get("thresholds", {})
    if not isinstance(spec, dict):
        raise ValueError("thresholds must be an object")
    values.update(spec)
    values.update({key: value for key, value in overrides.items() if value is not None})
    positive = ("min_reference_detail_energy", "min_detail_retention_ratio",
                "noise_min_excess_energy", "noise_min_energy_ratio", "noise_min_fraction",
                "noise_edge_delta", "noise_edge_threshold")
    for key in positive:
        if not _finite(values.get(key)) or values[key] < 0:
            raise ValueError(f"thresholds.{key} must be a non-negative finite number")
    for key in ("min_detail_retention_ratio", "noise_min_fraction", "aliasing_periodicity_score"):
        if not _finite(values.get(key)) or not 0 <= values[key] <= 1:
            raise ValueError(f"thresholds.{key} must be between 0 and 1")
    if not _finite(values.get("detail_edge_threshold")) or not 0 <= values["detail_edge_threshold"] <= 255:
        raise ValueError("thresholds.detail_edge_threshold must be from 0 to 255")
    if not _finite(values.get("shimmer_tolerance")) or not 0 <= values["shimmer_tolerance"] <= 510:
        raise ValueError("thresholds.shimmer_tolerance must be from 0 to 510")
    if type(values.get("min_shimmer_pixels")) is not int or values["min_shimmer_pixels"] < 1:
        raise ValueError("thresholds.min_shimmer_pixels must be a positive integer")
    return values


def review(manifest_path, output_dir, *, detail_retention=None, noise_ratio=None,
           noise_excess=None, shimmer_tolerance=None):
    """Analyze a registered capture manifest and write a report and contact sheet.

    ``output_dir`` must be new. Capture files and manifest remain untouched.
    Finding bounds use half-open coordinates in the registered PNG images.
    """
    manifest_path, manifest = scene_replay._read_manifest(manifest_path)
    evidence_class = manifest.get("evidence_class")
    if evidence_class not in EVIDENCE_CLASSES:
        raise ValueError("evidence_class must be measured_capture or offline_simulation")
    if evidence_class == "offline_simulation":
        simulation = manifest.get("simulation")
        if (not isinstance(simulation, dict) or not _text(simulation.get("method")) or
                not _text(simulation.get("description")) or not _text(simulation.get("limitations"))):
            raise ValueError("offline_simulation requires simulation.method, description, and limitations")
    else:
        simulation = None
    samples = manifest.get("samples")
    if not isinstance(samples, list) or not samples:
        raise ValueError("manifest.samples must be a non-empty array")
    threshold_values = _thresholds(manifest, {
        "min_detail_retention_ratio": detail_retention,
        "noise_min_energy_ratio": noise_ratio,
        "noise_min_excess_energy": noise_excess,
        "shimmer_tolerance": shimmer_tolerance,
    })
    output_dir = Path(output_dir).expanduser().resolve()
    if output_dir.exists() or output_dir.is_symlink():
        raise FileExistsError(f"Output directory already exists: {output_dir}")
    rows = [_sample_row(sample, index, evidence_class, manifest_path.parent, threshold_values)
            for index, sample in enumerate(samples)]
    findings = []
    checks = []
    for row in rows:
        sample_checks = row["checks"]
        checks.extend({**check, "view": row["view"]} for check in sample_checks)
        if row.get("metrics"):
            detail = row["metrics"]["detail"]
            pattern = row["metrics"]["pattern"]
            if detail["status"] == "flagged" and detail["bounds"]:
                findings.append(_finding("fine_detail_loss", detail["bounds"], row, detail))
            if pattern["status"] == "flagged" and pattern["bounds"]:
                findings.append(_finding("patterned_noise", pattern["bounds"], row, pattern,
                                          aliasing_like=pattern["aliasing_like"]))
    motion_checks, motion_findings = _sequence_checks(rows, threshold_values)
    checks.extend(motion_checks)
    findings.extend(motion_findings)
    statuses = {check["status"] for check in checks}
    if "flagged" in statuses:
        status = "checks_failed"
    elif "blocked" in statuses:
        status = "blocked"
    elif "inconclusive" in statuses:
        status = "inconclusive"
    else:
        status = "checks_passed"
    report = {
        "schema": SCHEMA,
        "case": manifest.get("case"),
        "evidence_class": evidence_class,
        "simulation": simulation,
        "status": status,
        "checks": checks,
        "findings": findings,
        "samples": [{key: value for key, value in row.items() if not key.startswith("_")}
                    for row in rows],
        "thresholds": threshold_values,
        "interpretation": (
            "Measured capture metadata is declared by the manifest; file provenance is not independently verified. "
            "Offline simulation results describe only the labeled projection or mip method and do not establish "
            "gameplay appearance." if evidence_class == "offline_simulation" else
            "Only registered PNGs and declared capture metadata were checked. Capture authenticity and runtime "
            "appearance are not inferred."),
        "bounds_convention": "half-open [left, top, right, bottom] in registered PNG pixel coordinates",
    }
    output_dir.mkdir(parents=True, exist_ok=False)
    preview = _contact_sheet(rows, output_dir / "contact-sheet.png", evidence_class, simulation or {})
    report["preview"] = preview.name if preview else None
    report["output"] = str(output_dir)
    (output_dir / "report.json").write_text(
        json.dumps(report, indent=2, ensure_ascii=False, allow_nan=False) + "\n", encoding="utf-8")
    # Drop Pillow objects before returning so callers receive a JSON-only report.
    return report


def parser():
    root = argparse.ArgumentParser(description=__doc__)
    commands = root.add_subparsers(dest="command", required=True)
    compare = commands.add_parser("review", help="Review paired material captures across camera samples")
    compare.add_argument("manifest", type=Path)
    compare.add_argument("--out", type=Path, required=True,
                         help="new folder for report.json and contact-sheet.png")
    compare.add_argument("--detail-retention", type=float,
                         help="override the minimum retained high-frequency detail ratio")
    compare.add_argument("--noise-ratio", type=float,
                         help="override the minimum candidate-to-stock high-frequency ratio")
    compare.add_argument("--noise-excess", type=float,
                         help="override the minimum excess high-frequency energy")
    compare.add_argument("--shimmer-tolerance", type=float,
                         help="override the pixel delta threshold for movement shimmer")
    return root


def main(argv=None):
    args = parser().parse_args(list(sys.argv[1:] if argv is None else argv))
    try:
        report = review(args.manifest, args.out, detail_retention=args.detail_retention,
                        noise_ratio=args.noise_ratio, noise_excess=args.noise_excess,
                        shimmer_tolerance=args.shimmer_tolerance)
        print(json.dumps(report, indent=2, ensure_ascii=False, allow_nan=False))
        if report["status"] == "checks_failed":
            return 2
        if report["status"] in {"blocked", "inconclusive"}:
            return 3
        return 0
    except (KeyError, OSError, TypeError, ValueError) as error:
        print(f"Error: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
