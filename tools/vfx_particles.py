"""Author seeded particle layers and export a browser preview and C# sampler."""

import argparse
from bisect import bisect_left
import json
import math
from pathlib import Path
import random
import re
import sys


from vfx_physics import appearance_at, floor_segments, position_at
from vfx_unity import mesh_export

ROOT = Path(__file__).resolve().parent
MAX_PARTICLES = 4096
MAX_EMITTERS = 12
MAX_RECIPE_BYTES = 256 * 1024
DEFAULTS = {
    "start": 0, "burst": 0, "rate": 0, "position": [0, 0, 0], "radius": 0,
    "velocity": [0, 0, 0], "speed": [0, 0], "gravity": [0, 0, 0],
    "drag": 0, "inherit_motion": 0, "style": "spark", "blend": "add", "trail": 0.037,
}


def scalar(value, low, high, name):
    if type(value) not in (int, float) or not low <= value <= high:
        raise ValueError(f"{name} must be a number from {low} to {high}")
    return value


def integer(value, low, high, name):
    if type(value) is not int:
        raise ValueError(f"{name} must be an integer")
    return scalar(value, low, high, name)


def values(obj, length, name):
    if not isinstance(obj, list) or len(obj) != length:
        raise ValueError(f"{name} must contain {length} values")
    return obj


def vector(obj, limit, name):
    return [scalar(value, -limit, limit, name) for value in values(obj, 3, name)]


def interval(obj, low, high, name):
    low_value, high_value = values(obj, 2, name)
    return [scalar(low_value, low, high, name), scalar(high_value, low_value, high, name)]


def vortex_preset():
    def emit_track(radius, height, phase, direction):
        return [[i / 24 * 1.65,
                 radius * math.cos(phase + direction * i * math.tau / 24),
                 height + i * .75 / 24,
                 radius * math.sin(phase + direction * i * math.tau / 24)]
                for i in range(25)]

    swell = {"size": [[0, .24], [.22, 1], [.62, .8], [1, .06]],
             "opacity": [[0, 0], [.17, .44], [.63, .27], [1, 0]]}
    bands = []
    for index, (radius, turn, color) in enumerate([
        (1.05, .68, ["#8bfff0", "#18a3f2"]),
        (.92, .83, ["#d0f7ff", "#2368f1"]),
        (.65, -.81, ["#edb2ff", "#9d3bff"]),
    ]):
        bands.append(dict(
            name=f"spiral-ribbon-{index + 1}", duration=1.65, rate=43, size=.036,
            track=emit_track(radius, .20 + index * .26, index * 2.1, 1 if turn > 0 else -1),
            radius=.12, velocity=[0, .43, 0], speed=[.03, .36], life=[.56, .98],
            drag=.85, style="ribbon", color=color, trail=.32,
            vortex={"center": [0, 0], "turns": turn, "decay": .46}, envelope=swell,
        ))
    core = dict(
        name="luminous-core", duration=1.85, rate=40, position=[0, .78, 0], radius=.32,
        velocity=[0, .38, 0], speed=[.06, .22], life=[.55, .9], style="glow", size=.24,
        color=["#aafaff", "#354cd1"],
        envelope={"size": [[0, .6], [.63, 1.15], [1, 1.4]],
                  "opacity": [[0, 0], [.22, .24], [.74, .14], [1, 0]]},
    )
    sparks = dict(
        name="escaping-embers", start=.31, duration=1.4, rate=37, position=[0, 1.03, 0],
        radius=.61, velocity=[0, .51, 0], speed=[.21, 1.08], life=[.4, .88], size=.024,
        color=["#fff4bf", "#ed91ff"], drag=.7, trail=.087,
        vortex={"center": [0, 0], "turns": .55, "decay": 1.1},
        envelope={"opacity": [[0, 0], [.14, .9], [.57, .8], [1, 0]]},
    )
    flash = dict(
        name="closing-flash", start=1.76, duration=0, burst=7, position=[0, 1.24, 0],
        radius=.17, velocity=[0, .16, 0], speed=[0, .25], life=[.36, .51],
        color=["#fff5e5", "#5e40ee"], size=.33, style="glow",
        envelope={"size": [[0, .23], [.15, 1], [1, 1.6]], "opacity": [[0, 0], [.13, .63], [1, 0]]},
    )
    pulse = dict(
        name="opening-wave", start=.12, duration=0, burst=1, position=[0, .16, 0],
        style="ring", size=1.2, life=[.9, .9], color=["#81f3ff", "#327af3"],
        envelope={"size": [[0, .08], [.44, .67], [1, 1.3]],
                  "opacity": [[0, 0], [.12, .55], [.44, .24], [1, 0]]},
    )
    close = {**pulse, "name": "closing-wave", "start": 1.78, "life": [.7, .7],
             "color": ["#ebafff", "#6962f6"]}
    return dict(schema_version=1, seed=8493, duration=2.8, emitters=[pulse, core, *bands, sparks, flash, close])


def preset(name):
    if name == "vortex":
        return vortex_preset()
    spark = dict(
        name="staff-sparks", start=0, duration=0.86, rate=84,
        track=[[0, -1.8, 0.1, 0], [0.30, -1, 1.35, 0], [0.53, 0.2, 1.1, 0],
               [0.86, 0.5, 0.2, 0]],
        radius=0.085, speed=[0.48, 2.3], velocity=[0, 0.5, 0], life=[0.24, 0.53],
        gravity=[0, -3.8, 0], drag=1.8, inherit_motion=0.7,
        color=["#d8faff", "#5c69ff"], size=0.025,
    )
    aura = dict(
        name="rising-aura", start=0, duration=1.65, rate=43, radius=0.6, style="glow",
        velocity=[0, 0.54, 0], speed=[0.08, 0.28], life=[0.55, 0.85],
        gravity=[0, 0.12, 0], drag=1.25, color=["#a1fff0", "#177ead"], size=0.072,
    )
    flash = dict(
        name="impact-glow", start=0.72, duration=0, burst=18, position=[1.6, 0.1, 0],
        radius=0.14, speed=[0.3, 1.1], life=[0.12, 0.23], style="glow",
        color=["#fff6ca", "#ff805e"], size=0.15,
    )
    impact = dict(
        name="impact-sparks", start=0.72, duration=0, burst=55, position=[1.6, 0.1, 0],
        velocity=[0, 1.2, 0], speed=[0.9, 3.0], life=[0.27, 0.63], drag=0.8,
        gravity=[0, -5.1, 0], color=["#fff1be", "#b16cff"], size=0.036,
    )
    layers, end = {
        "sparks": ([spark], 1.5), "aura": ([aura], 2.5),
        "burst": ([{**flash, "start": 0}, {**impact, "start": 0}], 0.8),
        "cast": ([spark, flash, impact], 1.5),
    }[name]
    return dict(schema_version=1, seed=4207, duration=end, emitters=layers)


def validate_emitter(raw, effect_duration):
    required = {"name", "duration", "life", "color", "size"}
    if not isinstance(raw, dict) or not required <= raw.keys() or raw.keys() - (
        required | DEFAULTS.keys() | {"track", "floor", "vortex", "envelope"}
    ):
        raise ValueError("Each emitter needs name, duration, life, color, and size. Check unknown fields.")
    layer = {**DEFAULTS, **raw}
    name = layer["name"]
    if not isinstance(name, str) or not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_-]{0,47}", name):
        raise ValueError("Emitter names must be 1–48 letters, digits, dashes, or underscores")
    start = scalar(layer["start"], 0, effect_duration, f"{name} start")
    duration = scalar(layer["duration"], 0, effect_duration - start + 1e-9, f"{name} duration")
    scalar(layer["rate"], 0, 1000, f"{name} rate")
    integer(layer["burst"], 0, MAX_PARTICLES, f"{name} burst")
    scalar(layer["drag"], 0, 30, f"{name} drag")
    scalar(layer["inherit_motion"], 0, 2, f"{name} inherit_motion")
    scalar(layer["radius"], 0, 100, f"{name} radius")
    scalar(layer["size"], 0.001, 20, f"{name} size")
    scalar(layer["trail"], 0, 0.5, f"{name} trail")
    vector(layer["position"], 1000, f"{name} position")
    vector(layer["velocity"], 1000, f"{name} velocity")
    vector(layer["gravity"], 1000, f"{name} gravity")
    interval(layer["speed"], 0, 1000, f"{name} speed")
    interval(layer["life"], 0.01, 8, f"{name} life")
    if layer["style"] not in ("spark", "glow", "ribbon", "ring") or layer["blend"] not in ("add", "alpha"):
        raise ValueError(f"{name} style must be spark, glow, ribbon, or ring and blend must be add or alpha")
    if "floor" in raw:
        floor = raw["floor"]
        if not isinstance(floor, dict) or floor.keys() != {"height", "restitution", "friction"}:
            raise ValueError(f"{name} floor needs height, restitution, and friction")
        scalar(floor["height"], -1000, 1000, f"{name} floor height")
        scalar(floor["restitution"], 0, 1, f"{name} floor restitution")
        scalar(floor["friction"], 0, 1, f"{name} floor friction")
    if "vortex" in layer:
        vortex = layer["vortex"]
        if not isinstance(vortex, dict) or vortex.keys() != {"center", "turns", "decay"}:
            raise ValueError(f"{name} vortex needs center, turns, and decay")
        for coordinate in values(vortex["center"], 2, f"{name} vortex center"):
            scalar(coordinate, -1000, 1000, f"{name} vortex coordinate")
        scalar(vortex["turns"], -12, 12, f"{name} vortex turns per second")
        scalar(vortex["decay"], 0, 20, f"{name} vortex decay")
    if "envelope" in layer:
        validate_envelope(layer["envelope"], name)
    colors = values(layer["color"], 2, f"{name} color")
    if any(not isinstance(color, str) or not re.fullmatch(r"#[a-fA-F0-9]{6}", color) for color in colors):
        raise ValueError(f"{name} colors must use #RRGGBB")
    if "track" in layer:
        track = layer["track"]
        if "position" in raw or not isinstance(track, list) or not 2 <= len(track) <= 120:
            raise ValueError(f"{name} needs 2–120 track keys, or a static position")
        prior = -1
        for key in track:
            seconds, *point = values(key, 4, f"{name} track key")
            scalar(seconds, 0, duration, f"{name} track time")
            if seconds - prior < 0.001:
                raise ValueError(f"{name} track times must increase by at least 0.001 seconds")
            vector(point, 1000, f"{name} track position")
            prior = seconds
        if track[0][0] != 0 or track[-1][0] != duration:
            raise ValueError(f"{name} track must start at zero and end at its emission duration")
    return layer


def validate_envelope(envelope, name):
    if not isinstance(envelope, dict) or not envelope or envelope.keys() - {"size", "opacity"}:
        raise ValueError(f"{name} envelope needs a size or opacity curve")
    for channel, points in envelope.items():
        label = f"{name} {channel} envelope"
        if not isinstance(points, list) or not 2 <= len(points) <= 16:
            raise ValueError(f"{label} needs 2–16 keys")
        previous = -1
        for point in points:
            age, strength = values(point, 2, label)
            scalar(age, 0, 1, f"{label} age")
            scalar(strength, 0, 4 if channel == "size" else 1, f"{label} value")
            if age <= previous:
                raise ValueError(f"{label} times must increase")
            previous = age
        if points[0][0] != 0 or points[-1][0] != 1:
            raise ValueError(f"{label} must cover normalized age 0 through 1")


def track_sample(layer, when):
    track = layer.get("track")
    if track is None:
        return layer["position"], [0, 0, 0]
    index = max(1, bisect_left(track, when, key=lambda key: key[0]))
    t0, *a = track[index - 1]
    t1, *b = track[index]
    velocity = [(end - start) / (t1 - t0) for start, end in zip(a, b)]
    return [start + speed * (when - t0) for start, speed in zip(a, velocity)], velocity


def direction(rng):
    height = rng.uniform(-1, 1)
    angle = rng.random() * math.tau
    radius = math.sqrt(max(0, 1 - height * height))
    return [radius * math.cos(angle), height, radius * math.sin(angle)]


def compile_effect(recipe):
    keys = {"schema_version", "seed", "duration", "emitters"}
    if not isinstance(recipe, dict) or recipe.keys() != keys or type(recipe["schema_version"]) is not int or recipe["schema_version"] != 1:
        raise ValueError("Use schema_version 1, seed, duration, and emitters")
    rng = random.Random(integer(recipe["seed"], 0, 2**32 - 1, "seed"))
    end = scalar(recipe["duration"], 0.01, 8, "effect duration")
    layers = recipe["emitters"]
    if not isinstance(layers, list) or not 1 <= len(layers) <= MAX_EMITTERS:
        raise ValueError(f"An effect needs 1–{MAX_EMITTERS} emitters")
    layers = [validate_emitter(layer, end) for layer in layers]
    if len({layer["name"] for layer in layers}) != len(layers):
        raise ValueError("Use a unique name for each emitter")
    particles = []
    for index, layer in enumerate(layers):
        rate = layer["rate"]
        count = math.ceil(layer["duration"] * rate)
        if len(particles) + count + layer["burst"] > MAX_PARTICLES:
            raise ValueError(f"Limit the effect to {MAX_PARTICLES} emitted particles")
        moments = [0] * layer["burst"] + [i / rate for i in range(count) if i / rate < layer["duration"]]
        for delta in moments:
            origin, motion = track_sample(layer, delta)
            radius = layer["radius"] * rng.random() ** (1 / 3)
            speed = rng.uniform(*layer["speed"])
            offset_direction = direction(rng)
            velocity_direction = direction(rng)
            life = rng.uniform(*layer["life"])
            birth = layer["start"] + delta
            if birth >= end:
                raise ValueError(f"{layer['name']} emits at or after the effect ends")
            life = min(life, end - birth)
            particle = {
                "layer": index, "birth": birth, "life": life, "size": layer["size"],
                "origin": [a + b * radius for a, b in zip(origin, offset_direction)],
                "velocity": [a + b * layer["inherit_motion"] + c * speed
                             for a, b, c in zip(layer["velocity"], motion, velocity_direction)],
                "gravity": layer["gravity"], "drag": layer["drag"],
            }
            if "floor" in layer:
                particle["flight"], particle["floor_contacts"] = floor_segments(particle, layer["floor"])
            particles.append(particle)
    if not particles:
        raise ValueError("Set an emission rate or a burst count")
    style_keys = ("name", "style", "blend", "color", "trail", "vortex", "envelope")
    style = [{key: layer[key] for key in style_keys if key in layer} for layer in layers]
    return dict(schema_version=1, duration=end, layers=style, particles=particles)


def review(effect, time, emitter):
    particles = effect["particles"]
    duration = effect["duration"]
    changes = sorted((stamp, delta) for particle in particles for stamp, delta in (
        (particle["birth"], 1), (particle["birth"] + particle["life"], -1)
    ))
    count = peak = 0
    for _, delta in changes:
        count += delta
        peak = max(peak, count)
    low, high = [math.inf] * 3, [-math.inf] * 3
    for particle in particles:
        life = particle["life"]
        ages = [life * portion for portion in (0, 0.25, 0.5, 0.75, 1)]
        ages.extend(segment["age"] for segment in particle.get("flight", ()))
        layer = effect["layers"][particle["layer"]]
        if layer.get("vortex"):
            ages.extend(life * i / 24 for i in range(1, 24))
        for age in ages:
            size, _ = appearance_at(particle, age, layer)
            for axis, coord in enumerate(position_at(particle, age, layer.get("vortex"))):
                low[axis] = min(low[axis], coord - size)
                high[axis] = max(high[axis], coord + size)
    report = {"duration": duration, "particle_count": len(particles), "peak_active": peak,
              "sampled_bounds": [low, high],
              "floor_contacts": sum(p.get("floor_contacts", 0) for p in particles)}
    if emitter is not None and time is None:
        raise ValueError("Set a sample time when selecting an emitter")
    if time is not None:
        scalar(time, 0, duration, "sample time")
        names = [layer["name"] for layer in effect["layers"]]
        if emitter is not None and emitter not in names:
            raise ValueError(f"Select an emitter from: {', '.join(names)}")
        active = [(i, p, time - p["birth"]) for i, p in enumerate(particles) if
                  p["birth"] <= time < p["birth"] + p["life"]]
        selected = [(i, p, age) for i, p, age in active if emitter in (None, names[p["layer"]])]
        report["sample"] = {
            "time": time, "emitter": emitter, "active_count": len(active), "sampled_layer_count": len(selected),
            "particles": [sample_report(i, p, age, effect["layers"][p["layer"]])
                          for i, p, age in selected[:32]],
        }
    return report


def sample_report(index, particle, age, layer):
    size, opacity = appearance_at(particle, age, layer)
    return {"index": index, "emitter": layer["name"],
            "position": position_at(particle, age, layer.get("vortex")), "size": size, "opacity": opacity}


def runtime_source(effect, namespace="GawVfx"):
    rows = []
    for p in effect["particles"]:
        data = [p["layer"], p["birth"], p["life"], p["size"], p["drag"],
                *p["origin"], *p["velocity"], *p["gravity"]]
        for segment in p.get("flight", ()):
            data.extend([segment["age"], *segment["origin"], *segment["velocity"], segment["gravity_y"]])
        rows.append('        "' + ",".join(map(str, data)) + '",')
    template = (ROOT / "vfx_particles.cs").read_text(encoding="utf-8")
    output = template.replace("namespace GawVfx", "namespace " + namespace, 1)
    output = output.replace("/* PARTICLE_ROWS */", "\n".join(rows))

    def packed(numbers):
        return '        "' + ",".join(map(str, numbers)) + '",'

    layer_rows = {"VORTEX": [], "SIZE": [], "OPACITY": [], "LAYER_INFO": []}
    for layer in effect["layers"]:
        vortex = layer.get("vortex")
        layer_rows["VORTEX"].append(packed([*vortex["center"], vortex["turns"], vortex["decay"]] if vortex else []))
        name = json.dumps(layer["name"])
        shape = layer["style"].capitalize()
        blend = "true" if layer["blend"] == "add" else "false"
        birth, fade = ["0x" + color[1:] for color in layer["color"]]
        layer_rows["LAYER_INFO"].append(
            f"            new LayerInfo({name}, Shape.{shape}, {blend}, {birth}, {fade}, {layer['trail']}),"
        )
        for channel in ("size", "opacity"):
            points = layer.get("envelope", {}).get(channel, [])
            layer_rows[channel.upper()].append(packed([value for pair in points for value in pair]))
    for channel, entries in layer_rows.items():
        output = output.replace(f"/* {channel}_ROWS */", "\n".join(entries))
    return output


def runtime_namespace(csharp_id):
    if csharp_id is not None and not re.fullmatch(r"[A-Za-z0-9_]{1,48}", csharp_id):
        raise ValueError("C# ID must be 1–48 letters, digits, or underscores")
    return "GawVfx" if csharp_id is None else "GawVfx.Effect_" + csharp_id


def write_bundle(recipe, output, time, emitter, preview, unity_mesh=False, csharp_id=None):
    namespace = runtime_namespace(csharp_id)
    effect = compile_effect(recipe)
    report = review(effect, time, emitter)
    report["preview"] = preview
    if csharp_id is not None:
        report["csharp_namespace"] = namespace
    data = json.dumps({**effect, "bounds": report["sampled_bounds"], "recipe": recipe, "preview": preview,
                       "limits": {"emitters": MAX_EMITTERS, "particles": MAX_PARTICLES}}, allow_nan=False)
    html = (ROOT / "vfx_preview.html").read_text(encoding="utf-8")
    html = html.replace("/* WORKSHOP_RENDERER */", (ROOT / "vfx_render.js").read_text(encoding="utf-8"))
    html = html.replace("/* WORKSHOP_GPU */", (ROOT / "vfx_gpu.js").read_text(encoding="utf-8"))
    html = html.replace("/* WORKSHOP_BIRTHS */", (ROOT / "vfx_births.js").read_text(encoding="utf-8"))
    html = html.replace("/* WORKSHOP_AUTHORING */", (ROOT / "vfx_authoring.js").read_text(encoding="utf-8"))
    html = html.replace("<!-- EFFECT_DATA -->", data.replace("<", "\\u003c"))
    files = {
        "effect.json": json.dumps(recipe, indent=2, allow_nan=False),
        "particles.json": json.dumps(effect, indent=2, allow_nan=False),
        "GawParticles.cs": runtime_source(effect, namespace),
        "preview.html": html,
    }
    if unity_mesh:
        unity_files, report["unity_mesh"] = mesh_export(ROOT, len(effect["layers"]), namespace)
        files.update(unity_files)
    files["vfx-report.json"] = json.dumps(report, indent=2, allow_nan=False)
    output.mkdir()
    for name, content in files.items():
        path = output / name
        if isinstance(content, bytes):
            with path.open("xb") as stream:
                stream.write(content)
        else:
            with path.open("x", encoding="utf-8", newline="\n") as stream:
                stream.write(content + "\n")


def read_recipe(path):
    with path.open("rb") as stream:
        data = stream.read(MAX_RECIPE_BYTES + 1)
    if len(data) > MAX_RECIPE_BYTES:
        raise ValueError("Effect recipe must be at most 256 KiB")
    return json.loads(data)


def read_stage(path):
    with path.open("rb") as stream:
        data = stream.read(4097)
    if len(data) > 4096:
        raise ValueError("Preview stage must be at most 4 KiB")
    stage = json.loads(data)
    if not isinstance(stage, dict) or stage.keys() != {"view", "zoom", "floor", "softness", "target"}:
        raise ValueError("Preview stage needs view, zoom, floor, softness, and target")
    if stage["view"] not in ("xy", "zy", "xz", "3q"):
        raise ValueError("Preview stage view must be xy, zy, xz, or 3q")
    zoom = scalar(stage["zoom"], 1, 3, "preview stage zoom")
    if zoom not in (1, 1.5, 2, 3):
        raise ValueError("Preview stage zoom must be 1, 1.5, 2, or 3")
    scalar(stage["floor"], -1000, 1000, "preview stage floor")
    scalar(stage["softness"], 0.001, 4, "preview stage softness")
    target = stage["target"]
    if target is not None:
        if not isinstance(target, dict) or target.keys() != {"x", "z", "height", "radius"}:
            raise ValueError("Preview target needs x, z, height, and radius")
        scalar(target["x"], -1000, 1000, "preview target x")
        scalar(target["z"], -1000, 1000, "preview target z")
        scalar(target["height"], 0.05, 20, "preview target height")
        scalar(target["radius"], 0.01, 10, "preview target radius")
    return stage


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--preset", choices=["sparks", "aura", "burst", "cast", "vortex"])
    source.add_argument("--recipe", type=Path)
    parser.add_argument("--out-dir", type=Path, required=True)
    parser.add_argument("--time", type=float, help="Report particle positions at a time in seconds")
    parser.add_argument("--emitter", help="Limit position samples to a named emitter")
    parser.add_argument("--preview-renderer", choices=["canvas", "webgpu"])
    parser.add_argument("--preview-bloom", type=float, default=0.7, help="Initial WebGPU bloom strength from 0 to 2")
    parser.add_argument("--preview-stage", type=Path, help="Load the WebGPU battle stage and camera from JSON")
    parser.add_argument("--unity-mesh", action="store_true", help="Export a legacy Unity mesh adapter and shape textures")
    parser.add_argument("--csharp-id", help="Give this effect a separate C# namespace within GawVfx")
    args = parser.parse_args()
    try:
        recipe = read_recipe(args.recipe) if args.recipe else preset(args.preset)
        bloom = scalar(args.preview_bloom, 0, 2, "preview bloom")
        renderer = args.preview_renderer or ("webgpu" if args.preview_stage else "canvas")
        preview = {"renderer": renderer, "bloom": bloom}
        if args.preview_stage:
            preview["stage"] = read_stage(args.preview_stage)
        write_bundle(recipe, args.out_dir, args.time, args.emitter, preview,
                     unity_mesh=args.unity_mesh, csharp_id=args.csharp_id)
    except (OSError, ValueError, RecursionError) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
