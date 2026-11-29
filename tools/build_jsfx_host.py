"""Build the standalone GAW JSFX renderer from pinned YSFX sources."""

import argparse
import hashlib
import io
import os
from pathlib import Path, PurePosixPath
import shutil
import stat
import subprocess
import sys
from tempfile import TemporaryDirectory
from urllib.request import urlopen
from zipfile import ZipFile


SOURCE = Path(__file__).resolve().parent / "jsfx_host"
YSFX = ("JoepVanlier/ysfx", "5c3452fee62583aa3d1b7e877d0c758c4024af89",
        "8b81daabff730fcd0f2b83b2bcffa98b7d07f5de414b427534d1d2a54f8a9a04")
DR_LIBS = ("mackron/dr_libs", "f13cbcfd06afe7287f99b1bb5982cefdf3d6a974",
           "f7125add822cb9381ecaf30d774be6ec9fddb148d3725a704fe30879e3b5b8a4")
ARCHIVE_LIMIT = 25 * 1024**2


def unpack(pin, destination):
    repository, commit, checksum = pin
    with urlopen(f"https://codeload.github.com/{repository}/zip/{commit}", timeout=30) as response:
        data = response.read(ARCHIVE_LIMIT + 1)
    if len(data) > ARCHIVE_LIMIT or hashlib.sha256(data).hexdigest() != checksum:
        raise ValueError(f"Source archive checksum did not match {repository} at {commit}")
    with ZipFile(io.BytesIO(data)) as archive:
        for member in archive.infolist():
            prefix, _, name = member.filename.partition("/")
            if not prefix or not name:
                continue
            relative = PurePosixPath(name)
            if (relative.is_absolute() or ".." in relative.parts or "\\" in name or ":" in name
                or stat.S_ISLNK(member.external_attr >> 16)):
                raise ValueError("Unexpected entry in the pinned source archive")
            output = destination.joinpath(*relative.parts)
            if member.is_dir():
                output.mkdir(parents=True, exist_ok=True)
            else:
                output.parent.mkdir(parents=True, exist_ok=True)
                with output.open("xb") as stream, archive.open(member) as incoming:
                    shutil.copyfileobj(incoming, stream, length=1024**2)


def confine_ysfx(source):
    """Apply GAW's read-only effects-root checks to this pinned YSFX source tree."""
    sources = source / "sources"
    shutil.copyfile(SOURCE / "scope.hpp", sources / "gaw_jsfx_scope.hpp")
    utils = sources / "ysfx_utils.cpp"
    text = utils.read_text(encoding="utf-8")
    changes = [
        ("FILE *fopen_utf8(const char *path, const char *mode)\n{",
         'FILE *fopen_utf8(const char *path, const char *mode)\n{\n'
         '    if ((strcmp(mode, "r") && strcmp(mode, "rb")) || !gaw_jsfx::observe_file(path))\n        return nullptr;', 1),
        ("bool exists(const char *path)\n{",
         "bool exists(const char *path)\n{\n    if (!gaw_jsfx::inside(path))\n        return false;", 2),
        ("string_list list_directory(const char *path)\n{",
         "string_list list_directory(const char *path)\n{\n    if (!gaw_jsfx::inside(path))\n        return {};", 2),
    ]
    for before, after, count in changes:
        if text.count(before) != count:
            raise ValueError("The pinned YSFX file-access code did not match its expected form")
        text = text.replace(before, after)
    utils.write_text('#include "gaw_jsfx_scope.hpp"\n' + text, encoding="utf-8")
    file_sources = sources / "ysfx.cpp"
    text = file_sources.read_text(encoding="utf-8")
    before = "if (ysfx::exists(filepath.c_str())) {\n            result.assign(filepath);"
    if text.count(before) != 1:
        raise ValueError("The pinned YSFX data-file resolver did not match its expected form")
    after = "if (gaw_jsfx::observe_file(filepath.c_str())) {\n            result.assign(filepath);"
    file_sources.write_text('#include "gaw_jsfx_scope.hpp"\n' + text.replace(before, after), encoding="utf-8")


def build(args):
    output = args.out_dir.resolve()
    if output.exists():
        raise ValueError("Choose a new JSFX host output folder")
    cmake = shutil.which(args.cmake)
    if not cmake:
        raise ValueError("CMake is needed to build the JSFX host")
    output.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix="gaw-jsfx-build-", dir=output.parent) as scratch:
        root = Path(scratch)
        source, tree, ready = root / "ysfx", root / "build", root / "ready"
        unpack(YSFX, source)
        unpack(DR_LIBS, source / "thirdparty/dr_libs")
        confine_ysfx(source)
        generator = ["-G", args.generator] if args.generator else []
        options = {"creationflags": subprocess.BELOW_NORMAL_PRIORITY_CLASS} if os.name == "nt" else {}
        subprocess.run([cmake, "-S", source, "-B", tree, *generator,
                        *["-D" + definition for definition in args.define],
                        "-DCMAKE_BUILD_TYPE=Release", "-DYSFX_PORTABLE=ON", "-DYSFX_PLUGIN=OFF", "-DYSFX_GFX=OFF",
                        "-DYSFX_TESTS=OFF", "-DYSFX_TOOLS=OFF", "-DYSFX_STATIC_CRT=ON",
                        "-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded",
                        f"-DCMAKE_PROJECT_INCLUDE={SOURCE.joinpath('host.cmake').as_posix()}"],
                       check=True, timeout=90, **options)
        subprocess.run([cmake, "--build", tree, "--config", "Release", "--parallel", "2"],
                       check=True, timeout=420, **options)
        binary = "gaw-jsfx-host.exe" if os.name == "nt" else "gaw-jsfx-host"
        program = next((folder / binary for folder in (tree / "Release", tree) if (folder / binary).is_file()), None)
        if program is None:
            raise ValueError("The build returned no JSFX host binary")
        ready.mkdir()
        shutil.copy2(program, ready / binary)
        licenses = ready / "licenses"
        licenses.mkdir()
        for path, name in (
            ("LICENSE", "ysfx.txt"), ("thirdparty/WDL/LICENSE.txt", "cockos-wdl.txt"),
            ("sources/eel2-gas/LICENSE.txt", "eel2-gas.txt"), ("thirdparty/dr_libs/LICENSE", "dr-libs.txt"),
        ):
            shutil.copyfile(source / path, licenses / name)
        shutil.copyfile(SOURCE / "json-LICENSE.txt", licenses / "nlohmann-json.txt")
        shutil.copyfile(SOURCE / "NOTICE.txt", licenses / "gaw-jsfx.txt")
        if output.exists():
            raise ValueError("The JSFX host output folder already exists")
        ready.rename(output)
    print(output / binary)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out-dir", type=Path, required=True)
    parser.add_argument("--cmake", default="cmake")
    parser.add_argument("--generator")
    parser.add_argument("--define", action="append", default=[], metavar="NAME=VALUE")
    args = parser.parse_args()
    try:
        build(args)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
