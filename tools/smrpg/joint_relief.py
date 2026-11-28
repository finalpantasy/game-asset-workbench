"""Turn stock normal-map joint traces into 4x recessed bevels for GAW."""

import argparse
import json
from pathlib import Path

import cv2
import numpy as np
from PIL import Image

from material_pass import image, write_png

def paired_slopes(channel):
    smoothed = cv2.GaussianBlur(channel.astype(np.float32), (0, 0), sigmaX=.75)
    return .5 * (
        np.roll(smoothed, 2, axis=0) + np.roll(smoothed, 1, axis=0) -
        np.roll(smoothed, -1, axis=0) - np.roll(smoothed, -2, axis=0)
    )


def blur_line(values, sigma):
    return cv2.GaussianBlur(values[np.newaxis, :], (0, 1), sigmaX=sigma)[0]


def trace(response, seed, run, sigma, minimum_support=False):
    # Weak spans inherit the neighboring path. They do not switch the groove off.
    centers = np.arange(max(2, seed - 4), min(response.shape[0] - 2, seed + 5))
    span = np.arange(run.start, run.stop)
    bands = response[np.ix_(centers, span)]
    if minimum_support and np.count_nonzero(bands.max(axis=0) > 21) < 5:
        return None
    locality = np.exp(-.5 * ((centers - seed) / 2.3) ** 2)
    weights = np.maximum(bands - 12., 0) * locality[:, np.newaxis]
    support = blur_line(weights.sum(axis=0), sigma)
    offset = blur_line(((centers - seed)[:, np.newaxis] * weights).sum(axis=0), sigma)
    return (seed + np.clip(offset / (support + 18.), -2.4, 2.4)).astype(np.float32)


def path_fields(stock, safe, first_course, pitch, head_joints):
    ny = paired_slopes(stock[:, :, 1]) * safe
    nx = paired_slopes(stock[:, :, 3].T) * safe.T
    h, w = safe.shape
    x4 = (np.arange(w * 4, dtype=np.float32) + .5) / 4 - .5
    y4 = (np.arange(h * 4, dtype=np.float32) + .5) / 4 - .5
    x, y = x4[np.newaxis, :], y4[:, np.newaxis]
    stock_x = np.arange(w)
    course_positions = [first_course + p * pitch for p in range(len(head_joints))]
    beds = [np.full_like(x4, -1)]
    recess = np.zeros((h * 4, w * 4), np.float32)
    guard = np.zeros_like(recess)
    # Preserve the fine chips in the curve while giving the groove a consistent cross-section.
    for row in course_positions:
        curve = np.interp(x4, stock_x, trace(ny, row, slice(0, w), 7)).astype(np.float32)
        beds.append(curve)
        distance = y - curve
        width = 1.55 + .13 * np.sin(.121 * x + row)
        np.maximum(recess, np.exp(-.5 * (distance / width) ** 2), out=recess)
        np.maximum(guard, np.exp(-.5 * (distance / 2.9) ** 2), out=guard)

    vertical_count = 0
    bounds = [-1, *course_positions]
    for j, seeds in enumerate(head_joints):
        top, bottom = bounds[j:j + 2]
        start, end = max(0, top + 3), bottom - 2
        for seed in seeds:
            local_curve = trace(nx, seed, slice(start, end), 3.8, minimum_support=True)
            if local_curve is None:
                continue
            vertical_count += 1
            xa, xb = max(0, (seed - 13) * 4), min(w * 4, (seed + 14) * 4)
            t, b = max(0, (top - 5) * 4), min(h * 4, (bottom + 6) * 4)
            sample = np.s_[t:b, xa:xb]
            yc = y4[t:b]
            x_local = x[:, xa:xb]
            xc = np.interp(yc, np.arange(start, end), local_curve).astype(np.float32)
            distance = x_local - xc[:, np.newaxis]
            upper, lower = beds[j][xa:xb], beds[j + 1][xa:xb]
            # T-junctions merge into the bed joints without a cap or piled-up slopes.
            merge = (np.clip((yc[:, np.newaxis] - upper + .8) / 1.8, 0, 1) *
                     np.clip((lower - yc[:, np.newaxis] + .8) / 1.8, 0, 1))
            width = 1.37 + .12 * np.sin(.27 * yc[:, np.newaxis] + seed)
            depth = .87 * merge * np.exp(-.5 * (distance / width) ** 2)
            recess[sample] += (1 - recess[sample]) * depth
            np.maximum(guard[sample], merge * np.exp(-.5 * (distance / 2.7) ** 2), out=guard[sample])
    return recess, guard, vertical_count


def edit_chart(color, normal, base_color, stock, labels, coverage, entry):
    x0, y0, x1, y1 = entry['box']
    y, x = slice(y0 * 4, y1 * 4), slice(x0 * 4, x1 * 4)
    chart = (labels[y0:y1, x0:x1] == entry['id']).astype(np.uint8)
    safe = cv2.distanceTransform(chart, cv2.DIST_L2, 3) > 4.
    recess, guard, vertical_count = path_fields(
        stock[y0:y1, x0:x1], safe, entry['first_course'], entry['pitch'], entry['head_joints'],
    )
    actual_uv = coverage[y, x]
    margin = cv2.distanceTransform(actual_uv.astype(np.uint8), cv2.DIST_L2, 3)
    fade = np.clip(margin / 8, 0, 1)

    # Keep the original color beneath the groove and remove the recent pitting there.
    rgb = color[y, x, :3]
    original = rgb.astype(np.float32)
    near_joint = cv2.GaussianBlur(guard, (0, 0), 2.) * fade
    rgb[:] = np.rint(original + (base_color[y, x, :3] - original) *
                     (.93 * near_joint[:, :, np.newaxis])).astype(np.uint8)

    old_xy = normal[y, x][:, :, [3, 1]].astype(np.float32) - 128.
    drift = cv2.GaussianBlur(old_xy, (0, 0), 21.)
    gx = cv2.Sobel(recess, cv2.CV_32F, 1, 0, ksize=3, scale=.125)
    gy = cv2.Sobel(recess, cv2.CV_32F, 0, 1, ksize=3, scale=.125)
    slopes = np.stack((gx, gy), axis=-1)
    bevel = (old_xy + .99 * (drift - old_xy) * guard[:, :, np.newaxis] +
             515 * slopes)
    bevel *= np.minimum(1, 110 / np.maximum(np.linalg.norm(bevel, axis=2), 1))[:, :, None]
    live = (guard > .0001) & actual_uv
    result = old_xy + (bevel - old_xy) * fade[:, :, None]
    encoded = np.rint(np.clip(result + 128, 0, 255)).astype(np.uint8)
    patch = normal[y, x]
    patch[:, :, 3][live] = encoded[:, :, 0][live]
    patch[:, :, 1][live] = encoded[:, :, 1][live]
    patch[:, :, 2][live] = encoded[:, :, 1][live]
    return dict(chart=entry['id'], courses=len(entry['head_joints']), supported_head_joints=vertical_count,
                max_normal_delta=round(float(np.max(np.abs(result[live] - old_xy[live]))), 1))


def trace_atlas(recipe, output):
    """Paint curves inside a supplied high-resolution UV coverage mask."""
    plan = json.loads(recipe.read_text(encoding='utf-8'))
    if plan.get('version') != 1:
        raise ValueError('Expected a version 1 joint-trace recipe')
    root = recipe.parent
    color = np.array(image(root / plan['base_color']))
    normal = np.array(image(root / plan['base_normal']))
    clean = np.asarray(image(root / plan['low_grain_color']))
    stock = np.asarray(image(root / plan['stock_normal']))
    with image(root / plan['uv_coverage']) as mask:
        coverage = np.asarray(mask.convert('L')) > 0
    with image(root / plan['uv_labels']) as mask:
        labels = np.asarray(mask.convert('L'))
    if labels.shape != stock.shape[:2]:
        raise ValueError('UV component labels must match the stock normal')
    expected = (stock.shape[0] * 4, stock.shape[1] * 4)
    if color.shape[:2] != expected or clean.shape != color.shape or normal.shape != color.shape or coverage.shape != expected:
        raise ValueError('Color, packed normal, and coverage sizes must be 4x the stock normal')
    modified = np.zeros(expected, dtype=bool)
    result = []
    for entry in plan['charts']:
        x0, y0, x1, y1 = entry['box']
        patch = np.s_[y0 * 4:y1 * 4, x0 * 4:x1 * 4]
        if modified[patch].any():
            raise ValueError('Joint chart boxes overlap')
        modified[patch] = coverage[patch]
        result.append(edit_chart(color, normal, clean, stock, labels, coverage, entry))
    output.mkdir(parents=True, exist_ok=False)
    write_png(output / 'color.png', Image.fromarray(color))
    write_png(output / 'normal.png', Image.fromarray(normal))
    (output / 'trace-receipt.json').write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('recipe', type=Path)
    p.add_argument('output', type=Path)
    args = p.parse_args()
    trace_atlas(args.recipe, args.output)


if __name__ == '__main__':
    main()
