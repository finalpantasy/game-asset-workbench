"""Draw plan and elevation views of a sampled asset path. CSV coordinates are meters, Y up."""
import argparse
import csv
import math
from pathlib import Path


def read_points(source):
    with source.open(encoding="utf-8-sig", newline="") as stream:
        reader = csv.DictReader(stream)
        if not {"x", "y", "z"}.issubset(reader.fieldnames or ()):
            raise ValueError("CSV needs x,y,z columns in meters")
        points = []
        for row in reader:
            point = tuple(float(row[key]) for key in ("x", "y", "z"))
            if not all(map(math.isfinite, point)):
                raise ValueError(f"nonfinite coordinate at row {reader.line_num}")
            points.append(point)
    if len(points) < 2:
        raise ValueError("at least two samples are required")
    return points


def profile(points):
    distances = [0.0]
    for a, b in zip(points, points[1:]):
        length = math.dist(a, b)
        end = distances[-1] + length
        if not math.isfinite(end) or end <= distances[-1]:
            raise ValueError("duplicate point or unrepresentable distance")
        distances.append(end)
    return distances


def panel(pairs, top, label):
    xs, ys = zip(*pairs)
    dx, dy = max(xs) - min(xs), max(ys) - min(ys)
    scale = min(660 / dx if dx else math.inf, 160 / dy if dy else math.inf)
    if math.isinf(scale):
        scale = 1
    coords = " ".join(
        f"{360 + ((x-min(xs))-dx/2)*scale:.2f},{top+100 - ((y-min(ys))-dy/2)*scale:.2f}"
        for x, y in pairs
    )
    return (f'<text x="20" y="{top+15}">{label}</text>'
            f'<polyline fill="none" stroke="#30806a" stroke-width="2" points="{coords}"/>')


def write_profile(source, output):
    points = read_points(source)
    distances = profile(points)
    total_ft = distances[-1] / 0.3048
    rise_ft = (max(p[1] for p in points) - min(p[1] for p in points)) / 0.3048
    views = panel([(x, -z) for x, _, z in points], 28, "Plan view")
    views += panel(list(zip(distances, (p[1] for p in points))), 230, "Elevation along traveled distance")
    with output.open("x", encoding="utf-8") as stream:
        stream.write(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 720 440">'
                     f'<rect width="720" height="440" fill="#f9f8f3"/>'
                     f'<text x="20" y="20">Length {total_ft:.1f} ft | Height range {rise_ft:.1f} ft</text>'
                     f'{views}</svg>\n')


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path, help="new SVG file")
    args = parser.parse_args()
    try:
        write_profile(args.source, args.output)
    except (KeyError, TypeError, ValueError, OSError) as error:
        parser.exit(1, f"{error}\n")
