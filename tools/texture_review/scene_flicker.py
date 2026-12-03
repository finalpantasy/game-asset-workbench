"""Detect changes in a repaint across registered frame sequences."""

import math

import numpy as np
from PIL import Image


def visible(image):
    # Premultiplied samples make color under zero alpha irrelevant.
    return np.asarray(image.convert("RGBa"), dtype=np.int16)


def error(left, right):
    return np.max(np.abs(left - right), axis=-1)


def bounded(value, low, high, label):
    if type(value) not in (int, float) or not math.isfinite(value) or not low <= value <= high:
        raise ValueError(f"{label} must be between {low} and {high}")
    return value


def flicker(stock, candidate, *, mask=None, stock_tolerance=8, tolerance=16):
    """Measure changes in the edit delta where the underlying stock pixels remain stable."""
    bounded(stock_tolerance, 0, 255, "Stock stability tolerance")
    bounded(tolerance, 0, 510, "Flicker tolerance")
    before, after = stock["frames"], candidate["frames"]
    if len(before) != len(after) or len(before) < 2:
        raise ValueError("Provide the same frame count, with at least two frames")
    if any(stock[key] != candidate[key] for key in ("loop", "durations_ms")):
        raise ValueError("Stock and candidate timing or loop settings differ")
    size = before[0].size
    if any(image.size != size for frames in (before, after) for image in frames):
        raise ValueError("All stock and candidate frames must use the same registered dimensions")
    if mask is not None and mask.size != size:
        raise ValueError("Inspection mask dimensions must match the registered frames")
    selected = None if mask is None else np.asarray(mask.convert("L")) > 0
    pairs = list(zip(range(len(before) - 1), range(1, len(before))))
    if stock["loop"]:
        pairs.append((len(before) - 1, 0))
    findings = []
    for start, stop in pairs:
        histogram = np.zeros(511, dtype=np.int64)
        bounds = None
        width, height = size
        for top in range(0, height, 256):
            bottom = min(top + 256, height)
            box = (0, top, width, bottom)
            stock_a, stock_b, candidate_a, candidate_b = [visible(image.crop(box)) for image in
                (before[start], before[stop], after[start], after[stop])]
            stable = error(stock_a, stock_b) <= stock_tolerance
            stable &= ((stock_a[..., 3] > 0) | (stock_b[..., 3] > 0) |
                       (candidate_a[..., 3] > 0) | (candidate_b[..., 3] > 0))
            if selected is not None:
                stable &= selected[top:bottom]
            difference = error(candidate_a - stock_a, candidate_b - stock_b)
            histogram += np.bincount(difference[stable], minlength=511)
            hotspot = Image.fromarray(stable & (difference > tolerance)).getbbox()
            if hotspot:
                left, y0, right, y1 = hotspot
                bounds = ([left, y0 + top, right, y1 + top] if bounds is None else
                          [min(bounds[0], left), bounds[1], max(bounds[2], right), y1 + top])
        count = int(histogram.sum())
        findings.append({"from": start, "to": stop, "compared_pixels": count,
                         "flicker_pixels": int(histogram[math.floor(tolerance) + 1:].sum()),
                         "p95": int(np.searchsorted(histogram.cumsum(), math.ceil(count * 0.95))) if count else None,
                         "peak": int(np.flatnonzero(histogram)[-1]) if count else None,
                         "bounds": bounds})
    if any(row["flicker_pixels"] for row in findings):
        passed = False
    else:
        passed = True if all(row["compared_pixels"] for row in findings) else None
    return {"size": list(size), "loop": stock["loop"], "stock_tolerance": stock_tolerance,
            "tolerance": tolerance, "transitions": findings, "passed": passed}
