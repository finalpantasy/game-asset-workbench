"""Inspect and print JSFX effects using GAW's offline YSFX host."""

import argparse
import json
import os
from pathlib import Path, PureWindowsPath
import re
from subprocess import TimeoutExpired
import sys
from tempfile import TemporaryDirectory

from audio_mix import MAX_SECONDS, SAMPLE_RATES, ffmpeg, fields, file_digest, input_audio, normalize_session, numeric
from audio_mix import read_session, sample, scoped_stem, stage_stem, wav_layout
from audio_provenance import DIGEST, saved_source
from audio_review import run
from audio_session import load, session_digest, validate_known


HOST_NAME = "gaw-jsfx-host.exe" if os.name == "nt" else "gaw-jsfx-host"
HERE = Path(__file__).resolve().parent
SLIDER = re.compile(r"[1-9][0-9]{0,2}")
DESCRIPTION = re.compile(rb"^[ \t]*desc\s*:", re.MULTILINE)


def host_path(configured=None):
    if configured is not None:
        return Path(configured).resolve()
    packaged = HERE / HOST_NAME
    return packaged if packaged.is_file() else HERE.parent / "target" / "jsfx" / HOST_NAME


def effects_path(root, configured=None):
    return ((root / configured) if configured is not None else HERE / "vendor/jsfx").resolve()


def relative_file(root, value):
    if (not isinstance(value, str) or not value or len(value) > 480 or any(ord(c) < 32 for c in value)
        or Path(value).is_absolute() or PureWindowsPath(value).drive or value.startswith(("/", "\\"))):
        raise ValueError("Choose a relative path inside the JSFX effects folder")
    target = (root / value).resolve(strict=True)
    if not target.is_relative_to(root) or not target.is_file():
        raise ValueError("Choose a regular file inside the JSFX effects folder")
    return target


def effect_file(root, value):
    target = relative_file(root, value)
    if target.suffix.lower() not in ("", ".jsfx") or target.stat().st_size > 4 * 1024**2:
        raise ValueError("Choose a JSFX file up to 4 MiB")
    return target


def configuration(root, host, effects):
    program = host_path(host)
    folder = effects_path(root, effects)
    if not program.is_file():
        raise ValueError("Build or configure the GAW JSFX host first")
    if not folder.is_dir():
        raise ValueError("Choose a local JSFX effects folder")
    return program, folder


def list_effects(root, host=None, effects=None, query=""):
    _, folder = configuration(root, host, effects)
    if not isinstance(query, str) or len(query) > 256:
        raise ValueError("Use up to 256 characters to find an effect")
    query = query.casefold()
    names = []
    for directory, subdirs, files in os.walk(folder, followlinks=False):
        here = Path(directory)
        subdirs[:] = sorted(name for name in subdirs if not name.startswith(".")
                            and not (here / name).is_symlink() and not (here / name).is_junction())
        for name in sorted(files):
            file = here / name
            relative = file.relative_to(folder).as_posix()
            if file.suffix.lower() not in ("", ".jsfx") or query not in relative.casefold() or file.is_symlink():
                continue
            try:
                with file.open("rb") as stream:
                    if DESCRIPTION.search(stream.read(4096).removeprefix(b"\xef\xbb\xbf")):
                        names.append(relative)
            except OSError:
                continue
            if len(names) > 500:
                return {"effects": names[:500], "has_more": True}
    return {"effects": names, "has_more": False}


def recipe_data(value, rate):
    spec = fields(value, ("schema_version", "effect", "effect_sha256", "sliders", "mix", "tempo_bpm", "tail_samples"),
                  "JSFX recipe")
    if type(spec.get("schema_version")) is not int or spec["schema_version"] != 1:
        raise ValueError("Use a JSFX recipe with schema_version 1")
    sliders = spec.get("sliders", {})
    if not isinstance(sliders, dict) or len(sliders) > 256 or not all(
        isinstance(key, str) and SLIDER.fullmatch(key) and int(key) <= 256 for key in sliders
    ):
        raise ValueError("JSFX recipes use slider numbers 1–256")
    result = {"schema_version": 1, "effect": spec.get("effect"),
              "sliders": {key: numeric(setting, -sys.float_info.max, sys.float_info.max, f"Slider {key}")
                          for key, setting in sliders.items()},
              "mix": numeric(spec.get("mix", 1), 0, 1, "Effect mix"),
              "tempo_bpm": numeric(spec.get("tempo_bpm", 120), 20, 300, "Effect tempo"),
              "tail_samples": sample(spec.get("tail_samples", 0), rate * MAX_SECONDS, "Effect tail")}
    if "effect_sha256" in spec:
        digest = spec["effect_sha256"]
        if not isinstance(digest, str) or not DIGEST.fullmatch(digest):
            raise ValueError("Use the inspected effect's SHA-256")
        result["effect_sha256"] = digest
    return result


def write_json(path, value):
    path.write_text(json.dumps(value, indent=2, allow_nan=False) + "\n", encoding="utf-8")


def host_request(host, effects, effect, work, request):
    spec = {"effects_root": str(effects), "effect": str(effect), **request}
    file = work / "host-request.json"
    write_json(file, spec)
    result = json.loads(run(str(host), [file], work).stdout)
    dependencies = result.pop("dependencies")
    result["dependencies"] = [{"path": name, "sha256": file_digest(relative_file(effects, name))}
                              for name in dependencies]
    return result


def inspect_effect(effect, root, host=None, effects=None):
    program, folder = configuration(root, host, effects)
    source = effect_file(folder, effect)
    digest = file_digest(source)
    with TemporaryDirectory(prefix="gaw-jsfx-inspect-") as temp:
        details = host_request(program, folder, source, Path(temp), {"mode": "inspect"})
    if file_digest(source) != digest:
        raise ValueError("The JSFX changed during inspection")
    return {**details, "effect": source.relative_to(folder).as_posix(), "effect_sha256": digest}


def render_source(source, settings, rate, root, destination, scratch, host, effects, ffmpeg_name):
    program, folder = configuration(root, host, effects)
    recipe = recipe_data(settings, rate)
    effect = effect_file(folder, recipe["effect"])
    effect_digest = file_digest(effect)
    if recipe.get("effect_sha256", effect_digest) != effect_digest:
        raise ValueError("The JSFX changed. Inspect it again before rendering")
    before = file_digest(source)
    recipe["effect"] = effect.relative_to(folder).as_posix()
    recipe["effect_sha256"] = effect_digest
    args = argparse.Namespace(ffmpeg=ffmpeg_name)
    decoded, channels, frames = stage_stem(args, source, rate, scratch / "source.wav")
    output_frames = frames + recipe["tail_samples"]
    if output_frames > rate * MAX_SECONDS:
        raise ValueError("The effect tail exceeds the audio timeline")
    dry, wet = scratch / "input.f32", scratch / "output.f32"
    ffmpeg(args, ["-v", "error", "-n", *input_audio(decoded), "-map", "0:a:0", "-c:a", "pcm_f32le", "-f", "f32le", dry],
           scratch)
    report = host_request(program, folder, effect, scratch, {
        "mode": "render", "input": str(dry), "output": str(wet), "channels": channels, "sample_rate": rate,
        "frames": frames, **{key: recipe[key] for key in ("sliders", "mix", "tempo_bpm", "tail_samples")},
    })
    if (report["sample_rate"], report["channels"], report["sample_frames"]) != (rate, channels, output_frames):
        raise ValueError("YSFX returned an unexpected sample count or layout")
    if wet.stat().st_size != output_frames * channels * 4:
        raise ValueError("The processed PCM has the wrong length")
    ffmpeg(args, ["-v", "error", "-n", "-f", "f32le", "-ar", rate, "-ac", channels, "-i", wet,
                  "-map", "0:a:0", "-c:a", "pcm_f32le", "-fflags", "+bitexact", destination], scratch)
    if wav_layout(destination) != (rate, channels, output_frames):
        raise ValueError("The processed WAV has the wrong layout")
    if file_digest(source) != before or file_digest(effect) != effect_digest:
        raise ValueError("The source recording or JSFX changed during the render")
    report.update(effect=recipe["effect"], effect_sha256=effect_digest, mix=recipe["mix"],
                  tempo_bpm=recipe["tempo_bpm"], tail_samples=recipe["tail_samples"],
                  source=source.relative_to(root).as_posix(), source_sha256=before,
                  processed_sha256=file_digest(destination))
    return report, recipe


def output_folder(root, value):
    result = (root / value).resolve()
    if not result.is_relative_to(root) or result.exists() or not result.parent.is_dir():
        raise ValueError("Choose a new output folder inside the audio project")
    return result


def publish(ready, output, report, recipe):
    write_json(ready / "effect-report.json", report)
    write_json(ready / "effect-settings.json", recipe)
    if output.exists():
        raise ValueError("The effect output folder already exists")
    ready.rename(output)
    return report


def print_effect(source, settings, root, output, rate=48000, host=None, effects=None, ffmpeg_name="ffmpeg"):
    if type(rate) is not int or rate not in SAMPLE_RATES:
        raise ValueError("Use a 44100, 48000, or 96000 Hz output rate")
    source_path = (root / source).resolve()
    if not source_path.is_relative_to(root):
        raise ValueError("Choose a source inside the audio project")
    path = scoped_stem(source_path.relative_to(root).as_posix(), root)
    output = output_folder(root, output)
    with TemporaryDirectory(prefix="gaw-jsfx-print-", dir=output.parent) as temp:
        scratch = Path(temp)
        ready = scratch / "ready"
        ready.mkdir()
        report, recipe = render_source(path, settings, rate, root, ready / "processed.wav", scratch, host,
                                       effects, ffmpeg_name)
        report["audio"] = (output / "processed.wav").relative_to(root).as_posix()
        return publish(ready, output, report, recipe)


def apply_effect(session, track, settings, root, output, host=None, effects=None, ffmpeg_name="ffmpeg", expected=None):
    def process(source, rate, destination, scratch):
        return render_source(source, settings, rate, root, destination, scratch, host, effects, ffmpeg_name)

    return apply_revision(session, track, root, output, process, expected=expected)


def apply_revision(session, track, root, output, process, expected=None):
    path = (root / session).resolve(strict=True)
    before, sources = load(path, root)
    digest = session_digest(before)
    if expected is not None and digest != expected:
        raise ValueError("The saved session changed. Open it again before applying the effect")
    track = sample(track, len(sources) - 1, "Track index")
    output = output_folder(root, output)
    with TemporaryDirectory(prefix="gaw-effect-revision-", dir=output.parent) as temp:
        scratch = Path(temp)
        ready = scratch / "ready"
        (ready / "stems").mkdir(parents=True)
        wet = ready / "stems/processed.wav"
        report, recipe = process(sources[track], before["sample_rate"], wet, scratch)
        if load(path, root)[0] != before:
            raise ValueError("The saved session changed during the effect render")
        before["tracks"][track]["file"] = wet.relative_to(root).as_posix()
        edited, decoded = normalize_session(before, root)
        validate_known(edited, decoded)
        edited["tracks"][track]["file"] = (output / "stems/processed.wav").relative_to(root).as_posix()
        report.update(base_session=path.relative_to(root).as_posix(), base_session_sha256=digest, track=track,
                      session=(output / "mix-session.json").relative_to(root).as_posix(),
                      audio=edited["tracks"][track]["file"])
        record = saved_source(sources[track])
        if record and record["sha256"] == report["source_sha256"]:
            record.setdefault("library_sha256", record["sha256"])
            record.update(copy="stems/processed.wav", sha256=report["processed_sha256"], transform="printed")
            write_json(ready / "import-report.json", {"sources": [record]})
        write_json(ready / "mix-session.json", edited)
        return publish(ready, output, report, recipe)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    forms = parser.add_subparsers(dest="action", required=True)
    listing = forms.add_parser("list")
    inspect = forms.add_parser("inspect")
    render = forms.add_parser("render")
    apply = forms.add_parser("apply")
    for form in (listing, inspect, render, apply):
        form.add_argument("--project-root", type=Path, default=Path.cwd())
        form.add_argument("--jsfx-host", type=Path)
        form.add_argument("--jsfx-effects", type=Path)
    inspect.add_argument("--effect", required=True)
    listing.add_argument("--query", default="")
    for form in (render, apply):
        form.add_argument("--recipe", type=Path, required=True)
        form.add_argument("--out-dir", type=Path, required=True)
        form.add_argument("--ffmpeg", default="ffmpeg")
    render.add_argument("--source", required=True)
    render.add_argument("--sample-rate", type=int, choices=SAMPLE_RATES, default=48000)
    apply.add_argument("--session", type=Path, required=True)
    apply.add_argument("--track", type=int, required=True)
    args = parser.parse_args()
    try:
        root = args.project_root.resolve(strict=True)
        if args.action == "list":
            result = list_effects(root, args.jsfx_host, args.jsfx_effects, args.query)
        elif args.action == "inspect":
            result = inspect_effect(args.effect, root, args.jsfx_host, args.jsfx_effects)
        else:
            settings = read_session(root / args.recipe, root)
            options = {"host": args.jsfx_host, "effects": args.jsfx_effects, "ffmpeg_name": args.ffmpeg}
            if args.action == "render":
                result = print_effect(args.source, settings, root, args.out_dir, args.sample_rate, **options)
            else:
                result = apply_effect(args.session, args.track, settings, root, args.out_dir, **options)
        print(json.dumps(result, allow_nan=False))
    except (OSError, ValueError, KeyError, TypeError, TimeoutExpired, RecursionError) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
