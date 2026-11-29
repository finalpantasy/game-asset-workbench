"""Stage the private Python runtime and AAF writer for the Windows audio app."""

import argparse
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from zipfile import ZipFile

from build_projectconverter import archive


PYTHON = ("https://www.python.org/ftp/python/3.14.6/python-3.14.6-embed-amd64.zip",
          "df901e84a896ff1ee720ad03377e0c8d8c2244fda79808aeeaff6316df1cb75c")
AAF = ("https://files.pythonhosted.org/packages/21/a6/4d89acdb0cfa4791166103e4c8d4392fb1026bdb339705189d472c107d3c/"
       "pyaaf2-1.7.1-py2.py3-none-any.whl",
       "67870dcce5239f463767f7acedcfab50f0a1e193525e3b6fa0889ebbeb0c55e6")


def build(output, cache):
    if sys.platform != "win32":
        raise ValueError("Build the Windows audio runtime on Windows")
    if output.exists():
        raise ValueError("Choose a new runtime output folder")
    output.parent.mkdir(parents=True, exist_ok=True)
    cache.mkdir(parents=True, exist_ok=True)
    python = archive(cache, "python-3.14.6-embed-amd64.zip", PYTHON)
    aaf = archive(cache, "pyaaf2-1.7.1-py2.py3-none-any.whl", AAF)
    with TemporaryDirectory(prefix="gaw-audio-runtime-", dir=output.parent) as directory:
        stage = Path(directory) / "ready"
        with ZipFile(python) as package:
            package.extractall(stage)
        with ZipFile(aaf) as wheel:
            wheel.extractall(stage / "Lib/site-packages")
        search = stage / "python314._pth"
        search.write_text("python314.zip\n.\nLib/site-packages\n../../tools\n", encoding="utf-8")
        subprocess.run([stage / "python.exe", "-B", "-c",
                        "import aaf2, sys; assert sys.version_info[:3] == (3, 14, 6); assert aaf2.__version__ == '1.7.1'"],
                       cwd=stage, check=True, timeout=15)
        stage.rename(output)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out-dir", type=Path, required=True)
    parser.add_argument("--cache", type=Path, default=Path("target/audio-downloads"))
    args = parser.parse_args()
    try:
        build(args.out_dir.resolve(), args.cache.resolve())
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
