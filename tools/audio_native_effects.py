"""Apply installed VST3 and CLAP effects to recorded stems."""

import argparse
import json
import os
from pathlib import Path, PurePosixPath
import subprocess
import sys
from tempfile import TemporaryDirectory

from audio_jsfx import apply_revision, write_json
from audio_mix import MAX_SECONDS, ffmpeg, fields, file_digest, input_audio, numeric
from audio_mix import read_session, sample, stage_stem, wav_layout
from audio_provenance import DIGEST, read_json

HERE = Path(__file__).resolve().parent
PROGRAM = "gaw-native-audio-host" + (".exe" if os.name == "nt" else "")
FORMATS = ("vst3", "clap")


def host_path(configured=None):
    if configured is not None:
        return Path(configured).resolve()
    packaged = HERE / PROGRAM
    return packaged if packaged.is_file() else HERE.parent / "target/native-audio-host/release" / PROGRAM


def effect_roots(vst3=None, clap=None):
    common = Path(os.getenv("CommonProgramFiles", "C:/Program Files/Common Files"))
    return {"vst3": Path(vst3 or os.getenv("GAW_VST3_DIR") or common / "VST3").resolve(),
            "clap": Path(clap or os.getenv("GAW_CLAP_DIR") or common / "CLAP").resolve()}


def available():
    return host_path().is_file()


def bundles(roots=None, query=""):
    if not isinstance(query, str) or len(query) > 256:
        raise ValueError("Use up to 256 characters to find an effect")
    roots = roots or effect_roots()
    query = query.casefold()
    rows = []
    for kind, root in roots.items():
        for directory, subdirs, files in os.walk(root, followlinks=False):
            base = Path(directory)
            matches = [name for name in subdirs if name.lower().endswith("." + kind)]
            subdirs[:] = sorted(name for name in subdirs if name not in matches and not name.startswith(".")
                                and not (base / name).is_symlink() and not (base / name).is_junction())
            for name in sorted([*matches, *files]):
                path = base / name
                if path.suffix.lower() != "." + kind or path.is_symlink() or path.is_junction():
                    continue
                relative = path.relative_to(root).as_posix()
                if query not in relative.casefold():
                    continue
                rows.append({"bundle": f"{kind}/{relative}", "name": path.stem, "format": kind})
                if len(rows) > 500:
                    return {"bundles": rows[:500], "has_more": True}
    return {"bundles": rows, "has_more": False}


def bundle_path(roots, identifier):
    if (not isinstance(identifier, str) or not identifier or len(identifier) > 480
        or any(ord(char) < 32 for char in identifier) or "\\" in identifier or ":" in identifier):
        raise ValueError("Choose an installed effect bundle")
    relative = PurePosixPath(identifier)
    if len(relative.parts) < 2:
        raise ValueError("Choose an installed effect bundle")
    kind, *parts = relative.parts
    if (relative.is_absolute() or relative.as_posix() != identifier or kind not in FORMATS
        or not parts or ".." in parts or relative.suffix.lower() != "." + kind):
        raise ValueError("Choose an installed effect bundle")
    parent = roots[kind]
    bundle = parent.joinpath(*parts).resolve(strict=True)
    if not bundle.is_relative_to(parent) or bundle.suffix.lower() != "." + kind:
        raise ValueError("Choose a bundle inside the configured plug-in folder")
    return bundle


def module_path(bundle):
    if bundle.is_file():
        return bundle
    if bundle.suffix.lower() != ".vst3":
        raise ValueError("Choose a Windows CLAP plug-in file")
    binary = (bundle / "Contents/x86_64-win" / bundle.name).resolve(strict=True)
    if not binary.is_file() or not binary.is_relative_to(bundle):
        raise ValueError("Choose a bundle with a Windows x64 plug-in binary")
    return binary


def effect_id(value):
    if not isinstance(value, str) or not value.partition(":")[2] or len(value) > 256 or any(ord(c) < 32 for c in value):
        raise ValueError("Choose an effect ID shown by the plug-in")
    return value


def request(host, bundle, work, mode, timeout=35, **arguments):
    if not host.is_file():
        raise ValueError("Build or install the GAW native audio effect host")
    source, receipt = work / "effect-request.json", work / "effect-response.json"
    write_json(source, {"mode": mode, "bundle": str(bundle), **arguments})
    flags = subprocess.BELOW_NORMAL_PRIORITY_CLASS | subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0
    with (work / "effect-host.log").open("w+b") as log:
        child = subprocess.run([host, source, receipt], cwd=work, stdout=subprocess.DEVNULL, stderr=log,
                               stdin=subprocess.DEVNULL, timeout=timeout, creationflags=flags)
        if child.returncode or not receipt.is_file():
            log.seek(max(0, log.seek(0, os.SEEK_END) - 800))
            detail = log.read().decode("utf-8", "replace").strip()
            raise ValueError(detail or f"The native effect host exited with code {child.returncode}")
    return read_json(receipt, limit=4 * 1024**2)


def inspect_bundle(identifier, selected=None, host=None, roots=None):
    bundle = bundle_path(roots or effect_roots(), identifier)
    module = module_path(bundle)
    digest = file_digest(module)
    with TemporaryDirectory(prefix="gaw-native-effect-") as directory:
        options = {"id": effect_id(selected)} if selected is not None else {}
        result = request(host_path(host), bundle, Path(directory), "inspect" if options else "list", **options)
    if file_digest(module) != digest:
        raise ValueError("The effect binary changed during inspection")
    return {"bundle": identifier, "plugin_sha256": digest, **result}


def recipe_data(settings, rate):
    value = fields(settings, ("schema_version", "bundle", "effect_id", "plugin_sha256", "parameters",
                              "mix", "tempo_bpm", "tail_samples"), "Native effect recipe")
    if type(value.get("schema_version")) is not int or value["schema_version"] != 1:
        raise ValueError("Use a native effect recipe with schema_version 1")
    parameters = value.get("parameters", {})
    if not isinstance(parameters, dict) or len(parameters) > 512:
        raise ValueError("Supply up to 512 effect parameters by ID")
    digest = value.get("plugin_sha256")
    if digest is not None and (not isinstance(digest, str) or not DIGEST.fullmatch(digest)):
        raise ValueError("Use the inspected plug-in's SHA-256")
    return {"schema_version": 1, "bundle": value["bundle"], "effect_id": effect_id(value["effect_id"]),
            "plugin_sha256": digest,
            "parameters": {key: numeric(number, -3.4028234e38, 3.4028234e38, f"Parameter {key}")
                           for key, number in parameters.items()},
            "mix": numeric(value.get("mix", 1), 0, 1, "Effect mix"),
            "tempo_bpm": numeric(value.get("tempo_bpm", 120), 20, 300, "Effect tempo"),
            "tail_samples": sample(value.get("tail_samples", 0), rate * MAX_SECONDS, "Effect tail")}


def render_source(source, settings, rate, root, destination, scratch, host, roots, ffmpeg_name):
    recipe = recipe_data(settings, rate)
    bundle = bundle_path(roots, recipe["bundle"])
    module = module_path(bundle)
    digest, source_digest = file_digest(module), file_digest(source)
    if recipe["plugin_sha256"] is not None and recipe["plugin_sha256"] != digest:
        raise ValueError("The effect binary changed. Inspect it again before rendering")
    recipe["plugin_sha256"] = digest
    args = argparse.Namespace(ffmpeg=ffmpeg_name)
    decoded, channels, frames = stage_stem(args, source, rate, scratch / "source.wav")
    output_frames = frames + recipe["tail_samples"]
    if output_frames > rate * MAX_SECONDS:
        raise ValueError("The effect tail exceeds the audio timeline")
    dry, wet = scratch / "input.f32", scratch / "output.f32"
    ffmpeg(args, ["-v", "error", "-n", *input_audio(decoded), "-map", "0:a:0", "-c:a", "pcm_f32le", "-f", "f32le", dry],
           scratch)
    audio = {"input": str(dry), "output": str(wet), "sample_rate": rate, "channels": channels, "frames": frames,
             **{key: recipe[key] for key in ("mix", "tempo_bpm", "tail_samples", "parameters")}}
    result = request(host, bundle, scratch, "render", timeout=300, id=recipe["effect_id"], audio=audio)
    if (result["sample_rate"], result["channels"], result["sample_frames"]) != (rate, channels, output_frames):
        raise ValueError("The native effect returned an unexpected sample count or layout")
    if wet.stat().st_size != output_frames * channels * 4:
        raise ValueError("The processed PCM has the wrong length")
    ffmpeg(args, ["-v", "error", "-n", "-f", "f32le", "-ar", rate, "-ac", channels, "-i", wet,
                  "-map", "0:a:0", "-c:a", "pcm_f32le", "-fflags", "+bitexact", destination], scratch)
    if wav_layout(destination) != (rate, channels, output_frames):
        raise ValueError("The processed WAV has the wrong layout")
    if file_digest(source) != source_digest or file_digest(module) != digest:
        raise ValueError("The source recording or effect binary changed during rendering")
    result.update(bundle=recipe["bundle"], plugin_sha256=digest, source=source.relative_to(root).as_posix(),
                  source_sha256=source_digest, processed_sha256=file_digest(destination))
    return result, recipe


def apply_effect(session, track, settings, root, output, host=None, roots=None, ffmpeg_name="ffmpeg", expected=None):
    program = host_path(host)
    installed = roots or effect_roots()

    def process(source, rate, destination, scratch):
        return render_source(source, settings, rate, root, destination, scratch, program, installed, ffmpeg_name)

    return apply_revision(session, track, root, output, process, expected=expected)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    forms = parser.add_subparsers(dest="action", required=True)
    listing = forms.add_parser("list")
    listing.add_argument("--query", default="")
    inspect = forms.add_parser("inspect")
    inspect.add_argument("--bundle", required=True)
    inspect.add_argument("--effect-id")
    apply = forms.add_parser("apply")
    for form in (listing, inspect, apply):
        form.add_argument("--native-host", type=Path)
        form.add_argument("--vst3-effects", type=Path)
        form.add_argument("--clap-effects", type=Path)
        form.add_argument("--project-root", type=Path, default=Path.cwd())
    apply.add_argument("--recipe", type=Path, required=True)
    apply.add_argument("--session", type=Path, required=True)
    apply.add_argument("--track", type=int, required=True)
    apply.add_argument("--out-dir", type=Path, required=True)
    apply.add_argument("--ffmpeg", default="ffmpeg")
    args = parser.parse_args()
    try:
        roots = effect_roots(args.vst3_effects, args.clap_effects)
        if args.action == "list":
            result = bundles(roots, args.query)
        elif args.action == "inspect":
            result = inspect_bundle(args.bundle, args.effect_id, args.native_host, roots)
        else:
            root = args.project_root.resolve(strict=True)
            settings = read_session(root / args.recipe, root)
            result = apply_effect(args.session, args.track, settings, root, args.out_dir, args.native_host, roots,
                                  args.ffmpeg)
        print(json.dumps(result, allow_nan=False))
    except (OSError, ValueError, TypeError, KeyError, subprocess.TimeoutExpired) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
