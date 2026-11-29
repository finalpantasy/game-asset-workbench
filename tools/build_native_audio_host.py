"""Build the Windows native audio effect host and collect its license notices."""

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys


MANIFEST = Path(__file__).resolve().parent / "native_audio_host/Cargo.toml"
TRANSIT = "git+https://github.com/transit-audio/transit?"


def cargo(*args, capture=False):
    flags = subprocess.BELOW_NORMAL_PRIORITY_CLASS | subprocess.CREATE_NO_WINDOW
    with subprocess.Popen(["cargo", *map(str, args)], creationflags=flags, text=True, encoding="utf-8",
                          stdout=subprocess.PIPE if capture else None) as child:
        try:
            stdout, _ = child.communicate(timeout=600)
        except subprocess.TimeoutExpired:
            subprocess.run(["taskkill", "/pid", str(child.pid), "/t", "/f"], capture_output=True, check=False)
            child.wait()
            raise
        if child.returncode:
            raise subprocess.CalledProcessError(child.returncode, child.args)
    return stdout


def licenses(folder):
    prefixes = ("license", "licence", "copying", "notice", "attribution", "copyright")
    return sorted(path for path in folder.iterdir() if path.is_file() and path.name.lower().startswith(prefixes))


def write_notices(destination, packages, transit):
    included = []
    shared = licenses(transit)
    if not shared:
        raise ValueError("Transit license files are missing from its Cargo checkout")

    def section(label, paths):
        included.append(f"\n{label}\n".encode())
        for path in paths:
            included.extend((f"\n{path.name}\n".encode(), path.read_bytes(), b"\n"))

    section("Transit workspace licenses and attribution (https://github.com/transit-audio/transit)", shared)
    for package in sorted(packages, key=lambda item: (item["name"], item["version"])):
        if package["source"] is None:
            continue
        name = package["name"]
        folder = Path(package["manifest_path"]).parent
        paths = licenses(folder)
        if name == "com-scrape-types" and package["version"] == "0.1.1" and not paths:
            # The published crate omits the vst3-rs workspace license files. They are
            # identical in its source revision and in the pinned vst3 0.3.0 crate.
            matching = next((item for item in packages if item["name"] == "vst3" and item["version"] == "0.3.0"),
                            None)
            if matching is not None:
                paths = licenses(Path(matching["manifest_path"]).parent)
        is_transit = package["source"].startswith(TRANSIT)
        if not paths and not is_transit:
            raise ValueError(f"Find the license text for {name} {package['version']}")
        label = f"{name} {package['version']} ({package['license']})"
        if is_transit:
            label += ". See the Transit workspace licenses above."
        section(label, paths)
    destination.write_bytes(b"GAW native audio host third-party notices\n" + b"".join(included))


def build(output, fixtures):
    cargo("build", "--release", "--locked", "--manifest-path", MANIFEST, "--target-dir", output)
    metadata = json.loads(cargo("metadata", "--locked", "--format-version", "1", "--filter-platform",
                                "x86_64-pc-windows-msvc", "--manifest-path", MANIFEST, capture=True))
    packages = {package["name"]: package for package in metadata["packages"]}
    transit_manifest = Path(packages["transit-clap-host"]["manifest_path"])
    write_notices(output / "THIRD-PARTY-NOTICES.txt", metadata["packages"], transit_manifest.parents[2])

    if fixtures is not None:
        for kind in ("clap", "vst3"):
            checkout = Path(packages[f"transit-{kind}-host"]["manifest_path"]).parent
            fixture = checkout / "tests/fixture/Cargo.toml"
            cargo("build", "--release", "--locked", "--manifest-path", fixture, "--target-dir", output)
            path = fixtures / kind / f"Fixture.{kind}"
            if kind == "vst3":
                path = path / "Contents/x86_64-win" / path.name
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(output / "release" / f"{kind}_fixture.dll", path)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out-dir", type=Path, default=Path("target/native-audio-host"))
    parser.add_argument("--test-fixtures", type=Path)
    args = parser.parse_args()
    if sys.platform != "win32":
        parser.error("The release host and test fixtures are built on Windows")
    try:
        build(args.out_dir.resolve(), args.test_fixtures.resolve() if args.test_fixtures else None)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
