"""Exchange editable audio with REAPER using the local ProjectConverter runtime."""

import argparse
import json
import os
from pathlib import Path, PureWindowsPath
import re
import shutil
from subprocess import TimeoutExpired
import sys
from tempfile import TemporaryDirectory
from xml.etree import ElementTree as ET
from zipfile import BadZipFile, ZipFile

import audio_dawproject
from audio_mix import MAX_PCM_BYTES, SAMPLE_RATES, file_digest
from audio_review import AUDIO_EXTENSIONS, run


TOOLS = Path(__file__).resolve().parent
DEFAULT_LIB = TOOLS.parent / "target/projectconverter"
TOKEN = re.compile(r"""[^\s"']+|"([^"]*)"|'([^']*)'""", re.ASCII)
MAX_PROJECT_BYTES = 8 * 1024**2


def configuration(lib=None, java=None):
    lib = Path(lib or os.environ.get("GAW_PROJECTCONVERTER_LIB") or DEFAULT_LIB).resolve()
    java = java or os.environ.get("GAW_PROJECTCONVERTER_JAVA")
    receipt = lib / "gaw-projectconverter.json"
    if java is None and receipt.is_file():
        java = json.loads(receipt.read_text(encoding="utf-8"))["java"]
    if not (lib / "GawProjectConverter.class").is_file() or not (lib / "projectconverter-1.2.14.jar").is_file():
        raise ValueError("Build ProjectConverter with tools/build_projectconverter.py or set --projectconverter-lib")
    binary = shutil.which(str(java or "java"))
    if binary is None:
        raise ValueError("Set --projectconverter-java to the local Java 25 executable")
    return lib, binary


def available(lib=None, java=None):
    try:
        configuration(lib, java)
    except (OSError, ValueError, KeyError, TypeError):
        return False
    return True


def converter(direction, source, destination, lib, java):
    runtime, executable = configuration(lib, java)
    classpath = os.pathsep.join((str(runtime), str(runtime / "*")))
    result = run(executable, ["-Xmx768m", "-Djava.awt.headless=true", "-Dfile.encoding=UTF-8",
                             "-cp", classpath, "GawProjectConverter", direction, source, destination], destination)
    return result.stdout.splitlines()[:20]


def media_path(raw, project, root):
    if not raw or raw.startswith(("//", "\\")) or any(ord(char) < 32 for char in raw):
        raise ValueError("REAPER media must be on a local path inside the audio project")
    path = Path(raw)
    windows = PureWindowsPath(raw)
    if (windows.drive and not windows.is_absolute()) or ":" in windows.name:
        raise ValueError("REAPER media must be on a local path inside the audio project")
    resolved = (project.parent / path).resolve()
    if not resolved.is_relative_to(root):
        raise ValueError("A REAPER media file resolves outside the audio project")
    if resolved.suffix.lower() not in AUDIO_EXTENSIONS or not resolved.is_file():
        raise ValueError(f"Missing or unsupported REAPER audio media: {resolved.name}")
    return resolved


def read_rpp(path):
    with path.open("rb") as stream:
        data = stream.read(MAX_PROJECT_BYTES + 1)
    if len(data) > MAX_PROJECT_BYTES or b"\0" in data:
        raise ValueError("REAPER project must be UTF-8 text of at most 8 MiB")
    text = data.decode("utf-8-sig")
    if not text.startswith("<REAPER_PROJECT "):
        raise ValueError("Choose a REAPER project (.rpp)")
    return text.splitlines()


def stage_rpp(project, root, output):
    """Rewrite ProjectConverter's FILE tokens to private, uniquely named copies."""
    media, lines, notices = {}, [], set()
    depth, count, rate = 0, 0, None
    for untrimmed in read_rpp(project):
        line = untrimmed.strip()
        if line == ">":
            depth -= 1
        chunk = line.startswith("<")
        if chunk:
            depth += 1
        if not 0 <= depth <= 64:
            raise ValueError("The REAPER project has an invalid chunk hierarchy")
        tokens = TOKEN.finditer(line[1:] if chunk else line)
        node = next(tokens, None)
        tag = None if node is None else node.group().strip("\"'")
        if tag == "FILE":
            value = next(tokens, None)
            if not value or chunk:
                raise ValueError("The REAPER project contains an invalid FILE record")
            raw = value.group(1) if value.group(1) is not None else value.group(2)
            source = media_path(raw if raw is not None else value.group(), project, root)
            if source not in media:
                size = source.stat().st_size
                count += size
                if count > MAX_PCM_BYTES or len(media) >= 256:
                    raise ValueError("REAPER audio exceeds the interchange budget")
                target = output.parent / f"audio-{len(media) + 1:03d}{source.suffix.lower()}"
                shutil.copyfile(source, target)
                if target.stat().st_size != size:
                    raise ValueError("A REAPER source changed while it was copied")
                media[source] = target.name
            line = f'FILE "{media[source]}"'
        elif depth == 1 and tag == "SAMPLERATE":
            value = next(tokens, None)
            if value and value.group().isdecimal() and len(value.group()) <= 6:
                rate = int(value.group())
        elif tag == "PLAYRATE":
            value = next(tokens, None)
            if value and float(value.group()) != 1:
                raise ValueError("Print REAPER items with non-unit playback rate before importing")
        elif tag == "TAKE":
            raise ValueError("Print the active REAPER take before importing a multi-take item")
        elif tag in {"FXCHAIN", "TAKEFX", "MASTERFXLIST"}:
            notices.add("Print REAPER effects before import to include their sound.")
        elif tag == "SOURCE":
            value = next(tokens, None)
            if value and value.group() not in {"WAVE", "FLAC"}:
                raise ValueError("Print REAPER sources to WAV or FLAC before importing")
        lines.append(line)
    if depth != 0 or not media:
        raise ValueError("A REAPER import needs a complete project with local audio items")
    output.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    return rate, sorted(notices)


def export_session(session, root, output, ffmpeg, lib=None, java=None):
    source = audio_dawproject.project_path(root, session)
    destination = audio_dawproject.project_path(root, output, new=True)
    configuration(lib, java)
    with TemporaryDirectory(prefix="gaw-reaper-", dir=destination.parent) as folder:
        work = Path(folder)
        bundle, report = audio_dawproject.stage_export(source, root, work, ffmpeg)
        reference = bundle.rename(work / "session.dawproject")
        warnings = converter("to-reaper", reference, work, lib, java)
        ready = work / "session"
        project = ready / "session.rpp"
        if not project.is_file():
            raise ValueError("ProjectConverter did not create a REAPER project. " + " ".join(warnings))
        lines = read_rpp(project)
        lines.insert(1, f"  SAMPLERATE {report['sample_rate']} 1 0")
        project.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
        files = sorted(ready.iterdir())
        if not any(path.is_file() and path.suffix.lower() == ".wav" for path in files):
            raise ValueError("ProjectConverter did not copy the REAPER audio files")
        archive = ready / "reaper-project.zip"
        with ZipFile(archive, "x") as package:
            for path in files:
                package.write(path, path.name)
        reference.rename(ready / "reference.dawproject")
        prefix = destination.relative_to(root).as_posix()
        result = {**report, "project": f"{prefix}/{project.name}", "archive": f"{prefix}/{archive.name}",
                  "reference": f"{prefix}/reference.dawproject", "sha256": file_digest(archive),
                  "converter": "ProjectConverter 1.2.14", "notices": warnings}
        (ready / "reaper-export.json").write_text(json.dumps(result, indent=2, allow_nan=False) + "\n", encoding="utf-8")
        ready.rename(destination)
    return result


def import_session(project, root, output, ffmpeg, rate=None, reference=None, lib=None, java=None):
    source = audio_dawproject.project_path(root, project, suffix=".rpp")
    destination = audio_dawproject.project_path(root, output, new=True)
    if source.stat().st_size > MAX_PROJECT_BYTES:
        raise ValueError("REAPER project must be UTF-8 text of at most 8 MiB")
    digest = file_digest(source)
    with TemporaryDirectory(prefix="gaw-reaper-", dir=destination.parent) as folder:
        work = Path(folder)
        sample_rate, notes = stage_rpp(source, root, work / "converted.rpp")
        warnings = converter("from-reaper", work / "converted.rpp", work, lib, java)
        archive = work / "converted.dawproject"
        if not archive.is_file():
            raise ValueError("ProjectConverter did not create a DAWproject archive. " + " ".join(warnings))
        if file_digest(source) != digest:
            raise ValueError("The REAPER project changed during import")
        origin = {"path": source.relative_to(root).as_posix(), "sha256": digest, "converter": "ProjectConverter 1.2.14"}
        target_rate = rate or (sample_rate if sample_rate in SAMPLE_RATES else None)
        return audio_dawproject.import_project(archive, root, destination, ffmpeg, target_rate, reference,
                                               source_reaper=origin, notices=notes + warnings)


def options(parser):
    parser.add_argument("--projectconverter-lib", type=Path, help="Trusted local ProjectConverter runtime")
    parser.add_argument("--projectconverter-java", help="Trusted Java 25 executable")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    exporter = commands.add_parser("export")
    exporter.add_argument("--session", type=Path, required=True)
    importer = commands.add_parser("import")
    importer.add_argument("--project", type=Path, required=True)
    importer.add_argument("--reference", type=Path)
    importer.add_argument("--sample-rate", type=int, choices=SAMPLE_RATES)
    for command in (exporter, importer):
        command.add_argument("--out-dir", type=Path, required=True)
        command.add_argument("--project-root", type=Path, default=Path.cwd())
        command.add_argument("--ffmpeg", default="ffmpeg")
        options(command)
    args = parser.parse_args()
    try:
        root = args.project_root.resolve(strict=True)
        settings = {"lib": args.projectconverter_lib, "java": args.projectconverter_java}
        if args.command == "export":
            report = export_session(args.session, root, args.out_dir, args.ffmpeg, **settings)
        else:
            report = import_session(args.project, root, args.out_dir, args.ffmpeg, args.sample_rate, args.reference,
                                    **settings)
        print(json.dumps(report, allow_nan=False))
    except (OSError, ValueError, TypeError, KeyError, RecursionError, OverflowError, BadZipFile, ET.ParseError,
            TimeoutExpired) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
